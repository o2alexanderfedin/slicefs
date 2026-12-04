//! Tests for the roots of the registry (the old GC mark is gone).

use slicefs_traits::key::ObjectKey;

// ─── Tag-aware GC roots ──────────────────────────────────────────────────────

use std::sync::{Arc, Mutex};

use chunk_store::ChunkStore;
use metadata::registry::{RefEntry, RefId, RefKind};
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};

fn new_store(dir: &tempfile::TempDir) -> (Arc<ChunkStore>, DictMetadataStore) {
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let cs = Arc::clone(io.lock().unwrap().store());
    let mut store = DictMetadataStore::new(io);
    // A ref change needs a write log.
    std::fs::create_dir_all(dir.path().join("segments")).unwrap();
    store.set_wal(metadata::wal::create_wal(metadata::wal::WalConfig::PerOp, dir.path(), 1).unwrap());
    (cs, store)
}

fn ref_at(store: &DictMetadataStore, kind: RefKind, commit: ObjectKey, n: u8) -> RefId {
    let id = RefId::new_v7(1_700_000_000_000 + u64::from(n), [n; 10]);
    store
        .put_ref(RefEntry {
            id,
            kind,
            target: commit,
            created_at: 1_700_000_000,
            parent: None,
            props: [("name".to_owned(), format!("r{n}"))].into(),
        })
        .unwrap();
    id
}

/// `gc_roots` lists the target commit and the tree of a branch, a tag, a pin
/// and a temp ref, and the head.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn test_gc_roots_includes_every_ref_kind() {
    let dir = tempfile::TempDir::new().unwrap();
    let (_cs, store) = new_store(&dir);
    let mut commits = Vec::new();
    for (i, kind) in [RefKind::Branch, RefKind::Tag, RefKind::Pin, RefKind::Temp].into_iter().enumerate() {
        let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
        store.link(1, &format!("f{i}"), ino).unwrap();
        let commit = store.commit_head().unwrap();
        let tree = store.current_root().unwrap();
        ref_at(&store, kind, commit, i as u8);
        commits.push((commit, tree));
    }
    // A head that no ref names.
    let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    store.link(1, "head", ino).unwrap();
    let head = (store.commit_head().unwrap(), store.current_root().unwrap());
    commits.push(head);

    let roots = store.gc_roots().unwrap();
    for (commit, tree) in &commits {
        assert!(roots.file_roots.contains(commit), "the commit {commit:?} is a root");
        assert!(roots.meta_roots.contains(tree), "its tree {tree:?} is a root");
    }
    assert_eq!(roots.file_roots.len(), 5);
    assert_eq!(roots.meta_roots.len(), 5);
}
