//! The parent chain through seed and a non-FUSE load (CMT-01): the commit
//! of a loaded store names the seed's commit as its parent.

use metadata::commit::read_commit;
use metadata::segment::scan_store;
use metadata::store_io::NodeReader;
use metadata::wal::WalConfig;
use slicefs_cli::{mount, seed};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use std::sync::Arc;
use tempfile::TempDir;

#[test]
fn a_commit_after_seed_and_load_names_the_seed_commit_as_parent() {
    let store = TempDir::new().unwrap();
    let source = TempDir::new().unwrap();
    std::fs::write(source.path().join("a.txt"), b"alpha").unwrap();
    std::fs::write(source.path().join("b.txt"), b"beta").unwrap();
    seed::run_seed(store.path(), source.path(), None).unwrap();

    let segs = store.path().join("segments");
    let seeded = scan_store(&segs).unwrap().head.expect("seed wrote a head");
    let seed_commit = {
        let io = metadata::store_io::StoreIo::open(store.path()).unwrap();
        let mut r = NodeReader(Arc::clone(io.store()));
        let c = read_commit(&mut r, &seeded.commit).unwrap();
        assert_eq!(c.tree, seeded.root);
        assert!(c.parents.is_empty(), "the first commit has no parent");
        seeded.commit
    };

    {
        let (meta, _io, _locks) = mount::load_store(store.path(), WalConfig::PerOp, None).unwrap();
        assert_eq!(meta.head_commit(), Some(seed_commit));
        let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
        meta.link(1, "c.txt", ino).unwrap();
        meta.commit().unwrap();
        meta.shutdown_wal().unwrap();
    }

    let head = scan_store(&segs).unwrap().head.unwrap();
    assert_ne!(head.commit, seed_commit);
    assert_ne!(head.root, seeded.root);
    let io = metadata::store_io::StoreIo::open(store.path()).unwrap();
    let c = read_commit(&mut NodeReader(Arc::clone(io.store())), &head.commit).unwrap();
    assert_eq!(c.parents, vec![seed_commit]);
    assert_eq!(c.tree, head.root);
}

#[test]
fn a_bad_checkpoint_refuses_the_load() {
    use metadata::registry::RefId;
    use metadata::segment::{RootState, SegmentEntry, SegmentWriter};

    let store = TempDir::new().unwrap();
    let source = TempDir::new().unwrap();
    std::fs::write(source.path().join("a.txt"), b"alpha").unwrap();
    seed::run_seed(store.path(), source.path(), None).unwrap();

    // Replace the seed's segment by one whose registry checkpoint is damaged.
    let segs = store.path().join("segments");
    let head = scan_store(&segs).unwrap().head.unwrap();
    let path = segs.join("segment-000001.seg");
    std::fs::remove_file(&path).unwrap();
    let mut w = SegmentWriter::new(&path, 1).unwrap();
    let bad = RootState { owner: RefId::NIL, commit: head.commit, root: head.root, registry: vec![9] };
    w.write_entry(&SegmentEntry::RootUpdate(bad)).unwrap();
    w.close().unwrap();

    let listing = |dir: &std::path::Path| {
        let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        v.sort();
        v
    };
    let before = listing(&segs);
    let err = match mount::load_store(store.path(), WalConfig::PerOp, None) {
        Ok(_) => panic!("a damaged checkpoint must refuse the load"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("registry checkpoint"), "{err}");
    assert_eq!(listing(&segs), before, "segments/ is unchanged");
}
