//! The `Collector` service of `App` (#389, D-10): the GC policy that
//! `AppBuilder::collector` sets and `CollectorService::collector` gives back.
//! The default (`EngineCollector`) runs one engine round and frees a garbage
//! pack; `NoCollector` never runs the step and frees nothing.
//!
//! Each test builds its `App` on a `ManualClock`, makes every store through that
//! `App`, and moves time with `drive`. No test sleeps in real time; each one has
//! a real-time watchdog that fails it and does not let it hang.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use slicefs_cli::collector::{collect_with, NoCollector};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers as h;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::CollectorService;
use slicefs_traits::metadata::MetadataStore;
use storage_engine::{Clock, CollectOptions, Collected, ManualClock};
use tempfile::TempDir;

const RENEW: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_millis(50);
const EXPIRE: Duration = Duration::from_secs(3);

/// The step of the clock while a round runs in `drive`.
const STEP: Duration = Duration::from_millis(100);

/// The default `Tuning` with the lease times of this file.
fn short() -> storage_engine::Tuning {
    common::short_lease(RENEW, POLL, EXPIRE)
}

/// The builder of an `App` with the short lease times on the clock `clock`:
/// every store that the `App` opens waits on it.
fn manual_builder(clock: &Arc<ManualClock>) -> slicefs::AppBuilder {
    common::builder(slicefs::Config::default()).tuning(short()).clock(Arc::clone(clock) as Arc<dyn Clock>)
}

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`. A test on a [`ManualClock`] that waits on
/// another thread has one, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}
/// No test waits longer than this for a thing that must happen.
const LIMIT: Duration = Duration::from_secs(60);
const MIB: usize = 1 << 20;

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

fn write_big(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = match h::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        h::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    for (n, piece) in bytes.chunks(MIB).enumerate() {
        assert!(matches!(h::handle_write(fs, fh, (n * MIB) as u64, piece), h::WriteResult::Ok(_)), "write {name}");
    }
    assert!(matches!(h::handle_release(fs, ino, fh), h::EmptyResult::Ok), "release {name}");
}

fn unlink(fs: &SliceFsFilesystem, name: &str) {
    assert!(matches!(h::handle_unlink(fs, 1, name), h::EmptyResult::Ok), "unlink {name}");
}

/// A clean unmount: the final commit, then stop.
fn unmount(started: Started) {
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

/// Mounts `args` through `app`, runs `f`, and unmounts clean.
fn mounted_on<T>(app: &slicefs::App, store: &Path, args: StartArgs, f: impl FnOnce(&Started) -> T) -> T {
    let started = start(app, store, &args, None).unwrap_or_else(|e| panic!("start: {e}"));
    let out = f(&started);
    unmount(started);
    out
}

/// A new store, seeded through `app`.
fn seeded_on(app: &slicefs::App, dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.join("store");
    slicefs_cli::seed::run_seed(app, &store, &src, None).unwrap();
    store
}

/// A store whose branch of this host has `live.bin` and whose pack of `gone.bin`
/// is garbage. Nothing is mounted.
fn with_garbage_on(app: &slicefs::App, dir: &Path) -> PathBuf {
    let store = seeded_on(app, dir);
    mounted_on(app, &store, StartArgs::default(), |s| {
        write_big(&s.fs, "live.bin", &data(1, 2 * MIB));
        write_big(&s.fs, "gone.bin", &data(2, 2 * MIB));
        s.fs.meta().commit().unwrap();
        unlink(&s.fs, "gone.bin");
        s.fs.meta().commit().unwrap();
    });
    store
}

/// The number of pack files of `store`.
fn packs(store: &Path) -> usize {
    common::pack_state(store).len()
}

/// One round of the collector of `app` on `store`, with the stop flag `stop`,
/// while the clock moves.
fn round_of(app: &slicefs::App, clock: &ManualClock, store: &Path, stop: bool) -> storage_engine::Result<Collected> {
    let engine = slicefs_cli::open::collector_store(app, store).unwrap();
    clock.drive(STEP, LIMIT, || collect_with(&*app.collector(), &engine, &CollectOptions::default(), &AtomicBool::new(stop)))
}

/// The collector of an `App` with no `.collector(..)` call runs the engine
/// round and frees the garbage pack; an `App` with `NoCollector` frees nothing.
#[test]
fn the_default_collector_of_app_is_the_engine_round() {
    let _dog = watchdog("the_default_collector_of_app_is_the_engine_round", LIMIT);

    let clock = ManualClock::new();
    let a = manual_builder(&clock).build().unwrap();
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&a, dir.path());
    let before = packs(&store);
    let c = round_of(&a, &clock, &store, false).unwrap();
    assert!(c.packs >= 1, "the default collector frees the garbage pack: {c:?}");
    assert!(packs(&store) < before, "a pack went away: {} of {before}", packs(&store));

    let clock = ManualClock::new();
    let b = manual_builder(&clock).collector(Arc::new(NoCollector)).build().unwrap();
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&b, dir.path());
    let before = packs(&store);
    assert_eq!(round_of(&b, &clock, &store, false).unwrap(), Collected::default());
    assert_eq!(packs(&store), before, "NoCollector frees no pack");
}
