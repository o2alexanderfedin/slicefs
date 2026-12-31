//! The wiring of the collector of `App` (#389, D-06, D-10): `slicefs gc` and
//! the collector thread of a mount run each round through the collector that
//! `AppBuilder::collector` sets. A `Counting` collector given to the `App`
//! sees each round; on the old wiring it saw none, because both paths called
//! the engine round themselves.
//!
//! With `NoCollector` (D-07, D-23) a mount runs for several intervals and
//! deletes no pack, and `slicefs gc` ends after one idle round but still runs
//! the expiry pass. A positive control on the same setup shows that the
//! default collector frees packs there (D-10).
//!
//! Each test builds its `App` on a `ManualClock`, makes every store through that
//! `App`, and moves time with `drive` or `advance`. No test sleeps in real time;
//! each one has a real-time watchdog that fails it and does not let it hang.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use metadata::names::Fresh;
use slicefs_cli::collector::{CollectStep, Collector, EngineCollector, NoCollector};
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
/// every store that the `App` opens waits on it. The stores make no sync call
/// (`FileSync::Skip`): they are in temporary folders, and no test crashes the
/// system. With full syncs one test made about 180 of them, at about 20 ms
/// each on macOS (#712).
fn manual_builder(clock: &Arc<ManualClock>) -> slicefs::AppBuilder {
    common::builder(slicefs::Config::default()).tuning(short()).clock(Arc::clone(clock) as Arc<dyn Clock>).file_sync(slicefs::FileSync::Skip)
}

/// A collector that gives each round to `inner`. `calls` counts a round when
/// it starts, `ended` when it ends. A round can sleep on the clock, and
/// `advance_until` can return while it sleeps; a test that waits on `ended`
/// goes on only when no round is in flight.
struct Counting {
    inner: Arc<dyn Collector>,
    calls: Arc<AtomicUsize>,
    ended: Arc<AtomicUsize>,
}

impl Collector for Counting {
    fn collect(&self, step: &CollectStep<'_>, opts: &CollectOptions) -> storage_engine::Result<Collected> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let out = self.inner.collect(step, opts);
        self.ended.fetch_add(1, Ordering::SeqCst);
        out
    }
}

/// An `App` on `clock` whose collector is a `Counting` around the engine round,
/// and the counter of that collector.
fn counting_app(clock: &Arc<ManualClock>) -> (slicefs::App, Arc<AtomicUsize>) {
    let (app, calls, _) = app_around(clock, Arc::new(EngineCollector));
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

fn read_big(fs: &SliceFsFilesystem, name: &str) -> Vec<u8> {
    let ino = match h::handle_lookup(fs, 1, name) {
        h::EntryResult::Ok(ino, _) => ino,
        _ => panic!("lookup {name}"),
    };
    let mut out = Vec::new();
    loop {
        match h::handle_read(fs, ino, out.len() as u64, MIB as u32) {
            h::DataResult::Ok(block) if block.is_empty() => return out,
            h::DataResult::Ok(block) => out.extend_from_slice(&block),
            h::DataResult::Error(e) => panic!("read {name}: errno {e}"),
        }
    }
}

fn unlink(fs: &SliceFsFilesystem, name: &str) {
    assert!(matches!(h::handle_unlink(fs, 1, name), h::EmptyResult::Ok), "unlink {name}");
}

/// The names of the pack files of `store`. Call it only while no collector
/// round runs.
fn packs(store: &Path) -> Vec<String> {
    common::pack_state(store).into_iter().map(|(name, _)| name).collect()
}

/// The packs of `before` that are not in `after`.
fn gone(before: &[String], after: &[String]) -> Vec<String> {
    before.iter().filter(|p| !after.contains(p)).cloned().collect()
}

/// An `App` on `clock` whose collector is a `Counting` around `inner`, and the
/// two counters of that collector (`calls`, `ended`).
fn app_around(clock: &Arc<ManualClock>, inner: Arc<dyn Collector>) -> (slicefs::App, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let ended = Arc::new(AtomicUsize::new(0));
    let app = manual_builder(clock).collector(Arc::new(Counting { inner, calls: Arc::clone(&calls), ended: Arc::clone(&ended) })).build().unwrap();
    (app, calls, ended)
}

/// The arguments of a mount whose collector thread runs every 2 s and prints
/// to `lines`.
fn every_2s(lines: &Lines) -> StartArgs {
    StartArgs { gc_interval_secs: 2, lease: lines.setup(), ..StartArgs::default() }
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

/// A new store, seeded through `app`. The branch of this host is the only
/// ref: the tag of the seed is deleted after the clone, so the seed commit is
/// live only through the branch, and a later head leaves its packs to the
/// collector.
fn seeded_on(app: &slicefs::App, dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.join("store");
    slicefs_cli::test_flow::create_seed_clone(app, &store, &src, "base", None).unwrap();
    slicefs_cli::roots::delete(app, &store, "base", false, false).unwrap();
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

/// The positive control of the `NoCollector` mount test (D-10): on the same
/// store and the same clock steps, the default collector of the mount frees
/// the garbage pack.
#[test]
fn a_mount_with_the_default_collector_frees_packs() {
    let _dog = common::watchdog("a_mount_with_the_default_collector_frees_packs", LIMIT);
    let clock = ManualClock::new();
    let (app, calls, _) = app_around(&clock, Arc::new(EngineCollector));
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let before = packs(&store);
    let calls_before = calls.load(Ordering::SeqCst);

    let lines = Lines::default();
    let started = start(&app, &store, &every_2s(&lines), None).unwrap_or_else(|e| panic!("start: {e}"));
    let freed = || lines.all().iter().any(|l| l.starts_with("gc: freed ") && !l.starts_with("gc: freed 0 packs"));
    clock.advance_until(Duration::from_millis(100), Duration::from_secs(30), freed);
    // The round is done and the clock stands still: no collector deletes now.
    let after = packs(&store);
    unmount(started);
    assert!(calls.load(Ordering::SeqCst) > calls_before, "the thread asked the collector");
    assert!(after.len() < before.len(), "the default collector frees packs: {} packs before, {} after\n{:?}", before.len(), after.len(), lines.all());
    assert!(lines.all().iter().all(|l| !l.contains("this round failed")), "{:?}", lines.all());
}

/// D-07, D-10: with `NoCollector` a mount runs for several collector intervals
/// (3 rounds of the thread end), a file written through it reads
/// back, and no pack of the store goes. The positive control is
/// `a_mount_with_the_default_collector_frees_packs`.
#[test]
fn a_mount_with_no_collector_deletes_nothing() {
    let _dog = common::watchdog("a_mount_with_no_collector_deletes_nothing", LIMIT);
    let clock = ManualClock::new();
    let (app, _, ended) = app_around(&clock, Arc::new(NoCollector));
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let before = packs(&store);
    let ended_before = ended.load(Ordering::SeqCst);

    let lines = Lines::default();
    let started = start(&app, &store, &every_2s(&lines), None).unwrap_or_else(|e| panic!("start: {e}"));
    clock.advance_until(Duration::from_millis(100), Duration::from_secs(30), || ended.load(Ordering::SeqCst) >= ended_before + 3);
    let bytes = data(3, 2 * MIB);
    write_big(&started.fs, "new.bin", &bytes);
    started.fs.meta().commit().unwrap();
    let read = read_big(&started.fs, "new.bin");
    // The asserts come after the unmount: a failed assert must not leave a
    // mount up. The write adds packs, so the check is by name, not by count.
    unmount(started);
    assert!(read == bytes, "the file reads back through the mount");
    let after = packs(&store);
    assert!(gone(&before, &after).is_empty(), "no pack goes: {:?}\n{:?}", gone(&before, &after), lines.all());
    assert!(after.len() >= before.len(), "the pack count is not lower: {} packs before, {} after", before.len(), after.len());
    assert!(lines.all().iter().all(|l| !l.contains("this round failed")), "{:?}", lines.all());
}

/// D-07, D-23: `slicefs gc` with `NoCollector` ends after one idle round
/// (`gc: freed 0 packs`) and deletes no pack, but its expiry pass still
/// removes an ended pin.
#[test]
fn gc_with_no_collector_ends_after_one_idle_round_and_still_ends_a_pin() {
    let _dog = common::watchdog("gc_with_no_collector_ends_after_one_idle_round_and_still_ends_a_pin", LIMIT);
    let clock = ManualClock::new();
    let (app, calls, _) = app_around(&clock, Arc::new(NoCollector));
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    {
        let map = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
        let host_ref = map.resolve(&common::branch(), |_| true).unwrap();
        // An end time of 10 s after the epoch: the pin has ended.
        map.pin(host_ref.commit_key(), &host_ref, Some("ended"), Some(10), Fresh { ms: 1_000, rand: [1; 10] }).unwrap();
    }
    let before = packs(&store);
    let calls_before = calls.load(Ordering::SeqCst);

    let report = clock.drive(STEP, LIMIT, || gc_report(&app, &store, &GcOptions::default())).unwrap_or_else(|e| panic!("gc: {e}"));
    assert!(report.lines().any(|l| l == "expiry: removed 1 ended ref(s)"), "the expiry pass runs:\n{report}");
    let rounds: Vec<&str> = report.lines().filter(|l| l.starts_with("gc: freed ")).collect();
    assert_eq!(rounds.len(), 1, "one idle round:\n{report}");
    assert!(rounds[0].starts_with("gc: freed 0 packs"), "the round frees nothing:\n{report}");
    assert_eq!(calls.load(Ordering::SeqCst), calls_before + 1, "gc asked the collector once");
    let after = packs(&store);
    assert!(gone(&before, &after).is_empty(), "no pack goes: {:?}\n{report}", gone(&before, &after));
    assert_eq!(after.len(), before.len(), "the pack count is unchanged:\n{report}");
}

/// A collector whose rounds give up on a busy store: the engine error `Busy`,
/// as a flush of the copied objects gives it after the stall limit with no
/// upload end.
struct BusyRounds;

impl Collector for BusyRounds {
    fn collect(&self, _step: &CollectStep<'_>, _opts: &CollectOptions) -> storage_engine::Result<Collected> {
        Err(storage_engine::Error::Busy(Duration::from_secs(60)))
    }
}

/// Owner answer Q2 of Phase 71: `slicefs gc` whose round gives up on a busy
/// store ends with an error that the CLI maps to exit status 75 ("the store
/// is busy, try again"). The round error keeps its engine type through the
/// gc run; before, gc made text of it and exited 1. The text stays the same.
#[test]
fn gc_whose_round_gives_up_on_a_busy_store_exits_75() {
    let _dog = common::watchdog("gc_whose_round_gives_up_on_a_busy_store_exits_75", LIMIT);
    let clock = ManualClock::new();
    let (app, calls, _) = app_around(&clock, Arc::new(BusyRounds));
    let dir = TempDir::new().unwrap();
    let store = seeded_on(&app, dir.path());
    let calls_before = calls.load(Ordering::SeqCst);

    let e = clock.drive(STEP, LIMIT, || gc_report(&app, &store, &GcOptions::default())).unwrap_err();
    assert_eq!(e.to_string(), "gc: all upload slots stayed busy for 60000 ms");
    assert!(slicefs::is_busy_error(&*e), "the busy round lost its type: {e:?}");
    assert_eq!(slicefs_cli::cmd::exit_code(&*e, 1), slicefs_cli::cmd::EX_TEMPFAIL, "{e:?}");
    assert_eq!(calls.load(Ordering::SeqCst), calls_before + 1, "gc stops at the first busy round");
}
