//! The engine collector in SliceFS (phase 41, plan 41-21): the collector thread
//! of a mount, a busy collector, a failed remove, a store with SHA-256 and 16 MiB
//! chunks, and the lease of a dead writer.
//!
//! The mounts run in this process with no FUSE (`mount::start`), with short times
//! of the lease: renew 200 ms, poll 50 ms, expire 3 s. Every wait has a limit.

pub mod common;

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use chunk_store::ChunkStore;
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::StoreIo;
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::collector::{self, CollectorThread, BUSY_NOTE};
use slicefs_cli::content;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::gc::{gc_report, GcOptions};
use slicefs_cli::handlers as h;
use slicefs_cli::lease::LeaseSetup;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs::FileSync;
use slicefs_traits::metadata::MetadataStore;
use storage::mem_shared::{MemShared, Switch};
use storage_engine::{Clock, CollectOptions, Error, ManualClock, Reader, Store};
use tempfile::TempDir;

const RENEW: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_millis(50);
const EXPIRE: Duration = Duration::from_secs(3);

/// The default `Tuning` with the lease times of this file.
fn short() -> storage_engine::Tuning {
    common::short_lease(RENEW, POLL, EXPIRE)
}

/// The builder of every `App` of this file: its stores make no sync call
/// (`FileSync::Skip`). The stores are in temporary folders, and no test
/// crashes the system. With full syncs one test made about 180 of them, at
/// about 20 ms each on macOS (#712).
fn no_sync() -> slicefs::AppBuilder {
    common::builder(slicefs::Config::default()).file_sync(FileSync::Skip)
}

/// The `App` of a test with the default times, on the system clock.
fn plain_app() -> slicefs::App {
    no_sync().build().unwrap()
}

/// The `App` of the mounts, the opens and the collectors of this file that
/// use the short lease times.
fn short_app() -> slicefs::App {
    no_sync().tuning(short()).build().unwrap()
}

/// [`short_app`] on the clock `clock`: every store that it opens waits on it.
fn manual_app(clock: &Arc<ManualClock>) -> slicefs::App {
    no_sync().tuning(short()).clock(Arc::clone(clock) as Arc<dyn Clock>).build().unwrap()
}

/// No test waits longer than this for a thing that must happen.
const LIMIT: Duration = Duration::from_secs(60);
const MIB: usize = 1 << 20;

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

    fn with(&self, part: &str) -> usize {
        self.all().iter().filter(|l| l.contains(part)).count()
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

fn name_of(seed: u64) -> String {
    format!("f{seed:02}.bin")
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

/// Mounts `args`, runs `f`, and unmounts clean.
fn mounted<T>(store: &Path, args: StartArgs, f: impl FnOnce(&Started) -> T) -> T {
    mounted_on(&plain_app(), store, args, f)
}

/// [`mounted`] through `app` (an `App` on the clock of the test).
fn mounted_on<T>(app: &slicefs::App, store: &Path, args: StartArgs, f: impl FnOnce(&Started) -> T) -> T {
    let started = start(app, store, &args, None).unwrap_or_else(|e| panic!("start: {e}"));
    let out = f(&started);
    unmount(started);
    out
}

fn pack_bytes(store: &Path) -> u64 {
    common::pack_state(store).iter().map(|(_, n)| n).sum()
}

/// The bytes of the files below `pack/` while a collector may delete them (a
/// file that goes during the walk counts as 0).
fn pack_bytes_now(store: &Path) -> u64 {
    let mut sum = 0;
    let mut todo = vec![store.join("pack")];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => todo.push(e.path()),
                Ok(m) => sum += m.len(),
                Err(_) => {}
            }
        }
    }
    sum
}

fn seeded(dir: &Path) -> PathBuf {
    seeded_on(&plain_app(), dir)
}

/// [`seeded`] through `app` (an `App` on the clock of the test).
fn seeded_on(app: &slicefs::App, dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.join("store");
    slicefs_cli::test_flow::create_seed_clone(app, &store, &src, "base", None).unwrap();
    store
}

/// A store whose branch of this host has `live.bin` and whose pack of `gone.bin`
/// is garbage, made through `app` (an `App` on the clock of the test). Nothing
/// is mounted.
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

// ── The collector thread of a mount ─────────────────────────────────────────

/// `--gc-interval 1`: a mount that writes and deletes files, and the clock
/// moves by the interval between the writes. The collector thread frees the
/// dead packs while the mount runs. After the
/// unmount the files of the head read back and the store holds less than the
/// bytes that were written.
#[test]
fn a_mount_collects_while_it_writes() {
    let _dog = common::watchdog("a_mount_collects_while_it_writes", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = seeded_on(&app, dir.path());
    let lines = Lines::default();
    let args = StartArgs { gc_interval_secs: 1, lease: lines.setup(), ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    // Six passes of writes. After each third pass the clock moves by one
    // `--gc-interval`, so a round runs while the mount writes.
    let mut written = 0usize;
    let n = 6u64;
    for i in 1..=n {
        write_big(&started.fs, &name_of(i), &data(i, 2 * MIB));
        written += 2 * MIB;
        started.fs.meta().commit().unwrap();
        if i > 2 {
            unlink(&started.fs, &name_of(i - 2));
            started.fs.meta().commit().unwrap();
        }
        if i % 3 == 0 {
            clock.advance(Duration::from_secs(1));
        }
    }
    // The writes ended. The rounds go on while the mount runs, and free the dead packs.
    // (The line of a round comes when the round ends, a moment after its deletes.)
    // No round sleeps on the clock at the end, so the stop of the unmount does
    // not wait for the clock.
    let freed_line = || lines.all().iter().any(|l| l.starts_with("gc: freed ") && !l.starts_with("gc: freed 0 packs"));
    clock.advance_until(POLL, LIMIT, || pack_bytes_now(&store) < written as u64 / 2 && freed_line() && clock.sleepers() == 0);
    unmount(started);
    assert_eq!(lines.with("this round failed"), 0, "{:?}", lines.all());

    // The last two files are the head. Read them with a mount that runs no collector.
    mounted(&store, StartArgs::default(), |s| {
        for seed in [n - 1, n] {
            assert!(read_big(&s.fs, &name_of(seed)).as_deref() == Some(&data(seed, 2 * MIB)[..]), "{} reads back", name_of(seed));
        }
        assert!(read_big(&s.fs, &name_of(n - 2)).is_none());
    });
    let now = pack_bytes(&store);
    assert!(now < written as u64, "the packs hold {now} bytes of {written} that were written: {:?}", lines.all());
}

/// The collector thread waits on the clock of its store: on a `ManualClock`
/// a round runs when the test moves the clock by `every` (2 s), not after 2 s
/// of real time. A round can sleep on the clock inside its pass, so the test
/// moves the clock in steps until the line of the round is there.
#[test]
fn a_collector_thread_runs_on_the_manual_clock() {
    let _dog = common::watchdog("a_collector_thread_runs_on_the_manual_clock", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let lines = Lines::default();
    let thread = CollectorThread::start(slicefs_cli::open::collector_store(&app, &store).unwrap(), Duration::from_secs(2), CollectOptions::default(), lines.setup().sink);
    let round = || lines.all().iter().any(|l| l.starts_with("gc: freed ") && !l.starts_with("gc: freed 0 packs"));
    clock.advance(Duration::from_millis(1900));
    assert!(!round(), "no round before `every`: {:?}", lines.all());
    clock.advance_until(Duration::from_millis(100), Duration::from_secs(10), round);
    thread.stop();
    assert_eq!(lines.with("this round failed"), 0, "{:?}", lines.all());
}

/// A mount with no `--gc-interval` runs no collector, and one that only reads
/// runs none either: no round, no line.
#[test]
fn no_gc_interval_and_a_read_only_mount_run_no_collector() {
    let _dog = common::watchdog("no_gc_interval_and_a_read_only_mount_run_no_collector", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let lines = Lines::default();
    let started = start(&app, &store, &StartArgs { lease: lines.setup(), ..StartArgs::default() }, None).unwrap();
    clock.advance(Duration::from_millis(1500));
    unmount(started);
    let before = pack_bytes(&store);
    let made = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(["root", "clone"]).arg(&store).args([&common::branch(), "--kind", "tag", "--name", "t"]).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let args = StartArgs { gc_interval_secs: 1, root: Some("t".into()), lease: lines.setup(), ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    clock.advance(Duration::from_millis(2500));
    started.stop();
    assert_eq!(pack_bytes(&store), before, "nothing was freed");
    assert!(lines.all().iter().all(|l| !l.starts_with("gc:")), "{:?}", lines.all());
}

// ── `slicefs gc` beside a live writer ───────────────────────────────────────

/// #741 (CR-02 of the Phase 60 review): `slicefs gc` beside a mount that
/// writes, with the default lease times (renew 30 s, so the mount renews each
/// 15 s; poll 2 s). Each round waits for the lease of the mount two times:
/// step 2 until it changes, step 7 until it saw the round. With a store that
/// has garbage, the run needs at least two rounds. Before the fix, each wait
/// lasted until the next renewal of the mount (up to 15 s), so the run took
/// 45 to 70 s (also on Linux FUSE). The renew thread of the mount now answers
/// a collector round that runs at each `poll`. The run ends in less than one
/// renew time of the virtual clock.
#[test]
fn gc_beside_a_live_writer_does_not_wait_for_its_renew_time() {
    let _dog = common::watchdog("gc_beside_a_live_writer_does_not_wait_for_its_renew_time", LIMIT);
    let clock = ManualClock::new();
    let app = no_sync().clock(Arc::clone(&clock) as Arc<dyn Clock>).build().unwrap();
    let t = storage_engine::Tuning::default();
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    let before = clock.now();
    let report = clock.drive(t.poll, Duration::from_secs(600), || gc_report(&app, &store, &GcOptions::default())).unwrap_or_else(|e| panic!("gc: {e}"));
    let used = clock.now() - before;
    unmount(started);
    assert!(report.lines().any(|l| l.starts_with("gc: freed ") && !l.starts_with("gc: freed 0 packs")), "the run freed the garbage: {report}");
    let rounds = report.lines().filter(|l| l.starts_with("gc: freed ")).count();
    assert!(rounds >= 2, "a run with garbage has two rounds or more: {report}");
    assert!(used < t.renew_every(), "the run took {used:?} of the clock ({rounds} rounds), not less than the renew time {:?} of the mount: {report}", t.renew_every());
}

// ── A busy collector ────────────────────────────────────────────────────────

/// One collector runs a round with a grace of 3 s. Another one, `slicefs gc`,
/// and the thread of a mount say that a collector runs and skip the round. They
/// end with no error, and the first one frees the garbage.
#[test]
fn a_second_collector_is_skipped_with_a_note() {
    let _dog = common::watchdog("a_second_collector_is_skipped_with_a_note", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let lines = Lines::default();
    // The first collector runs on a thread that the clock tracks, so a move of
    // the clock waits until it is back in a clock wait.
    let (done_tx, done_rx) = mpsc::channel();
    let first = {
        let es = slicefs_cli::open::collector_store(&app, &store).unwrap();
        let signal = slicefs::stop::StopSignal::with_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        signal
            .spawn_loop("first-collector", move |_| {
                let _ = done_tx.send(collector::run_collect(&es, &CollectOptions { grace: Duration::from_secs(3), ..CollectOptions::default() }));
            })
            .unwrap()
    };
    // The first collector sleeps in its grace: it holds the state and beats every `renew`.
    clock.advance_until(POLL, LIMIT, || clock.sleepers() >= 1);

    let report = clock.drive(POLL, LIMIT, || gc_report(&app, &store, &GcOptions::default())).unwrap_or_else(|e| panic!("the second gc ends with no error: {e}"));
    assert!(report.lines().any(|l| l == BUSY_NOTE), "{report}");
    assert!(!report.contains("gc: freed"), "the skipped round freed nothing: {report}");

    let thread = CollectorThread::start(slicefs_cli::open::collector_store(&app, &store).unwrap(), Duration::from_millis(100), CollectOptions::default(), lines.setup().sink);
    clock.advance_until(Duration::from_millis(100), LIMIT, || lines.with(BUSY_NOTE) > 0);
    thread.stop();

    let mut done = None;
    clock.advance_until(POLL, LIMIT, || {
        done = done_rx.try_recv().ok();
        done.is_some()
    });
    first.join().unwrap();
    let done = done.unwrap().unwrap();
    assert!(done.packs >= 1, "the first collector freed the garbage: {done:?}");
}

/// A reader that holds nothing that the collector respects (a read-only mount
/// of a store that this release can only read, or `rehash` on its source) holds
/// the shared store lock. The thread of a mount runs no round beside it, as
/// `slicefs gc` does, and says so once. After the reader ends, a round runs and
/// frees the garbage.
#[test]
fn the_collector_thread_runs_no_round_beside_a_reader_that_holds_nothing() {
    let _dog = common::watchdog("the_collector_thread_runs_no_round_beside_a_reader_that_holds_nothing", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let lines = Lines::default();
    let before = pack_bytes(&store);
    let reader = slicefs_cli::header::lock_read_mount(&app, &store).unwrap();
    let thread = CollectorThread::start_beside(slicefs_cli::open::collector_store(&app, &store).unwrap(), Duration::from_millis(100), CollectOptions::default(), lines.setup().sink, Some(readers(&app, &store)));
    clock.advance_until(Duration::from_millis(100), LIMIT, || lines.with("this round is skipped") > 0);
    clock.advance(Duration::from_millis(600));
    assert_eq!(lines.with("this round is skipped"), 1, "the note comes once: {:?}", lines.all());
    assert_eq!(pack_bytes(&store), before, "no round ran beside the reader");
    drop(reader);
    clock.advance_until(Duration::from_millis(100), LIMIT, || lines.with("gc: freed") > 0);
    thread.stop();
}

/// The reader check of a collector thread of the store `store`, with the
/// services of `app`.
fn readers(app: &slicefs::App, store: &Path) -> collector::ReaderCheck {
    let (app, store) = (app.clone(), store.to_path_buf());
    Box::new(move || slicefs_cli::header::refuse_beside_readers(&app, &store))
}

/// An unmount stops the thread while a round waits for its grace (120 s here):
/// the stop does not wait for the end of the round, and the store is whole, so
/// the next round frees the garbage.
#[test]
fn a_stop_does_not_wait_for_a_round_that_runs() {
    let _dog = common::watchdog("a_stop_does_not_wait_for_a_round_that_runs", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = with_garbage_on(&app, dir.path());
    let lines = Lines::default();
    let opts = CollectOptions { grace: Duration::from_secs(120), ..CollectOptions::default() };
    let thread = CollectorThread::start(slicefs_cli::open::collector_store(&app, &store).unwrap(), Duration::from_millis(50), opts, lines.setup().sink);
    // The round has chosen the garbage and waits for the grace.
    clock.advance_until(Duration::from_millis(50), LIMIT, || clock.sleepers() >= 1);
    // The round looks at the stop between its sleeps on the clock: the stop
    // runs on a helper thread, and the test moves the clock until the round
    // has left its sleep. Then the join of the helper ends (the watchdog
    // bounds it in real time).
    let stopper = std::thread::spawn(move || thread.stop());
    let used = clock.advance_until(POLL, LIMIT, || clock.sleepers() == 0);
    stopper.join().unwrap();
    assert!(used < Duration::from_secs(20), "the stop took {used:?} of the clock");
    assert_eq!(lines.with("this round failed"), 0, "{:?}", lines.all());

    let es = slicefs_cli::open::collector_store(&app, &store).unwrap();
    let done = clock.drive(POLL, LIMIT, || collector::run_collect(&es, &CollectOptions::default())).unwrap();
    assert!(done.packs >= 1, "the next round frees the garbage: {done:?}");
}

// ── A failed remove (ledger row 18) ─────────────────────────────────────────

/// A store in RAM with a branch `b`: `live.bin` and a `gone.bin` that was
/// deleted. The writer is closed, so no lease is left.
struct Rig {
    mem: Arc<MemShared>,
    dir: TempDir,
}

impl Rig {
    fn store(&self, name: &str, opts: &chunk_store::Options) -> Store {
        let es = Store::new(self.mem.clone(), self.mem.clone(), self.dir.path().join(name));
        let mut es = ChunkStore::prepare(es, opts).unwrap();
        let t = short();
        (es.t.renew, es.t.poll, es.t.expire) = (t.renew, t.poll, t.expire);
        es
    }

    fn new() -> Rig {
        let rig = Rig { mem: Arc::new(MemShared::new()), dir: TempDir::new().unwrap() };
        let opts = metadata::refs::options();
        let es = rig.store("scratch", &opts);
        let (writer, log) = common::open_log(&es, "b", &rig.dir.path().join("local"));
        let cs = Arc::new(ChunkStore::on_branch(es, writer, opts).unwrap());
        let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&cs))));
        let mut meta = DictMetadataStore::new(io.clone());
        meta.attach_refs(RefsInit { node_id: [7; 16], head: None, note: Vec::new() });
        meta.set_wal(create_wal(WalConfig::PerOp, Arc::new(log)).unwrap());
        let fs = SliceFsFilesystem::new(meta, io, None);
        write_big(&fs, "live.bin", &data(1, 2 * MIB));
        write_big(&fs, "gone.bin", &data(2, 2 * MIB));
        fs.meta().commit().unwrap();
        unlink(&fs, "gone.bin");
        fs.meta().commit().unwrap();
        fs.meta().shutdown_wal().unwrap();
        fs.content().close().unwrap();
        rig
    }

    /// The bytes of `name` in the head of the branch, read by a new reader.
    fn read(&self, name: &str) -> Option<Vec<u8>> {
        let opts = chunk_store::Options { read_only: true, ..metadata::refs::options() };
        let es = self.store("scratch-read", &opts);
        let reader = Reader::open_branch(&es, "b", false).ok()?;
        let commit = reader.commit().clone();
        let cs = Arc::new(ChunkStore::on_reader(es, reader, opts).ok()?);
        let head = metadata::commit::read_head(&cs, &commit).ok()?;
        let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&cs))));
        let meta = DictMetadataStore::load_from_root(io, &head.root).ok()?;
        let ino = meta.lookup(1, name).ok()?;
        let manifest = meta.get_manifest(ino).ok()?;
        content::get_all(&cs, &manifest[0])
    }
}

/// Ledger row 18 (`set_fail_removes`). Every remove of a pack fails during a
/// round: the round fails, the live file reads back, the switch fired. With the
/// switch off the next round finishes and frees the garbage.
#[test]
fn a_collect_with_a_failed_remove_leaves_the_store_whole() {
    let rig = Rig::new();
    let es = rig.store("scratch-gc", &metadata::refs::options());
    assert!(rig.read("live.bin").as_deref() == Some(&data(1, 2 * MIB)[..]), "the file reads before the round");

    rig.mem.fail_removes(true);
    let e = collector::run_collect(&es, &CollectOptions::default()).expect_err("a failed remove fails the round");
    assert!(matches!(e, Error::Store(_)), "{e}");
    assert!(rig.mem.fired(Switch::FailRemoves) > 0, "the switch fired");
    assert!(rig.read("live.bin").as_deref() == Some(&data(1, 2 * MIB)[..]), "the file reads back after the failed round");

    rig.mem.fail_removes(false);
    let done = collector::run_collect(&es, &CollectOptions::default()).expect("the next round finishes");
    assert!(done.packs >= 1, "the garbage is freed: {done:?}");
    assert_eq!((done.damaged, done.missing), (0, 0));
    assert!(rig.read("live.bin").as_deref() == Some(&data(1, 2 * MIB)[..]), "the file reads back after the round");
    assert!(rig.read("gone.bin").is_none());
}

/// The thread of a mount says a failed round once and goes on: with the
/// switch off the next round frees the garbage.
#[test]
fn the_collector_thread_says_a_failed_round_and_goes_on() {
    let _dog = common::watchdog("the_collector_thread_says_a_failed_round_and_goes_on", LIMIT);
    let clock = ManualClock::new();
    let rig = Rig::new();
    let lines = Lines::default();
    rig.mem.fail_removes(true);
    let mut es = rig.store("scratch-thread", &metadata::refs::options());
    es.clock = Arc::clone(&clock) as Arc<dyn Clock>;
    let thread = CollectorThread::start(es, Duration::from_millis(100), CollectOptions::default(), lines.setup().sink);
    clock.advance_until(Duration::from_millis(100), LIMIT, || lines.with("gc: this round failed, the next one goes on") > 0);
    rig.mem.fail_removes(false);
    clock.advance_until(Duration::from_millis(100), LIMIT, || lines.with("gc: freed ") > 0);
    thread.stop();
    assert!(rig.read("live.bin").as_deref() == Some(&data(1, 2 * MIB)[..]), "the file reads back");
}

// ── SHA-256 and 16 MiB chunks ───────────────────────────────────────────────

/// The same plan test as `gc_frees_deleted_files_and_keeps_every_ref`, on a
/// store with SHA-256 and chunks of 1/4/16 MiB: a file that a tag and a pin
/// keep, and two files in one pack of which one is deleted (the collector
/// copies the live one). The space is freed, every ref reads back, and every
/// object that a ref reaches has a SHA-256 id: the copies too.
#[test]
fn gc_keeps_every_ref_on_a_sha256_store_with_16mib_chunks() {
    let app = plain_app();
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.path().join("store");
    let profile = content::parse_chunk_profile("1024/4096/16384").unwrap();
    slicefs_cli::test_flow::create_seed_clone_with(&app, &store, &src, "base", Some("sha256"), Some(profile)).unwrap();
    let on_a = || StartArgs { branch: Some("a".into()), ..StartArgs::default() };

    mounted(&store, on_a(), |s| {
        write_big(&s.fs, &name_of(1), &data(1, 16 * MIB));
        s.fs.meta().commit().unwrap();
    });
    let cli = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(&args[..2]).arg(&store).args(&args[2..]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    cli(&["root", "clone", "a", "--kind", "tag", "--name", "t"]);
    cli(&["pin", "add", "--ref", "a", "--name", "p"]);
    mounted(&store, on_a(), |s| {
        write_big(&s.fs, &name_of(2), &data(2, 24 * MIB));
        write_big(&s.fs, &name_of(3), &data(3, 24 * MIB));
        s.fs.meta().commit().unwrap();
    });
    mounted(&store, on_a(), |s| {
        unlink(&s.fs, &name_of(2));
        unlink(&s.fs, &name_of(1));
        s.fs.meta().commit().unwrap();
    });
    let before = pack_bytes(&store);

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(["gc", "--grace", "0"]).arg(&store).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(0), "{text}{}", String::from_utf8_lossy(&out.stderr));
    // "gc: freed P packs, B bytes; copied C bytes; ...": the words 2 and 5 of a line without its prefix.
    let sum = |at: usize| -> u64 { text.lines().filter_map(|l| l.strip_prefix("gc: freed ")).filter_map(|l| l.split(' ').nth(at)?.parse::<u64>().ok()).sum() };
    let (freed, copied) = (sum(2), sum(5));
    let after = pack_bytes(&store);
    assert!(before - after >= 20 * MIB as u64, "the packs went from {before} to {after} bytes: {text}");
    // #521: the one-entry packs of the large chunks of the live files stay
    // (they are not merged), so the freed bytes are about those of file 2.
    assert!(freed >= before - after && copied > 0, "freed {freed}, copied {copied}: {text}");

    // The head of `a` has file 3 only; the tag and the pin have file 1.
    mounted(&store, on_a(), |s| {
        assert!(read_big(&s.fs, &name_of(3)).as_deref() == Some(&data(3, 24 * MIB)[..]), "file 3 reads back");
        assert!(read_big(&s.fs, &name_of(1)).is_none() && read_big(&s.fs, &name_of(2)).is_none());
    });
    for r in ["t", "p"] {
        let args = StartArgs { root: Some(r.into()), ..StartArgs::default() };
        let started = start(&app, &store, &args, None).unwrap_or_else(|e| panic!("start {r}: {e}"));
        assert!(read_big(&started.fs, &name_of(1)).as_deref() == Some(&data(1, 16 * MIB)[..]), "file 1 reads back from {r}");
        started.stop();
    }

    // Every object that a ref reaches reads (the engine checks it against its
    // id with the hash of the store) and has a SHA-256 id.
    let es = slicefs_cli::open::collector_store(&app, &store).unwrap();
    let tag = chunk_store::hasher_by_name("sha256").expect("sha256 is known").tag();
    let refs = slicefs_cli::open::ref_map(&app, &store).unwrap().list_all().unwrap();
    assert!(refs.len() >= 3, "the branches and the tag and the pin: {}", refs.len());
    for r in refs {
        let reader = match r.kind {
            metadata::names::RefKind::Branch | metadata::names::RefKind::Temp => Reader::open_branch(&es, &r.engine_name, false),
            _ => Reader::open_tag(&es, &r.engine_name, false),
        }
        .unwrap_or_else(|e| panic!("{}: {e}", r.engine_name));
        let mut count = 0;
        storage_engine::walk(&reader, &metadata::refs::SliceRefs, &mut |id, _, _| {
            assert_eq!(id.tag(), tag, "{}: an object with another hash", r.engine_name);
            count += 1;
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{}: {e}", r.engine_name));
        assert!(count > 3, "{}: {count} objects", r.engine_name);
    }
}

// ── A dead writer ───────────────────────────────────────────────────────────

/// A writer that was killed (no close, no renew) holds the lease of its branch.
/// A round that runs past `expire` ends it. The round waits on the clock of
/// the test, not for `expire` of real time (#712).
#[test]
fn a_dead_writer_lease_is_expired() {
    let _dog = common::watchdog("a_dead_writer_lease_is_expired", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = seeded_on(&app, dir.path());
    let lines = Lines::default();
    let take = storage_engine::OpenOptions { store_id: Some(common::TEST_STORE_ID), ..lines.setup().open_options(false, &short()) };
    let dead = slicefs_cli::open::open_branch(&app, &store, "dead", Some(&dir.path().join("local")), None, true, &take).unwrap();
    // Nothing closes or renews it: this is what a kill leaves.
    std::mem::forget(dead);
    let es = slicefs_cli::open::collector_store(&app, &store).unwrap();
    let held = || es.branch_leased("dead").unwrap();
    assert!(held(), "the lease record is there");

    let begin = clock.now();
    let done = clock.drive(POLL, LIMIT, || collector::run_collect(&es, &CollectOptions::default())).unwrap();
    let used = clock.now().saturating_sub(begin);
    assert_eq!(done.expired, 1, "{done:?}");
    assert!(used >= EXPIRE, "the round waited for the lease to expire: {used:?} of the clock");
    assert!(!held(), "the lease record is gone");
}


// ── Data that only the write log names ──────────────────────────────────────

/// A mount writes and fsyncs a file and never commits it, then crashes (no
/// shutdown): the write log names the data, and no commit does. A `slicefs gc`
/// runs before the next mount. The file reads back after the replay.
#[test]
fn gc_after_a_crash_keeps_what_only_the_write_log_names() {
    let app = short_app();
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let lines = Lines::default();
    let args = StartArgs { lease: lines.setup(), ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    write_big(&started.fs, "logged.bin", &data(7, 3 * MIB));
    let (ino, _) = started.fs.test_lookup(1, "logged.bin").unwrap();
    let fh = match h::handle_open(&started.fs, ino, libc::O_RDWR) {
        h::OpenResult::Ok(fh, ..) => fh,
        _ => panic!("open"),
    };
    assert!(matches!(h::handle_fsync(&started.fs, ino, fh), h::EmptyResult::Ok));
    started.fs.meta().flush_wal().unwrap();
    started.stop();

    let report = gc_report(&app, &store, &GcOptions::default()).unwrap();
    eprintln!("{report}");
    let started = start(&app, &store, &args, None).unwrap();
    assert!(read_big(&started.fs, "logged.bin").as_deref() == Some(&data(7, 3 * MIB)[..]), "the data that the log names is still there after gc");
    unmount(started);
}
