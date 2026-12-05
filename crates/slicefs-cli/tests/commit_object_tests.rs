//! The parent chain through seed and a non-FUSE load (CMT-01): the commit
//! of a loaded store names the seed's commit as its parent. Store format 9 at
//! the command level (REG-03): `seed` makes a store with a random node ID, one
//! default branch and a first commit with no parent; every commit object of
//! the store carries the node ID of its header; a second `seed` into the store
//! is refused and changes nothing.

mod common;

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};

use metadata::commit::read_commit;
use metadata::registry::RefKind;
use metadata::segment::{scan_store, StoreState};
use metadata::store_io::NodeReader;
use metadata::wal::WalConfig;
use slicefs_cli::content::{self, SaltOpt};
use slicefs_cli::header::{self, FORMAT_FILE, REFS_FLAG, REFS_RELEASE};
use slicefs_cli::mount::load_store;
use slicefs_cli::{mount, seed};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use tempfile::TempDir;

/// Names, sizes and blake3 hashes of all files and directories under `root`.
fn tree(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    let mut buf = vec![0u8; 64 << 10];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(root).unwrap().display().to_string();
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                out.insert(format!("{rel}/"), String::new());
                todo.push(p);
                continue;
            }
            let mut f = std::fs::File::open(&p).unwrap();
            let mut h = blake3::Hasher::new();
            loop {
                let n = f.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            out.insert(rel, format!("{} {}", m.len(), h.finalize().to_hex()));
        }
    }
    out
}

/// A source with one small file at `<dir>/src`.
fn source(dir: &Path) -> std::path::PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    src
}

/// The node ID in the header of `store`.
fn node(store: &Path) -> [u8; 16] {
    let text = std::fs::read_to_string(store.join(FORMAT_FILE)).unwrap();
    header::parse(store, &text).unwrap().node().expect("a node line")
}

fn state(store: &Path) -> StoreState {
    scan_store(&store.join("segments")).unwrap()
}

/// The commit object `key` of the store whose objects `io` reads.
fn commit_node(io: &Arc<Mutex<metadata::store_io::StoreIo>>, key: &slicefs_traits::key::ObjectKey) -> metadata::commit::Commit {
    let reader = NodeReader(Arc::clone(io.lock().unwrap().store()));
    read_commit(&mut { reader }, key).unwrap()
}

/// The one ref of `state` must be the default Branch, the target of which is
/// the head commit, with the property `name` = `main`.
fn assert_one_default_branch(state: &StoreState) {
    let head = state.head.as_ref().expect("a head");
    assert_eq!(state.registry.len(), 1, "one ref");
    let id = state.registry.default_ref().expect("a default ref");
    let entry = state.registry.get(&id).expect("the default ref is in the registry");
    assert_eq!(entry.kind, RefKind::Branch);
    assert_eq!(entry.target, head.commit, "the default branch targets the head commit");
    assert_eq!(id, head.owner, "the default branch is the owner ref");
    assert_eq!(entry.props.get("name").map(String::as_str), Some("main"));
}

#[test]
fn seed_makes_a_node_and_one_default_branch() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    seed::run_seed(&store, &source(dir.path()), None).unwrap();

    // The header: format 10, a node line of 32 lowercase hex digits and the flag.
    let text = std::fs::read_to_string(store.join(FORMAT_FILE)).unwrap();
    assert!(text.starts_with("slicefs-store 10 "), "{text}");
    let node_lines: Vec<&str> = text.lines().filter(|l| l.starts_with("node ")).collect();
    assert_eq!(node_lines.len(), 1, "{text}");
    let hex = node_lines[0].strip_prefix("node ").unwrap();
    assert!(hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{hex}");
    assert!(text.lines().any(|l| l == format!("incompat {REFS_FLAG} {REFS_RELEASE}")), "{text}");
    assert_ne!(node(&store), [0u8; 16], "the node ID is random");

    // The registry: one Branch, the default, at the first commit.
    let state = state(&store);
    assert_one_default_branch(&state);
    let head = state.head.as_ref().unwrap();
    assert_eq!(head.owner.as_bytes()[6] >> 4, 7, "the owner is a UUIDv7");

    // The first commit: no parent, the imported tree, the node of the header.
    let io = Arc::new(Mutex::new(content::store_io(&store).unwrap()));
    let c = commit_node(&io, &head.commit);
    assert!(c.parents.is_empty());
    assert_eq!(c.tree, head.root);
    assert_eq!(c.node, node(&store));
}

#[test]
fn two_new_stores_have_two_node_ids() {
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    seed::run_seed(&a, &src, None).unwrap();
    seed::run_seed(&b, &src, None).unwrap();
    assert_ne!(node(&a), node(&b));
    assert_ne!(state(&a).head.unwrap().owner, state(&b).head.unwrap().owner);
}

#[test]
fn a_commit_after_a_mount_load_carries_the_node_and_moves_the_default_branch() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    seed::run_seed(&store, &source(dir.path()), None).unwrap();
    let first = state(&store).head.unwrap();

    let (meta, io, _locks) = load_store(&store, WalConfig::PerOp, None).unwrap();
    let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    meta.link(1, "b.txt", ino).unwrap();
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();

    let after = state(&store);
    let head = after.head.as_ref().unwrap();
    assert_ne!(head.commit, first.commit, "the commit changed the head");
    assert_one_default_branch(&after);
    let c = commit_node(&io, &head.commit);
    assert_eq!(c.parents, [first.commit], "the parent is the seed commit");
    assert_eq!(c.node, node(&store));
}

#[test]
fn a_second_seed_is_refused_and_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed::run_seed(&store, &src, None).unwrap();
    let before = tree(&store);

    let err = seed::run_seed(&store, &src, None).unwrap_err().to_string();
    assert_eq!(err, seed::msg_store_has_data(&store));
    assert_eq!(tree(&store), before, "segments/, packs/ and FORMAT are unchanged");

    // The salt and profile checks come first.
    let err = seed::run_seed_with_salt(&store, &src, None, None, Some(SaltOpt::Random)).unwrap_err().to_string();
    assert_eq!(err, header::msg_salt_differs(&store, false, "random"));
    let other = chunk_store::ChunkProfile::new(16384, 65536, 262144).unwrap();
    let err = seed::run_seed_with(&store, &src, None, Some(other)).unwrap_err().to_string();
    assert_eq!(err, header::msg_profile_differs(&store, chunk_store::ChunkProfile::DEFAULT, other));
    assert_eq!(tree(&store), before, "still unchanged");
}

#[test]
fn a_store_opened_with_load_attached_keeps_its_default_branch() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    seed::run_seed(&store, &source(dir.path()), None).unwrap();
    let first = state(&store).head.unwrap();

    let io = Arc::new(Mutex::new(content::store_io(&store).unwrap()));
    let mut meta = common::load_attached(&store, io);
    meta.set_wal(metadata::wal::create_wal(WalConfig::PerOp, &store, 2).unwrap());
    let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    meta.link(1, "c.txt", ino).unwrap();
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();

    let after = state(&store);
    assert_ne!(after.head.as_ref().unwrap().commit, first.commit);
    assert_one_default_branch(&after);
}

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
