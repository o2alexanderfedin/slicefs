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

/// The bytes of the pack files of the store, after a sync. A new object
/// makes a new pack file; a put of an object that the store has makes none
/// (the front does not count a new object apart from a repeated one).
fn objects(meta: &DictMetadataStore) -> u64 {
    let io = meta.io().lock().unwrap();
    io.store().sync().unwrap();
    let mut bytes = 0;
    let mut todo = vec![io.root().join("pack")];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let m = e.metadata().unwrap();
            if m.is_dir() {
                todo.push(e.path());
            } else {
                bytes += m.len();
            }
        }
    }
    bytes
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
    // The reloaded store has no test clock yet: a commit at the real time
    // would raise the high-water time above the registry built at CLOCK.
    meta.test_set_clock(CLOCK);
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

/// CONTEXT [Research OQ3]: every commit puts its time into the high-water
/// time of the checkpoint, and the high-water time never goes down.
#[test]
fn commits_raise_the_high_water_time_and_never_lower_it() {
    let dir = TempDir::new().unwrap();
    // A ref created 100 s before the clock of the commit.
    let mut registry = Registry::new();
    registry.apply_put(RefEntry {
        id: RefId::new_v7((CLOCK - 100) * 1000, [3; 10]),
        kind: RefKind::Tag,
        target: ObjectKey::example(77),
        created_at: CLOCK - 100,
        parent: None,
        props: [("name".to_owned(), "old".to_owned())].into(),
    });
    assert_eq!(registry.high_water(), CLOCK - 100);
    {
        let meta = store(&dir, WalConfig::PerOp);
        meta.attach_refs(RefsInit { node_id: [0; 16], owner: RefId::NIL, head: None, registry });
        assert_eq!(meta.high_water(), CLOCK - 100);
        assert_eq!(meta.owner(), RefId::NIL);
        change(&meta, "a");
        meta.commit().unwrap();
        assert_eq!(scan_store(&segments(&dir)).unwrap().registry.high_water(), CLOCK);
        assert_eq!(meta.high_water(), CLOCK, "memory and disk agree");
        assert_eq!(meta.high_water(), meta.registry().high_water());
        // A later commit with a clock that went back keeps the high water.
        meta.test_set_clock(CLOCK - 50);
        change(&meta, "b");
        meta.commit().unwrap();
        assert_eq!(scan_store(&segments(&dir)).unwrap().registry.high_water(), CLOCK);
        // note_time raises it in memory; a commit that changes no tree makes it durable.
        meta.test_set_clock(CLOCK);
        meta.note_time(CLOCK + 500);
        assert_eq!(meta.high_water(), CLOCK + 500);
        assert_eq!(scan_store(&segments(&dir)).unwrap().registry.high_water(), CLOCK, "not durable before a commit");
        meta.commit().unwrap();
        assert!(scan_store(&segments(&dir)).unwrap().registry.high_water() >= CLOCK + 500);
        // note_time with a lower time does nothing.
        meta.note_time(5);
        assert_eq!(meta.high_water(), CLOCK + 500);
        meta.shutdown_wal().unwrap();
    }
    // After a reload the high-water time is still there, and a commit of the
    // reloaded store at an earlier clock (C - 50) does not lower it.
    let state = scan_store(&segments(&dir)).unwrap();
    let high = state.registry.high_water();
    assert!(high >= CLOCK + 500);
    let head = state.head.unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let mut meta = DictMetadataStore::load_from_root(io, &head.root).unwrap();
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: head.owner, head: Some((head.commit, head.root)), registry: state.registry });
    assert_eq!(meta.high_water(), high, "attach keeps the scanned high-water time");
    meta.set_wal(create_wal(WalConfig::PerOp, dir.path(), 50).unwrap());
    meta.test_set_clock(CLOCK - 50);
    change(&meta, "c");
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();
    assert_eq!(scan_store(&segments(&dir)).unwrap().registry.high_water(), high, "an earlier clock does not lower it");
}

/// An unchanged-tree commit (the tree is the head's tree) still raises the
/// high-water time with the clock.
#[test]
fn an_unchanged_commit_raises_the_high_water_time_with_the_clock() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: RefId::NIL, head: None, registry: Registry::new() });
    change(&meta, "a");
    meta.commit().unwrap();
    let head = meta.head_commit().unwrap();
    assert_eq!(scan_store(&segments(&dir)).unwrap().registry.high_water(), CLOCK);
    meta.test_set_clock(CLOCK + 900);
    meta.commit().unwrap();
    assert_eq!(meta.head_commit().unwrap(), head, "the tree did not change: no new commit");
    assert_eq!(scan_store(&segments(&dir)).unwrap().registry.high_water(), CLOCK + 900);
}

/// ROOT-06 (research F4): a commit carries the message of its own
/// `begin_commit_with`, and its caller gets its own commit key from the
/// outcome, never from a read of the head after the call.
#[test]
fn a_commit_with_a_message_stores_it() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    let p = meta.begin_commit_with(Some("m".into())).unwrap();
    let outcome = meta.finish_commit_outcome(p).unwrap();
    assert!(outcome.new, "a changed tree writes a commit object");
    assert_eq!(read_commit(&mut reader(&meta), &outcome.commit).unwrap().message.as_deref(), Some("m"));
    assert_eq!(meta.head_commit(), Some(outcome.commit), "the outcome is the head commit");
    assert_eq!(read_commit(&mut reader(&meta), &outcome.commit).unwrap().tree, outcome.root);
}

/// Phase 36 review WR-01: the outcome names the first parent of the commit
/// object that it wrote (the head before the commit), so a mount can log the
/// link; no new commit object gives no parent.
#[test]
fn the_outcome_names_the_parent_of_a_new_commit() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    let before = meta.head_commit();
    let first = meta.finish_commit_outcome(meta.begin_commit_with(None).unwrap()).unwrap();
    assert!(first.new);
    assert_eq!(first.parent, before, "the head before the commit");
    assert_eq!(read_commit(&mut reader(&meta), &first.commit).unwrap().parents.first().copied(), first.parent);
    change(&meta, "b");
    let second = meta.finish_commit_outcome(meta.begin_commit_with(None).unwrap()).unwrap();
    assert!(second.new);
    assert_eq!(second.parent, Some(first.commit));
    let same = meta.finish_commit_outcome(meta.begin_commit_with(None).unwrap()).unwrap();
    assert!(!same.new);
    assert_eq!(same.parent, None, "no new commit object: no new link");
}

/// CMT-02 with a message: an equal tree gives the head commit, no new
/// commit object, and the message is dropped.
#[test]
fn an_unchanged_tree_gives_the_head_and_no_new_commit() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    let first = meta.finish_commit_outcome(meta.begin_commit_with(None).unwrap()).unwrap();
    let objects_before = objects(&meta);
    let p = meta.begin_commit_with(Some("x".into())).unwrap();
    let outcome = meta.finish_commit_outcome(p).unwrap();
    assert!(!outcome.new, "an equal tree writes no commit object");
    assert_eq!(outcome.commit, first.commit, "the old head");
    assert_eq!(meta.head_commit(), Some(first.commit));
    assert_eq!(objects(&meta), objects_before, "no commit object carries the message");
    assert_eq!(read_commit(&mut reader(&meta), &outcome.commit).unwrap().message, None);
}

/// T-35-01: a message over `MAX_MESSAGE` is refused with an error before the
/// cut (the encoder would panic); the store still commits afterwards. An
/// empty message is no message.
#[test]
fn a_message_over_the_limit_is_refused() {
    let dir = TempDir::new().unwrap();
    let meta = store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    let long = "x".repeat(metadata::commit::MAX_MESSAGE + 1);
    let refused = meta.begin_commit_with(Some(long)).err().expect("a message over the limit is refused");
    assert!(refused.to_string().contains("at most 65536 bytes"), "{refused}");
    assert_eq!(meta.head_commit(), None, "nothing was committed");
    let outcome = meta.finish_commit_outcome(meta.begin_commit_with(Some(String::new())).unwrap()).unwrap();
    assert!(outcome.new);
    assert_eq!(read_commit(&mut reader(&meta), &outcome.commit).unwrap().message, None, "an empty message is none");
    // The limit itself is accepted.
    change(&meta, "b");
    let max = "y".repeat(metadata::commit::MAX_MESSAGE);
    let outcome = meta.finish_commit_outcome(meta.begin_commit_with(Some(max.clone())).unwrap()).unwrap();
    assert_eq!(read_commit(&mut reader(&meta), &outcome.commit).unwrap().message, Some(max));
}

// ── Commits and root records are typed single objects (plan 41-15) ──────────

mod typed {
    use std::time::Duration;

    use chunk_store::file::FileWriter;
    use chunk_store::{ChunkStore, Options};
    use metadata::commit::{write_commit, Commit};
    use metadata::kinds::{K_COMMIT, K_MAP_DIR, K_MAP_INODE, K_MAP_MANIFEST, K_MAP_REFCOUNT, K_MAP_XATTR, K_ROOT};
    use metadata::refs::SliceRefs;
    use metadata::store_io::{get_object, to_id, to_key};
    use storage::mem_shared::MemShared;
    use storage_engine::{collect, CollectOptions, Refs, Store};

    use super::*;

    /// A store of SliceFS on a front in RAM that records links with
    /// `SliceRefs`, and the engine store under it (for a collection).
    struct Fx {
        engine: Store,
        front: Arc<ChunkStore>,
        meta: DictMetadataStore,
        _scratch: TempDir,
    }

    fn fx() -> Fx {
        let mem = Arc::new(MemShared::new());
        let scratch = TempDir::new().unwrap();
        let engine = Store::new(mem.clone(), mem, scratch.path().to_path_buf());
        let front = Arc::new(ChunkStore::new(engine.clone(), Options { refs: Some(Arc::new(SliceRefs)), ..Options::default() }).unwrap());
        let meta = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&front)))));
        meta.test_set_clock(CLOCK);
        Fx { engine, front, meta, _scratch: scratch }
    }

    /// A file named `name` in the root with `bytes` as content: its inode.
    fn file(fx: &Fx, name: &str, bytes: &[u8]) -> u64 {
        let ino = fx.meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
        fx.meta.link(1, name, ino).unwrap();
        let mut w = FileWriter::new();
        w.write(&fx.front, bytes).unwrap();
        let key = to_key(w.finish(&fx.front).unwrap());
        fx.meta.set_manifest(ino, &[key]).unwrap();
        fx.meta.increment_refcount(&key);
        ino
    }

    fn collect_all(engine: &Store) {
        let o = CollectOptions { grace: Duration::ZERO, dead_one_of: u64::MAX, ..CollectOptions::default() };
        collect(engine, &SliceRefs, &o).unwrap();
    }

    /// Three commits c1 <- c2 <- c3, each with a tree of its own (the file of
    /// the one before is deleted). Only c3 has a tag. After a collection c3,
    /// its root record, its tree and its file are there; the parents are
    /// weak links, so c1, c2 and the files only they held are gone.
    #[test]
    fn a_commit_keeps_its_tree_but_not_its_parents() {
        let fx = fx();
        let a = file(&fx, "a", &[1u8; 20_000]);
        let key_a = fx.meta.get_manifest(a).unwrap()[0];
        fx.meta.commit().unwrap();
        let c1 = fx.meta.head_commit().unwrap();
        fx.meta.unlink(1, "a").unwrap();
        fx.meta.delete_inode(a).unwrap();
        let b = file(&fx, "b", &[2u8; 20_000]);
        let key_b = fx.meta.get_manifest(b).unwrap()[0];
        let r2 = fx.meta.commit().unwrap();
        let c2 = fx.meta.head_commit().unwrap();
        fx.meta.unlink(1, "b").unwrap();
        fx.meta.delete_inode(b).unwrap();
        file(&fx, "c", &[3u8; 20_000]);
        let r3 = fx.meta.commit().unwrap();
        let c3 = fx.meta.head_commit().unwrap();
        assert!(c1 != c2 && c2 != c3);
        let mut io = NodeReader(Arc::clone(&fx.front));
        assert_eq!(read_commit(&mut io, &c3).unwrap().parents, vec![c2], "c3 names c2 as its parent");
        let old_root = to_id(&r2);

        fx.front.publish_tag("c3", to_id(&c3), K_COMMIT).unwrap();
        fx.front.sync().unwrap();
        fx.front.close().unwrap();
        collect_all(&fx.engine);

        let after = Arc::new(ChunkStore::new(fx.engine.clone(), Options { read_only: true, refs: Some(Arc::new(SliceRefs)), ..Options::default() }).unwrap());
        let mut io = NodeReader(Arc::clone(&after));
        let kept = read_commit(&mut io, &c3).expect("c3 is kept");
        assert_eq!(kept.tree, r3, "its tree is the root record of c3");
        assert!(after.contains(&to_id(&r3)), "the root record of c3");
        assert!(!after.contains(&to_id(&c1)), "c1 is a weak link: gone");
        assert!(!after.contains(&to_id(&c2)), "c2 is a weak link: gone");
        assert!(!after.contains(&old_root), "the root record that only c2 held is gone");
        assert!(!after.contains(&to_id(&key_a)) && !after.contains(&to_id(&key_b)), "the files that only c1 and c2 held are gone");
        // Its tree is whole: load it and read the file.
        let loaded = DictMetadataStore::load_from_root(Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&after)))), &r3).unwrap();
        let ino = loaded.lookup(1, "c").unwrap();
        let key = loaded.get_manifest(ino).unwrap()[0];
        let mut r = chunk_store::file::FileReader::open(&after, to_id(&key)).unwrap();
        assert_eq!(r.read(&after, 0, 20_000).unwrap(), vec![3u8; 20_000]);
        assert!(loaded.lookup(1, "a").is_err() && loaded.lookup(1, "b").is_err());
    }

    /// The five fields of a root record are the roots of the five maps, each
    /// with the kind of its map. A swap would lose data without a sign, so the
    /// order of the kinds is fixed here.
    #[test]
    fn the_root_record_links_the_five_map_roots() {
        let fx = fx();
        file(&fx, "a", b"x");
        let root = fx.meta.commit().unwrap();
        let rec = get_object(&fx.front, &root).unwrap();
        let at = |o: usize| chunk_store::ObjectId(rec[o..o + 33].try_into().unwrap());
        // The record: two numbers of 8 bytes, then the keys of inode, dir,
        // manifest, xattr and refcount maps.
        let want = vec![
            (at(16), K_MAP_INODE),
            (at(49), K_MAP_DIR),
            (at(82), K_MAP_MANIFEST),
            (at(115), K_MAP_XATTR),
            (at(148), K_MAP_REFCOUNT),
        ];
        assert_eq!(SliceRefs.refs(K_ROOT, &rec).unwrap(), want);
        assert!(SliceRefs.refs(K_ROOT, &rec[..196]).is_err(), "a short record is corrupt");
        let mut long = rec.clone();
        long.push(0);
        assert!(SliceRefs.refs(K_ROOT, &long).is_err(), "a long record is corrupt");
    }

    /// The root record and the commit are each one engine object (a plain
    /// read gives their bytes, there is no SFM1 root), and each is far below
    /// the size limit of an object.
    #[test]
    fn a_commit_and_a_root_record_are_one_object_each() {
        let fx = fx();
        file(&fx, "a", b"x");
        let root = fx.meta.commit().unwrap();
        let commit = fx.meta.head_commit().unwrap();
        let rec = get_object(&fx.front, &root).unwrap();
        let obj = get_object(&fx.front, &commit).unwrap();
        assert_eq!(rec.len(), 197, "the root record is its own bytes");
        assert_eq!(Commit::decode(&obj).unwrap().tree, root, "the commit is its own bytes");
        let max = fx.front.tuning().max_object;
        assert!(rec.len() < max && obj.len() < max);
        assert!(metadata::commit::MAX_COMMIT_BYTES < max);
        assert!(!rec.starts_with(b"SFM1") && !obj.starts_with(b"SFM1"));
        // The links are known to the engine: the commit has the root record.
        assert_eq!(SliceRefs.refs(K_COMMIT, &obj).unwrap(), vec![(to_id(&root), K_ROOT)]);
    }

    /// A commit with 255 parents and a message of 64 KiB is stored and read
    /// back.
    #[test]
    fn a_commit_of_the_largest_size_is_stored() {
        let fx = fx();
        file(&fx, "a", b"x");
        let root = fx.meta.commit().unwrap();
        let largest = Commit {
            tree: root,
            parents: (0..255).map(ObjectKey::example).collect(),
            time: CLOCK,
            node: [3; 16],
            message: Some("m".repeat(metadata::commit::MAX_MESSAGE)),
        };
        let mut io = fx.meta.io().lock().unwrap();
        let key = write_commit(&mut *io, &largest);
        assert_ne!(key, ObjectKey::ZERO, "the put was refused");
        io.sync_written().unwrap();
        drop(io);
        assert_eq!(read_commit(&mut NodeReader(Arc::clone(&fx.front)), &key).unwrap(), largest);
        assert_eq!(get_object(&fx.front, &key).unwrap().len(), metadata::commit::MAX_COMMIT_BYTES);
    }
}
