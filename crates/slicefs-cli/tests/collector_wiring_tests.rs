//! The wiring of the collector of `App` (#389, D-06, D-10): `slicefs gc` and
//! the collector thread of a mount run each round through the collector that
//! `AppBuilder::collector` sets. A `Counting` collector given to the `App`
//! sees each round; on the old wiring it saw none, because both paths called
//! the engine round themselves.
//!
//! Each test builds its `App` on a `ManualClock`, makes every store through that
//! `App`, and moves time with `drive` or `advance`. No test sleeps in real time;
//! each one has a real-time watchdog that fails it and does not let it hang.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slicefs_cli::collector::{CollectStep, Collector, EngineCollector};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::gc::{gc_report, GcOptions};
use slicefs_cli::handlers as h;
use slicefs_cli::lease::LeaseSetup;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_traits::metadata::MetadataStore;
use storage_engine::{Clock, CollectOptions, Collected, ManualClock};
use tempfile::TempDir;

const RENEW: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_millis(50);
const EXPIRE: Duration = Duration::from_secs(3);

/// The step of the clock while a command runs in `drive`.
const STEP: Duration = Duration::from_millis(100);

/// No test waits longer than this for a thing that must happen.
const LIMIT: Duration = Duration::from_secs(60);
const MIB: usize = 1 << 20;

/// The default `Tuning` with the lease times of this file.
fn short() -> storage_engine::Tuning {
    common::short_lease(RENEW, POLL, EXPIRE)
}

/// The builder of an `App` with the short lease times on the clock `clock`:
/// every store that the `App` opens waits on it.
fn manual_builder(clock: &Arc<ManualClock>) -> slicefs::AppBuilder {
    common::builder(slicefs::Config::default()).tuning(short()).clock(Arc::clone(clock) as Arc<dyn Clock>)
}

/// A collector that counts its rounds and gives each one to `inner`.
struct Counting {
    inner: Arc<dyn Collector>,
    calls: Arc<AtomicUsize>,
}

impl Collector for Counting {
    fn collect(&self, step: &CollectStep<'_>, opts: &CollectOptions) -> storage_engine::Result<Collected> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.collect(step, opts)
    }
}

/// An `App` on `clock` whose collector is a `Counting` around the engine round,
/// and the counter of that collector.
fn counting_app(clock: &Arc<ManualClock>) -> (slicefs::App, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let app = manual_builder(clock).collector(Arc::new(Counting { inner: Arc::new(EngineCollector), calls: Arc::clone(&calls) })).build().unwrap();
    (app, calls)
}

/// The lines that the lease and the collector printed.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<String>>>);

impl Lines {
    fn setup(&self) -> LeaseSetup {
        let list = Arc::clone(&self.0);
        LeaseSetup { print_every: Duration::from_secs(1), sink: Arc::new(move |l| list.lock().unwrap().push(l.to_string())) }
    }

    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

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

/// `slicefs gc` asks the collector of the `App` for each round, and the round
/// of that collector frees the garbage pack.
#[test]
fn gc_uses_the_collector_of_the_app() {
    let _dog = common::watchdog("gc_uses_the_collector_of_the_app", LIMIT);
    let clock = ManualClock::new();
    let (app, calls) = counting_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());

    let report = clock.drive(STEP, LIMIT, || gc_report(&app, &store, &GcOptions::default())).unwrap_or_else(|e| panic!("gc: {e}"));
    assert!(calls.load(Ordering::SeqCst) >= 1, "each round of gc goes through the collector of the App: {} calls\n{report}", calls.load(Ordering::SeqCst));
    assert!(report.lines().any(|l| l.starts_with("gc: freed ") && !l.starts_with("gc: freed 0 packs")), "a round frees the garbage pack:\n{report}");
}

/// The collector thread of a mount (`--gc-interval 2`) asks the collector of
/// the `App` for its round once the clock passes the interval, and not before.
/// The test waits for the line of that round before the unmount, so no round
/// is in flight when the mount stops.
#[test]
fn the_mount_thread_uses_the_collector_of_the_app() {
    let _dog = common::watchdog("the_mount_thread_uses_the_collector_of_the_app", LIMIT);
    let clock = ManualClock::new();
    let (app, calls) = counting_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let before = calls.load(Ordering::SeqCst);

    let lines = Lines::default();
    let started = start(&app, &store, &StartArgs { gc_interval_secs: 2, lease: lines.setup(), ..StartArgs::default() }, None).unwrap_or_else(|e| panic!("start: {e}"));
    clock.advance(Duration::from_millis(1900));
    assert_eq!(calls.load(Ordering::SeqCst), before, "no round before the interval: {:?}", lines.all());
    clock.advance_until(Duration::from_millis(100), Duration::from_secs(10), || calls.load(Ordering::SeqCst) > before);
    let freed = || lines.all().iter().any(|l| l.starts_with("gc: freed ") && !l.starts_with("gc: freed 0 packs"));
    clock.advance_until(Duration::from_millis(100), Duration::from_secs(10), freed);
    unmount(started);
    assert!(lines.all().iter().all(|l| !l.contains("this round failed")), "{:?}", lines.all());
}
