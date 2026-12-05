//! The registry of a live store (REG-02, plan 31-04): a ref change is durable
//! when it returns, the owner ref follows the head, and the checks of a put.
//! The registry that a mount reads is the head record of the branch with the
//! ref records of its journal (`support/branch.rs`).
use std::collections::BTreeMap;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use metadata::commit::{write_commit, Commit};
use metadata::registry::{RefEntry, RefId, RefKind, Registry, CHECKPOINT_MARGIN, MAX_CHECKPOINT_BYTES, MAX_PROPS, MAX_PROP_VALUE, MAX_REFS};
use metadata::store::{CommitFault, DictMetadataStore, RefChangeError, RefsInit};
use metadata::store_io::StoreIo;
use metadata::testkit::BulkSpec;
use metadata::wal::{create_wal, Lsn, WalConfig, WalEntry, WalError, WalStrategy};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use tempfile::TempDir;

#[path = "support/branch.rs"]
mod branch;
use branch::{store_on, view};

fn id(n: u8) -> RefId {
    RefId::new_v7(1_000 + n as u64, [n; 10])
}

fn entry(n: u8) -> RefEntry {
    let mut props = BTreeMap::new();
    props.insert("name".to_owned(), format!("ref-{n}"));
    RefEntry {
        id: id(n),
        kind: RefKind::Branch,
        target: ObjectKey::example(n as u32),
        created_at: n as u64,
        parent: None,
        props,
    }
}

// --- live registry changes (plan 31-04) ---------------------------------------

const CLOCK: u64 = 1_700_000_000;

fn live_store(dir: &TempDir, config: WalConfig) -> DictMetadataStore {
    let meta = store_on(dir.path(), config);
    meta.test_set_clock(CLOCK);
    meta
}

/// A change of the tree: a new file in the root directory.
fn change(meta: &DictMetadataStore, name: &str) {
    let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    meta.link(1, name, ino).unwrap();
}

/// A commit object in the store of `meta` for ref `n` (the same key for the
/// same `n`): a ref target must be a commit, and its state must be whole (the
/// tree is a real, small, deterministic one: two calls give the same root).
fn commit_for(meta: &DictMetadataStore, n: u8) -> ObjectKey {
    let spec = BulkSpec { files: 1, dirs: 1, xattr_every: 10, refcounts_per_file: 1 };
    let tree = metadata::testkit::bulk_store(meta.io(), &spec).unwrap();
    assert_eq!(tree, metadata::testkit::bulk_store(meta.io(), &spec).unwrap(), "the tree of a commit is deterministic");
    let c = Commit { tree, parents: vec![], time: n as u64, node: [n; 16], message: None };
    write_commit(&mut *meta.io().lock().unwrap(), &c)
}

/// `entry(n)` with a target that is a commit of `meta`.
fn live(meta: &DictMetadataStore, n: u8) -> RefEntry {
    RefEntry { target: commit_for(meta, n), ..entry(n) }
}

/// `registry(ns)` of `live` entries.
fn live_registry(meta: &DictMetadataStore, ns: &[u8]) -> Registry {
    let mut r = Registry::new();
    for &n in ns {
        r.apply_put(live(meta, n));
    }
    r
}

/// `live_registry(ns)` for a registry that has seen time `t` (the
/// high-water time is durable state: it stays after a delete, and a commit
/// raises it to the commit time).
fn live_registry_seen(meta: &DictMetadataStore, ns: &[u8], t: u64) -> Registry {
    let mut r = live_registry(meta, ns);
    r.note_time(t);
    r
}

#[test]
fn put_ref_is_on_disk_when_it_returns() {
    for config in [WalConfig::PerOp, WalConfig::FlushOnFsync, WalConfig::Periodic { interval_secs: 0 }, WalConfig::NoWal] {
        let dir = TempDir::new().unwrap();
        let meta = live_store(&dir, config.clone());
        meta.put_ref(live(&meta, 1)).unwrap();
        // No flush_wal, no commit, no shutdown.
        assert_eq!(view(&meta).registry, live_registry(&meta, &[1]), "{config:?}");
        assert!(meta.del_ref(&id(1)).unwrap());
        // The delete leaves the high-water time the put raised (ref 1 was created at 1).
        assert_eq!(view(&meta).registry, live_registry_seen(&meta, &[], 1), "{config:?}");
    }
}

#[test]
fn del_ref_says_whether_the_ref_was_there() {
    let dir = TempDir::new().unwrap();
    let meta = live_store(&dir, WalConfig::PerOp);
    meta.put_ref(live(&meta, 1)).unwrap();
    assert!(meta.del_ref(&id(1)).unwrap());
    assert!(!meta.del_ref(&id(1)).unwrap());
    assert!(!meta.del_ref(&id(2)).unwrap());
    assert_eq!(meta.registry(), live_registry_seen(&meta, &[], 1), "no refs; the high-water time of the put stays");
}

#[test]
fn registry_epoch_grows_on_every_change() {
    let dir = TempDir::new().unwrap();
    let meta = live_store(&dir, WalConfig::PerOp);
    let e0 = meta.registry_epoch();
    meta.put_ref(live(&meta, 1)).unwrap();
    assert_eq!(meta.registry_epoch(), e0 + 1);
    meta.del_ref(&id(1)).unwrap();
    assert_eq!(meta.registry_epoch(), e0 + 2);
    meta.del_ref(&id(1)).unwrap();
    assert_eq!(meta.registry_epoch(), e0 + 3, "a delete of an absent ref counts too");
}

#[test]
fn a_store_with_no_write_log_refuses_ref_changes() {
    // A change only in memory would be gone at unmount (review WR-03).
    let dir = TempDir::new().unwrap();
    let meta = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap())));
    assert!(matches!(meta.put_ref(live(&meta, 1)), Err(RefChangeError::NoWriteLog)));
    assert!(matches!(meta.del_ref(&id(1)), Err(RefChangeError::NoWriteLog)));
    assert!(meta.registry().is_empty());
    assert_eq!(meta.registry_epoch(), 0);
}

/// A strategy whose append of a request record fails; it writes nothing.
struct FailOps;

impl WalStrategy for FailOps {
    fn append(&self, e: &WalEntry) -> Result<Lsn, WalError> {
        match e {
            WalEntry::Op { .. } => Err(WalError::Io(std::io::Error::other("append failed"))),
            _ => Ok(Lsn(1)),
        }
    }
    fn write_out(&self, _: Lsn) -> Result<(), WalError> {
        Ok(())
    }
    fn flush_and_sync(&self) -> Result<(), WalError> {
        Ok(())
    }
    fn shutdown(&self) -> Result<(), WalError> {
        Ok(())
    }
}

#[test]
fn a_failed_write_log_refuses_ref_changes() {
    let dir = TempDir::new().unwrap();
    let mut meta = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap())));
    meta.set_wal(Box::new(FailOps));
    meta.put_ref(live(&meta, 1)).unwrap();
    let epoch = meta.registry_epoch();
    meta.log_op(b"lost".to_vec());
    assert!(meta.put_ref(live(&meta, 2)).is_err(), "put_ref after a failed append");
    assert!(meta.del_ref(&id(1)).is_err(), "del_ref after a failed append");
    assert_eq!(meta.registry(), live_registry(&meta, &[1]), "nothing changed");
    assert_eq!(meta.registry_epoch(), epoch);
}

/// A strategy whose registry write fails.
struct FailDurable;

impl WalStrategy for FailDurable {
    fn append(&self, _: &WalEntry) -> Result<Lsn, WalError> {
        Ok(Lsn(1))
    }
    fn write_out(&self, _: Lsn) -> Result<(), WalError> {
        Ok(())
    }
    fn flush_and_sync(&self) -> Result<(), WalError> {
        Err(WalError::Io(std::io::Error::other("sync failed")))
    }
    fn shutdown(&self) -> Result<(), WalError> {
        Ok(())
    }
}

#[test]
fn a_failed_registry_write_changes_nothing_and_marks_the_log_failed() {
    let dir = TempDir::new().unwrap();
    let mut meta = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap())));
    meta.set_wal(Box::new(FailDurable));
    let epoch = meta.registry_epoch();
    assert!(meta.put_ref(live(&meta, 1)).is_err());
    assert_eq!(meta.registry(), live_registry(&meta, &[]));
    assert_eq!(meta.registry_epoch(), epoch);
    assert!(meta.flush_wal().is_err(), "the log is failed until the next commit");
}

#[test]
fn a_ref_change_waits_for_a_running_commit() {
    let dir = TempDir::new().unwrap();
    let meta = live_store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    let tag = live(&meta, 1);
    let prepared = meta.begin_commit().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|sc| {
        sc.spawn(|| {
            meta.put_ref(tag).unwrap();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "put_ref must wait for the commit");
        meta.finish_commit(prepared).unwrap();
        rx.recv_timeout(Duration::from_secs(10)).expect("put_ref after the commit");
    });
    // The ref came after the root: it is a ref record, and the registry has it.
    // The commit raised the high-water time to its clock.
    assert_eq!(view(&meta).registry, live_registry_seen(&meta, &[1], CLOCK));
}

fn owner_id() -> RefId {
    RefId::new_v7(5_000, [7; 10])
}

#[test]
fn the_owner_ref_follows_the_head() {
    let dir = TempDir::new().unwrap();
    let meta = live_store(&dir, WalConfig::PerOp);
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: owner_id(), head: None, registry: Registry::new() });
    change(&meta, "a");
    meta.commit().unwrap();
    let head1 = meta.head_commit().unwrap();
    let owner = view(&meta).registry.get(&owner_id()).cloned().expect("an owner entry");
    assert_eq!(owner.target, head1);
    assert_eq!(owner.kind, RefKind::Branch);
    assert_eq!(owner.created_at, CLOCK);
    assert_eq!(owner.parent, None);
    assert!(owner.props.is_empty());
    // The next commit moves the target and keeps the rest.
    meta.test_set_clock(CLOCK + 10);
    change(&meta, "b");
    meta.commit().unwrap();
    let head2 = meta.head_commit().unwrap();
    assert_ne!(head1, head2);
    let owner = view(&meta).registry.get(&owner_id()).cloned().unwrap();
    assert_eq!(owner.target, head2);
    assert_eq!(owner.created_at, CLOCK);
    assert_eq!(meta.registry().get(&owner_id()), Some(&owner), "memory and disk agree");
    // An unchanged tree leaves the target.
    meta.commit().unwrap();
    assert_eq!(view(&meta).registry.get(&owner_id()).unwrap().target, head2);
}

const ALL_FAULTS: [CommitFault; 6] = [
    CommitFault::AfterApply,
    CommitFault::BeforeSync,
    CommitFault::AfterCommitObject,
    CommitFault::AfterInstall,
    CommitFault::BeforePreRootSync,
    CommitFault::BeforeRoot,
];

/// A commit stopped at any point leaves the previous head, the registry
/// (a ref put before the commit included) and the owner ref together; a
/// following good commit moves them on.
#[test]
fn a_commit_stopped_at_any_point_keeps_head_and_registry_together() {
    for fault in ALL_FAULTS {
        let dir = TempDir::new().unwrap();
        let meta = live_store(&dir, WalConfig::PerOp);
        meta.attach_refs(RefsInit { node_id: [0; 16], owner: owner_id(), head: None, registry: Registry::new() });
        change(&meta, "a");
        meta.commit().unwrap();
        let head1 = meta.head_commit().unwrap();
        meta.put_ref(live(&meta, 1)).unwrap();
        change(&meta, "b");
        meta.test_fail_next_commit_at(fault);
        assert!(meta.commit().is_err(), "{fault:?}: the commit fails");
        let st = view(&meta);
        assert_eq!(st.head.unwrap().commit, head1, "{fault:?}: the previous head");
        assert!(st.registry.get(&id(1)).is_some(), "{fault:?}: the ref put before the commit");
        assert_eq!(st.registry.get(&owner_id()).unwrap().target, head1, "{fault:?}: the owner ref");
        meta.commit().unwrap_or_else(|e| panic!("{fault:?}: the next commit: {e}"));
        let head2 = meta.head_commit().unwrap();
        assert_ne!(head1, head2, "{fault:?}");
        let st = view(&meta);
        assert_eq!(st.head.unwrap().commit, head2, "{fault:?}");
        assert!(st.registry.get(&id(1)).is_some(), "{fault:?}: the ref after the good commit");
        assert_eq!(st.registry.get(&owner_id()).unwrap().target, head2, "{fault:?}");
    }
}

/// Under no-wal a commit still writes its root, so a scan finds it.
#[test]
fn a_commit_under_no_wal_is_found_by_a_scan() {
    let dir = TempDir::new().unwrap();
    let meta = live_store(&dir, WalConfig::NoWal);
    change(&meta, "a");
    meta.commit().unwrap();
    let head = meta.head_commit().unwrap();
    meta.put_ref(live(&meta, 1)).unwrap();
    let st = view(&meta);
    assert_eq!(st.head.unwrap().commit, head);
    assert_eq!(st.registry, live_registry_seen(&meta, &[1], CLOCK));
}

// --- guards of the owner ref and the default ref (review WR-01) --------------

/// A store attached to the owner ref with two commits: (store, older head,
/// head). The owner ref names the head.
fn owned_store(dir: &TempDir) -> (DictMetadataStore, ObjectKey, ObjectKey) {
    let meta = live_store(dir, WalConfig::PerOp);
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: owner_id(), head: None, registry: Registry::new() });
    change(&meta, "a");
    let older = meta.commit_head().unwrap();
    change(&meta, "b");
    let head = meta.commit_head().unwrap();
    assert_ne!(older, head);
    (meta, older, head)
}

#[test]
fn the_owner_ref_cannot_be_deleted_or_moved_off_the_head() {
    let dir = TempDir::new().unwrap();
    let (meta, older, head) = owned_store(&dir);
    let (before, epoch) = (view(&meta).registry, meta.registry_epoch());

    assert!(matches!(meta.del_ref(&owner_id()), Err(RefChangeError::OwnerRef(id)) if id == owner_id()));
    let mut moved = meta.registry().get(&owner_id()).cloned().unwrap();
    moved.target = older;
    assert!(matches!(meta.put_ref(moved), Err(RefChangeError::OwnerRef(id)) if id == owner_id()));
    assert_eq!(view(&meta).registry, before, "no record was written");
    assert_eq!(meta.registry_epoch(), epoch, "nothing changed");

    // A put of the owner ref at the head (a new property) is allowed.
    let mut same = meta.registry().get(&owner_id()).cloned().unwrap();
    same.props.insert("name".to_owned(), "main".to_owned());
    meta.put_ref(same.clone()).unwrap();
    assert_eq!(same.target, head);
    assert_eq!(view(&meta).registry.get(&owner_id()), Some(&same));
}

#[test]
fn the_default_ref_cannot_be_deleted() {
    let dir = TempDir::new().unwrap();
    let (meta, older, head) = owned_store(&dir);
    // A tag cannot be the default any more; the default is a branch.
    let branch = RefEntry { target: older, kind: RefKind::Branch, ..entry(1) };
    let mut reg = meta.registry();
    reg.apply_put(branch);
    reg.set_default(Some(id(1)));
    assert_eq!(reg.default_ref(), Some(id(1)));
    let tree = meta.current_root().unwrap();
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: owner_id(), head: Some((head, tree)), registry: reg.clone() });
    let epoch = meta.registry_epoch();

    assert!(matches!(meta.del_ref(&id(1)), Err(RefChangeError::DefaultRef(i)) if i == id(1)));
    assert_eq!(meta.registry(), reg, "nothing changed");
    assert_eq!(meta.registry_epoch(), epoch);
}

fn with_default(mut e: RefEntry) -> RefEntry {
    e.props.insert("default".to_owned(), "1".to_owned());
    e
}

/// CONTEXT [Research OQ2]: one `RefPut` moves the default, before and after
/// a commit, and the previous default ref can be deleted afterwards.
#[test]
fn a_default_move_is_one_durable_ref_put() {
    let dir = TempDir::new().unwrap();
    let (meta, older, head) = owned_store(&dir);
    assert_eq!(meta.owner(), owner_id(), "owner() is the attached owner");
    let (a, b) = (id(1), id(2));
    meta.put_ref(with_default(RefEntry { target: older, ..entry(1) })).unwrap();
    assert_eq!(view(&meta).registry.default_ref(), Some(a));
    assert_eq!(meta.registry().default_ref(), Some(a));
    // The one record that moves the default to B.
    meta.put_ref(with_default(RefEntry { target: head, ..entry(2) })).unwrap();
    let check = |reg: &Registry| {
        assert_eq!(reg.default_ref(), Some(b));
        assert!(!reg.get(&a).unwrap().props.contains_key("default"), "A lost the property");
        assert_eq!(reg.get(&b).unwrap().props.get("default").map(String::as_str), Some("1"));
        assert_eq!(reg.iter().filter(|e| e.props.contains_key("default")).count(), 1);
    };
    check(&view(&meta).registry);
    check(&meta.registry());
    // After a commit (the checkpoint holds the move) the scan gives the same.
    change(&meta, "c");
    meta.commit().unwrap();
    check(&view(&meta).registry);
    check(&meta.registry());
    // A is no longer the default and can go; B is the default and cannot.
    assert!(meta.del_ref(&a).unwrap());
    assert!(matches!(meta.del_ref(&b), Err(RefChangeError::DefaultRef(i)) if i == b));
    let reg = view(&meta).registry;
    assert!(reg.get(&a).is_none());
    assert_eq!(reg.default_ref(), Some(b));
}

#[test]
fn a_ref_put_of_a_tag_with_default_is_refused() {
    let dir = TempDir::new().unwrap();
    let (meta, older, _head) = owned_store(&dir);
    let before = view(&meta).registry;
    let epoch = meta.registry_epoch();
    let tag = with_default(RefEntry { target: older, kind: RefKind::Tag, ..entry(1) });
    assert!(meta.put_ref(tag).is_err());
    // A branch with the property set to something else is refused too.
    let mut zero = RefEntry { target: older, ..entry(2) };
    zero.props.insert("default".to_owned(), "0".to_owned());
    assert!(meta.put_ref(zero).is_err());
    assert_eq!(view(&meta).registry, before, "nothing was written");
    assert_eq!(meta.registry_epoch(), epoch);
    assert_eq!(meta.registry().default_ref(), None);
}

// --- a ref target is a commit (review WR-02) ---------------------------------

#[test]
fn put_ref_refuses_a_target_that_is_not_a_commit() {
    let dir = TempDir::new().unwrap();
    let meta = live_store(&dir, WalConfig::PerOp);
    change(&meta, "a");
    meta.commit().unwrap();
    let epoch = meta.registry_epoch();
    // A key with no object, and a root record (an object that is not a commit).
    for target in [ObjectKey::example(4242), meta.current_root().unwrap()] {
        let e = RefEntry { target, ..entry(1) };
        assert!(matches!(meta.put_ref(e), Err(RefChangeError::NotACommit { .. })), "{target:?}");
    }
    assert!(view(&meta).registry.is_empty(), "no record was written");
    assert_eq!(meta.registry_epoch(), epoch);
}

// --- a store loaded from a root keeps its refs (review WR-03) ----------------

#[test]
fn a_store_loaded_from_a_root_commits_only_once_attached() {
    let dir = TempDir::new().unwrap();
    let (meta, _, _) = owned_store(&dir);
    meta.put_ref(live(&meta, 1)).unwrap();
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();
    let io = Arc::clone(meta.io());
    let log = meta.branch_log().unwrap();
    let state = view(&meta);
    let head = state.head.unwrap();
    drop(meta);

    // Loaded with `load_from_root` and given a write log, but not attached:
    // a commit would write an empty registry over every ref.
    let mut loaded = DictMetadataStore::load_from_root(io, &head.root).unwrap();
    loaded.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    // The loaded store has no test clock: at the real time its commit would raise
    // the high-water time above the registry of the scan.
    loaded.test_set_clock(CLOCK);
    assert!(loaded.commit().is_err(), "a commit of a store with no registry attached");
    assert!(matches!(loaded.put_ref(live(&loaded, 2)), Err(RefChangeError::NotAttached)));
    assert_eq!(view(&loaded).registry, state.registry, "the refs are still there");

    loaded.attach_refs(RefsInit { node_id: [0; 16], owner: head.owner, head: Some((head.commit, head.root)), registry: state.registry.clone() });
    loaded.commit().unwrap();
    assert_eq!(view(&loaded).registry, state.registry);
}

// --- the size of a record and of the registry (review WR-04) -----------------

#[test]
fn put_ref_refuses_a_ref_over_the_count_cap() {
    let dir = TempDir::new().unwrap();
    let meta = live_store(&dir, WalConfig::PerOp);
    let mut full = Registry::new();
    for i in 0..MAX_REFS as u64 {
        let mut b = [0u8; 10];
        b[3..].copy_from_slice(&i.to_le_bytes()[..7]);
        full.apply_put(RefEntry { id: RefId::new_v7(1, b), props: BTreeMap::new(), ..entry(1) });
    }
    assert_eq!(full.len(), MAX_REFS);
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: RefId::NIL, head: None, registry: full.clone() });
    assert!(matches!(meta.put_ref(live(&meta, 1)), Err(RefChangeError::TooManyRefs { max }) if max == MAX_REFS));
    assert_eq!(meta.registry(), full);
    // A put of a ref that is there already is not a new ref.
    let first = full.iter().next().unwrap().clone();
    meta.put_ref(RefEntry { target: commit_for(&meta, 1), ..first }).unwrap();
}

#[test]
fn a_registry_above_the_cap_is_refused() {
    let dir = TempDir::new().unwrap();
    let meta = live_store(&dir, WalConfig::PerOp);
    // Entries at the property limits: 64 properties of 1 KiB values.
    let big = |n: u32| {
        let props = (0..MAX_PROPS).map(|p| (format!("k{p:02}"), "v".repeat(MAX_PROP_VALUE))).collect();
        let mut b = [0u8; 10];
        b[3..7].copy_from_slice(&n.to_le_bytes());
        RefEntry { id: RefId::new_v7(2, b), props, ..entry(1) }
    };
    let mut reg = Registry::new();
    let mut n = 0;
    // Fill until one more entry fits and two do not (4: the length of an entry).
    let each = big(0).encode().len() + 4;
    let room = MAX_CHECKPOINT_BYTES - CHECKPOINT_MARGIN;
    while reg.checkpoint_len() + 2 * each <= room {
        reg.apply_put(big(n));
        n += 1;
    }
    assert_eq!(reg.len(), n as usize, "no id was used twice");
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: RefId::NIL, head: None, registry: reg.clone() });
    let target = commit_for(&meta, 1);
    meta.put_ref(RefEntry { target, ..big(n) }).unwrap();
    let over = RefEntry { target, ..big(n + 1) };
    assert!(matches!(meta.put_ref(over), Err(RefChangeError::CheckpointTooLarge { .. })));
    assert!(meta.registry().checkpoint_len() <= room);
    // The head record of a registry at the cap fits one engine object.
    let mut real = Registry::new();
    for e in meta.registry().iter() {
        real.apply_put(RefEntry { target, ..e.clone() });
    }
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: RefId::NIL, head: None, registry: real });
    change(&meta, "a");
    meta.commit().expect("a registry at the cap commits");
}
