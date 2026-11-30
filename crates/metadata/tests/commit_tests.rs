//! Commit objects (CMT-01, CMT-02): every commit that changes the tree
//! writes one immutable commit object, and the `RootUpdate` record names it.

use std::sync::{Arc, Mutex};

use metadata::commit::read_commit;
use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::segment::{scan_store, RootState, SegmentEntry, SegmentWriter};
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::{NodeReader, StoreIo};
use metadata::wal::{create_wal, WalConfig};
use slicefs_traits::key::ObjectKey;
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

/// REG-03: the node ID that `attach_refs` sets is the node of every commit
/// object that the store writes.
#[test]
fn a_commit_carries_the_node_id_of_attach_refs() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    let node = [0xA5; 16];
    meta.attach_refs(RefsInit { node_id: node, owner: RefId::NIL, head: None, registry: Registry::new() });
    change(&meta, "a");
    meta.commit().unwrap();
    let first = meta.head_commit().unwrap();
    change(&meta, "b");
    meta.commit().unwrap();
    for key in [first, meta.head_commit().unwrap()] {
        assert_eq!(read_commit(&mut reader(&meta), &key).unwrap().node, node);
    }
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
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: RefId::NIL, head: Some((old_head, old_root)), registry: Registry::new() });
    assert_eq!(meta.head_commit(), Some(old_head));
    change(&meta, "b");
    let root = meta.commit().unwrap();
    let c = read_commit(&mut reader(&meta), &meta.head_commit().unwrap()).unwrap();
    assert_eq!(c.parents, vec![old_head]);
    assert_eq!(c.tree, root);
    assert_eq!(c.time, CLOCK + 5);
}

fn objects(meta: &DictMetadataStore) -> u64 {
    meta.io().lock().unwrap().store().stats().objects
}

#[test]
fn an_unchanged_tree_writes_no_commit() {
    for config in [WalConfig::PerOp, WalConfig::FlushOnFsync] {
        let dir = TempDir::new().unwrap();
        let meta = store(&dir, config);
        change(&meta, "a");
        let first = meta.commit_head().unwrap();
        let objects_after_first = objects(&meta);
        // Later in time, no change of the tree: still no new commit.
        meta.test_set_clock(CLOCK + 60);
        let second = meta.commit_head().unwrap();
        assert_eq!(second, first, "the same commit key");
        assert_eq!(meta.head_commit(), Some(first), "the head stays");
        assert_eq!(objects(&meta), objects_after_first, "no commit object was written");
        // The head in the segments is the same commit.
        assert_eq!(scan_store(&segments(&dir)).unwrap().head.unwrap().commit, first);
    }
}

#[test]
fn commit_head_returns_the_commit_after_a_change() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    let c = meta.commit_head().unwrap();
    assert_eq!(Some(c), meta.head_commit());
    assert_eq!(read_commit(&mut reader(&meta), &c).unwrap().time, CLOCK);
}

#[test]
fn a_detached_store_writes_its_first_commit() {
    let dir = TempDir::new().unwrap();
    let root = {
        let meta = store(&dir, WalConfig::PerOp);
        change(&meta, "a");
        let root = meta.commit().unwrap();
        meta.shutdown_wal().unwrap();
        root
    };
    // Loaded and not attached: no head, so the first commit writes a commit
    // object even though the tree did not change.
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::load_from_root(io, &root).unwrap();
    meta.test_set_clock(CLOCK);
    assert_eq!(meta.head_commit(), None);
    let c = meta.commit_head().unwrap();
    let commit = read_commit(&mut reader(&meta), &c).unwrap();
    assert_eq!(commit.tree, root);
    assert!(commit.parents.is_empty());
}

#[test]
fn a_change_after_an_unchanged_commit_links_to_it() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    let first = meta.commit_head().unwrap();
    assert_eq!(meta.commit_head().unwrap(), first);
    change(&meta, "b");
    meta.test_set_clock(CLOCK + 1);
    let third = meta.commit_head().unwrap();
    assert_ne!(third, first);
    let c = read_commit(&mut reader(&meta), &third).unwrap();
    assert_eq!(c.parents, vec![first]);
}

/// A registry with one tag.
fn one_tag() -> Registry {
    let mut r = Registry::new();
    r.apply_put(RefEntry {
        id: RefId::new_v7(CLOCK * 1000, [7; 10]),
        kind: RefKind::Tag,
        target: ObjectKey::example(77),
        created_at: CLOCK,
        parent: None,
        props: [("name".to_owned(), "v1".to_owned())].into(),
    });
    r
}

#[test]
fn the_registry_survives_a_commit_and_a_reload() {
    let dir = TempDir::new().unwrap();
    let registry = one_tag();
    {
        let meta = store(&dir, WalConfig::PerOp);
        meta.attach_refs(RefsInit { node_id: [0; 16], owner: RefId::NIL, head: None, registry: registry.clone() });
        change(&meta, "a");
        meta.commit().unwrap();
        assert_eq!(scan_store(&segments(&dir)).unwrap().registry, registry);
        // A second commit rotates the log again: the registry is in the new seed.
        change(&meta, "b");
        meta.commit().unwrap();
        assert_eq!(scan_store(&segments(&dir)).unwrap().registry, registry);
        meta.shutdown_wal().unwrap();
    }
    // A reload attaches what the scan found; the next commit keeps it.
    let state = scan_store(&segments(&dir)).unwrap();
    let head = state.head.unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::load_from_root(io, &head.root).unwrap();
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: head.owner, head: Some((head.commit, head.root)), registry: state.registry });
    let wal = create_wal(WalConfig::PerOp, dir.path(), 9).unwrap();
    let mut meta = meta;
    meta.set_wal(wal);
    change(&meta, "c");
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();
    assert_eq!(scan_store(&segments(&dir)).unwrap().registry, registry);
}

#[test]
fn a_bad_checkpoint_fails_the_scan() {
    let dir = TempDir::new().unwrap();
    let segs = segments(&dir);
    std::fs::create_dir_all(&segs).unwrap();
    let path = segs.join("segment-000001.seg");
    let mut w = SegmentWriter::new(&path, 1).unwrap();
    let state = RootState {
        owner: RefId::NIL,
        commit: ObjectKey::example(1),
        root: ObjectKey::example(2),
        registry: vec![9],
    };
    w.write_entry(&SegmentEntry::RootUpdate(state)).unwrap();
    w.close().unwrap();
    let err = scan_store(&segs).unwrap_err().to_string();
    assert!(err.contains("segment-000001.seg"), "names the segment: {err}");
    assert!(err.contains("registry checkpoint"), "says what failed: {err}");
}
