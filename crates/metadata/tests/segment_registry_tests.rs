//! RefPut / RefDel records and the strict replay of `scan_store` (REG-02).
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use metadata::commit::{write_commit, Commit};
use metadata::registry::{RefEntry, RefId, RefKind, Registry, MAX_CHECKPOINT_BYTES, MAX_PROPS, MAX_PROP_VALUE, MAX_REFS};
use metadata::segment::{
    frame_record, scan_store, RecordTooLarge, SegmentEntry, SegmentError, SegmentReader, SegmentWriter, RootState,
    MAX_PAYLOAD, SEGMENT_MAGIC, SEGMENT_VERSION,
};
use metadata::store::{CommitFault, DictMetadataStore, RefChangeError, RefsInit};
use metadata::store_io::StoreIo;
use metadata::testkit::BulkSpec;
use metadata::wal::{create_wal, Lsn, WalConfig, WalEntry, WalError, WalStrategy};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use tempfile::TempDir;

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

fn registry(ns: &[u8]) -> Registry {
    let mut r = Registry::new();
    for &n in ns {
        r.apply_put(entry(n));
    }
    r
}

fn root(ns: &[u8]) -> SegmentEntry {
    let state = RootState {
        owner: RefId::NIL,
        commit: ObjectKey::example(100),
        root: ObjectKey::example(101),
        registry: registry(ns).encode_checkpoint(),
    };
    SegmentEntry::RootUpdate(state)
}

fn put(n: u8) -> SegmentEntry {
    SegmentEntry::RefPut(entry(n).encode())
}

fn del(n: u8) -> SegmentEntry {
    SegmentEntry::RefDel(id(n))
}

fn op(b: u8) -> SegmentEntry {
    SegmentEntry::Op { bytes: vec![b; 5] }
}

fn seg_path(dir: &Path, n: u64) -> std::path::PathBuf {
    dir.join(format!("segment-{n:06}.seg"))
}

fn write_seg(dir: &Path, n: u64, entries: &[SegmentEntry]) {
    let mut w = SegmentWriter::new(&seg_path(dir, n), n).unwrap();
    for e in entries {
        w.write_entry(e).unwrap();
    }
    w.sync().unwrap();
}

/// A segment of raw frames (type, payload), so a test can write what a
/// writer never would.
fn write_raw(dir: &Path, n: u64, frames: &[(u8, Vec<u8>)]) {
    let mut f = std::fs::File::create(seg_path(dir, n)).unwrap();
    f.write_all(&SEGMENT_MAGIC).unwrap();
    f.write_all(&SEGMENT_VERSION.to_le_bytes()).unwrap();
    f.write_all(&n.to_le_bytes()).unwrap();
    for (seq, (t, payload)) in frames.iter().enumerate() {
        f.write_all(&frame_record(*t, seq as u64, payload)).unwrap();
    }
}

fn root_bytes(ns: &[u8]) -> Vec<u8> {
    root(ns).payload_bytes()
}

#[test]
fn ref_records_replay_in_file_order() {
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[1]), put(2), del(1)]);
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.registry, registry(&[2]));
    assert!(st.head.is_some());
}

#[test]
fn the_last_record_for_an_id_wins() {
    let d = TempDir::new().unwrap();
    let mut second = entry(2);
    second.created_at = 99;
    write_seg(
        d.path(),
        1,
        &[root(&[]), put(2), SegmentEntry::RefPut(second.encode())],
    );
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.registry.get(&id(2)).unwrap().created_at, 99);
    assert_eq!(st.registry.len(), 1);
}

#[test]
fn a_later_checkpoint_replaces_the_registry() {
    // Segment 1 deletes A after its checkpoint; segment 3 checkpoints {A}.
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[1]), del(1)]);
    write_seg(d.path(), 3, &[root(&[1])]);
    assert_eq!(scan_store(d.path()).unwrap().registry, registry(&[1]));
}

#[test]
fn a_ref_put_after_a_broken_cut_still_applies() {
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[1]), op(1)]);
    // The cut says segment 1 had 99 records: the link is broken.
    write_seg(d.path(), 2, &[SegmentEntry::Cut { prev_id: 1, records: 99 }, op(2), put(2)]);
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.registry, registry(&[1, 2]));
    assert_eq!(st.log.len(), 1, "only the op of segment 1 is replayed, not the one after the broken link");
}

#[test]
fn ref_records_are_not_operation_records() {
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[]), op(1), put(1), op(2), del(1), put(3)]);
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.log.len(), 2);
    let ops: Vec<Vec<u8>> = st.log.records().collect::<Result<_, _>>().unwrap();
    assert_eq!(ops, vec![vec![1u8; 5], vec![2u8; 5]]);
    assert_eq!(st.registry, registry(&[3]));
}

#[test]
fn a_record_that_does_not_decode_is_a_hard_error() {
    let mut bad_kind = entry(1).encode();
    bad_kind[16] = 9; // the kind byte follows the 16-byte id
    let cases: Vec<(&str, u8, Vec<u8>)> = vec![
        ("unknown type", 0x07, vec![1, 2, 3]),
        ("legacy type 0x01", 0x01, vec![1, 2, 3]),
        // A well-formed payload of the retired snapshot record: 8 + key + 8 + 4 bytes.
        ("retired type 0x03", 0x03, vec![0; 8 + slicefs_traits::key::KEY_BYTES + 8 + 4]),
        ("RefPut with a bad kind", 0x05, bad_kind),
        ("RefPut that is empty", 0x05, vec![]),
        ("RefDel of 15 bytes", 0x06, vec![7; 15]),
        ("RefDel of 17 bytes", 0x06, vec![7; 17]),
        ("RootUpdate of 10 bytes", 0x02, vec![0; 10]),
        ("Cut of 15 bytes", 0x04, vec![0; 15]),
    ];
    for (what, t, payload) in cases {
        let d = TempDir::new().unwrap();
        // The bad record is record number 1, after a good root.
        write_raw(d.path(), 4, &[(0x02, root_bytes(&[])), (t, payload)]);
        let err = scan_store(d.path()).expect_err(what);
        let SegmentError::Corrupt(msg) = &err else { panic!("{what}: {err:?}") };
        assert!(msg.contains("segment-000004.seg"), "{what}: {msg}");
        assert!(msg.contains("record 1"), "{what}: {msg}");
    }
}

#[test]
fn the_reader_yields_bad_and_goes_on() {
    let d = TempDir::new().unwrap();
    write_raw(d.path(), 1, &[(0xFE, vec![1]), (0x02, root_bytes(&[]))]);
    let got: Vec<SegmentEntry> = SegmentReader::open(&seg_path(d.path(), 1)).unwrap().collect();
    assert_eq!(got.len(), 2);
    assert!(matches!(&got[0], SegmentEntry::Bad { record_type: 0xFE, .. }));
    assert!(matches!(&got[1], SegmentEntry::RootUpdate(_)));
}

#[test]
fn a_writer_refuses_a_bad_entry() {
    let d = TempDir::new().unwrap();
    let mut w = SegmentWriter::new(&seg_path(d.path(), 1), 1).unwrap();
    let e = w.write_entry(&SegmentEntry::Bad { record_type: 7, reason: "x".into() }).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(w.records(), 0);
}

#[test]
fn a_torn_last_record_gives_the_previous_state() {
    // [root {1}, put 2] then a last record at every cut length. The state is
    // that before the last record, whatever the cut, never an error.
    let last_kinds: Vec<(&str, SegmentEntry, Registry, Registry)> = vec![
        ("RefPut", put(3), registry(&[1, 2]), registry(&[1, 2, 3])),
        ("RefDel", del(1), registry(&[1, 2]), registry(&[2])),
        ("RootUpdate", root(&[5]), registry(&[1, 2]), registry(&[5])),
    ];
    for (what, last, before, after) in last_kinds {
        let d = TempDir::new().unwrap();
        write_seg(d.path(), 1, &[root(&[1]), put(2)]);
        let path = seg_path(d.path(), 1);
        let whole = std::fs::metadata(&path).unwrap().len();
        let first_head = scan_store(d.path()).unwrap().head;
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(&frame_record(last.record_type() as u8, 2, &last.payload_bytes())).unwrap();
        }
        let full = std::fs::metadata(&path).unwrap().len();
        let bytes = std::fs::read(&path).unwrap();
        for len in whole..full {
            std::fs::write(&path, &bytes[..len as usize]).unwrap();
            let st = scan_store(d.path()).unwrap_or_else(|e| panic!("{what} cut at {len}: {e}"));
            assert_eq!(st.registry, before, "{what} cut at {len}");
            assert_eq!(st.head, first_head, "{what} cut at {len}");
        }
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(scan_store(d.path()).unwrap().registry, after, "{what} whole");
    }
}

#[test]
fn a_crash_window_gives_the_later_checkpoint_and_its_ref_records() {
    // A commit synced its root segment (2), but segment 1 was not removed.
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[1]), put(9)]);
    write_seg(d.path(), 2, &[root(&[2]), put(3)]);
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.registry, registry(&[2, 3]));
}

// --- live registry changes (plan 31-04) ---------------------------------------

const CLOCK: u64 = 1_700_000_000;

fn live_store(dir: &TempDir, config: WalConfig) -> DictMetadataStore {
    std::fs::create_dir_all(dir.path().join("segments")).unwrap();
    let wal = create_wal(config, dir.path(), 1).unwrap();
    let mut meta = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap())));
    meta.set_wal(wal);
    meta.test_set_clock(CLOCK);
    meta
}

fn segs(dir: &TempDir) -> std::path::PathBuf {
    dir.path().join("segments")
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
        assert_eq!(scan_store(&segs(&dir)).unwrap().registry, live_registry(&meta, &[1]), "{config:?}");
        assert!(meta.del_ref(&id(1)).unwrap());
        // The delete leaves the high-water time the put raised (ref 1 was created at 1).
        assert_eq!(scan_store(&segs(&dir)).unwrap().registry, live_registry_seen(&meta, &[], 1), "{config:?}");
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
    assert_eq!(scan_store(&segs(&dir)).unwrap().registry, live_registry_seen(&meta, &[1], CLOCK));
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
    let owner = scan_store(&segs(&dir)).unwrap().registry.get(&owner_id()).cloned().expect("an owner entry");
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
    let owner = scan_store(&segs(&dir)).unwrap().registry.get(&owner_id()).cloned().unwrap();
    assert_eq!(owner.target, head2);
    assert_eq!(owner.created_at, CLOCK);
    assert_eq!(meta.registry().get(&owner_id()), Some(&owner), "memory and disk agree");
    // An unchanged tree leaves the target.
    meta.commit().unwrap();
    assert_eq!(scan_store(&segs(&dir)).unwrap().registry.get(&owner_id()).unwrap().target, head2);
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
        let st = scan_store(&segs(&dir)).unwrap_or_else(|e| panic!("{fault:?}: {e}"));
        assert_eq!(st.head.unwrap().commit, head1, "{fault:?}: the previous head");
        assert!(st.registry.get(&id(1)).is_some(), "{fault:?}: the ref put before the commit");
        assert_eq!(st.registry.get(&owner_id()).unwrap().target, head1, "{fault:?}: the owner ref");
        meta.commit().unwrap_or_else(|e| panic!("{fault:?}: the next commit: {e}"));
        let head2 = meta.head_commit().unwrap();
        assert_ne!(head1, head2, "{fault:?}");
        let st = scan_store(&segs(&dir)).unwrap();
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
    let st = scan_store(&segs(&dir)).unwrap();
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
    let (before, epoch) = (scan_store(&segs(&dir)).unwrap().registry, meta.registry_epoch());

    assert!(matches!(meta.del_ref(&owner_id()), Err(RefChangeError::OwnerRef(id)) if id == owner_id()));
    let mut moved = meta.registry().get(&owner_id()).cloned().unwrap();
    moved.target = older;
    assert!(matches!(meta.put_ref(moved), Err(RefChangeError::OwnerRef(id)) if id == owner_id()));
    assert_eq!(scan_store(&segs(&dir)).unwrap().registry, before, "no record was written");
    assert_eq!(meta.registry_epoch(), epoch, "nothing changed");

    // A put of the owner ref at the head (a new property) is allowed.
    let mut same = meta.registry().get(&owner_id()).cloned().unwrap();
    same.props.insert("name".to_owned(), "main".to_owned());
    meta.put_ref(same.clone()).unwrap();
    assert_eq!(same.target, head);
    assert_eq!(scan_store(&segs(&dir)).unwrap().registry.get(&owner_id()), Some(&same));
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
    assert_eq!(scan_store(&segs(&dir)).unwrap().registry.default_ref(), Some(a));
    assert_eq!(meta.registry().default_ref(), Some(a));
    // The one record that moves the default to B.
    meta.put_ref(with_default(RefEntry { target: head, ..entry(2) })).unwrap();
    let check = |reg: &Registry| {
        assert_eq!(reg.default_ref(), Some(b));
        assert!(!reg.get(&a).unwrap().props.contains_key("default"), "A lost the property");
        assert_eq!(reg.get(&b).unwrap().props.get("default").map(String::as_str), Some("1"));
        assert_eq!(reg.iter().filter(|e| e.props.contains_key("default")).count(), 1);
    };
    check(&scan_store(&segs(&dir)).unwrap().registry);
    check(&meta.registry());
    // After a commit (the checkpoint holds the move) the scan gives the same.
    change(&meta, "c");
    meta.commit().unwrap();
    check(&scan_store(&segs(&dir)).unwrap().registry);
    check(&meta.registry());
    // A is no longer the default and can go; B is the default and cannot.
    assert!(meta.del_ref(&a).unwrap());
    assert!(matches!(meta.del_ref(&b), Err(RefChangeError::DefaultRef(i)) if i == b));
    let reg = scan_store(&segs(&dir)).unwrap().registry;
    assert!(reg.get(&a).is_none());
    assert_eq!(reg.default_ref(), Some(b));
}

#[test]
fn a_ref_put_of_a_tag_with_default_is_refused() {
    let dir = TempDir::new().unwrap();
    let (meta, older, _head) = owned_store(&dir);
    let before = scan_store(&segs(&dir)).unwrap().registry;
    let epoch = meta.registry_epoch();
    let tag = with_default(RefEntry { target: older, kind: RefKind::Tag, ..entry(1) });
    assert!(meta.put_ref(tag).is_err());
    // A branch with the property set to something else is refused too.
    let mut zero = RefEntry { target: older, ..entry(2) };
    zero.props.insert("default".to_owned(), "0".to_owned());
    assert!(meta.put_ref(zero).is_err());
    assert_eq!(scan_store(&segs(&dir)).unwrap().registry, before, "nothing was written");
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
    assert!(scan_store(&segs(&dir)).unwrap().registry.is_empty(), "no record was written");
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
    let state = scan_store(&segs(&dir)).unwrap();
    let head = state.head.unwrap();
    drop(meta);

    // Loaded with `load_from_root` and given a write log, but not attached:
    // a commit would write an empty registry over every ref.
    let mut loaded = DictMetadataStore::load_from_root(io, &head.root).unwrap();
    let next = std::fs::read_dir(segs(&dir)).unwrap().count() as u64 + 100;
    loaded.set_wal(create_wal(WalConfig::PerOp, dir.path(), next).unwrap());
    // The loaded store has no test clock: at the real time its commit would raise
    // the high-water time above the registry of the scan.
    loaded.test_set_clock(CLOCK);
    assert!(loaded.commit().is_err(), "a commit of a store with no registry attached");
    assert!(matches!(loaded.put_ref(live(&loaded, 2)), Err(RefChangeError::NotAttached)));
    assert_eq!(scan_store(&segs(&dir)).unwrap().registry, state.registry, "the refs are still there");

    loaded.attach_refs(RefsInit { node_id: [0; 16], owner: head.owner, head: Some((head.commit, head.root)), registry: state.registry.clone() });
    loaded.commit().unwrap();
    assert_eq!(scan_store(&segs(&dir)).unwrap().registry, state.registry);
}

// --- the size of a record and of the registry (review WR-04) -----------------

/// A root record whose payload is one byte over the reader's limit.
fn oversize_root() -> RootState {
    let head = RootState::empty_registry(RefId::NIL, ObjectKey::example(1), ObjectKey::example(2)).encode().len();
    let empty = Registry::new().encode_checkpoint().len();
    let state = RootState {
        owner: RefId::NIL,
        commit: ObjectKey::example(1),
        root: ObjectKey::example(2),
        registry: vec![0; MAX_PAYLOAD + 1 - (head - empty)],
    };
    assert_eq!(state.encode().len(), MAX_PAYLOAD + 1);
    state
}

fn too_large(e: &std::io::Error) -> Option<&RecordTooLarge> {
    e.get_ref().and_then(|i| i.downcast_ref::<RecordTooLarge>())
}

#[test]
fn a_writer_refuses_a_record_over_the_reader_limit() {
    let d = TempDir::new().unwrap();
    let mut w = SegmentWriter::new(&seg_path(d.path(), 1), 1).unwrap();
    let e = w.write_entry(&SegmentEntry::RootUpdate(oversize_root())).unwrap_err();
    assert_eq!(too_large(&e).map(|t| (t.len, t.max)), Some((MAX_PAYLOAD + 1, MAX_PAYLOAD)), "{e}");
    assert_eq!(w.records(), 0);
}

#[test]
fn an_oversize_root_writes_nothing_and_deletes_no_segment() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(segs(&dir)).unwrap();
    let wal = create_wal(WalConfig::PerOp, dir.path(), 1).unwrap();
    wal.log_durable(&WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(1), ObjectKey::example(2))))
        .unwrap();
    let cut = wal.cut().unwrap().expect("a per-op log has generations");
    let listing = || {
        let mut v: Vec<String> = std::fs::read_dir(segs(&dir)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    };
    let before = listing();
    let Err(WalError::Io(e)) = wal.install_root(&cut, &[WalEntry::RootUpdate(oversize_root())]) else {
        panic!("an oversize root must be refused")
    };
    assert!(too_large(&e).is_some(), "{e}");
    assert_eq!(listing(), before, "no root segment, and no segment deleted");
    assert_eq!(scan_store(&segs(&dir)).unwrap().head.unwrap().commit, ObjectKey::example(1));
}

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
fn put_ref_refuses_a_ref_over_the_checkpoint_cap() {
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
    while reg.checkpoint_len() + 2 * each <= MAX_CHECKPOINT_BYTES {
        reg.apply_put(big(n));
        n += 1;
    }
    assert_eq!(reg.len(), n as usize, "no id was used twice");
    meta.attach_refs(RefsInit { node_id: [0; 16], owner: RefId::NIL, head: None, registry: reg.clone() });
    let target = commit_for(&meta, 1);
    meta.put_ref(RefEntry { target, ..big(n) }).unwrap();
    let over = RefEntry { target, ..big(n + 1) };
    assert!(matches!(meta.put_ref(over), Err(RefChangeError::CheckpointTooLarge { .. })));
    assert!(meta.registry().checkpoint_len() <= MAX_CHECKPOINT_BYTES);
    const { assert!(MAX_CHECKPOINT_BYTES <= MAX_PAYLOAD / 2, "the cap is well under the record limit") };
}
