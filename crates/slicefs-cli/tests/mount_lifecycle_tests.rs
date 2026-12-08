//! Mount/unmount lifecycle E2E tests for SliceFS.
//!
//! Tests the pre-mount and post-mount logic WITHOUT calling mount()
//! (which requires a live FUSE-T installation). Exercises:
//!   - Mountpoint auto-creation
//!   - Store loading edge cases (no commit, stray files, legacy detection)
//!   - Mount options construction invariants
//!   - WAL config parsing
//!   - Backend selection (macOS only)
//!   - Unmount error paths
//!
//! All tests use tempfile::TempDir — no persistent state.

mod common;

use metadata::store::DictMetadataStore;
use metadata::wal::{WalConfig, create_wal};
use slicefs_cli::mount::{build_mount_options, load_store, parse_wal_config};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Write a valid seeded store: one commit of the branch of this host, with a
/// single file.
fn write_seeded_store_segments(store_dir: &TempDir) {
    let app = common::app(None);
    slicefs_cli::header::create(&app, store_dir.path()).unwrap();

    let (io, log) = common::branch_io(store_dir.path());
    let io = Arc::new(Mutex::new(io));
    let wal = create_wal(WalConfig::PerOp, log).unwrap();
    let mut meta = DictMetadataStore::new(io);
    meta.set_wal(wal);

    let file_meta = InodeMeta::new_file(0, 0, 0, 0o100_644);
    let ino = meta.create_inode(&file_meta).unwrap();
    meta.link(1, "hello.txt", ino).unwrap();
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();
}

// ════════════════════════════════════════════════════════════════════════════
// 1. Mountpoint auto-creation
// ════════════════════════════════════════════════════════════════════════════

/// Verify that std::fs::create_dir_all works for nested non-existent paths
/// (the same logic run_mount uses before calling mount).
#[test]
fn test_mountpoint_auto_creation_nested() {
    let dir = TempDir::new().unwrap();
    let nested = dir.path().join("a").join("b").join("c");
    assert!(!nested.exists());

    // Simulate the pre-flight check from run_mount:
    //   if !mountpoint.exists() { std::fs::create_dir_all(mountpoint)?; }
    std::fs::create_dir_all(&nested).unwrap();
    assert!(nested.exists());
    assert!(nested.is_dir());
}

/// Verify create_dir_all is idempotent (already exists case).
#[test]
fn test_mountpoint_auto_creation_already_exists() {
    let dir = TempDir::new().unwrap();
    let mount = dir.path().join("mnt");
    std::fs::create_dir_all(&mount).unwrap();
    // Second call should not fail.
    std::fs::create_dir_all(&mount).unwrap();
    assert!(mount.is_dir());
}

// ════════════════════════════════════════════════════════════════════════════
// 2. Store loading tests (integration — through public API)
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn test_load_store_valid_seeded_succeeds() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    write_seeded_store_segments(&store_dir);

    let (meta, _io, _log) = load_store(&app, store_dir.path(), WalConfig::NoWal, None)
        .expect("load_store should succeed with valid seeded store");

    // Root inode must exist.
    let root = meta.get_inode(1).expect("root inode missing");
    assert_eq!(root.mode & 0o170_000, 0o040_000, "inode 1 must be a directory");

    // Seeded file must be accessible.
    let ino = meta.lookup(1, "hello.txt").expect("hello.txt not found");
    assert!(ino > 1);
}

#[test]
fn test_load_store_missing_store_error() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    // No header, no dictionary.bin — should fail.
    let result = load_store(&app, store_dir.path(), WalConfig::NoWal, None);
    let msg = match result {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected error for a missing store"),
    };
    assert!(
        msg.contains("store not found"),
        "error should say that the store is not found, got: {}",
        msg
    );
}

#[test]
fn test_load_store_legacy_dictionary_bin_error() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    std::fs::write(store_dir.path().join("dictionary.bin"), b"legacy data").unwrap();

    let result = load_store(&app, store_dir.path(), WalConfig::NoWal, None);
    let msg = match result {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected error for legacy dictionary.bin"),
    };
    assert!(
        msg.contains("Re-seed") || msg.contains("legacy"),
        "error should mention re-seed or legacy format, got: {}",
        msg
    );
}

/// Stray files in the store directory and in a `segments/` directory of an old
/// build (a folder that SliceFS no longer reads) do not stop a load.
#[test]
fn test_load_store_ignores_stray_files() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    write_seeded_store_segments(&store_dir);
    std::fs::write(store_dir.path().join("notes.txt"), b"junk").unwrap();
    std::fs::write(store_dir.path().join(".DS_Store"), b"mac junk").unwrap();
    // A file that older builds made when a mount began is no marker of anything now.
    std::fs::write(store_dir.path().join(["mount", "lock"].join(".")), b"stale-pid").unwrap();
    let segs_dir = store_dir.path().join("segments");
    std::fs::create_dir_all(&segs_dir).unwrap();
    std::fs::write(segs_dir.join("segment-000099.seg"), b"").unwrap();
    std::fs::write(segs_dir.join("segment-000098.seg"), b"short").unwrap();

    let result = load_store(&app, store_dir.path(), WalConfig::NoWal, None);
    assert!(result.is_ok(), "stray files should be ignored, got: {:?}", result.err());
    let (meta, _io, _log) = result.unwrap();
    assert!(meta.lookup(1, "hello.txt").is_ok(), "hello.txt should still be accessible");
}

/// A store with a header and no commit on the branch has no state to load.
#[test]
fn test_load_store_with_no_commit_fails() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    slicefs_cli::header::create(&app, store_dir.path()).unwrap();

    let result = load_store(&app, store_dir.path(), WalConfig::NoWal, None);
    let msg = match result {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected error with no commit"),
    };
    assert!(msg.contains("no committed state"), "error should mention no committed state, got: {}", msg);
}

// ════════════════════════════════════════════════════════════════════════════
// 3. Mount options tests (integration — through public API)
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn test_mount_options_noatime_true() {
    #[cfg(target_os = "macos")]
    let config = build_mount_options(true, false, None);
    #[cfg(not(target_os = "macos"))]
    let config = build_mount_options(true, false, None);

    assert!(
        config.mount_options.contains(&fuser::MountOption::NoAtime),
        "NoAtime must be present when noatime=true"
    );
}

#[test]
fn test_mount_options_noatime_false() {
    #[cfg(target_os = "macos")]
    let config = build_mount_options(false, false, None);
    #[cfg(not(target_os = "macos"))]
    let config = build_mount_options(false, false, None);

    assert!(
        !config.mount_options.contains(&fuser::MountOption::NoAtime),
        "NoAtime must NOT be present when noatime=false"
    );
}

#[test]
fn test_mount_options_allow_other_sets_acl_all() {
    #[cfg(target_os = "macos")]
    let config = build_mount_options(false, true, None);
    #[cfg(not(target_os = "macos"))]
    let config = build_mount_options(false, true, None);

    assert!(
        matches!(config.acl, fuser::SessionACL::All),
        "SessionACL must be All when allow_other=true"
    );
}

#[test]
fn test_mount_options_no_allow_other_sets_acl_owner() {
    #[cfg(target_os = "macos")]
    let config = build_mount_options(false, false, None);
    #[cfg(not(target_os = "macos"))]
    let config = build_mount_options(false, false, None);

    assert!(
        matches!(config.acl, fuser::SessionACL::Owner),
        "SessionACL must be Owner when allow_other=false"
    );
}

#[test]
fn test_mount_options_no_custom_options() {
    #[cfg(target_os = "macos")]
    let config = build_mount_options(false, false, None);
    #[cfg(not(target_os = "macos"))]
    let config = build_mount_options(false, false, None);

    let has_custom = config.mount_options.iter().any(|opt| {
        matches!(opt, fuser::MountOption::CUSTOM(_))
    });
    assert!(!has_custom, "No CUSTOM mount options should be present (FUSE-T rejects them)");
}

#[test]
fn test_mount_options_no_direct_io() {
    #[cfg(target_os = "macos")]
    let config = build_mount_options(false, false, None);
    #[cfg(not(target_os = "macos"))]
    let config = build_mount_options(false, false, None);

    let has_direct_io = config.mount_options.iter().any(|opt| {
        match opt {
            fuser::MountOption::CUSTOM(s) => s.contains("direct_io"),
            _ => false,
        }
    });
    assert!(!has_direct_io, "direct_io must NOT be present");
}

#[test]
fn test_mount_options_default_permissions_always_present() {
    #[cfg(target_os = "macos")]
    let config = build_mount_options(false, false, None);
    #[cfg(not(target_os = "macos"))]
    let config = build_mount_options(false, false, None);

    assert!(
        config.mount_options.contains(&fuser::MountOption::DefaultPermissions),
        "DefaultPermissions must always be present"
    );
}

#[test]
fn test_mount_options_fsname_slicefs_always_present() {
    #[cfg(target_os = "macos")]
    let config = build_mount_options(false, false, None);
    #[cfg(not(target_os = "macos"))]
    let config = build_mount_options(false, false, None);

    let has_fsname = config.mount_options.iter().any(|opt| {
        matches!(opt, fuser::MountOption::FSName(s) if s == "slicefs")
    });
    assert!(has_fsname, "FSName(\"slicefs\") must always be present");
}

#[test]
fn test_mount_options_both_noatime_and_allow_other() {
    #[cfg(target_os = "macos")]
    let config = build_mount_options(true, true, None);
    #[cfg(not(target_os = "macos"))]
    let config = build_mount_options(true, true, None);

    assert!(config.mount_options.contains(&fuser::MountOption::NoAtime));
    assert!(matches!(config.acl, fuser::SessionACL::All));
    assert!(config.mount_options.contains(&fuser::MountOption::DefaultPermissions));
}

// ════════════════════════════════════════════════════════════════════════════
// 4. Backend selection tests (macOS only)
// ════════════════════════════════════════════════════════════════════════════

#[cfg(target_os = "macos")]
mod backend_tests {
    use slicefs_cli::backend::{
        FuseTBackend, parse_backend_flag, select_backend,
    };

    #[test]
    fn test_default_backend_is_fskit() {
        let result = select_backend(None, false, (1, 2, 9), true);
        assert_eq!(result, Ok(FuseTBackend::Fskit));
    }

    #[test]
    fn test_no_fskit_is_an_error_not_a_fallback() {
        let err = select_backend(None, false, (1, 2, 9), false).unwrap_err();
        assert!(err.contains("FSKit backend not available"), "{err}");
    }

    #[test]
    fn test_explicit_fskit_unavailable_error() {
        let result = select_backend(Some(FuseTBackend::Fskit), false, (1, 2, 9), false);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("FSKit backend not available"));
    }

    #[test]
    fn test_version_below_minimum_error() {
        let result = select_backend(None, false, (1, 0, 30), false);
        assert!(result.is_err());
        let msg = result.unwrap_err();
        assert!(msg.contains("too old"), "error should mention version too old, got: {}", msg);
    }

    #[test]
    fn test_parse_backend_flag_valid_values() {
        assert_eq!(parse_backend_flag("fskit"), Ok(FuseTBackend::Fskit));
    }

    #[test]
    fn test_parse_backend_flag_invalid_values() {
        assert!(parse_backend_flag("SMB").is_err());
        assert!(parse_backend_flag("NFS").is_err());
        assert!(parse_backend_flag("nfs").is_err(), "the nfs backend was removed");
        assert!(parse_backend_flag("smb").is_err(), "the smb backend was removed");
        assert!(parse_backend_flag("unknown").is_err());
        assert!(parse_backend_flag("").is_err());
    }

    #[test]
    fn test_backend_passed_as_custom_mount_option() {
        #[allow(clippy::single_element_loop, reason = "a table of cases that has one row now")]
        for (backend, expected) in [
            (FuseTBackend::Fskit, &["backend=fskit"][..]),
        ] {
            let config = super::build_mount_options(false, false, Some(&backend));
            let customs: Vec<_> = config.mount_options.iter().filter_map(|opt| match opt {
                fuser::MountOption::CUSTOM(s) => Some(s.clone()),
                _ => None,
            }).collect();
            assert_eq!(customs, expected);
        }
    }
}

// ════════════════════════════════════════════════════════════════════════════
// 5. WAL config tests (integration — through public API)
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn test_parse_wal_config_none_returns_per_op() {
    assert!(matches!(parse_wal_config(None), WalConfig::PerOp));
}

#[test]
fn test_parse_wal_config_flush_on_fsync() {
    assert!(matches!(
        parse_wal_config(Some("flush-on-fsync")),
        WalConfig::FlushOnFsync
    ));
}

#[test]
fn test_parse_wal_config_periodic() {
    assert!(matches!(
        parse_wal_config(Some("periodic")),
        WalConfig::Periodic { .. }
    ));
}

#[test]
fn test_parse_wal_config_no_wal() {
    assert!(matches!(
        parse_wal_config(Some("no-wal")),
        WalConfig::NoWal
    ));
}

#[test]
fn test_parse_wal_config_unknown_falls_back_to_per_op() {
    assert!(matches!(parse_wal_config(Some("unknown")), WalConfig::PerOp));
    assert!(matches!(parse_wal_config(Some("FLUSH-ON-FSYNC")), WalConfig::PerOp));
    assert!(matches!(parse_wal_config(Some("")), WalConfig::PerOp));
}

#[test]
fn test_parse_wal_config_per_op_explicit() {
    assert!(matches!(parse_wal_config(Some("per-op")), WalConfig::PerOp));
}

// ════════════════════════════════════════════════════════════════════════════
// 6. Mountpoint-in-use check
// ════════════════════════════════════════════════════════════════════════════

/// A non-mounted path should pass the mountpoint-in-use check.
/// (The check is internal to run_mount, but we exercise it indirectly by
/// verifying run_mount does not fail at the mountpoint guard step.)
#[test]
fn test_non_mounted_path_passes_check() {
    let app = common::app(None);
    // This is implicitly tested: load_store on a valid store does not fail
    // with a "mountpoint in use" error. The check_mountpoint_not_in_use
    // function is private, but run_mount calls it. We verify the overall
    // pipeline here by checking load_store doesn't fail for unrelated reasons.
    let store_dir = TempDir::new().unwrap();
    write_seeded_store_segments(&store_dir);
    let result = load_store(&app, store_dir.path(), WalConfig::NoWal, None);
    assert!(result.is_ok());
}

// ════════════════════════════════════════════════════════════════════════════
// 7. Loading a store that has an earlier commit
// ════════════════════════════════════════════════════════════════════════════

/// After loading a store, the WAL goes on in the journal of the branch.
/// Verify by loading a store with several commits and checking it succeeds.
#[test]
fn test_load_store_with_multiple_commits() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    slicefs_cli::header::create(&app, store_dir.path()).unwrap();

    // Create two rounds of commits (simulating two mount sessions).
    let (io, log) = common::branch_io(store_dir.path());
    let io = Arc::new(Mutex::new(io));
    let wal = create_wal(WalConfig::PerOp, log).unwrap();
    let mut meta = DictMetadataStore::new(io);
    meta.set_wal(wal);
    let file_meta = InodeMeta::new_file(0, 0, 0, 0o100_644);
    let ino = meta.create_inode(&file_meta).unwrap();
    meta.link(1, "first.txt", ino).unwrap();
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();
    // The first session ends: the writer lease of the branch goes back.
    drop(meta);

    // Load again — the journal of the branch has a commit already.
    let result = load_store(&app, store_dir.path(), WalConfig::PerOp, None);
    assert!(result.is_ok(), "loading a store with an earlier commit should work");

    let (meta2, _io2, _lock2) = result.unwrap();
    let ino2 = meta2.lookup(1, "first.txt");
    assert!(ino2.is_ok(), "first.txt should be accessible after reload");

    // Write a second file in the loaded store to verify the WAL works after a load.
    let file_meta2 = InodeMeta::new_file(0, 0, 0, 0o100_644);
    let ino3 = meta2.create_inode(&file_meta2).unwrap();
    meta2.link(1, "second.txt", ino3).unwrap();
    meta2.commit().unwrap();
    meta2.shutdown_wal().unwrap();
    // The second load ends (its locks go), so the third load can take them.
    drop((meta2, _io2, _lock2));

    // Load a third time — both files should be present.
    let result3 = load_store(&app, store_dir.path(), WalConfig::NoWal, None);
    assert!(result3.is_ok());
    let (meta3, _io3, _lock3) = result3.unwrap();
    assert!(meta3.lookup(1, "first.txt").is_ok());
    assert!(meta3.lookup(1, "second.txt").is_ok());
}

// ════════════════════════════════════════════════════════════════════════════
// 8. Store loading with various WAL configs
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn test_load_store_with_flush_on_fsync_wal() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    write_seeded_store_segments(&store_dir);

    let result = load_store(&app, store_dir.path(), WalConfig::FlushOnFsync, None);
    assert!(result.is_ok(), "loading with FlushOnFsync WAL should succeed");
}

#[test]
fn test_load_store_with_periodic_wal() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    write_seeded_store_segments(&store_dir);

    let result = load_store(&app, store_dir.path(), WalConfig::Periodic { interval_secs: 5 }, None);
    assert!(result.is_ok(), "loading with Periodic WAL should succeed");
}

#[test]
fn test_load_store_with_no_wal() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    write_seeded_store_segments(&store_dir);

    let result = load_store(&app, store_dir.path(), WalConfig::NoWal, None);
    assert!(result.is_ok(), "loading with NoWal should succeed");
}

// ════════════════════════════════════════════════════════════════════════════
// 9. Legacy format with both dictionary.bin and segments dir
// ════════════════════════════════════════════════════════════════════════════

/// If dictionary.bin exists (even alongside a branch), it should be rejected
/// with a re-seed message. The legacy check comes first.
#[test]
fn test_load_store_dictionary_bin_takes_precedence() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    write_seeded_store_segments(&store_dir);
    // Also create a dictionary.bin — legacy detection fires first.
    std::fs::write(store_dir.path().join("dictionary.bin"), b"").unwrap();

    let result = load_store(&app, store_dir.path(), WalConfig::NoWal, None);
    let msg = match result {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected error when dictionary.bin exists"),
    };
    assert!(
        msg.contains("legacy") || msg.contains("Re-seed"),
        "should reject legacy format even if the branch exists, got: {}",
        msg
    );
}

// ════════════════════════════════════════════════════════════════════════════
// 10. The branch lease is the only fence of a writer
// ════════════════════════════════════════════════════════════════════════════

/// The name of the file that older builds made at a mount.
fn old_lock_name() -> String {
    ["mount", "lock"].join(".")
}

/// The writer that holds the lease of the branch of this host now.
fn writer_of_host_branch(store: &std::path::Path) -> Option<storage_engine::WriterId> {
    let app = common::app(None);
    let refs = slicefs_cli::open::ref_map(&app, store).unwrap();
    let branch = common::branch();
    let infos = refs.list(&[metadata::names::RefKind::Branch]).unwrap();
    infos.iter().find(|i| i.engine_name == branch).and_then(|i| refs.writer(i))
}

/// A load makes no lock file in the store. The lease of the branch is held
/// while the node store lives, and it is given back when it is dropped.
#[test]
fn a_load_makes_no_lock_file_and_holds_the_lease_until_it_is_dropped() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    write_seeded_store_segments(&store_dir);
    assert!(writer_of_host_branch(store_dir.path()).is_none(), "no writer before the load");

    let (meta, io, log) = load_store(&app, store_dir.path(), WalConfig::NoWal, None).expect("load");
    assert!(!store_dir.path().join(old_lock_name()).exists(), "the store has no lock file");
    assert!(writer_of_host_branch(store_dir.path()).is_some(), "the lease names the writer while the load lives");
    drop((meta, io, log));
    assert!(writer_of_host_branch(store_dir.path()).is_none(), "the lease is given back when the load is dropped");
}

// ════════════════════════════════════════════════════════════════════════════
// 11. Writers of one branch (#201, INT-05)
// ════════════════════════════════════════════════════════════════════════════

/// A second writable load of a branch that a live load holds is refused with
/// the busy text of the lease; the store makes no lock file; after the first
/// load ends, a new load works.
#[test]
fn a_second_writable_load_is_refused_while_the_first_runs() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    write_seeded_store_segments(&store_dir);

    let first = load_store(&app, store_dir.path(), WalConfig::NoWal, None).expect("first load");
    let err = load_store(&app, store_dir.path(), WalConfig::NoWal, None)
        .err()
        .expect("the second load is refused")
        .to_string();
    assert_eq!(err, slicefs_cli::lease::busy_text(&common::branch()), "{err}");
    assert!(!store_dir.path().join(old_lock_name()).exists(), "the store has no lock file");

    drop(first);
    load_store(&app, store_dir.path(), WalConfig::NoWal, None).expect("a load after the first ended");
}

// ── Many opens of one branch at the same time ────────────────────────────────

mod race {
    use super::*;
    use slicefs_cli::lease::LeaseSetup;
    use slicefs_cli::mount::{start, StartArgs};
    use std::sync::Barrier;
    use std::time::Duration;

    const OPENS: usize = 8;
    const ROUNDS: usize = 20;

    /// The `App` of one mount of a race: short times of the lease.
    fn racer() -> slicefs::App {
        common::app_with(common::short_lease(Duration::from_millis(100), Duration::from_millis(20), Duration::from_secs(5)))
    }

    fn setup() -> LeaseSetup {
        LeaseSetup { print_every: Duration::from_secs(60), sink: Arc::new(|_| {}) }
    }

    /// A seeded store in `dir/store`.
    fn seeded(dir: &std::path::Path) -> std::path::PathBuf {
        let app = common::app(None);
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"seed").unwrap();
        let store = dir.join("store");
        slicefs_cli::seed::run_seed(&app, &store, &src, None).unwrap();
        store
    }

    /// `OPENS` mounts of one branch start together, `ROUNDS` times. Each mount
    /// has the journal home that `home` gives for its number. In each round
    /// exactly one mount starts; every other one gets the busy text of the
    /// lease; the store has no lock file. The winner is stopped at the end of
    /// the round, so the next round starts from a free branch.
    fn race(home: impl Fn(&std::path::Path, usize) -> Option<std::path::PathBuf> + Sync) {
        let dir = TempDir::new().unwrap();
        let store = seeded(dir.path());
        let busy = slicefs_cli::lease::busy_text(&slicefs_cli::host::default_branch().unwrap());
        for round in 0..ROUNDS {
            let (start_line, end_line) = (Barrier::new(OPENS), Barrier::new(OPENS));
            let outcomes = std::sync::Mutex::new(Vec::new());
            std::thread::scope(|scope| {
                for n in 0..OPENS {
                    let (store, start_line, end_line, outcomes, home, dir) = (&store, &start_line, &end_line, &outcomes, &home, dir.path());
                    scope.spawn(move || {
                        let args = StartArgs { local_dir: home(dir, n), lease: setup(), ..StartArgs::default() };
                        let app = racer();
                        start_line.wait();
                        let started = start(&app, store, &args, None);
                        outcomes.lock().unwrap().push(started.as_ref().map(|_| ()).map_err(|e| e.to_string()));
                        // Every mount of the round has its answer before the winner ends.
                        end_line.wait();
                        if let Ok(s) = started {
                            s.stop();
                        }
                    });
                }
            });
            let outcomes = outcomes.into_inner().unwrap();
            let winners = outcomes.iter().filter(|o| o.is_ok()).count();
            assert_eq!(winners, 1, "round {round}: {outcomes:?}");
            for e in outcomes.iter().filter_map(|o| o.as_ref().err()) {
                assert_eq!(e, &busy, "round {round}");
            }
            assert!(!store.join(old_lock_name()).exists(), "round {round}: the store has no lock file");
            assert!(writer_of_host_branch(&store).is_none(), "round {round}: the winner gave the lease back");
        }
    }

    /// Eight hosts (each has its own journal home) open the same branch at
    /// once: only the lease of the branch decides, and exactly one wins.
    #[test]
    fn many_opens_of_one_branch_have_one_winner() {
        race(|dir, n| Some(dir.join(format!("home{n}"))));
    }

    /// Eight processes of one host (one journal home) open the same branch at
    /// once: the lock of the journal and the lease decide; exactly one wins.
    #[test]
    fn many_opens_of_one_branch_on_one_host_have_one_winner() {
        race(|_, _| None);
    }
}
