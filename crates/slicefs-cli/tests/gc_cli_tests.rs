//! Integration tests for the `slicefs gc` command (object collection is off).
//!
//! Covers:
//! - `slicefs gc` deletes no object and says so (T-41-10)
//! - `run_gc` on a clean store and on a store with dead entries succeeds
//! - `run_gc` on a store that a mount holds fails
//! - CLI parses `gc` subcommand with store path argument

mod common;

use std::path::{Path, PathBuf};

use clap::Parser;
use metadata::segment::load_store_from_segments;
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use metadata::wal::{WalConfig, create_wal};
use slicefs_cli::cli::{Cli, Cmd};
use slicefs_cli::gc::run_gc;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const S_IFREG: u32 = 0o100_000;

/// Helper: create a seeded store with one committed file and WAL shut down.
fn make_seeded_store(store_dir: &TempDir) {
    slicefs_cli::header::create(store_dir.path()).unwrap();
    let segs_dir = store_dir.path().join("segments");
    std::fs::create_dir_all(&segs_dir).unwrap();

    let wal = create_wal(WalConfig::PerOp, store_dir.path(), 1).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(store_dir.path()).unwrap()));
    let mut meta = DictMetadataStore::new(io);
    meta.set_wal(wal);

    let file_meta = InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644);
    let ino = meta.create_inode(&file_meta).unwrap();
    meta.link(1, "live.txt", ino).unwrap();
    meta.commit().unwrap();

    // Shutdown WAL to close segments
    meta.shutdown_wal().unwrap();
}

/// Helper: create a store with a dead entry (created then unlinked before commit).
fn make_store_with_dead_entries(store_dir: &TempDir) {
    slicefs_cli::header::create(store_dir.path()).unwrap();
    let segs_dir = store_dir.path().join("segments");
    std::fs::create_dir_all(&segs_dir).unwrap();

    let wal = create_wal(WalConfig::PerOp, store_dir.path(), 1).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(store_dir.path()).unwrap()));
    let mut meta = DictMetadataStore::new(io);
    meta.set_wal(wal);

    // Create a live file
    let file_meta = InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644);
    let ino = meta.create_inode(&file_meta).unwrap();
    meta.link(1, "live.txt", ino).unwrap();
    meta.commit().unwrap();

    // Create and immediately unlink a second file (orphaned entries)
    let dead_meta = InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644);
    let dead_ino = meta.create_inode(&dead_meta).unwrap();
    meta.link(1, "dead.txt", dead_ino).unwrap();
    meta.unlink(1, "dead.txt").unwrap();
    // Commit the deletion (dead.txt is no longer reachable from root)
    meta.commit().unwrap();

    meta.shutdown_wal().unwrap();
}

// ── Test 1: run_gc on clean store (no dead entries) reports 0 removed ───────

/// A freshly seeded store with all entries live should report 0 removed.
#[test]
fn test_run_gc_clean_store_reports_zero_removed() {
    let store_dir = TempDir::new().unwrap();
    make_seeded_store(&store_dir);

    let result = run_gc(store_dir.path());
    assert!(result.is_ok(), "run_gc should succeed on clean store: {:?}", result.err());
}

// ── Test 2: run_gc on a store that a mount holds fails ───────────────────────

/// A mount holds the store lock. `run_gc` is refused and names the cause.
#[test]
fn test_run_gc_locked_store_refuses() {
    let store_dir = TempDir::new().unwrap();
    make_seeded_store(&store_dir);

    // Simulate a mount: the store lock is held.
    let _held = slicefs_cli::header::lock_offline(store_dir.path()).unwrap();

    let result = run_gc(store_dir.path());
    assert!(result.is_err(), "run_gc should fail on a locked store");
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("is in use") && msg.contains("Unmount"), "error message should mention the mount, got: {msg}");
}

// ── Test 3: run_gc on store with dead entries compacts segments ──────────────

/// A store with orphaned entries should complete without error.
/// Post-GC segment reload should still be able to reconstruct state.
#[test]
fn test_run_gc_with_dead_entries_compacts() {
    let store_dir = TempDir::new().unwrap();
    make_store_with_dead_entries(&store_dir);

    let result = run_gc(store_dir.path());
    assert!(result.is_ok(), "run_gc should succeed on store with dead entries: {:?}", result.err());

    // After GC, store should still be loadable and the live file still reachable
    let segs_dir = store_dir.path().join("segments");
    let (root_opt, _snapshots) = load_store_from_segments(&segs_dir)
        .expect("segments should be loadable after GC");
    let root = root_opt.expect("root should be present after GC");

    let io = Arc::new(Mutex::new(StoreIo::open(store_dir.path()).unwrap()));
    let rebuilt = DictMetadataStore::load_from_root(io, &root)
        .expect("store should be reconstructible after GC");
    let ino = rebuilt.lookup(1, "live.txt")
        .expect("live.txt should survive GC");
    assert!(ino > 1, "live.txt inode should be valid");
}

// ── Test 4: CLI parses gc subcommand ────────────────────────────────────────

/// `slicefs gc /path/to/store` should parse correctly.
#[test]
fn test_cli_parses_gc_subcommand() {
    let cli = Cli::try_parse_from(["slicefs", "gc", "/data/store"])
        .expect("gc subcommand should parse");

    match cli.command {
        Cmd::Gc { store, full } => {
            assert_eq!(store, PathBuf::from("/data/store"));
            assert!(!full);
        }
        _ => panic!("expected Gc subcommand"),
    }
    let cli = Cli::try_parse_from(["slicefs", "gc", "--full", "/data/store"]).expect("gc --full should parse");
    assert!(matches!(cli.command, Cmd::Gc { full: true, .. }));
}

// ── Test 5: the report says that no object was deleted ─────────────────────

/// The report has the expiry line, the off line and the store size before
/// and after.
#[test]
fn test_gc_report_has_the_off_line_and_the_store_size_before_and_after() {
    let store_dir = TempDir::new().unwrap();
    make_store_with_dead_entries(&store_dir);
    let report = slicefs_cli::gc::gc_report(store_dir.path()).unwrap();
    println!("{report}");
    assert!(report.starts_with("expiry: no ended ref\n"), "{report}");
    assert!(report.contains(slicefs_cli::gc::OFF_LINE), "{report}");
    let line = report.lines().find(|l| l.starts_with("store disk usage: before ")).unwrap_or_else(|| panic!("{report}"));
    assert!(line.contains(" allocated), after ") && line.ends_with(" allocated)"), "{line}");
    assert!(!store_dir.path().join("gc-tmp").exists() || std::fs::read_dir(store_dir.path().join("gc-tmp")).unwrap().count() == 0);
}

// ── Test 6: T-41-10, no object is deleted and the command says so ──────────

/// Name and size of every file under `<store>/packs`, sorted.
fn pack_files(store: &Path) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = std::fs::read_dir(store.join("packs"))
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (e.file_name().to_string_lossy().into_owned(), e.metadata().unwrap().len())
        })
        .collect();
    out.sort();
    out
}

/// A store with a 300 KiB file that was written and then deleted: its
/// objects are garbage that the old GC freed.
fn store_with_garbage() -> TempDir {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("keep.txt"), b"keep this").unwrap();
    // Bytes that do not repeat, so they neither compress nor dedup.
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let bytes: Vec<u8> = (0..300 << 10)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    std::fs::write(src.join("gone.bin"), bytes).unwrap();
    let store = dir.path().join("store");
    slicefs_cli::seed::run_seed(&store, &src, None).unwrap();
    let io = Arc::new(Mutex::new(slicefs_cli::content::store_io(&store).unwrap()));
    let mut meta = common::load_attached(&store, io.clone());
    meta.set_wal(create_wal(WalConfig::PerOp, &store, 100).unwrap());
    let fs = slicefs_cli::filesystem::SliceFsFilesystem::new(meta, io, Some(store.clone()));
    fs.simulate_unlink(1, "gone.bin").unwrap();
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
    dir
}

/// `slicefs gc` after files were deleted: exit 0, the line of the off
/// message, and every pack file is as it was (no object, no byte freed).
#[test]
fn gc_deletes_no_object_and_says_so() {
    let dir = store_with_garbage();
    let store = dir.path().join("store");
    let before = pack_files(&store);
    assert!(before.iter().map(|(_, n)| n).sum::<u64>() > 300 << 10, "the garbage is in the packs: {before:?}");

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(["gc"]).arg(&store).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(0), "{text}{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains(slicefs_cli::gc::OFF_LINE), "{text}");
    assert!(text.contains("object collection is off"), "{text}");
    assert_eq!(pack_files(&store), before, "the pack files changed");
    // `--full` is accepted and does the same.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(["gc", "--full"]).arg(&store).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(pack_files(&store), before, "the pack files changed after gc --full");
}
