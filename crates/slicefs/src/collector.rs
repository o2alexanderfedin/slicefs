//! The engine collector in SliceFS.
//!
//! The GC policy is the [`Collector`] of `App` ([`crate::AppBuilder::collector`],
//! default [`EngineCollector`]). `slicefs gc` ([`run_rounds`]) and the collector
//! thread of a mount ([`CollectorThread::start_with`]) run each round through
//! it, with [`collect_with`]: they get to the engine only through a
//! [`CollectStep`]. The step is [`storage_engine::collect_until`] with
//! [`metadata::refs::SliceRefs`], so the collector and the writers of the nodes
//! agree on the links of each object.
//! Only the engine deletes objects. It does so by the protocol of
//! `docs/design/storage-many-writers.md` (condemn, doom, grace, lease checks),
//! which is safe beside live writers of this and of other machines. This module
//! takes no lock of SliceFS.
//!
//! One engine round frees what no ref and no lease reaches, copies the live
//! part of a pack that is one fifth dead, and puts small packs together. A
//! copy can make more to free, so [`run_rounds`] goes on until a round does
//! nothing.
//!
//! A mount runs one round every `--gc-interval` seconds in a [`CollectorThread`].
//! The thread holds no lock of SliceFS: it has its own engine store and gets to
//! the engine only through the step of its collector.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use storage_engine::{Collected, CollectOptions, Error, IndexBuild, Result, Store};

use crate::lease::Sink;
use crate::stop::StopSignal;

/// What a round says when another collector runs.
pub const BUSY_NOTE: &str = "gc: another collector runs; this round is skipped";

/// The most rounds that one [`run_rounds`] does when nothing says to stop
/// earlier: a round that frees or copies can make more to do, but a store that
/// keeps changing must not hold the command for ever.
const MOST_ROUNDS: usize = 16;

/// Runs one round of the engine collector with the links of SliceFS.
///
/// It stays for tests and as the round of today: [`EngineCollector`] runs the
/// same round through a [`CollectStep`].
///
/// # Errors
///
/// `CollectorBusy` when another collector runs. After each error the store is
/// whole, and the next call goes on.
pub fn run_collect(store: &Store, opts: &CollectOptions) -> Result<Collected> {
    storage_engine::collect(store, &metadata::refs::SliceRefs, opts)
}

/// The one safe step of the engine that a [`Collector`] gets: one round of
/// [`storage_engine::collect_until`] with the links of SliceFS
/// ([`metadata::refs::SliceRefs`]) and the stop flag of the caller.
///
/// This is the only way of a collector to the engine. Only the engine deletes,
/// by its protocol (condemn, leases, grace; `docs/design/storage-many-writers.md`
/// "Collect"). The step gives no way to delete an object or a pack, and a
/// collector cannot choose other links (#389). Only [`collect_with`] makes a
/// step: code outside this crate cannot make one.
///
/// ```compile_fail,E0451
/// fn make<'a>(store: &'a storage_engine::Store, stop: &'a std::sync::atomic::AtomicBool) -> slicefs::collector::CollectStep<'a> {
///     slicefs::collector::CollectStep { store, stop }
/// }
/// ```
pub struct CollectStep<'a> {
    store: &'a Store,
    stop: &'a AtomicBool,
}

impl CollectStep<'_> {
    /// Runs one engine round with `opts`.
    ///
    /// # Errors
    ///
    /// `Stopped` when the stop flag is set. `CollectorBusy` when another
    /// collector runs. After each error the store is whole.
    pub fn run(&self, opts: &CollectOptions) -> Result<Collected> {
        storage_engine::collect_until(self.store, &metadata::refs::SliceRefs, opts, self.stop)
    }
}

/// The GC policy: it decides whether a round runs the [`CollectStep`], and with
/// which options. Set it with [`crate::AppBuilder::collector`].
///
/// The collector thread of a mount calls it once each `--gc-interval`, and
/// `slicefs gc` calls it once for each round of its loop.
/// The errors keep their meaning: `Error::Stopped` ends the thread of a mount,
/// and `Error::CollectorBusy` is a skipped round.
pub trait Collector: Send + Sync {
    /// One round.
    ///
    /// # Errors
    ///
    /// The errors of [`CollectStep::run`], or an error of the collector.
    fn collect(&self, step: &CollectStep<'_>, opts: &CollectOptions) -> Result<Collected>;
}

/// The default collector: each round runs the step with the options that it
/// gets. This is the behavior of today ([`run_collect`]).
#[derive(Debug, Default, Clone, Copy)]
pub struct EngineCollector;

impl Collector for EngineCollector {
    fn collect(&self, step: &CollectStep<'_>, opts: &CollectOptions) -> Result<Collected> {
        step.run(opts)
    }
}

/// A collector that never runs the step: each round gives an empty
/// [`Collected`]. With it, a mount runs and deletes nothing, and `slicefs gc`
/// ends after its first idle round. The expiry pass and the end of dead leases
/// of `slicefs gc` still run: they change refs and leases, not packs.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoCollector;

impl Collector for NoCollector {
    fn collect(&self, _step: &CollectStep<'_>, _opts: &CollectOptions) -> Result<Collected> {
        Ok(Collected::default())
    }
}

/// Runs one round of `collector` on `store`. This is the only public way to
/// make a [`CollectStep`]; the caller names the collector.
///
/// # Errors
///
/// The errors of the collector (see [`Collector::collect`]).
pub fn collect_with(collector: &dyn Collector, store: &Store, opts: &CollectOptions, stop: &AtomicBool) -> Result<Collected> {
    collector.collect(&CollectStep { store, stop }, opts)
}

/// The result of one round that did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Round {
    /// The round ran to its end.
    Done(Collected),
    /// Another collector runs: this round is skipped.
    Busy,
}

/// One round of `collector` ([`collect_with`], no stop flag), with a busy
/// collector as a result and not as an error.
pub fn round(collector: &dyn Collector, store: &Store, opts: &CollectOptions) -> Result<Round> {
    round_until(collector, store, opts, &AtomicBool::new(false))
}

/// [`round`] with the stop flag `stop`.
fn round_until(collector: &dyn Collector, store: &Store, opts: &CollectOptions, stop: &AtomicBool) -> Result<Round> {
    match collect_with(collector, store, opts, stop) {
        Ok(c) => Ok(Round::Done(c)),
        Err(Error::CollectorBusy) => Ok(Round::Busy),
        Err(e) => Err(e),
    }
}

/// The check of a run of rounds: `Err` when a round must not run (a reader
/// of this machine holds the store lock, [`crate::header::refuse_beside_readers`]).
/// It is called from the thread of a round, too ([`guarded`]).
pub type GuardCheck<'a> = &'a (dyn Fn() -> std::io::Result<()> + Sync);

/// WR-01 of the Phase 60 review: runs `round` with a stop flag that a watcher
/// thread sets when `check` fails while the round runs (it looks each `poll`
/// of `clock`), or when `outer` is stopped. A reader that starts during a
/// round thus stops the round within one `poll`; the store is whole after a
/// stopped round (the engine stops only at safe points). Returns the result
/// of the round and the error of the check that stopped it. The watcher is a
/// tracked loop of the clock, so a test that moves the clock waits for it.
fn guarded<T>(clock: &Arc<dyn storage_engine::Clock>, poll: Duration, check: GuardCheck<'_>, outer: Option<&StopSignal>, round: impl FnOnce(&AtomicBool) -> Result<T>) -> (Result<T>, Option<std::io::Error>) {
    let flag = AtomicBool::new(false);
    let refused: Mutex<Option<std::io::Error>> = Mutex::new(None);
    let end = StopSignal::with_clock(Arc::clone(clock));
    let done = std::thread::scope(|s| {
        let (ready, tracked) = std::sync::mpsc::channel::<()>();
        let (end, flag, refused) = (&end, &flag, &refused);
        let watcher = s.spawn(move || {
            let _track = end.track("gc-guard");
            let _ = ready.send(());
            while !end.wait(poll) {
                if outer.is_some_and(StopSignal::is_stopped) {
                    flag.store(true, Ordering::SeqCst);
                    return;
                }
                if let Err(e) = check() {
                    *refused.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(e);
                    flag.store(true, Ordering::SeqCst);
                    return;
                }
            }
        });
        // The watcher has its track before the round starts.
        let _ = tracked.recv();
        let done = round(flag);
        end.stop();
        let _ = watcher.join();
        done
    });
    (done, refused.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// The line that tells what a round did.
pub fn round_line(c: &Collected) -> String {
    format!(
        "gc: freed {} packs, {} bytes; copied {} bytes; expired {}; names freed {}; damaged {}; missing {}; skipped {}",
        c.packs, c.bytes, c.copied, c.expired, c.tombstones, c.damaged, c.missing, c.skipped
    )
}

/// The payload reads of a round, excluding table, lease and other metadata I/O.
pub fn io_line(c: &Collected) -> String {
    let m = c.mark_io;
    let p = c.copy_io;
    let v = c.verify_io;
    format!(
        "gc I/O: mark {} reads, {} bytes, {} retries, {} read ms / {} phase ms; copy {} reads, {} bytes, {} retries, {} read ms / {} phase ms; verify {} reads, {} bytes, {} retries, {} read ms / {} phase ms; peak reserved {} bytes",
        m.reads, m.bytes, m.retries, m.time.as_millis(), m.phase_time.as_millis(),
        p.reads, p.bytes, p.retries, p.time.as_millis(), p.phase_time.as_millis(),
        v.reads, v.bytes, v.retries, v.time.as_millis(), v.phase_time.as_millis(),
        m.peak.max(p.peak).max(v.peak)
    )
}

/// True when a round changed the store (it freed, copied, ended a dead lease
/// or freed a name), or skipped because a name changed during it (#325). The
/// next round can then find more.
fn worked(c: &Collected) -> bool {
    c.packs > 0 || c.copied > 0 || c.expired > 0 || c.tombstones > 0 || c.skipped > 0
}

/// Adds what a round did with the store index to the sums of a run: a run
/// that built once says so; else the last round says why it built nothing.
/// The damaged index objects are a state: the most that one round counted.
fn add_index(all: &mut Collected, c: &Collected) {
    all.index_shards += c.index_shards;
    all.index_merged += c.index_merged;
    all.index_deleted += c.index_deleted;
    all.index_damaged = all.index_damaged.max(c.index_damaged);
    all.index_keep_full |= c.index_keep_full;
    all.index_uncovered += c.index_uncovered;
    all.index_errors += c.index_errors;
    all.index_lost_runs += c.index_lost_runs;
    if all.index != IndexBuild::Built {
        (all.index, all.index_deltas) = (c.index, c.index_deltas);
    }
}

/// Runs rounds of `collector` until one does nothing, at most [`MOST_ROUNDS`], and then for
/// `stay` more (a round that does nothing waits `Tuning::poll` first). Each
/// round says one line. A busy collector says [`BUSY_NOTE`] and counts as a
/// round that did nothing. The result has the sums; `damaged` and `missing`
/// are those of the last round (they count the state, not the work).
///
/// # Errors
///
/// The first error of a round. The store is whole after it.
pub fn run_rounds(collector: &dyn Collector, store: &Store, opts: &CollectOptions, stay: Duration, say: &mut dyn FnMut(&str)) -> Result<Collected> {
    run_rounds_checked(collector, store, opts, stay, say, &|| Ok(()))
}

/// [`run_rounds`] with `check` before each round and each `Tuning::poll`
/// while a round runs (the readers check of `slicefs gc`: a reader can start
/// while `slicefs gc` runs; WR-01 of the Phase 60 review: also during a
/// round). A check that fails ends the run before that round, or
/// stops the round that runs, with its error.
///
/// # Errors
///
/// The error of `check`, or the first error of a round. The store is whole
/// after it.
pub fn run_rounds_checked(
    collector: &dyn Collector,
    store: &Store,
    opts: &CollectOptions,
    stay: Duration,
    say: &mut dyn FnMut(&str),
    check: GuardCheck<'_>,
) -> Result<Collected> {
    let start = store.clock.now();
    let mut all = Collected::default();
    let mut rounds = 0;
    loop {
        rounds += 1;
        check().map_err(Error::Io)?;
        let (done, refused) = guarded(&store.clock, store.t.poll, check, None, |stop| round_until(collector, store, opts, stop));
        if let Some(e) = refused {
            return Err(Error::Io(e));
        }
        let idle = match done? {
            Round::Busy => {
                say(BUSY_NOTE);
                true
            }
            Round::Done(c) => {
                say(&round_line(&c));
                if c.mark_io.reads + c.copy_io.reads + c.verify_io.reads > 0 {
                    say(&io_line(&c));
                }
                all.packs += c.packs;
                all.bytes += c.bytes;
                all.copied += c.copied;
                all.mark_io.add(c.mark_io);
                all.copy_io.add(c.copy_io);
                all.verify_io.add(c.verify_io);
                all.expired += c.expired;
                all.tombstones += c.tombstones;
                all.skipped += c.skipped;
                (all.damaged, all.missing) = (c.damaged, c.missing);
                add_index(&mut all, &c);
                !worked(&c)
            }
        };
        let within = store.clock.now().saturating_sub(start) < stay;
        match (idle, within) {
            (true, false) => return Ok(all),
            (true, true) => store.clock.sleep(store.t.poll),
            (false, false) if rounds >= MOST_ROUNDS => return Ok(all),
            (false, _) => {}
        }
    }
}

/// The collector thread of a mount: one round every `every`, with the lines of
/// a round that did something, a busy collector, or an error going to `sink`.
/// A busy collector of another process skips the round. Any other error is a
/// line, and the next round goes on: the store is whole after each error. It
/// ends at [`stop`], also in the middle of a round (the flag reaches the
/// engine), so an unmount does not wait for a grace or for a dead writer.
///
/// [`stop`]: CollectorThread::stop
pub struct CollectorThread {
    stop: Arc<StopSignal>,
    handle: Option<JoinHandle<()>>,
}

impl CollectorThread {
    /// Starts the thread. The first round runs after `every`.
    pub fn start(store: Store, every: Duration, opts: CollectOptions, sink: Sink) -> CollectorThread {
        Self::start_beside(store, every, opts, sink, None)
    }

    /// [`start`](Self::start), and with `readers` each round first looks for
    /// a reader of this machine that holds the store lock (a read-only mount
    /// of a store that this release can only read, or `rehash`), as `slicefs
    /// gc` does ([`crate::header::refuse_beside_readers`]): a round does
    /// not run beside one, and the thread says so once. A read-only mount also
    /// has a hold lease (lease records only, never data), which a collector of
    /// any machine respects.
    pub fn start_beside(store: Store, every: Duration, opts: CollectOptions, sink: Sink, readers: Option<ReaderCheck>) -> CollectorThread {
        Self::start_with(Arc::new(EngineCollector), store, every, opts, sink, readers)
    }

    /// [`start_beside`](Self::start_beside), and each round runs through
    /// `collector` ([`collect_with`] with the stop flag of the thread). A
    /// mount gives the collector of its `App`.
    pub fn start_with(collector: Arc<dyn Collector>, store: Store, every: Duration, opts: CollectOptions, sink: Sink, readers: Option<ReaderCheck>) -> CollectorThread {
        // The clock of the store: a test that moves it moves this loop.
        let stop = StopSignal::with_clock(Arc::clone(&store.clock));
        // The thread has its track before the start returns.
        let handle = stop.spawn_loop("collector", move |flag| collect_loop(&*collector, &store, every, &opts, flag, &*sink, readers.as_deref())).expect("the collector thread starts");
        CollectorThread { stop, handle: Some(handle) }
    }

    /// Ends the thread, and waits for it.
    pub fn stop(mut self) {
        self.end();
    }

    fn end(&mut self) {
        self.stop.stop();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for CollectorThread {
    fn drop(&mut self) {
        self.end();
    }
}

/// The check of [`CollectorThread::start_beside`] before each round and each
/// `Tuning::poll` while a round runs: an error when a reader of this machine
/// that holds the store lock runs (for a store,
/// [`crate::header::refuse_beside_readers`]).
pub type ReaderCheck = Box<dyn Fn() -> std::io::Result<()> + Send + Sync>;

fn collect_loop(collector: &dyn Collector, store: &Store, every: Duration, opts: &CollectOptions, stop: &StopSignal, sink: &dyn Fn(&str), readers: Option<&(dyn Fn() -> std::io::Result<()> + Send + Sync)>) {
    // True after a round that a reader stopped, so the note comes once for each stop.
    let mut refused = false;
    while !stop.wait(every) {
        if let Some(readers) = readers {
            match readers() {
                Ok(()) => refused = false,
                Err(e) => {
                    if !refused {
                        sink(&format!("gc: this round is skipped: {e}"));
                    }
                    refused = true;
                    continue;
                }
            }
        }
        // WR-01: the check runs again each `poll` while the round runs; when
        // it fails, the round stops (the store is whole), with the same note.
        let no_check = || Ok(());
        let check: GuardCheck<'_> = match readers {
            Some(r) => r,
            None => &no_check,
        };
        let (done, stopped_by) = guarded(&store.clock, store.t.poll, check, Some(stop), |flag| collect_with(collector, store, opts, flag));
        match done {
            // A round that did nothing says nothing: it comes every few seconds.
            Ok(c) if worked(&c) || c.damaged > 0 || c.missing > 0 => {
                sink(&round_line(&c));
                if c.mark_io.reads + c.copy_io.reads + c.verify_io.reads > 0 {
                    sink(&io_line(&c));
                }
            }
            Ok(_) => {}
            Err(Error::Stopped) if stop.is_stopped() => return,
            Err(Error::Stopped) => {
                if let Some(e) = stopped_by
                    && !refused
                {
                    sink(&format!("gc: this round is skipped: {e}"));
                    refused = true;
                }
            }
            Err(Error::CollectorBusy) => sink(BUSY_NOTE),
            Err(e) => sink(&format!("gc: this round failed, the next one goes on: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A collector that counts its rounds; each round says that it freed a
    /// pack, so a run goes on to the next round.
    #[derive(Default)]
    struct Busy(AtomicUsize);

    impl Collector for Busy {
        fn collect(&self, _step: &CollectStep<'_>, _opts: &CollectOptions) -> Result<Collected> {
            let n = self.0.fetch_add(1, Ordering::SeqCst);
            Ok(if n == 0 { Collected { packs: 1, ..Collected::default() } } else { Collected::default() })
        }
    }

    /// `run_rounds_checked` runs the check before each round; a check
    /// that fails after the first round stops the run before the second,
    /// with its error. `run_rounds` behaves as before (two rounds: one that
    /// worked, one idle).
    #[test]
    fn a_failed_check_stops_the_rounds_before_the_next_one() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"a").unwrap();
        let store_path = dir.path().join("store");
        crate::test_flow::create_seed_clone(&app, &store_path, &src, "base", None).unwrap();
        let store = crate::open::collector_store(&app, &store_path).unwrap();
        let busy = Busy::default();
        let checks = AtomicUsize::new(0);
        let check = || if checks.fetch_add(1, Ordering::SeqCst) == 0 { Ok(()) } else { Err(std::io::Error::other("a reader holds the store lock")) };
        let err = run_rounds_checked(&busy, &store, &CollectOptions::default(), Duration::ZERO, &mut |_| {}, &check).unwrap_err();
        assert!(err.to_string().contains("a reader holds the store lock"), "{err}");
        assert_eq!(busy.0.load(Ordering::SeqCst), 1, "no round after the failed check");
        let busy = Busy::default();
        let all = run_rounds(&busy, &store, &CollectOptions::default(), Duration::ZERO, &mut |_| {}).unwrap();
        assert_eq!((busy.0.load(Ordering::SeqCst), all.packs), (2, 1));
    }

    /// A round that runs until its stop flag is set; at its start a reader
    /// takes the store lock (the check fails from then on).
    struct Long<'a>(&'a std::sync::atomic::AtomicBool);

    impl Collector for Long<'_> {
        fn collect(&self, step: &CollectStep<'_>, _opts: &CollectOptions) -> Result<Collected> {
            self.0.store(true, Ordering::SeqCst);
            loop {
                if step.stop.load(Ordering::SeqCst) {
                    return Err(Error::Stopped);
                }
                step.store.clock.sleep(step.store.t.poll);
            }
        }
    }

    /// WR-01 of the Phase 60 review: a reader that starts while a round of
    /// `slicefs gc` runs stops that round within one poll, with the error
    /// of the check (before, the round went on to its end). On a manual clock.
    #[test]
    fn a_failed_check_stops_the_round_that_runs() {
        let clock = storage_engine::ManualClock::new();
        let app = crate::App::builder(crate::Config::default()).clock(clock.clone()).build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"a").unwrap();
        let store_path = dir.path().join("store");
        crate::test_flow::create_seed_clone(&app, &store_path, &src, "base", None).unwrap();
        let store = crate::open::collector_store(&app, &store_path).unwrap();
        let second = std::sync::atomic::AtomicBool::new(false);
        let check = || if second.load(Ordering::SeqCst) { Err(std::io::Error::other("a reader holds the store lock")) } else { Ok(()) };
        let poll = store.t.poll;
        let before = storage_engine::Clock::now(&*clock);
        let err = clock.drive(poll, Duration::from_secs(60), || run_rounds_checked(&Long(&second), &store, &CollectOptions::default(), Duration::ZERO, &mut |_| {}, &check)).unwrap_err();
        assert!(err.to_string().contains("a reader holds the store lock"), "{err}");
        let used = storage_engine::Clock::now(&*clock) - before;
        assert!(used <= 3 * poll, "the round stopped within about one poll: {used:?}");
    }
}
