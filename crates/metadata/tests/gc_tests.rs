//! Tests for the GC mark and the snapshot roots.

use slicefs_traits::key::ObjectKey;

use metadata::gc::live_objects_exact;

// ─── live_objects_exact ───────────────────────────────────────────────────────
// The full mark-and-sweep is tested end to end in slicefs-cli/tests/gc_sweep_tests.rs.

/// A root that is not in the store gives an error, not an empty or partial
/// live set: a sweep after a partial mark would delete live objects.
#[test]
fn live_objects_exact_fails_on_a_missing_root() {
    use metadata::store_io::StoreIo;
    use std::sync::atomic::AtomicBool;
    use tempfile::TempDir;
    let dir = TempDir::new().unwrap();
    let io = StoreIo::open(dir.path()).unwrap();
    let stop = AtomicBool::new(false);
    assert!(live_objects_exact(io.store(), &[ObjectKey::example(1)], &[], &stop).is_err());
    assert!(live_objects_exact(io.store(), &[], &[ObjectKey::example(1)], &stop).is_err(), "a missing file root too");
    assert_eq!(live_objects_exact(io.store(), &[], &[], &stop).unwrap().unwrap().inserted(), 0);
}

// ─── Snapshot-aware GC integration tests ────────────────────────────────────

/// Snapshot records survive segment replay.
///
/// Verifies that SnapshotRecord entries written to WAL are preserved on segment
/// read-back, which is the prerequisite for snapshot-aware GC.
/// Full GC integration testing (with FileStorage-backed load_from_root) will be
/// validated in Plan 03 once load_from_root is migrated to use StoreIo.
#[test]
fn test_gc_preserves_snapshot_blocks() {
    use metadata::segment::load_store_from_segments;
    use metadata::store::DictMetadataStore;
    use metadata::wal::{WalConfig, create_wal};
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};
    use tempfile::TempDir;

    const S_IFREG: u32 = 0o100_000;

    let store_dir = TempDir::new().unwrap();
    let segs_dir = store_dir.path().join("segments");
    std::fs::create_dir_all(&segs_dir).unwrap();

    // Create a store, add a file, commit, take snapshot — all written to WAL.
    {
        use std::sync::Mutex;
        use metadata::store_io::StoreIo;
        let store_io_dir = TempDir::new().unwrap();
        let io = std::sync::Arc::new(Mutex::new(StoreIo::open(store_io_dir.path()).unwrap()));
        let wal = create_wal(WalConfig::PerOp, store_dir.path(), 1).unwrap();
        let mut meta = DictMetadataStore::new(io);
        meta.set_wal(wal);

        let file_meta = InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644);
        let ino = meta.create_inode(&file_meta).unwrap();
        meta.link(1, "data.txt", ino).unwrap();
        meta.commit().unwrap();

        // Take snapshot — writes SnapshotRecord to WAL.
        let snap = meta.create_snapshot(Some("before-delete".to_string())).unwrap();
        assert_eq!(snap.version, 1);

        meta.shutdown_wal().unwrap();
    }

    // Reload from segments — snapshot must survive.
    let (_root_opt, snapshots) = load_store_from_segments(&segs_dir).unwrap();
    assert!(!snapshots.is_empty(), "snapshot must survive segment replay");
    assert_eq!(snapshots[0].name.as_deref(), Some("before-delete"));
    assert_eq!(snapshots[0].version, 1);
}

/// snapshot_roots() returns both snapshot roots and current live root.
#[test]
fn test_snapshot_roots_includes_all_anchors() {
    use metadata::store::DictMetadataStore;
    use metadata::wal::{WalConfig, create_wal};
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};
    use tempfile::TempDir;

    const S_IFREG: u32 = 0o100_000;

    let store_dir = TempDir::new().unwrap();
    let segs_dir = store_dir.path().join("segments");
    std::fs::create_dir_all(&segs_dir).unwrap();

    let store_io_dir = TempDir::new().unwrap();
    let io = {
        use std::sync::{Arc, Mutex};
        use metadata::store_io::StoreIo;
        Arc::new(Mutex::new(StoreIo::open(store_io_dir.path()).unwrap()))
    };
    let wal = create_wal(WalConfig::PerOp, store_dir.path(), 1).unwrap();
    let mut meta = DictMetadataStore::new(io);
    meta.set_wal(wal);

    let file_meta = InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644);
    let ino = meta.create_inode(&file_meta).unwrap();
    meta.link(1, "a.txt", ino).unwrap();
    let root1 = meta.commit().unwrap();

    // Before snapshot: only live root
    let roots_before = meta.snapshot_roots();
    assert!(roots_before.contains(&root1));

    // Create snapshot — now snapshot root + live root
    meta.create_snapshot(None).unwrap();
    let roots_after = meta.snapshot_roots();
    // snapshot root == root1 (create_snapshot calls commit() first)
    assert!(
        roots_after.contains(&root1),
        "snapshot root must be in snapshot_roots()"
    );
    assert!(
        !roots_after.is_empty(),
        "must have at least one root after snapshot"
    );

    meta.shutdown_wal().unwrap();
}
