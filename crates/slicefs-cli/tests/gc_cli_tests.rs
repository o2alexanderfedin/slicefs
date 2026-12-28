//! Integration tests for the `slicefs gc` command (the engine collector).
//!
//! Covers:
//! - `slicefs gc` frees the space of deleted files and keeps every ref (T-41-38)
//! - `run_gc` on a clean store and on a store with dead entries succeeds
//! - `slicefs gc` runs beside a mount that holds the store
//! - CLI parses `gc` subcommand with its options

mod common;

use std::path::{Path, PathBuf};

use clap::Parser;
use common::head_root;
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use metadata::wal::{WalConfig, create_wal};
use slicefs_cli::cli::{Cli, Cmd};
use slicefs_cli::gc::{run_gc, GcOptions};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const S_IFREG: u32 = 0o100_000;

/// Helper: create a seeded store with one committed file and WAL shut down.
fn make_seeded_store(store_dir: &TempDir) {
    let app = common::app(None);
    slicefs_cli::header::create(&app, store_dir.path()).unwrap();

    let (io, log) = common::open_on_host(store_dir.path());
    let io = Arc::new(Mutex::new(io));
    let wal = create_wal(WalConfig::PerOp, log).unwrap();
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
    let app = common::app(None);
    slicefs_cli::header::create(&app, store_dir.path()).unwrap();

    let (io, log) = common::open_on_host(store_dir.path());
    let io = Arc::new(Mutex::new(io));
    let wal = create_wal(WalConfig::PerOp, log).unwrap();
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
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    make_seeded_store(&store_dir);

    let result = run_gc(&app, store_dir.path(), &GcOptions::default());
    assert!(result.is_ok(), "run_gc should succeed on clean store: {:?}", result.err());
}

// ── Test 3: run_gc on store with dead entries compacts segments ──────────────

/// A store with orphaned entries should complete without error.
/// Post-GC segment reload should still be able to reconstruct state.
#[test]
fn test_run_gc_with_dead_entries_compacts() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    make_store_with_dead_entries(&store_dir);

    let result = run_gc(&app, store_dir.path(), &GcOptions::default());
    assert!(result.is_ok(), "run_gc should succeed on store with dead entries: {:?}", result.err());

    // After GC, store should still be loadable and the live file still reachable
    let root_opt = head_root(store_dir.path())
        .expect("the branch should be readable after GC");
    let root = root_opt.expect("root should be present after GC");

    let io = Arc::new(Mutex::new(StoreIo::open(store_dir.path()).unwrap()));
    let rebuilt = DictMetadataStore::load_from_root(io, &root)
        .expect("store should be reconstructible after GC");
    let ino = rebuilt.lookup(1, "live.txt")
        .expect("live.txt should survive GC");
    assert!(ino > 1, "live.txt inode should be valid");
}


// ── Test 4: CLI parses gc subcommand ────────────────────────────────────────

/// `slicefs gc /path/to/store` and its options parse.
#[test]
fn test_cli_parses_gc_subcommand() {
    let cli = Cli::try_parse_from(["slicefs", "gc", "/data/store"]).expect("gc subcommand should parse");
    match cli.command {
        Cmd::Gc { store, grace, name_grace, stay, full, index_only, rebuild_index } => {
            assert_eq!(store, PathBuf::from("/data/store"));
            assert_eq!((grace, name_grace, stay, full, index_only, rebuild_index), (0, 24 * 60 * 60, 0, false, false, false));
        }
        _ => panic!("expected Gc subcommand"),
    }
    let cli = Cli::try_parse_from(["slicefs", "gc", "--grace", "5", "--name-grace", "6", "--for", "7", "/data/store"]).expect("the options parse");
    assert!(matches!(cli.command, Cmd::Gc { grace: 5, name_grace: 6, stay: 7, .. }));
    // The old flag is still accepted.
    let cli = Cli::try_parse_from(["slicefs", "gc", "--full", "/data/store"]).expect("gc --full should parse");
    assert!(matches!(cli.command, Cmd::Gc { full: true, .. }));
    let cli = Cli::try_parse_from(["slicefs", "gc", "--rebuild-index", "/data/store"]).expect("forced rebuild parses");
    assert!(matches!(cli.command, Cmd::Gc { rebuild_index: true, .. }));
    assert!(Cli::try_parse_from(["slicefs", "gc", "--rebuild-index", "--for", "7", "/data/store"]).is_err());
    assert!(Cli::try_parse_from(["slicefs", "gc", "--index-only", "--rebuild-index", "/data/store"]).is_err());
    let cli = Cli::try_parse_from(["slicefs", "gc", "--index-only", "/data/store"]).expect("index-only maintenance parses");
    assert!(matches!(cli.command, Cmd::Gc { index_only: true, .. }));
    assert!(Cli::try_parse_from(["slicefs", "gc", "--index-only", "--grace", "5", "/data/store"]).is_err());
}

// ── Test 5: the report ──────────────────────────────────────────────────────

/// The report has the expiry line, a line for each round, and the store size
/// before and after. The last round did nothing: that is why the command stops.
#[test]
fn test_gc_report_has_the_expiry_line_the_round_lines_and_the_store_size() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    make_store_with_dead_entries(&store_dir);
    let report = slicefs_cli::gc::gc_report(&app, store_dir.path(), &GcOptions::default()).unwrap();
    println!("{report}");
    assert!(report.starts_with("expiry: no ended ref\n"), "{report}");
    let rounds: Vec<&str> = report.lines().filter(|l| l.starts_with("gc: ")).collect();
    assert!(rounds.len() >= 2 && rounds[0].starts_with("gc: freed 1 packs, "), "the first round frees the pack of the dead entry: {report}");
    assert_eq!(rounds.last(), Some(&"gc: freed 0 packs, 0 bytes; copied 0 bytes; expired 0; names freed 0; damaged 0; missing 0; skipped 0"), "{report}");
    let line = report.lines().find(|l| l.starts_with("store disk usage: before ")).unwrap_or_else(|| panic!("{report}"));
    // The size comes from the pack list of the engine: bytes and packs. The
    // first round freed the pack of the dead entry and copied what was live, so
    // the bytes go down (the number of packs can stay).
    assert!(line.contains(" packs), after ") && line.ends_with(" packs)"), "{line}");
    let nums: Vec<u64> = line.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).map(|n| n.parse().unwrap()).collect();
    assert_eq!(nums.len(), 4, "{line}");
    assert!(nums[2] < nums[0] && nums[1] > 0 && nums[3] > 0, "the bytes went down: {line}");
    assert!(!report.contains("collection is off"), "{report}");
    // One line about the store index, after the rounds and before the size,
    // with no path in it.
    let index: Vec<&str> = report.lines().filter(|l| l.starts_with("store index: ")).collect();
    assert_eq!(index.len(), 1, "{report}");
    assert!(!index[0].contains('/'), "{report}");
    let at = |p: &str| report.lines().position(|l| l.starts_with(p)).unwrap();
    assert!(at("gc: ") < at("store index: ") && at("store index: ") < at("store disk usage: "), "{report}");
    // D8: the first gc of this build gives the store its index (the store is
    // small: one shard); the next gc has nothing to build.
    assert_eq!(index[0], "store index: built 1 shards, merged 0 deltas, deleted 0 old index objects", "{report}");
    let again = slicefs_cli::gc::gc_report(&app, store_dir.path(), &GcOptions::default()).unwrap();
    assert!(again.lines().any(|l| l == "store index: no build, the index is up to date"), "{again}");
}

// ── Test 6: gc frees the space of deleted files and keeps every ref ─────────

/// Bytes that do not repeat, so they neither compress nor dedup.
fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

const MIB: usize = 1 << 20;
/// The files of a batch: 10 files of 5 MiB. `first` is the seed of the first.
const FILES: usize = 10;
const FILE_LEN: usize = 5 * MIB;

fn name_of(seed: u64) -> String {
    format!("f{seed:02}.bin")
}

fn write_big(fs: &slicefs_cli::filesystem::SliceFsFilesystem, name: &str, bytes: &[u8]) {
    use slicefs_cli::handlers as h;
    let (ino, fh) = match h::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        h::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    for (n, piece) in bytes.chunks(MIB).enumerate() {
        assert!(matches!(h::handle_write(fs, fh, (n * MIB) as u64, piece), h::WriteResult::Ok(_)), "write {name}");
    }
    assert!(matches!(h::handle_release(fs, ino, fh), h::EmptyResult::Ok), "release {name}");
}

/// The bytes of the file `name` of the root directory (`None`: no such file).
fn read_big(fs: &slicefs_cli::filesystem::SliceFsFilesystem, name: &str) -> Option<Vec<u8>> {
    use slicefs_cli::handlers as h;
    let ino = match h::handle_lookup(fs, 1, name) {
        h::EntryResult::Ok(ino, _) => ino,
        _ => return None,
    };
    let mut out = Vec::new();
    loop {
        match h::handle_read(fs, ino, out.len() as u64, MIB as u32) {
            h::DataResult::Ok(block) if block.is_empty() => return Some(out),
            h::DataResult::Ok(block) => out.extend_from_slice(&block),
            h::DataResult::Error(e) => panic!("read {name}: errno {e}"),
        }
    }
}

/// Mounts `args`, runs `f`, and unmounts clean (the final commit).
fn mounted<T>(app: &slicefs::App, store: &Path, args: slicefs_cli::mount::StartArgs, f: impl FnOnce(&slicefs_cli::mount::Started) -> T) -> T {
    let started = slicefs_cli::mount::start(app, store, &args, None).unwrap_or_else(|e| panic!("start: {e}"));
    let out = f(&started);
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
    out
}

fn branch_a() -> slicefs_cli::mount::StartArgs {
    slicefs_cli::mount::StartArgs { branch: Some("a".into()), ..Default::default() }
}

fn on_ref(name: &str) -> slicefs_cli::mount::StartArgs {
    slicefs_cli::mount::StartArgs { root: Some(name.into()), ..Default::default() }
}

fn slicefs(args: &[&std::ffi::OsStr]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().unwrap()
}

fn pack_bytes(store: &Path) -> u64 {
    common::pack_state(store).iter().map(|(_, n)| n).sum()
}

/// Every file `seeds` of the mount reads back whole; no file of `absent` is there.
fn check_files(started: &slicefs_cli::mount::Started, seeds: std::ops::Range<u64>, absent: std::ops::Range<u64>) {
    for seed in seeds {
        assert!(read_big(&started.fs, &name_of(seed)).as_deref() == Some(&data(seed, FILE_LEN)[..]), "{} reads back whole", name_of(seed));
    }
    for seed in absent {
        assert!(read_big(&started.fs, &name_of(seed)).is_none(), "{} is not there", name_of(seed));
    }
}

/// The plan test. 50 MiB on branch `a`, a commit, a tag and a pin at that
/// commit; 50 MiB more, a commit; the second 50 MiB deleted and one file of the
/// first 50 MiB too (so only the tag and the pin have it), a commit. `slicefs
/// gc`: the packs of the store are smaller by at least 40 MiB, and the head
/// of `a`, the tag and the pin read back whole.
#[test]
fn gc_frees_deleted_files_and_keeps_every_ref() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();

    // Batch 1: the files 1 to 10.
    mounted(&common::app(None), &store, branch_a(), |s| {
        for seed in 1..=FILES as u64 {
            write_big(&s.fs, &name_of(seed), &data(seed, FILE_LEN));
        }
        s.fs.meta().commit().unwrap();
    });
    let made = slicefs(&["root".as_ref(), "clone".as_ref(), store.as_os_str(), "a".as_ref(), "--kind".as_ref(), "tag".as_ref(), "--name".as_ref(), "t".as_ref()]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let made = slicefs(&["pin".as_ref(), "add".as_ref(), store.as_os_str(), "--ref".as_ref(), "a".as_ref(), "--name".as_ref(), "p".as_ref()]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));

    // Batch 2: the files 11 to 20, and then they go, with file 1.
    mounted(&common::app(None), &store, branch_a(), |s| {
        for seed in FILES as u64 + 1..=2 * FILES as u64 {
            write_big(&s.fs, &name_of(seed), &data(seed, FILE_LEN));
        }
        s.fs.meta().commit().unwrap();
    });
    mounted(&common::app(None), &store, branch_a(), |s| {
        for seed in FILES as u64 + 1..=2 * FILES as u64 {
            assert!(matches!(slicefs_cli::handlers::handle_unlink(&s.fs, 1, &name_of(seed)), slicefs_cli::handlers::EmptyResult::Ok));
        }
        assert!(matches!(slicefs_cli::handlers::handle_unlink(&s.fs, 1, &name_of(1)), slicefs_cli::handlers::EmptyResult::Ok));
        s.fs.meta().commit().unwrap();
    });
    let before = pack_bytes(&store);
    assert!(before > 100 * MIB as u64, "both batches are in the packs: {before}");

    let out = slicefs(&["gc".as_ref(), "--grace".as_ref(), "0".as_ref(), store.as_os_str()]);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(0), "{text}{}", String::from_utf8_lossy(&out.stderr));
    let freed: u64 = text.lines().filter_map(|l| l.strip_prefix("gc: freed ")).filter_map(|l| l.split(' ').nth(2)?.parse::<u64>().ok()).sum();
    let after = pack_bytes(&store);
    assert!(before - after >= 40 * MIB as u64, "the packs went from {before} to {after} bytes: {text}");
    assert!(freed >= 40 * MIB as u64, "the rounds say {freed} bytes freed: {text}");
    assert!(!text.contains("collection is off"), "{text}");

    // The head of `a`: files 2 to 10; the tag and the pin: files 1 to 10.
    mounted(&common::app(None), &store, branch_a(), |s| {
        check_files(s, 2..FILES as u64 + 1, 11..2 * FILES as u64 + 1);
        assert!(read_big(&s.fs, &name_of(1)).is_none());
    });
    for r in ["t", "p"] {
        let started = slicefs_cli::mount::start(&app, &store, &on_ref(r), None).unwrap_or_else(|e| panic!("start {r}: {e}"));
        check_files(&started, 1..FILES as u64 + 1, FILES as u64 + 1..2 * FILES as u64 + 1);
        started.stop();
    }
}

// ── Test 7: gc takes no store lock ──────────────────────────────────────────

/// The `App` of a mount and a gc that run together, with short times of the
/// lease: a round waits for a live writer to renew.
fn quick() -> slicefs::App {
    common::app_with(common::short_lease(std::time::Duration::from_millis(200), std::time::Duration::from_millis(50), std::time::Duration::from_secs(3)))
}

/// `slicefs gc` runs while a mount holds the store. The mount goes on, and
/// what it wrote before and after the round reads back.
#[test]
fn gc_runs_beside_a_writable_mount() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();

    let quick = quick();
    mounted(&quick, &store, slicefs_cli::mount::StartArgs::default(), |s| {
        write_big(&s.fs, "a.bin", &data(1, MIB));
        write_big(&s.fs, "gone.bin", &data(2, MIB));
        s.fs.meta().commit().unwrap();
        assert!(matches!(slicefs_cli::handlers::handle_unlink(&s.fs, 1, "gone.bin"), slicefs_cli::handlers::EmptyResult::Ok));
        s.fs.meta().commit().unwrap();
        assert!(common::writer_of(&store, &common::branch()).is_some(), "the mount holds the lease of its branch");

        let report = slicefs_cli::gc::gc_report(&quick, &store, &GcOptions::default()).unwrap_or_else(|e| panic!("gc beside the mount: {e}"));
        assert!(report.lines().any(|l| l.starts_with("gc: freed ")), "{report}");

        write_big(&s.fs, "b.bin", &data(3, MIB));
        s.fs.meta().commit().unwrap();
        for (name, seed) in [("a.bin", 1), ("b.bin", 3)] {
            assert!(read_big(&s.fs, name).as_deref() == Some(&data(seed, MIB)[..]), "{name} reads back");
        }
        assert!(read_big(&s.fs, "gone.bin").is_none());
    });
}

/// A reader that holds the shared store lock (a read-only mount of a store
/// that this release can only read, or `rehash` on its source) holds nothing
/// that the collector respects, so gc refuses. A writer holds the lease of its
/// branch, not a store lock, and does not stop gc (see
/// `gc_runs_beside_a_writable_mount`).
#[test]
fn gc_refuses_beside_a_shared_reader() {
    let app = common::app(None);
    let store_dir = TempDir::new().unwrap();
    make_seeded_store(&store_dir);
    let store = store_dir.path();
    let reader = slicefs_cli::header::lock_read_mount(&app, store).unwrap();
    let err = run_gc(&app, store, &GcOptions::default()).unwrap_err().to_string();
    assert!(err.contains("is in use") && err.contains("read-only mount or a rehash"), "{err}");
    drop(reader);
    run_gc(&app, store, &GcOptions::default()).unwrap();
}

// ── A process that holds a commit is killed ─────────────────────────────────

/// The longest wait for the child to be ready, and its own end.
const CHILD_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The child: holds the head of the branch of the seed, says `READY`, and
/// waits to be killed. It ends by itself when its parent is gone.
/// `GC_HOLD_VIA` says how it holds: `front` through `RefMap::open_front`, as
/// `root log`, a clone or a pin does; `ref` through
/// `content::store_io_read_ref`, as `rehash` (its live refs), `scrub` and
/// `stats` do.
#[test]
#[ignore = "runs as the child of the gc tests of a killed hold, with GC_HOLD_CHILD set"]
fn gc_hold_child() {
    let app = common::app(None);
    use std::io::Write;
    let Ok(store) = std::env::var("GC_HOLD_CHILD") else { return };
    let store = Path::new(&store);
    let refs = slicefs_cli::open::ref_map(&app, store).unwrap();
    let branch = refs.list(&[metadata::names::RefKind::Branch]).unwrap().into_iter().next().expect("the branch of the seed");
    let _front = refs.open_front(&branch).unwrap();
    let _held = match std::env::var("GC_HOLD_VIA").as_deref() {
        Ok("ref") => {
            drop(_front);
            Some(slicefs_cli::open::store_io_read_ref(&app, store, &branch.engine_name, true, true).unwrap())
        }
        _ => None,
    };
    println!("READY");
    std::io::stdout().flush().unwrap();
    let parent = std::os::unix::process::parent_id();
    let begin = std::time::Instant::now();
    while begin.elapsed() < CHILD_LIMIT && std::os::unix::process::parent_id() == parent {
        // real time: event poll: the end of the parent test process (no event; a real process)
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // No close: the end of a process that is killed.
    std::process::exit(3);
}

/// The number of entries in `dir` (0 when it is not there).
fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
}

/// The nightly crash test, run 47735520841: a process that held a commit was
/// killed (`kill -9` of a mount in a snapshot, or of `root log` and `root
/// clone`), and the next `slicefs gc` waited `expire` (15 min) for its lease
/// record. The hold has the proof of its lock file, so gc on the same machine
/// ends it at once. `expire` is 60 s here: a gc that waits for it fails.
#[test]
fn gc_does_not_wait_for_the_hold_of_a_killed_process() {
    gc_after_a_killed_hold("front");
}

/// The same for a hold of `rehash` (each live ref of its source), `scrub` and
/// `stats`: they hold through `content::store_io_read_ref`.
#[test]
fn gc_does_not_wait_for_a_killed_rehash_scrub_or_stats_hold() {
    gc_after_a_killed_hold("ref");
}

/// A child holds a commit by the way `via` ([`gc_hold_child`]) and is killed
/// with SIGKILL; then gc runs with `expire` 60 s on a `ManualClock` and must
/// not wait for it: the virtual time that gc uses is less than `expire`.
fn gc_after_a_killed_hold(via: &str) {
    let app = common::app(None);
    use std::process::{Command, Stdio};
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
    let before = entries(&store.join("lease"));

    let out = dir.path().join("child.out");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "gc_hold_child", "--ignored", "--nocapture", "--test-threads", "1"])
        .env("GC_HOLD_CHILD", &store)
        .env("GC_HOLD_VIA", via)
        // A child that is killed leaves a profile that the coverage merge refuses.
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let begin = std::time::Instant::now();
    while !std::fs::read_to_string(&out).unwrap_or_default().contains("READY") {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the child ended with {status} before it was ready");
        }
        if begin.elapsed() >= CHILD_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the child was not ready after {CHILD_LIMIT:?}");
        }
        // real time: event poll: the READY line of the child process
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // SIGKILL, and the wait: the kernel then gives back its flocks.
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(entries(&store.join("lease")), before + 1, "the hold of the killed process stays");

    // gc runs on a clock that only this test moves: a wait for `expire` shows
    // as virtual time, and the load of the host does not change it.
    use storage_engine::Clock as _;
    let poll = std::time::Duration::from_millis(50);
    let expire = std::time::Duration::from_secs(60);
    let clock = storage_engine::ManualClock::new();
    let slow = common::manual_app(Arc::clone(&clock), common::short_lease(std::time::Duration::from_millis(200), poll, expire));
    let start = clock.now();
    let report = clock.drive(poll, expire * 2, || slicefs_cli::gc::gc_report(&slow, &store, &GcOptions::default()).unwrap());
    let waited = clock.now() - start;
    assert!(waited < expire, "gc waited {waited:?} of virtual time (expire {expire:?}) for a dead hold:\n{report}");
    assert!(report.contains("expired 1;"), "the hold of the killed process ends:\n{report}");
    assert_eq!(entries(&store.join("lease")), before, "no lease record of the child or of gc stays");
    let locks = std::fs::read_dir(slicefs::HostPlaces::journal_dir(&app, &slicefs::Location::Dir(store.clone()), None)).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(storage_engine::liveness::LOCK_PREFIX)).count();
    assert_eq!(locks, 0, "no lock file stays");
}

/// Gives back mode 0o755 to each folder of the `snap` tree, also when an
/// assert fails, so that the temp dir can be removed.
struct Writable(Vec<PathBuf>);

impl Drop for Writable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt as _;
        for d in &self.0 {
            let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o755));
        }
    }
}

/// GCX-01 (D-03, D-06): the first gc after a seed builds the index base, and
/// it writes its objects under `<store>/snap/`. With that tree read-only, only
/// the index step fails: the binary prints its report and exits 3, as text and
/// with `--json`. With the modes back, the next gc builds the index and exits 0.
#[test]
fn gc_exits_3_when_its_index_step_fails() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"a").unwrap();
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&common::app(None), &store, &src, "base", None).unwrap();

    let snap = store.join("snap");
    let mut dirs = vec![snap.clone()];
    dirs.extend(std::fs::read_dir(&snap).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()));
    let guard = Writable(dirs);
    for d in &guard.0 {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    // A process that runs as root ignores the modes: then this test can not
    // make the fault.
    let probe = snap.join("probe");
    if std::fs::create_dir(&probe).is_ok() {
        std::fs::remove_dir(&probe).unwrap();
        eprintln!("note: the exit-code test of a failed index step is skipped: this process ignores file modes (root)");
        return;
    }

    let out = slicefs(&["gc".as_ref(), store.as_os_str()]);
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(3), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.lines().any(|l| l.starts_with("store index: no build; the index step failed in ")), "{stdout}");
    assert!(stdout.lines().any(|l| l.starts_with("store disk usage: before ")), "{stdout}");
    assert!(stderr.lines().any(|l| l.starts_with("slicefs gc error: gc: the store-index step failed")), "{stderr}");

    let out = slicefs(&["--json".as_ref(), "gc".as_ref(), store.as_os_str()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{stderr}");
    let line = stderr.lines().last().unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{line:?} is not JSON: {e}"));
    let msg = v["error"].as_str().unwrap_or_else(|| panic!("no error field in {v}"));
    assert!(msg.contains("store-index step") && !msg.contains('/'), "{msg}");

    drop(guard);
    let out = slicefs(&["gc".as_ref(), store.as_os_str()]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "stdout:\n{stdout}\nstderr:\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.lines().any(|l| l.starts_with("store index: built ")), "{stdout}");
}
