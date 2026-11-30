/// Tests for WalStrategy trait implementations.
use metadata::registry::RefId;
use metadata::segment::RootState;
use metadata::segment::{SegmentEntry, SegmentReader};
use metadata::wal::{create_wal, WalConfig, NoWal, PerOpWal, FlushOnFsyncWal, PeriodicWal, WalEntry, WalStrategy};
use slicefs_traits::key::ObjectKey;
use tempfile::TempDir;

fn make_key(v: u32) -> ObjectKey {
    ObjectKey::example(v)
}

// ─── NoWal ──────────────────────────────────────────────────────────────────

/// NoWal::log_mutation returns Ok.
#[test]
fn test_no_wal_log_mutation() {
    let wal = NoWal;
    let entry = WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(115), make_key(1)));
    assert!(wal.log_mutation(&entry).is_ok());
}

/// NoWal::flush_and_sync returns Ok.
#[test]
fn test_no_wal_flush_and_sync() {
    let wal = NoWal;
    assert!(wal.flush_and_sync().is_ok());
}

/// NoWal::shutdown returns Ok.
#[test]
fn test_no_wal_shutdown() {
    let wal = NoWal;
    assert!(wal.shutdown().is_ok());
}

// ─── PerOpWal ────────────────────────────────────────────────────────────────

/// PerOpWal::log_mutation with RootUpdate writes RootUpdate to segment.
#[test]
fn test_per_op_wal_log_mutation_root_update() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("wal0.seg");

    let wal = PerOpWal::new(&path, 0).unwrap();
    let root = make_key(10);
    wal.log_mutation(&WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(116), root))).unwrap();
    wal.shutdown().unwrap();

    let entries: Vec<SegmentEntry> = SegmentReader::open(&path).unwrap().collect();
    assert_eq!(entries.len(), 1);
    match &entries[0] {
        SegmentEntry::RootUpdate(RootState { root: r, .. }) => {
            assert_eq!(r, &root);
        }
        _ => panic!("expected RootUpdate"),
    }
}

/// PerOpWal::log_mutation with Snapshot writes SnapshotRecord to segment.
#[test]
fn test_per_op_wal_log_mutation_snapshot() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("wal1.seg");

    let wal = PerOpWal::new(&path, 1).unwrap();
    let root = make_key(99);
    wal.log_mutation(&WalEntry::Snapshot {
        version: 1,
        root,
        created_at: 12345,
        name: Some("v1".to_string()),
    }).unwrap();
    wal.shutdown().unwrap();

    let entries: Vec<SegmentEntry> = SegmentReader::open(&path).unwrap().collect();
    assert_eq!(entries.len(), 1);
    match &entries[0] {
        SegmentEntry::SnapshotRecord { version, root: r, name, .. } => {
            assert_eq!(*version, 1);
            assert_eq!(r, &root);
            assert_eq!(name.as_deref(), Some("v1"));
        }
        _ => panic!("expected SnapshotRecord"),
    }
}

/// PerOpWal::flush_and_sync — entries written before flush are readable.
#[test]
fn test_per_op_wal_flush_and_sync() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("wal2.seg");

    let wal = PerOpWal::new(&path, 2).unwrap();
    wal.log_mutation(&WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(117), make_key(20)))).unwrap();
    wal.flush_and_sync().unwrap();
    wal.shutdown().unwrap();

    let entries: Vec<SegmentEntry> = SegmentReader::open(&path).unwrap().collect();
    assert_eq!(entries.len(), 1);
}

// ─── FlushOnFsyncWal ─────────────────────────────────────────────────────────

/// FlushOnFsyncWal::log_mutation alone does NOT write to segment.
#[test]
fn test_flush_on_fsync_wal_buffers_entries() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("wal3.seg");

    let wal = FlushOnFsyncWal::new(&path, 3).unwrap();
    wal.log_mutation(&WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(118), make_key(30)))).unwrap();
    // Do NOT call flush_and_sync; just read the segment
    // We can't safely open the file while wal holds it, so read after shutdown
    // without flush_and_sync first — entries should be missing from segment
    wal.shutdown_without_flush();

    let entries: Vec<SegmentEntry> = SegmentReader::open(&path).unwrap().collect();
    // Without flush, no entries on disk
    assert_eq!(entries.len(), 0, "buffered entries must not be on disk before flush");
}

/// FlushOnFsyncWal::flush_and_sync writes all buffered entries to segment.
#[test]
fn test_flush_on_fsync_wal_flush_writes_entries() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("wal4.seg");

    let wal = FlushOnFsyncWal::new(&path, 4).unwrap();
    wal.log_mutation(&WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(119), make_key(40)))).unwrap();
    wal.log_mutation(&WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(120), make_key(41)))).unwrap();
    wal.flush_and_sync().unwrap();
    wal.shutdown().unwrap();

    let entries: Vec<SegmentEntry> = SegmentReader::open(&path).unwrap().collect();
    assert_eq!(entries.len(), 2);
}

// ─── PeriodicWal ─────────────────────────────────────────────────────────────

/// PeriodicWal::shutdown writes all pending entries.
#[test]
fn test_periodic_wal_shutdown_flushes_entries() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("wal5.seg");

    let wal = PeriodicWal::new(&path, 5).unwrap();
    wal.log_mutation(&WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(121), make_key(50)))).unwrap();
    wal.log_mutation(&WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(122), make_key(51)))).unwrap();
    wal.shutdown().unwrap();

    let entries: Vec<SegmentEntry> = SegmentReader::open(&path).unwrap().collect();
    assert_eq!(entries.len(), 2);
}

// --- log_durable and the no-wal strategy through create_wal ------------------

fn ref_entry(n: u8) -> metadata::registry::RefEntry {
    metadata::registry::RefEntry {
        id: RefId::new_v7(1_000 + n as u64, [n; 10]),
        kind: metadata::registry::RefKind::Branch,
        target: make_key(n as u32),
        created_at: n as u64,
        parent: None,
        props: Default::default(),
    }
}

fn four_configs() -> [(&'static str, WalConfig); 4] {
    [
        ("per-op", WalConfig::PerOp),
        ("flush-on-fsync", WalConfig::FlushOnFsync),
        ("periodic", WalConfig::Periodic { interval_secs: 0 }),
        ("no-wal", WalConfig::NoWal),
    ]
}

/// REG-02 / D1: under every strategy, a RefPut and a RefDel are in the file,
/// seen by a second reader, as soon as `log_durable` returns: no flush, no
/// shutdown.
#[test]
fn log_durable_reaches_the_file_under_every_config() {
    for (name, config) in four_configs() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("segments")).unwrap();
        let wal = create_wal(config, dir.path(), 1).unwrap();
        let put = WalEntry::RefPut(ref_entry(1).encode());
        wal.log_durable(&put).unwrap();
        wal.log_durable(&WalEntry::RefDel(ref_entry(1).id)).unwrap();
        let path = dir.path().join("segments").join("segment-000001.seg");
        let got: Vec<SegmentEntry> = SegmentReader::open(&path).unwrap().collect();
        assert!(
            matches!(got.as_slice(), [SegmentEntry::RefPut(b), SegmentEntry::RefDel(id)]
                if *b == ref_entry(1).encode() && *id == ref_entry(1).id),
            "{name}: got {} records",
            got.len()
        );
    }
}

/// The no-wal strategy drops Op records and still writes a root segment on
/// a cut and install_root.
#[test]
fn no_wal_drops_ops_and_keeps_roots() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("segments")).unwrap();
    let wal = create_wal(WalConfig::NoWal, dir.path(), 1).unwrap();
    wal.log_mutation(&WalEntry::Op { bytes: vec![1, 2, 3] }).unwrap();
    wal.flush_and_sync().unwrap();
    let first = dir.path().join("segments").join("segment-000001.seg");
    assert_eq!(SegmentReader::open(&first).unwrap().count(), 0, "no Op record is queued");
    let cut = wal.cut().unwrap().unwrap();
    let seed = [WalEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(123), make_key(7)))];
    wal.install_root(&cut, &seed).unwrap();
    let root_seg = dir.path().join("segments").join(format!("segment-{:06}.seg", cut.root_id));
    let got: Vec<SegmentEntry> = SegmentReader::open(&root_seg).unwrap().collect();
    assert!(matches!(got.as_slice(), [SegmentEntry::RootUpdate(_)]));
}
