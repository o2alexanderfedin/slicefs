//! The `Collector` service of `App` (#389, D-10): the GC policy that
//! `AppBuilder::collector` sets and `CollectorService::collector` gives back.
//! The default (`EngineCollector`) runs one engine round and frees a garbage
//! pack; `NoCollector` never runs the step and frees nothing.
//!
//! Each test builds its `App` on a `ManualClock`, makes every store through that
//! `App`, and moves time with `drive`. No test sleeps in real time; each one has
//! a real-time watchdog that fails it and does not let it hang.

pub mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use slicefs_cli::collector::{collect_with, run_collect, CollectStep, Collector, EngineCollector, NoCollector};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers as h;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::CollectorService;
use slicefs_traits::metadata::MetadataStore;
use storage_engine::{Clock, CollectOptions, Collected, Error, ManualClock};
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
/// every store that the `App` opens waits on it. The stores make no sync call
/// (`FileSync::Skip`): they are in temporary folders, and no test crashes the
/// system. With full syncs one test made about 180 of them, at about 20 ms
/// each on macOS (#712).
fn manual_builder(clock: &Arc<ManualClock>) -> slicefs::AppBuilder {
    common::builder(slicefs::Config::default()).tuning(short()).clock(Arc::clone(clock) as Arc<dyn Clock>).file_sync(slicefs::FileSync::Skip)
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
    let (ino, fh) = match h::handle_create(fs, 1, name, 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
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

/// The bytes of the file `name` of the root directory (`None`: no such file).
fn read_big(fs: &SliceFsFilesystem, name: &str) -> Option<Vec<u8>> {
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

/// A collector that counts its rounds and gives each one to `inner`: the
/// outcome of a round is the decision of the collector of the `App`.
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

/// The contract of a collector of the crate, through an `App` on its own
/// `ManualClock`: (a) a round is `Ok`, and it frees the garbage pack when
/// `frees`, else it gives an empty result and the packs stay; (b) the live file
/// reads back whole; (c) a round with the stop flag set changes no pack; (d)
/// each round went through the collector of the `App`.
fn contract(name: &'static str, inner: Arc<dyn Collector>, frees: bool) {
    let _dog = watchdog(name, LIMIT);
    let clock = ManualClock::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let app = manual_builder(&clock).collector(Arc::new(Counting { inner, calls: Arc::clone(&calls) })).build().unwrap();
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());

    let before = packs(&store);
    let c = round_of(&app, &clock, &store, false).unwrap_or_else(|e| panic!("{name}: a round fails: {e}"));
    if frees {
        assert!(c.packs >= 1, "{name}: the garbage pack is freed: {c:?}");
        assert!(packs(&store) < before, "{name}: a pack went away");
    } else {
        assert_eq!(c, Collected::default(), "{name}: an empty round");
        assert_eq!(packs(&store), before, "{name}: no pack went away");
    }

    let live = mounted_on(&app, &store, StartArgs::default(), |s| read_big(&s.fs, "live.bin"));
    assert!(live.as_deref() == Some(&data(1, 2 * MIB)[..]), "{name}: live.bin reads back whole");

    let after = common::pack_state(&store);
    match round_of(&app, &clock, &store, true) {
        Ok(_) | Err(Error::Stopped) => {}
        Err(e) => panic!("{name}: a stopped round gives {e}"),
    }
    assert_eq!(common::pack_state(&store), after, "{name}: a stopped round changes no pack");

    assert_eq!(calls.load(Ordering::SeqCst), 2, "{name}: each round went through the collector of the App");
}

/// Each collector of the crate keeps the one contract (D-10).
#[test]
fn every_collector_keeps_the_contract() {
    contract("EngineCollector", Arc::new(EngineCollector), true);
    contract("NoCollector", Arc::new(NoCollector), false);
}

/// The default collector of an `App` frees the same packs as `run_collect`,
/// the round of today (D-07), on two stores made the same way. The freed bytes
/// are not compared: the records keep the times of the files from the wall
/// clock, and two such stores differ by a byte or two before any round.
#[test]
fn the_default_frees_what_run_collect_frees() {
    let _dog = watchdog("the_default_frees_what_run_collect_frees", LIMIT);

    let clock = ManualClock::new();
    let app = manual_builder(&clock).build().unwrap();
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let engine = slicefs_cli::open::collector_store(&app, &store).unwrap();
    let today = clock.drive(STEP, LIMIT, || run_collect(&engine, &CollectOptions::default())).unwrap();

    let clock = ManualClock::new();
    let app = manual_builder(&clock).build().unwrap();
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let now = round_of(&app, &clock, &store, false).unwrap();

    assert!(today.packs >= 1, "the round of today frees the garbage pack: {today:?}");
    assert_eq!(now.packs, today.packs, "the default is the round of today: {now:?} and {today:?}");
}
