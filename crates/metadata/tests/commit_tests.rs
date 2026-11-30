//! Commit objects (CMT-01, CMT-02): every commit that changes the tree
//! writes one immutable commit object, and the `RootUpdate` record names it.

use std::sync::{Arc, Mutex};

use metadata::commit::read_commit;
use metadata::segment::scan_store;
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::{NodeReader, StoreIo};
use metadata::wal::{create_wal, WalConfig};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use tempfile::TempDir;

const CLOCK: u64 = 1_700_000_000;

fn store(dir: &TempDir, config: WalConfig) -> DictMetadataStore {
    std::fs::create_dir_all(dir.path().join("segments")).unwrap();
    let wal = create_wal(config, dir.path(), 1).unwrap();
    let mut meta = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap())));
    meta.set_wal(wal);
    meta.test_set_clock(CLOCK);
    meta
}

/// A change of the tree: a new file in the root directory.
fn change(meta: &DictMetadataStore, name: &str) {
    let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    meta.link(1, name, ino).unwrap();
}

fn reader(meta: &DictMetadataStore) -> NodeReader {
    NodeReader(Arc::clone(meta.io().lock().unwrap().store()))
}

fn segments(dir: &TempDir) -> std::path::PathBuf {
    dir.path().join("segments")
}

#[test]
fn a_commit_writes_a_commit_object() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    let root = meta.commit().unwrap();
    let head = meta.head_commit().expect("a head commit after a commit");
    let c = read_commit(&mut reader(&meta), &head).unwrap();
    assert_eq!(c.tree, root);
    assert!(c.parents.is_empty());
    assert_eq!(c.time, CLOCK);
    assert_eq!(c.node, [0; 16]);
    assert_eq!(c.message, None);
}

#[test]
fn the_next_commit_names_the_first_as_parent() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    meta.commit().unwrap();
    let first = meta.head_commit().unwrap();
    change(&meta, "b");
    let root = meta.commit().unwrap();
    let second = meta.head_commit().unwrap();
    assert_ne!(first, second);
    let c = read_commit(&mut reader(&meta), &second).unwrap();
    assert_eq!(c.tree, root);
    assert_eq!(c.parents, vec![first]);
}

#[test]
fn scan_store_reads_the_head_back() {
    for config in [WalConfig::PerOp, WalConfig::FlushOnFsync] {
        let dir = TempDir::new().unwrap();
        let meta = store(&dir, config);
        change(&meta, "a");
        let root = meta.commit().unwrap();
        let state = scan_store(&segments(&dir)).unwrap();
        let head = state.head.expect("a head in the segments");
        assert_eq!(Some(head.commit), meta.head_commit());
        assert_eq!(head.root, root);
        assert_eq!(read_commit(&mut reader(&meta), &head.commit).unwrap().tree, head.root);
    }
}

#[test]
fn a_reload_keeps_the_parent_chain() {
    let dir = TempDir::new().unwrap();
    let (old_head, old_root) = {
        let meta = store(&dir, WalConfig::PerOp);
        change(&meta, "a");
        meta.commit().unwrap();
        meta.shutdown_wal().unwrap();
        let state = scan_store(&segments(&dir)).unwrap();
        let h = state.head.unwrap();
        (h.commit, h.root)
    };
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::load_from_root(Arc::clone(&io), &old_root).unwrap();
    meta.test_set_clock(CLOCK + 5);
    meta.attach_refs(RefsInit { owner: metadata::registry::RefId::NIL, head: Some((old_head, old_root)) });
    assert_eq!(meta.head_commit(), Some(old_head));
    change(&meta, "b");
    let root = meta.commit().unwrap();
    let c = read_commit(&mut reader(&meta), &meta.head_commit().unwrap()).unwrap();
    assert_eq!(c.parents, vec![old_head]);
    assert_eq!(c.tree, root);
    assert_eq!(c.time, CLOCK + 5);
}
