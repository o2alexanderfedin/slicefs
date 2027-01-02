//! The criterion tests of Phase 69 (patient waiters in the mount).
//!
//! Each test here was written first and was red on the phase base (commit
//! `09609318`): there, a wait ended with EIO at a fixed limit (15 s, 60 s or
//! 120 s) while the store still made progress, and a stop did not end a
//! wait. The plan named in the ignore text of a test makes it green and
//! removes the ignore.
//!
//! Every test runs on a `ManualClock`. The default stall limit
//! (`STALL_LIMIT_DEFAULT`, 60 s) is the limit. "Progress" is one pack upload
//! that ended: the rig adds 1 to the progress count of the store
//! (`Store.progress`), as the end of an upload does. Real time is used only
//! as the bound of an event wait (module `rt`).

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use storage_engine::{BusySnapshot, Clock, LoopTrack, ManualClock};
use tempfile::TempDir;

use crate::filesystem::{mark_store_busy_for_test, SliceFsFilesystem};
use crate::handlers::{busy_retrying, handle_write_retrying, EmptyResult, WriteResult};
use crate::pool::{self, Progress};
use crate::request::RequestScope;
use crate::retry::{retry_or_park, RetryPark, PAUSE_MAX, PAUSE_MIN, SLOT_YIELD};

/// The no-progress limit of every wait: the default `mount.stall_limit`.
const LIMIT: Duration = crate::config::STALL_LIMIT_DEFAULT;
/// The time between two progress events of a round test.
const ROUND: Duration = Duration::from_secs(59);
/// The rounds of progress of a round test (5 x 59 s = 295 s, past 120 s).
const ROUNDS: u32 = 5;
/// The step of each drive and advance. It divides 59 s and 60 s.
pub(crate) const STEP: Duration = Duration::from_secs(1);
/// 64 KiB.
const CHUNK: usize = 64 << 10;

/// The real-time bounds of the event waits. A test that fails at one of
/// them fails; it does not hang. (The `cfg(test)` is for
/// `scripts/time-inventory.sh`: it reads a test region from that line.)
#[cfg(test)]
pub(crate) mod rt {
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    /// The bound of a wait for an event that comes at once in a passing run.
    pub(crate) const EVENT: Duration = Duration::from_secs(10);
    /// The bound of a hold in a hook: longer than any test of this file.
    const HOLD: Duration = Duration::from_secs(120);

    /// Yield until `cond` is true; fail the test after `EVENT`.
    pub(crate) fn until(what: &str, mut cond: impl FnMut() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(start.elapsed() < EVENT, "no event: {what}");
            std::thread::yield_now();
        }
    }

    /// True when `cond` is true within `EVENT`; false after it. For a test
    /// whose red on the base comes later, at a clock limit: the caller does
    /// not fail here.
    pub(super) fn seen(mut cond: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while !cond() {
            // real time: event-wait: the bound of a wait for an event; the caller asserts on a later result
            if start.elapsed() >= EVENT {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }

    /// [`until`] with `detail()` in the failure text (read at the failure).
    pub(crate) fn until_with(what: &str, detail: impl Fn() -> String, mut cond: impl FnMut() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(start.elapsed() < EVENT, "no event: {what}: {}", detail());
            std::thread::yield_now();
        }
    }

    /// `f`, and the real time that it took (printed by a test).
    pub(super) fn timed<T>(f: impl FnOnce() -> T) -> (T, Duration) {
        let start = Instant::now();
        let out = f();
        (out, start.elapsed())
    }

    /// The next message of `rx`, or an error after `EVENT`. The caller
    /// asserts on the result.
    pub(crate) fn within<T>(rx: &Receiver<T>) -> Result<T, RecvTimeoutError> {
        // real time: watchdog: the bound of an event wait; the caller asserts on the result
        rx.recv_timeout(EVENT)
    }

    /// Block while `held()` is true (the hold of a pack write of the slow
    /// backend, ended by an event), with the lock of `g` let go in the wait.
    /// Gives the lock back to the caller. After `HOLD` it goes on by itself.
    pub(super) fn wait_while<'a>(g: std::sync::MutexGuard<'a, ()>, cv: &std::sync::Condvar, mut held: impl FnMut() -> bool) -> std::sync::MutexGuard<'a, ()> {
        // real time: watchdog: a held pack write goes on by itself after HOLD, so a test that fails does not hang
        cv.wait_timeout_while(g, HOLD, |_| held()).unwrap().0
    }

    /// Block until `go` has a message (or its sender is gone). After `HOLD`
    /// it goes on by itself.
    pub(super) fn hold(go: &Receiver<()>) {
        // real time: watchdog: the hook goes on by itself after HOLD, so a test that fails does not hang
        let _ = go.recv_timeout(HOLD);
    }
}

/// Bytes from a seed (xorshift), so two writes differ.
pub(crate) fn seeded(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.max(1);
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// A file system on a store in RAM on a manual clock, with a handle on the
/// progress count of the store. (Also the rig of
/// `fuse_callbacks::tests::a_request_ends_at_its_deadline_on_the_mount_clock`.)
///
/// #842: the packs and values are in RAM (`MemShared`), not in a directory.
/// A commit syncs the store before it asks for the gate and again after
/// its cut, and each sync writes the open pack. On a directory store that
/// write is a file, a `rename` and an fsync on the real disk. On a loaded
/// machine one such write took more than the 10 s of `rt::EVENT` (stack
/// samples: `SharedDir::write` in `rename` or `sync_all`), and
/// `g839_the_end_of_a_commit...` failed at that real-time limit, which is
/// only a watchdog. In RAM a commit of the rig does no disk I/O for its
/// packs, so its events come at once.
pub(crate) struct Rig {
    pub(crate) fs: Arc<SliceFsFilesystem>,
    progress: Arc<AtomicU64>,
    pub(crate) manual: Arc<ManualClock>,
    /// The packs and values of the store.
    pub(crate) mem: Arc<storage::mem_shared::MemShared>,
    /// The scratch directory of the store (temporary files).
    dir: TempDir,
}

pub(crate) fn rig() -> Rig {
    rig_with(None)
}

/// `rig` with the step policy `policy` (a test fake), or the default.
pub(crate) fn rig_with(policy: Option<Arc<dyn crate::step_policy::StepPolicy>>) -> Rig {
    rig_tuned(policy, storage_engine::Tuning::default())
}

/// `rig_with` and the store tuning `tuning` (for example `pack_objects: 1`,
/// so each object that is put is written to the packs at once).
pub(crate) fn rig_tuned(policy: Option<Arc<dyn crate::step_policy::StepPolicy>>, tuning: storage_engine::Tuning) -> Rig {
    rig_on_with(|manual, _| manual, policy, tuning)
}

/// [`rig`] whose store has the clock that `clock` makes from the manual
/// clock of the rig and the progress count of the store (a clock of a
/// test that wraps the manual clock).
fn rig_on(clock: impl FnOnce(Arc<ManualClock>, &Arc<AtomicU64>) -> Arc<dyn Clock>) -> Rig {
    rig_on_with(clock, None, storage_engine::Tuning::default())
}

/// [`rig_on`] with the step policy `policy` (a test fake), or the default,
/// and the store tuning `tuning`.
fn rig_on_with(
    clock: impl FnOnce(Arc<ManualClock>, &Arc<AtomicU64>) -> Arc<dyn Clock>,
    policy: Option<Arc<dyn crate::step_policy::StepPolicy>>,
    tuning: storage_engine::Tuning,
) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let manual = ManualClock::new();
    let mem = Arc::new(storage::mem_shared::MemShared::new());
    let mut store = storage_engine::Store::new(mem.clone(), mem.clone(), dir.path().join("scratch"));
    store.clock = clock(Arc::clone(&manual), &store.progress);
    store.t = tuning;
    let progress = Arc::clone(&store.progress);
    let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
    let mut fs = SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None);
    if let Some(p) = policy {
        fs.set_step_policy(p);
    }
    let fs = Arc::new(fs);
    Rig { fs, progress, manual, mem, dir }
}

impl Rig {
    /// One pack upload of the store ended, as an event of a script.
    fn bumper(&self) -> Box<dyn FnOnce() + Send> {
        let p = Arc::clone(&self.progress);
        Box::new(move || {
            p.fetch_add(1, Ordering::Release);
        })
    }

    /// The counters of the file system now.
    pub(crate) fn counters(&self) -> BusySnapshot {
        self.fs.busy_counters().snapshot()
    }
}

/// The events of a test on the clock: a thread that is a tracked loop of the
/// clock sleeps to each time (absolute virtual time) and runs its event. The
/// clock does not pass an event time before the event ran. It returns when
/// the thread has its track.
fn script(rig: &Rig, events: Vec<(Duration, Box<dyn FnOnce() + Send>)>) -> Script {
    script_on(&rig.manual, events)
}

/// `script` on `manual`.
fn script_on(manual: &Arc<ManualClock>, events: Vec<(Duration, Box<dyn FnOnce() + Send>)>) -> Script {
    script_held(manual, events, None)
}

/// `script_on` whose thread, after its track ended and before it ends,
/// blocks until `exit_hold` has a message (a test of `Script::ended`).
fn script_held(manual: &Arc<ManualClock>, events: Vec<(Duration, Box<dyn FnOnce() + Send>)>, exit_hold: Option<Receiver<()>>) -> Script {
    let clock: Arc<dyn Clock> = manual.clone();
    let (ready_tx, ready) = channel();
    let done = Arc::new(AtomicBool::new(false));
    let set = Arc::clone(&done);
    let h = std::thread::Builder::new()
        .name("the script of the test".to_string())
        .spawn(move || {
            // Dropped after `_track` (locals drop in reverse order): the hold
            // is between the end of the track and the end of the thread.
            let _exit_hold = exit_hold.map(BlockOnDrop);
            let _track = clock.track("the script of the test");
            ready_tx.send(()).ok();
            for (at, event) in events {
                let now = clock.now();
                if at > now {
                    clock.sleep(at - now);
                }
                event();
            }
            // Still a tracked loop: the clock cannot move before this store.
            set.store(true, Ordering::SeqCst);
        })
        .unwrap();
    rt::within(&ready).expect("the script has its track on the clock");
    Script { done, h }
}

/// The thread of a script.
struct Script {
    /// Set after the last event, before the track of the thread ends.
    done: Arc<AtomicBool>,
    h: JoinHandle<()>,
}

impl Script {
    /// True when the last event ran, or when the thread ended (also by a
    /// panic). A condition of `advance_until` must not be `is_finished`
    /// alone: after its track ends, the thread still exits in real time,
    /// which the clock does not see, so the clock could run to the limit
    /// before `is_finished` is true.
    fn ended(&self) -> bool {
        self.done.load(Ordering::SeqCst) || self.h.is_finished()
    }

    /// Wait for the exit of the thread (real time, after `ended`); a panic
    /// of the script fails the test.
    fn join(self) {
        rt::until("the script thread ended", || self.h.is_finished());
        self.h.join().expect("the script ended with no panic");
    }
}

/// A value whose drop blocks until its channel has a message (or after
/// `rt::HOLD`). In a script thread it holds that thread after the track of
/// the script ended: the gap that `Script::ended` covers (69-06 deviation
/// 3). A thread-local destructor (the hook that the review proposed) does not
/// do this: `JoinHandle::is_finished` is true before the thread-local
/// destructors run.
struct BlockOnDrop(Receiver<()>);

impl Drop for BlockOnDrop {
    fn drop(&mut self) {
        rt::hold(&self.0);
    }
}

/// Review IN-06: the clock stops at the last event of a script, also when
/// the thread of the script still runs after its track ended (here a hold
/// in its last drop). `advance_until` with `Script::ended` returns at the
/// time of the event, while the thread is still alive. With `is_finished`
/// alone the clock would run to the limit.
#[test]
fn script_end_is_seen_before_the_thread_exits() {
    const EVENT_AT: Duration = Duration::from_secs(5);
    let manual = ManualClock::new();
    let (release, held) = channel::<()>();
    let script = script_held(&manual, vec![(EVENT_AT, Box::new(|| {}))], Some(held));
    let used = manual.advance_until(STEP, LIMIT, || script.ended());
    let alive = !script.h.is_finished();
    release.send(()).ok();
    script.join();
    assert_eq!(used, EVENT_AT, "the clock stopped at the last event");
    assert!(alive, "the script thread was still alive (in its thread-local destructor) when the clock stopped");
}

/// A bump of the progress count at each round: 59 s, 118 s, ... 295 s.
fn rounds(rig: &Rig) -> Vec<(Duration, Box<dyn FnOnce() + Send>)> {
    (1..=ROUNDS).map(|n| (ROUND * n, rig.bumper())).collect()
}

/// `rounds`, for a waiter that sees a bump only at its next turn (within a
/// `TICK` of real time, while the pump of a drive can run ahead to the end
/// of its stall). After each bump the script stays in its pass, so the
/// clock does not move, until the waiter has started its stall again at the
/// bump (`next_deadline` is the bump + `LIMIT`) or has left its wait
/// (`left`). The waiter then sees each bump at its time, and its exit is
/// exact.
fn seen_rounds(rig: &Rig, what: &'static str, left: Arc<dyn Fn() -> bool + Send + Sync>) -> Vec<(Duration, Box<dyn FnOnce() + Send>)> {
    (1..=ROUNDS)
        .map(|n| {
            let at = ROUND * n;
            let (bump, manual, left) = (rig.bumper(), Arc::clone(&rig.manual), Arc::clone(&left));
            let event: Box<dyn FnOnce() + Send> = Box::new(move || {
                bump();
                rt::until(what, || manual.next_deadline() == Some(at + LIMIT) || left());
            });
            (at, event)
        })
        .collect()
}

/// `seen_rounds` for a step waiter.
fn step_rounds(rig: &Rig) -> Vec<(Duration, Box<dyn FnOnce() + Send>)> {
    let fs = Arc::clone(&rig.fs);
    seen_rounds(rig, "the step waiter starts its stall again at the progress", Arc::new(move || fs.test_step_waiters() == 0))
}

/// `rounds`, for a request that waits for park space: it sees a bump only
/// at its next turn (a slice of real time), while the pump of a drive can run
/// ahead (the filler sleeps on the clock, so the clock stops each second).
/// After each bump the script stays in its pass, so the clock does not move,
/// until the waiter has made two more turns (the second one checked after
/// the bump) or has left its wait (it counted its exit, at this round or
/// before). The waiter then sees each bump at its time, and its exit is
/// exact.
fn space_rounds(rig: &Rig, park: &Arc<RetryPark>) -> Vec<(Duration, Box<dyn FnOnce() + Send>)> {
    // The exits before the wait began: a change means that the waiter left.
    let exits = rig.counters().parked_queue_space;
    (1..=ROUNDS)
        .map(|n| {
            let (bump, park, fs) = (rig.bumper(), Arc::clone(park), Arc::clone(&rig.fs));
            let event: Box<dyn FnOnce() + Send> = Box::new(move || {
                let turns = park.space_waits();
                bump();
                rt::until("the request that waits for space checks after the progress", || {
                    park.space_waits() >= turns + 2 || fs.busy_counters().snapshot().parked_queue_space != exits
                });
            });
            (ROUND * n, event)
        })
        .collect()
}

/// The time of the last round.
fn last_round() -> Duration {
    ROUND * ROUNDS
}

/// Move the clock until `h` has run its last event, then wait for its end.
fn finish(rig: &Rig, h: Script) {
    rig.manual.advance_until(STEP, ROUND * (ROUNDS + 1), || h.ended());
    h.join();
}

/// True when `at` is in `[from + LIMIT, from + LIMIT + STEP]`.
fn at_limit(at: Duration, from: Duration) -> bool {
    at >= from + LIMIT && at <= from + LIMIT + STEP
}

/// The end of a hold in the push hook: it lets the holder step go on and
/// waits until the holder has its track on the clock, so the clock does not
/// run ahead of the rest of that step.
struct Release {
    go: Sender<()>,
    tracked: Receiver<()>,
}

impl Release {
    fn run(self) {
        self.go.send(()).ok();
        rt::within(&self.tracked).expect("the holder took its track after the release");
    }
}

/// A file whose holder write is held in the I/O phase of its stream step,
/// and a second handle of the same file for the waiter.
pub(crate) struct Held {
    ino: u64,
    /// The handle of the holder write.
    fh: u64,
    pub(crate) other: u64,
    /// The bytes at 0 (before the hold) and of the holder at `CHUNK`.
    first: Vec<u8>,
    holder: Vec<u8>,
    result: Receiver<Result<u32, i32>>,
    release: Option<Release>,
}

impl Held {
    /// Make the file, write 64 KiB, open a second handle, set the hook and
    /// start the holder write on a thread that the clock does not track (it
    /// blocks on a std channel). It returns when the step is held.
    pub(crate) fn start(rig: &Rig) -> Held {
        Held::start_on(&rig.fs)
    }

    /// `start` on the file system `fs` (a mount).
    fn start_on(fs: &Arc<SliceFsFilesystem>) -> Held {
        let (ino, fh) = fs.test_create(1, "held", 0o644, 0, 0, 0).unwrap();
        let first = seeded(1, CHUNK);
        assert_eq!(fs.test_write(fh, 0, &first), Ok(CHUNK as u32));
        let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        let (parked_tx, parked) = channel::<()>();
        let (go, go_rx) = channel::<()>();
        let (tracked_tx, tracked) = channel::<()>();
        let slot: Arc<Mutex<Option<Box<dyn LoopTrack>>>> = Arc::new(Mutex::new(None));
        let (once, go_rx, hook_slot, clock) = (AtomicBool::new(true), Mutex::new(go_rx), Arc::clone(&slot), fs.clock());
        let (parked_tx, tracked_tx) = (Mutex::new(parked_tx), Mutex::new(tracked_tx));
        fs.test_set_push_hook(Some(Arc::new(move || {
            if once.swap(false, Ordering::SeqCst) {
                parked_tx.lock().unwrap().send(()).ok();
                rt::hold(&go_rx.lock().unwrap());
                // From the release to the send of its result the holder is a
                // tracked loop of the clock.
                *hook_slot.lock().unwrap() = clock.track("the holder of the step");
                tracked_tx.lock().unwrap().send(()).ok();
            }
        })));
        let holder = seeded(2, CHUNK);
        let (result_tx, result) = channel();
        let (fs2, data) = (Arc::clone(fs), holder.clone());
        std::thread::Builder::new()
            .name("the holder of the step".to_string())
            .spawn(move || {
                let r = fs2.test_write(fh, CHUNK as u64, &data);
                result_tx.send(r).ok();
                drop(slot.lock().unwrap().take());
            })
            .unwrap();
        rt::within(&parked).expect("the holder step reached its I/O phase");
        Held { ino, fh, other, first, holder, result, release: Some(Release { go, tracked }) }
    }

    /// The release, for a script.
    fn take_release(&mut self) -> Release {
        self.release.take().expect("one release")
    }

    /// Release the hold now (if no script did) and move the clock until the
    /// holder write ended; its result.
    pub(crate) fn join(&mut self, rig: &Rig) -> Result<u32, i32> {
        self.join_on(&rig.manual, &rig.fs)
    }

    /// `join` on the clock `manual` and the file system `fs` (a mount).
    fn join_on(&mut self, manual: &ManualClock, fs: &SliceFsFilesystem) -> Result<u32, i32> {
        if let Some(r) = self.release.take() {
            r.run();
        }
        let mut got = None;
        manual.advance_until(STEP, 2 * LIMIT, || {
            got = got.take().or_else(|| self.result.try_recv().ok());
            got.is_some()
        });
        fs.test_set_push_hook(None);
        got.unwrap()
    }

    /// The content of the file: the first bytes, the holder bytes, and the
    /// waiter bytes at `2 * CHUNK` when `waiter` is given.
    fn model(&self, waiter: Option<&[u8]>) -> Vec<u8> {
        let mut m = self.first.clone();
        m.extend_from_slice(&self.holder);
        if let Some(w) = waiter {
            m.extend_from_slice(w);
        }
        m
    }
}

// ── WAIT-01: the wait for a step in flight ───────────────────────────────────

/// WAIT-01, criterion 1: the holder of a step waits 40 s for its pack upload
/// (the upload ends at 40 s: a progress event, then the step ends). The
/// waiter on the second handle gets no EIO. On the base it got EIO at 15 s
/// (one slice with no progress of the step).
#[test]
fn w01_a_step_waiter_gets_no_eio_while_the_holder_upload_takes_40_s() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let before = rig.counters();
    let (bump, release) = (rig.bumper(), held.take_release());
    let script = script(&rig, vec![(Duration::from_secs(40), Box::new(move || {
        bump();
        release.run();
    }))]);
    let waiter = seeded(3, CHUNK);
    let fs = Arc::clone(&rig.fs);
    let r = rig.manual.drive(STEP, 2 * LIMIT, || fs.test_write(held.other, 2 * CHUNK as u64, &waiter));
    let at = rig.manual.now();
    let delta = rig.counters();
    let holder = held.join(&rig);
    finish(&rig, script);
    let content = rig.fs.test_read(held.ino, 0, 1 << 20);
    assert_eq!(r, Ok(CHUNK as u32), "the waiter got {r:?} at {at:?}: it must wait while the holder upload takes 40 s");
    assert!(at >= Duration::from_secs(40), "the waiter ended at {at:?}, before the holder step ended at 40 s");
    assert_eq!(holder, Ok(CHUNK as u32), "the holder write");
    assert_eq!(delta, before, "a wait that ends well counts nothing");
    assert!(content.unwrap() == held.model(Some(&waiter)), "both writes read back");
}

/// WAIT-01: a holder with no progress at all. The waiter gets EIO exactly
/// `LIMIT` after its wait began, and counts one `step_wait` (no scope). The
/// holder write is not hurt. On the base: EIO at 15 s.
#[test]
fn w01_a_step_waiter_gets_eio_at_the_stall_limit_with_no_progress() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let before = rig.counters();
    let waiter = seeded(3, CHUNK);
    let fs = Arc::clone(&rig.fs);
    let r = rig.manual.drive(STEP, 3 * LIMIT, || fs.test_write(held.other, 2 * CHUNK as u64, &waiter));
    let at = rig.manual.now();
    let delta = rig.counters();
    let holder = held.join(&rig);
    let content = rig.fs.test_read(held.ino, 0, 1 << 20);
    assert_eq!(r, Err(libc::EIO), "the waiter got {r:?} at {at:?}");
    assert!(at_limit(at, Duration::ZERO), "the waiter got EIO at {at:?}, not at the stall limit {LIMIT:?} (+{STEP:?})");
    assert_eq!(delta, BusySnapshot { step_wait: before.step_wait + 1, ..before }, "one stall exit with no scope counts one step_wait");
    assert_eq!(holder, Ok(CHUNK as u32), "the holder write");
    assert!(content.unwrap() == held.model(None), "the holder data, and not the waiter data");
}

/// WAIT-01: the store makes progress every 59 s for 5 rounds (295 s, past
/// the old 120 s), then none. The waiter waits through all rounds and gets
/// EIO exactly `LIMIT` after the last progress, with one `step_wait`. On
/// the base: EIO at 15 s.
#[test]
fn w01_a_step_waiter_waits_through_five_rounds_of_store_progress() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let before = rig.counters();
    let script = script(&rig, step_rounds(&rig));
    let waiter = seeded(3, CHUNK);
    let fs = Arc::clone(&rig.fs);
    let r = rig.manual.drive(STEP, last_round() + 2 * LIMIT, || fs.test_write(held.other, 2 * CHUNK as u64, &waiter));
    let at = rig.manual.now();
    let delta = rig.counters();
    finish(&rig, script);
    let holder = held.join(&rig);
    assert_eq!(r, Err(libc::EIO), "the waiter got {r:?} at {at:?}");
    assert!(
        at_limit(at, last_round()),
        "the waiter got EIO at {at:?}, not {LIMIT:?} (+{STEP:?}) after the last progress at {:?}",
        last_round()
    );
    assert_eq!(delta, BusySnapshot { step_wait: before.step_wait + 1, ..before }, "one stall exit with no scope counts one step_wait");
    assert_eq!(holder, Ok(CHUNK as u32), "the holder write");
}

/// Review WR-01 (the tick of the pool watchdog): the step waiter of
/// `w01_a_step_waiter_waits_through_five_rounds_of_store_progress` runs as a
/// job of a request pool. Its step token does not move; only the store
/// moves, for 5 rounds of 59 s (295 s, more than `pool::SUBMIT_WAIT`). A live
/// holder can be in this state: with `background_uploads` on (the default),
/// a put of a large object that finds the large slots full waits for an
/// upload end with no limit, and while other writers take the freed slots
/// its token does not move, but each upload that ends is store progress.
/// The waiter ticks the pool once at each round, so the watchdog of the pool
/// (`pool::Watch` with `SUBMIT_WAIT`), read at each round and at the exit,
/// never aborts. A tick only on a move of the step token would give no tick
/// in 355 s, and the watchdog would abort at 200 s. The cost of this rule: a
/// holder that is stuck while the store moves elsewhere is not seen by the
/// watchdog either; its waiter ends `stall_limit` after the last store
/// progress (docs/design/request-handling.md).
#[test]
fn wr01_a_step_waiter_ticks_the_pool_at_each_round_of_store_progress() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let record = Arc::new(Progress::default());
    // The watchdog reads the record at each round, after the waiter saw it.
    let reads = Arc::new(Mutex::new(Vec::new()));
    let events = step_rounds(&rig)
        .into_iter()
        .map(|(at, event)| {
            let (record, reads, clock) = (Arc::clone(&record), Arc::clone(&reads), rig.fs.clock());
            let read: Box<dyn FnOnce() + Send> = Box::new(move || {
                event();
                reads.lock().unwrap().push((clock.now(), record.read()));
            });
            (at, read)
        })
        .collect();
    let script = script(&rig, events);
    let waiter = seeded(3, CHUNK);
    let fs = Arc::clone(&rig.fs);
    let r = rig.manual.drive(STEP, last_round() + 2 * LIMIT, || {
        pool::with_current_progress(&record, || fs.test_write(held.other, 2 * CHUNK as u64, &waiter))
    });
    let at = rig.manual.now();
    let (ticks, _, _) = record.read();
    finish(&rig, script);
    let holder = held.join(&rig);
    let mut reads = reads.lock().unwrap().clone();
    reads.push((at, record.read()));
    let mut watch = pool::Watch::new(0, 0, Duration::ZERO);
    let verdicts: Vec<_> = reads.iter().map(|&(t, (a, b, u))| (t, watch.check(a, b, u, t, pool::SUBMIT_WAIT))).collect();
    assert_eq!(r, Err(libc::EIO), "the waiter got {r:?} at {at:?}");
    assert!(at_limit(at, last_round()), "the waiter got EIO at {at:?}, not {LIMIT:?} after the last progress");
    assert!(
        verdicts.iter().all(|&(_, v)| v == pool::Verdict::Wait),
        "the pool watchdog must not abort while the stall rule keeps the wait: {verdicts:?}"
    );
    assert_eq!(ticks, u64::from(ROUNDS), "one tick of the pool at each round of store progress, with a still step token");
    assert_eq!(holder, Ok(CHUNK as u32), "the holder write");
}

// ── Helpers of the busy retries and the park ─────────────────────────────────

/// An attempt that meets a busy store (EIO with the busy mark).
fn busy_empty() -> EmptyResult {
    mark_store_busy_for_test();
    EmptyResult::Error(libc::EIO)
}

/// `busy_empty` for a write.
fn busy_write() -> WriteResult {
    mark_store_busy_for_test();
    WriteResult::Error(libc::EIO)
}

/// The reply of a parked request (its `done`).
type Done<R> = Box<dyn FnOnce(R) + Send>;

/// The `done` of a parked request: it sends the result and the time of the
/// clock when it ran.
fn reply<R: Send + 'static>(rig: &Rig) -> (Done<R>, Receiver<(R, Duration)>) {
    reply_on(&rig.fs)
}

/// `reply` on the clock of `fs`.
fn reply_on<R: Send + 'static>(fs: &SliceFsFilesystem) -> (Done<R>, Receiver<(R, Duration)>) {
    let (tx, rx) = channel();
    let clock = fs.clock();
    (Box::new(move |r| tx.send((r, clock.now())).unwrap_or(())), rx)
}

/// Move the clock until `rx` has a message; the message.
fn await_reply<T>(rig: &Rig, rx: &Receiver<T>, limit: Duration) -> T {
    await_on(&rig.manual, rx, limit)
}

/// `await_reply` on the clock `manual`.
fn await_on<T>(manual: &ManualClock, rx: &Receiver<T>, limit: Duration) -> T {
    let mut got = None;
    manual.advance_until(STEP, limit, || {
        got = got.take().or_else(|| rx.try_recv().ok());
        got.is_some()
    });
    got.unwrap()
}

/// A park on the clock of `rig` with a byte bound of `max_bytes`.
fn small_park(rig: &Rig, max_bytes: usize) -> RetryPark {
    small_park_on(&rig.fs, max_bytes)
}

/// `small_park` on the clock of `fs`.
fn small_park_on(fs: &SliceFsFilesystem, max_bytes: usize) -> RetryPark {
    RetryPark::with_limits(Arc::new(Progress::default()), fs.clock(), PAUSE_MIN, PAUSE_MAX, max_bytes, fs.busy_counters()).unwrap()
}

/// A parked request of 1024 bytes (inode 1, no scope) whose retry attempt
/// stays in flight until `filler.end` is set: the park then holds its bytes
/// and the request cannot give up. It returns when that attempt runs.
struct Filler {
    end: Arc<AtomicBool>,
    reply: Receiver<(EmptyResult, Duration)>,
}

impl Filler {
    fn start(rig: &Rig, park: &RetryPark) -> Filler {
        Filler::start_on(&rig.fs, &rig.manual, park)
    }

    /// `start` on the file system `fs` (a mount) and the clock `manual`.
    fn start_on(fs: &Arc<SliceFsFilesystem>, manual: &ManualClock, park: &RetryPark) -> Filler {
        let (end, running) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (e, r, clock) = (Arc::clone(&end), Arc::clone(&running), fs.clock());
        let (done, reply) = reply_on(fs);
        retry_or_park(fs, park, "write", 1, 1024, busy_empty, move || {
            Box::new(move || {
                r.store(true, Ordering::SeqCst);
                while !e.load(Ordering::SeqCst) {
                    clock.sleep(STEP);
                }
                EmptyResult::Ok
            })
        }, done);
        // The first retry is due `PAUSE_MIN` after the park.
        manual.advance_until(PAUSE_MIN, LIMIT, || running.load(Ordering::SeqCst));
        Filler { end, reply }
    }

    /// End the attempt in flight; its result.
    fn finish(self, rig: &Rig) -> EmptyResult {
        self.finish_on(&rig.manual)
    }

    /// `finish` on the clock `manual`.
    fn finish_on(self, manual: &ManualClock) -> EmptyResult {
        self.end.store(true, Ordering::SeqCst);
        await_on(manual, &self.reply, LIMIT).0
    }
}

/// Run the items of the park to their end (the clock moves only while one
/// is in the park), then close it. The close waits for the retry thread in
/// slices of the clock with a far deadline; a pump of the clock would run
/// ahead of that real-time event, so the clock does not move in the close.
fn drain(rig: &Rig, park: &RetryPark) {
    drain_on(&rig.manual, park);
}

/// `drain` on the clock `manual`.
fn drain_on(manual: &ManualClock, park: &RetryPark) {
    manual.advance_until(STEP, 2 * LIMIT, || park.is_empty());
    assert_eq!(park.close_and_drain(LIMIT), Ok(()), "the park drained");
}

/// The end of a thread that the clock does not track and that waits on the
/// clock (a sleep): one step wakes it, then it ends with no clock wait.
fn end_thread(rig: &Rig, h: &JoinHandle<()>) {
    rig.manual.advance(STEP);
    rt::until("the thread ended", || h.is_finished());
}

// ── WAIT-02: the request deadline, the gate, the park ───────────────────────

/// WAIT-02, criterion 2: `w01_a_step_waiter_waits_through_five_rounds_of_store_progress`
/// inside a request scope of `LIMIT` (the request length of Planning
/// decision 2). The deadline slides while the store makes progress; at the
/// end the deadline and the stall limit are at the same time, and the
/// deadline wins: one `request_deadline`, no `step_wait`. On the base: EIO
/// at 15 s.
#[test]
fn w02_a_step_waiter_in_a_request_waits_through_five_rounds() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let before = rig.counters();
    let script = script(&rig, step_rounds(&rig));
    let waiter = seeded(3, CHUNK);
    let fs = Arc::clone(&rig.fs);
    let r = rig.manual.drive(STEP, last_round() + 2 * LIMIT, || {
        let _scope = RequestScope::enter(fs.clock(), LIMIT);
        fs.test_write(held.other, 2 * CHUNK as u64, &waiter)
    });
    let at = rig.manual.now();
    let delta = rig.counters();
    finish(&rig, script);
    let holder = held.join(&rig);
    assert_eq!(r, Err(libc::EIO), "the waiter got {r:?} at {at:?}");
    assert!(
        at_limit(at, last_round()),
        "the waiter got EIO at {at:?}, not {LIMIT:?} (+{STEP:?}) after the last progress at {:?}",
        last_round()
    );
    assert_eq!(
        delta,
        BusySnapshot { request_deadline: before.request_deadline + 1, ..before },
        "in a scope the deadline wins the tie: one request_deadline, no step_wait"
    );
    assert_eq!(holder, Ok(CHUNK as u32), "the holder write");
}

/// The time of the store progress of the CR-01 test, and the time at which
/// its request begins to wait (no wait of the request runs before it).
const QUIET_BUMP: Duration = Duration::from_secs(50);
const FIRST_WAIT: Duration = Duration::from_secs(55);

/// WAIT-02, review CR-01: store progress that comes while no wait of the
/// request runs (here before its first wait) moves the deadline too. The
/// request enters its scope as a FUSE job does (`request_scope`) at 0 s; the
/// store makes progress at 50 s; the request starts to wait for a held step
/// at 55 s, and the store makes no more progress. The request gets EIO
/// exactly `LIMIT` after its wait began (115 s), at the deadline that the
/// progress moved: one `request_deadline`. Before the fix the deadline did
/// not see the progress, and the request got EIO at 60 s, 10 s after the
/// last store progress.
#[test]
fn w02_store_progress_before_the_first_wait_of_a_request_moves_its_deadline() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let before = rig.counters();
    let script = script(&rig, vec![(QUIET_BUMP, rig.bumper())]);
    let waiter = seeded(3, CHUNK);
    let fs = Arc::clone(&rig.fs);
    let r = rig.manual.drive(STEP, FIRST_WAIT + 2 * LIMIT, || {
        let _scope = crate::fuse_callbacks::request_scope(&fs);
        // The request works with no wait until 55 s (the progress at 50 s
        // comes in this time).
        fs.clock().sleep(FIRST_WAIT);
        fs.test_write(held.other, 2 * CHUNK as u64, &waiter)
    });
    let at = rig.manual.now();
    let delta = rig.counters();
    finish(&rig, script);
    let holder = held.join(&rig);
    assert_eq!(r, Err(libc::EIO), "the waiter got {r:?} at {at:?}");
    assert!(
        at_limit(at, FIRST_WAIT),
        "the waiter got EIO at {at:?}, not {LIMIT:?} (+{STEP:?}) after its wait began at {FIRST_WAIT:?}: the store progress at {QUIET_BUMP:?} must move the deadline"
    );
    assert_eq!(
        delta,
        BusySnapshot { request_deadline: before.request_deadline + 1, ..before },
        "the deadline and the stall end together, and the deadline wins: one request_deadline"
    );
    assert_eq!(holder, Ok(CHUNK as u32), "the holder write");
}

/// One real pack upload of the store, as an event of a script: a put of
/// 64 KiB and a sync, which seals the open pack and uploads it. The event
/// ends when the progress count of the store has moved.
fn real_upload(rig: &Rig, seed: u64) -> Box<dyn FnOnce() + Send> {
    let content = Arc::clone(rig.fs.content());
    Box::new(move || {
        let before = content.progress();
        content.put(&seeded(seed, CHUNK)).expect("the put of a real upload");
        content.sync().expect("the sync of a real upload");
        rt::until("the real upload ended", || content.progress() != before);
    })
}

/// The real uploads of the integration tests of WAIT-02.
const UPLOADS: [u64; 2] = [50, 100];
/// The holder (of the step or of the gate) lets go at this time.
const LET_GO: Duration = Duration::from_secs(130);

/// WAIT-02, integration: a step waiter inside a request scope of `LIMIT`,
/// on a directory store. Real pack uploads end at 50 s and 100 s (past the
/// first 60 s of the request); the holder step ends at 130 s. The request
/// gets no EIO, and both writes read back. On the base the fixed deadline of
/// the scope ends the wait at 60 s.
#[test]
fn i02_a_step_waiter_in_a_request_waits_while_real_uploads_end() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let release = held.take_release();
    let mut events: Vec<(Duration, Box<dyn FnOnce() + Send>)> =
        UPLOADS.iter().map(|&t| (Duration::from_secs(t), real_upload(&rig, 100 + t))).collect();
    events.push((LET_GO, Box::new(move || release.run())));
    let script = script(&rig, events);
    let waiter = seeded(3, CHUNK);
    let fs = Arc::clone(&rig.fs);
    let r = rig.manual.drive(STEP, LET_GO + 2 * LIMIT, || {
        let _scope = RequestScope::enter(fs.clock(), LIMIT);
        fs.test_write(held.other, 2 * CHUNK as u64, &waiter)
    });
    let at = rig.manual.now();
    finish(&rig, script);
    let holder = held.join(&rig);
    let content = rig.fs.test_read(held.ino, 0, 1 << 20);
    assert_eq!(r, Ok(CHUNK as u32), "the waiter got {r:?} at {at:?}: it must wait while real uploads end");
    assert!(at >= LET_GO, "the waiter ended at {at:?}, before the holder let go at {LET_GO:?}");
    assert_eq!(holder, Ok(CHUNK as u32), "the holder write");
    assert!(content.unwrap() == held.model(Some(&waiter)), "both writes read back");
}

/// The commit gate held exclusive by a thread that the clock does not track
/// (it blocks on a std channel) until `go` has a message.
fn hold_gate(rig: &Rig) -> (Sender<()>, JoinHandle<()>) {
    hold_gate_on(&rig.fs)
}

/// [`hold_gate`] on the file system `fs` (a mount).
fn hold_gate_on(fs: &Arc<SliceFsFilesystem>) -> (Sender<()>, JoinHandle<()>) {
    let (held_tx, held_rx) = channel::<()>();
    let (go, go_rx) = channel::<()>();
    let fs = Arc::clone(fs);
    let holder = std::thread::spawn(move || {
        let _x = fs.gate_exclusive();
        held_tx.send(()).ok();
        rt::hold(&go_rx);
    });
    rt::within(&held_rx).expect("the gate is held exclusive");
    (go, holder)
}

/// WAIT-02, integration: a request (a scope of `LIMIT`) waits for the commit
/// gate behind an exclusive holder, on a directory store. Real pack uploads
/// end at 50 s and 100 s; the holder lets go at 130 s. The wait gets no EIO
/// and gets the gate at 130 s: the end of the hold wakes it (#839). The
/// event of the script stays in its pass until the holder thread (which the
/// clock does not track) has let go, so the clock does not move before the
/// gate is free. On the base the wait ends at the fixed deadline of the
/// scope, 60 s.
#[test]
fn i02_the_gate_wait_waits_while_real_uploads_end() {
    let rig = rig();
    let (go, holder) = hold_gate(&rig);
    let mut events: Vec<(Duration, Box<dyn FnOnce() + Send>)> =
        UPLOADS.iter().map(|&t| (Duration::from_secs(t), real_upload(&rig, 200 + t))).collect();
    events.push((LET_GO, Box::new(move || {
        go.send(()).ok();
        rt::until("the holder of the gate let go", || holder.is_finished());
        holder.join().expect("the holder of the gate ended");
    })));
    let script = script(&rig, events);
    let fs = Arc::clone(&rig.fs);
    let r = rig.manual.drive(STEP, LET_GO + 2 * LIMIT, || {
        let _scope = RequestScope::enter(fs.clock(), LIMIT);
        fs.gate_shared_bounded().map(|_| ())
    });
    let at = rig.manual.now();
    finish(&rig, script);
    assert_eq!(r, Ok(()), "the gate wait got {r:?} at {at:?}: it must wait while real uploads end");
    assert_eq!(at, LET_GO, "the gate wait ended at {at:?}, not when the holder let go at {LET_GO:?}");
}

/// WAIT-02, criterion 2: a request waits for the commit gate, which another
/// thread holds exclusive. While the store makes progress (5 rounds of
/// 59 s) the wait goes on; it ends with EIO `LIMIT` after the last progress
/// and counts one `gate_deadline`. On the base: EIO at the fixed request
/// deadline (60 s from the start). The waiter sees a progress event at its
/// next turn (`seen_rounds`). It prints the real time of the wait (research
/// assumption A8; #839: a poll of 1-10 ms made this more than 120 s under a
/// high machine load).
#[test]
fn w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last() {
    let rig = rig();
    let before = rig.counters();
    // The holder of the gate is not tracked: it blocks on a std channel.
    let (held_tx, held_rx) = channel::<()>();
    let (go, go_rx) = channel::<()>();
    let fs = Arc::clone(&rig.fs);
    let holder = std::thread::spawn(move || {
        let _x = fs.gate_exclusive();
        held_tx.send(()).ok();
        rt::hold(&go_rx);
    });
    rt::within(&held_rx).expect("the gate is held exclusive");
    let gone = Arc::new(AtomicBool::new(false));
    let left = Arc::clone(&gone);
    let script = script(&rig, seen_rounds(&rig, "the gate waiter starts its stall again at the progress", Arc::new(move || left.load(Ordering::SeqCst))));
    let fs = Arc::clone(&rig.fs);
    let (r, wall) = rt::timed(|| {
        rig.manual.drive(STEP, last_round() + 2 * LIMIT, || {
            let _scope = RequestScope::enter(fs.clock(), LIMIT);
            let r = fs.gate_shared_bounded().map(|_| ());
            gone.store(true, Ordering::SeqCst);
            r
        })
    });
    let at = rig.manual.now();
    let delta = rig.counters();
    eprintln!("the gate wait took {wall:?} of real time for {at:?} of the clock");
    finish(&rig, script);
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    let free = rig.fs.gate_shared_bounded().map(|_| ());
    assert_eq!(r, Err(libc::EIO), "the gate wait got {r:?} at {at:?}");
    assert!(
        at_limit(at, last_round()),
        "the gate wait got EIO at {at:?}, not {LIMIT:?} (+{STEP:?}) after the last progress at {:?}",
        last_round()
    );
    assert_eq!(delta, BusySnapshot { gate_deadline: before.gate_deadline + 1, ..before }, "one gate_deadline, no other count");
    assert_eq!(free, Ok(()), "no scope, the gate is free");
}

// ── #839: the gate wait sleeps until an event ────────────────────────────────

/// The most clock stops of one gate wait for each event that it waits for
/// (`g839_the_gate_wait_costs_a_few_clock_stops_for_each_event`).
const STOPS_PER_EVENT: u64 = 4;

/// #839: one gate wait of a request costs a few clock stops for each event
/// that it waits for, not one stop for each pause. The gate is held
/// exclusive the whole time. The store makes progress 5 times (each 59 s),
/// and the wait ends with EIO `LIMIT` after the last progress it saw. The
/// clock moves in steps of `LIMIT`, so the steps of the test add only about
/// 6 stops. The events: 5 progress events and the end of the wait. The
/// script does not hold the clock after a progress event, so the waiter can
/// see an event as late as the next stop of the clock: the end is between
/// 355 s and 355 s + `LIMIT`. (`w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last`
/// checks the exact time.) On the base the wait paused 1-10 ms on the clock
/// between two asks for the gate, and each pause was one stop: about 35,500
/// stops, which took more than 120 s of real time under a machine load of
/// 50 on 32 CPUs.
#[test]
fn g839_the_gate_wait_costs_a_few_clock_stops_for_each_event() {
    let rig = rig();
    let before = rig.counters();
    let (go, holder) = hold_gate(&rig);
    let script = script(&rig, rounds(&rig));
    let fs = Arc::clone(&rig.fs);
    let first = rig.manual.stops();
    let (r, at) = rig.manual.drive(LIMIT, last_round() + 2 * LIMIT, || {
        let _scope = RequestScope::enter(fs.clock(), LIMIT);
        let r = fs.gate_shared_bounded().map(|_| ());
        (r, fs.clock().now())
    });
    let stops = rig.manual.stops() - first;
    let delta = rig.counters();
    finish(&rig, script);
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    let events = u64::from(ROUNDS) + 1;
    eprintln!("the gate wait cost {stops} clock stops for {events} events and ended at {at:?}");
    assert!(
        stops <= STOPS_PER_EVENT * events,
        "the gate wait cost {stops} clock stops for {events} events (it ended at {at:?}): it must sleep until an event, not pause"
    );
    assert_eq!(r, Err(libc::EIO), "the gate wait got {r:?} at {at:?}");
    assert!(
        at >= last_round() + LIMIT && at <= last_round() + 2 * LIMIT,
        "the gate wait got EIO at {at:?}, not {LIMIT:?} (to the next stop) after the last progress at {:?}",
        last_round()
    );
    assert_eq!(delta, BusySnapshot { gate_deadline: before.gate_deadline + 1, ..before }, "one gate_deadline, no other count");
}

/// A request (a scope of `LIMIT`) that waits for the commit gate on its own
/// thread, which the clock does not track. It sends the result of the wait.
fn gate_waiter(rig: &Rig) -> (Receiver<Result<(), i32>>, JoinHandle<()>) {
    let (tx, rx) = channel();
    let fs = Arc::clone(&rig.fs);
    let waiter = std::thread::spawn(move || {
        let _scope = RequestScope::enter(fs.clock(), LIMIT);
        tx.send(fs.gate_shared_bounded().map(|_| ())).ok();
    });
    // The waiter waits on the clock: its deadline is on it.
    rt::until("the gate waiter waits on the clock", || rig.manual.next_deadline().is_some());
    (rx, waiter)
}

/// #839: the end of an exclusive hold wakes a request that waits for the
/// gate. It gets the gate at once, with no move of the clock, and nothing
/// counts. On the base the wait paused on the clock between two asks, so it
/// saw the free gate only after the clock moved.
#[test]
fn g839_the_end_of_an_exclusive_hold_wakes_the_gate_wait_with_no_clock_move() {
    let rig = rig();
    let before = rig.counters();
    let (go, holder) = hold_gate(&rig);
    let (rx, waiter) = gate_waiter(&rig);
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    let r = rt::within(&rx);
    assert_eq!(r, Ok(Ok(())), "the gate wait must end when the holder lets go, with no move of the clock");
    assert_eq!(rig.manual.now(), Duration::ZERO, "the clock did not move");
    assert_eq!(rig.counters(), before, "a wait that gets the gate counts nothing");
    rt::until("the waiter ended", || waiter.is_finished());
    waiter.join().expect("the waiter ended with no panic");
}

/// #839, the lesson of `RetryPark::space_freed` (69-05): the end of an
/// exclusive hold tells a clock that a test moves that its waiter runs,
/// before the waiter wakes. Right after the drop of the guard, on the thread
/// of the holder, the deadline of the waiter is not on the clock any more:
/// else the clock could move on to that deadline before the woken waiter
/// asks for the gate.
#[test]
fn g839_the_end_of_an_exclusive_hold_tells_the_clock_that_its_waiter_runs() {
    let rig = rig();
    let held = rig.fs.gate_exclusive();
    let (rx, waiter) = gate_waiter(&rig);
    assert_eq!(rig.manual.next_deadline(), Some(LIMIT), "the waiter sleeps until its stall limit");
    drop(held);
    let next = rig.manual.next_deadline();
    let r = rt::within(&rx);
    assert_eq!(next, None, "at the end of the hold the clock must know that the waiter runs");
    assert_eq!(r, Ok(Ok(())), "the waiter gets the gate");
    rt::until("the waiter ended", || waiter.is_finished());
    waiter.join().expect("the waiter ended with no panic");
}

/// The files below `dir`, but not below `dir/skip` (a test of the rig).
fn files_outside(dir: &std::path::Path, skip: Option<&str>) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                if skip.is_none_or(|k| p != dir.join(k)) {
                    todo.push(p);
                }
            } else {
                out.push(p);
            }
        }
    }
    out
}

/// #842: the rig keeps the packs and values of its store in RAM. A commit of
/// the rig (two syncs, each writes the open pack) puts its packs in the
/// `MemShared` of the rig, and no file below the directory of the rig
/// outside its scratch directory. On a directory store each of these pack
/// writes was a file, a `rename` and an fsync on the disk, and on a loaded
/// machine the commit of `g839_the_end_of_a_commit...` did not get to the
/// gate in the 10 s of `rt::EVENT`.
#[test]
fn rig_a_commit_writes_its_packs_to_ram_not_to_the_disk() {
    let rig = rig();
    assert_eq!(rig.mem.pack_count(), 0, "a new rig has no pack");
    let committed = crate::commit_timer::timed_commit(&rig.fs, &rig.fs.commit_gate()).map(|t| t.is_some()).map_err(|e| e.to_string());
    assert_eq!(committed, Ok(true), "the commit ran");
    assert!(rig.mem.pack_count() > 0, "the commit wrote its packs to the RAM store of the rig");
    let files = files_outside(rig.dir.path(), Some("scratch"));
    assert!(files.is_empty(), "the rig wrote no store file to the disk: {files:?}");
    assert_eq!(rig.manual.now(), Duration::ZERO, "the clock did not move");
}

/// #839: a commit (`commit_timer::timed_commit`) waits for the gate behind a
/// shared hold, and a request waits for the gate behind that commit (a std
/// `RwLock` lets no new reader in while a writer waits). When the shared
/// hold ends, the commit takes the gate, makes its cut and lets go. The end
/// of its hold wakes the request: it gets the gate with no move of the
/// clock. The commit stays at `Pause::CommitGateReleased` (the gate is free,
/// no node is written yet) until the request has its result: the rest of
/// the commit makes store progress, which would wake the request too. A
/// commit that takes the gate with no wake so leaves the request asleep. On
/// the base the wait paused on the clock between two asks.
#[test]
fn g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move() {
    let rig = rig();
    let (got_tx, got_rx) = channel::<()>();
    let got_rx = Mutex::new(got_rx);
    rig.fs.test_set_pause_hook(Some(Arc::new(move |at| {
        if at == crate::filesystem::Pause::CommitGateReleased {
            let _ = rt::within(&got_rx.lock().unwrap());
        }
    })));
    let shared = rig.fs.gate_shared();
    let (tx, commit_rx) = channel();
    let fs = Arc::clone(&rig.fs);
    let commit = std::thread::spawn(move || {
        let r = crate::commit_timer::timed_commit(&fs, &fs.commit_gate()).map(|t| t.is_some()).map_err(|e| e.to_string());
        tx.send(r).ok();
    });
    let gate = rig.fs.commit_gate();
    // Only the commit can be the writer: the shared hold lets no other one in.
    rt::until("the commit waits for the gate (no new reader gets in)", || gate.try_read().is_err());
    let (rx, waiter) = gate_waiter(&rig);
    drop(shared);
    let r = rt::within(&rx);
    got_tx.send(()).ok();
    let committed = rt::within(&commit_rx);
    rig.fs.test_set_pause_hook(None);
    assert_eq!(r, Ok(Ok(())), "the gate wait must end when the commit lets go of the gate, with no move of the clock");
    assert_eq!(rig.manual.now(), Duration::ZERO, "the clock did not move");
    assert_eq!(committed, Ok(Ok(true)), "the commit ran");
    rt::until("the commit and the waiter ended", || commit.is_finished() && waiter.is_finished());
    commit.join().expect("the commit thread ended with no panic");
    waiter.join().expect("the waiter ended with no panic");
}

/// The time at which the store makes progress in
/// `g839_store_progress_wakes_the_gate_wait_with_no_clock_move`.
const MID_WAIT: Duration = Duration::from_secs(30);

/// #839: store progress wakes a request that waits for the gate. At 30 s
/// (the wait ends at 60 s) the store makes progress, and the clock does not
/// move: the wait sees the progress at once and waits again until 90 s
/// (`LIMIT` after the progress). Then the holder lets go, and the wait gets
/// the gate. On the base the wait paused on the clock and saw the progress
/// only after the clock moved.
#[test]
fn g839_store_progress_wakes_the_gate_wait_with_no_clock_move() {
    let rig = rig();
    let (go, holder) = hold_gate(&rig);
    let (rx, waiter) = gate_waiter(&rig);
    rig.manual.advance(MID_WAIT);
    rig.bumper()();
    rt::until("the gate wait sees the progress at 30 s with no move of the clock and waits until 90 s", || {
        rig.manual.next_deadline() == Some(MID_WAIT + LIMIT)
    });
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    let r = rt::within(&rx);
    assert_eq!(r, Ok(Ok(())), "the gate wait gets the gate when the holder lets go");
    rt::until("the waiter ended", || waiter.is_finished());
    waiter.join().expect("the waiter ended with no panic");
}

/// WAIT-02, criterion 2: the park is full (a filler of 1024 bytes in a park
/// of 1024 bytes), so a parked request of 512 bytes waits for space, in a
/// request scope. While the store makes progress the wait goes on; it gives
/// up `LIMIT` after the last progress and counts one `parked_queue_space`.
/// On the base: give-up at the request deadline, 60 s from the start.
#[test]
fn w02_a_write_that_waits_for_park_space_waits_through_five_rounds() {
    let rig = rig();
    let park = Arc::new(small_park(&rig, 1024));
    let filler = Filler::start(&rig, &park);
    let before = rig.counters();
    let script = script(&rig, space_rounds(&rig, &park));
    let (done, reply) = reply::<EmptyResult>(&rig);
    let fs = Arc::clone(&rig.fs);
    rig.manual.drive(STEP, last_round() + 2 * LIMIT, || {
        let _scope = RequestScope::enter(fs.clock(), LIMIT);
        retry_or_park(&fs, &park, "write", 2, 512, busy_empty, || Box::new(busy_empty), done);
    });
    let got = reply.try_recv();
    let delta = rig.counters();
    finish(&rig, script);
    let filled = filler.finish(&rig);
    drain(&rig, &park);
    let (r, at) = got.expect("the request that waits for space has its reply when retry_or_park returns");
    assert!(matches!(r, EmptyResult::Error(libc::EIO)), "the request got {r:?} at {at:?}");
    assert!(
        at_limit(at, last_round()),
        "the request gave up at {at:?}, not {LIMIT:?} (+{STEP:?}) after the last progress at {:?}",
        last_round()
    );
    assert_eq!(delta, BusySnapshot { parked_queue_space: before.parked_queue_space + 1, ..before }, "one parked_queue_space");
    assert!(matches!(filled, EmptyResult::Ok), "the filler ends well: {filled:?}");
}

/// WAIT-02, integration: a write waits for park space (the park is full of
/// the filler) in a request scope of `LIMIT`, on a directory store. Real
/// pack uploads end at 50 s and 100 s; the filler ends at 130 s. The wait
/// does not give up at 60 s or 120 s: the request is admitted, its retry
/// completes, and nothing is counted. On the base the fixed deadline of the
/// scope ends the wait at 60 s.
#[test]
fn i02_a_write_that_waits_for_park_space_waits_while_real_uploads_end() {
    let rig = rig();
    let park = small_park(&rig, 1024);
    let filler = Filler::start(&rig, &park);
    let before = rig.counters();
    let end = Arc::clone(&filler.end);
    let mut events: Vec<(Duration, Box<dyn FnOnce() + Send>)> =
        UPLOADS.iter().map(|&t| (Duration::from_secs(t), real_upload(&rig, 300 + t))).collect();
    events.push((LET_GO, Box::new(move || end.store(true, Ordering::SeqCst))));
    let script = script(&rig, events);
    let (done, reply) = reply::<EmptyResult>(&rig);
    let fs = Arc::clone(&rig.fs);
    rig.manual.drive(STEP, LET_GO + 2 * LIMIT, || {
        let _scope = RequestScope::enter(fs.clock(), LIMIT);
        retry_or_park(&fs, &park, "write", 2, 512, busy_empty, || Box::new(|| EmptyResult::Ok), done);
    });
    let admitted = rig.manual.now();
    let got = match reply.try_recv() {
        Ok(x) => x,
        Err(_) => await_reply(&rig, &reply, LIMIT),
    };
    let delta = rig.counters();
    finish(&rig, script);
    let filled = filler.finish(&rig);
    drain(&rig, &park);
    let (r, at) = got;
    assert!(matches!(r, EmptyResult::Ok), "the request got {r:?} at {at:?}: it must wait for space while real uploads end");
    assert!(admitted >= LET_GO, "the wait for space ended at {admitted:?}, before the filler ended at {LET_GO:?}");
    assert_eq!(delta, before, "a wait that ends well counts nothing");
    assert!(matches!(filled, EmptyResult::Ok), "the filler ends well: {filled:?}");
}

/// WAIT-02, criterion 2: a parked request (no scope) whose store stays busy
/// while it makes progress (5 rounds of 59 s). It gives up `LIMIT` after the
/// last progress and counts one `busy_limit`. On the base: EIO 60 s after
/// the first attempt.
#[test]
fn w02_a_parked_write_waits_through_five_rounds_of_store_progress() {
    let rig = rig();
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &rig.fs).unwrap();
    let before = rig.counters();
    let script = script(&rig, rounds(&rig));
    let (done, reply) = reply::<EmptyResult>(&rig);
    retry_or_park(&rig.fs, &park, "flush", 3, 0, busy_empty, || Box::new(busy_empty), done);
    let (r, at) = await_reply(&rig, &reply, last_round() + 2 * LIMIT);
    let delta = rig.counters();
    finish(&rig, script);
    drain(&rig, &park);
    assert!(matches!(r, EmptyResult::Error(libc::EIO)), "the parked request got {r:?} at {at:?}");
    assert!(
        at_limit(at, last_round()),
        "the parked request gave up at {at:?}, not {LIMIT:?} (+{STEP:?}) after the last progress at {:?}",
        last_round()
    );
    assert_eq!(delta, BusySnapshot { busy_limit: before.busy_limit + 1, ..before }, "one busy_limit");
}

// ── WAIT-03: the blocking busy-retry ─────────────────────────────────────────

/// WAIT-03, criterion 3: the blocking retry of a write (no scope) whose
/// store stays busy while it makes progress (5 rounds of 59 s). It ends with
/// EIO `LIMIT` after the last progress and counts one `busy_limit`. On the
/// base: EIO 60 s after the first attempt.
#[test]
fn w03_the_blocking_busy_retry_waits_through_five_rounds_of_store_progress() {
    let rig = rig();
    let before = rig.counters();
    let script = script(&rig, rounds(&rig));
    let fs = Arc::clone(&rig.fs);
    let r = rig.manual.drive(STEP, last_round() + 2 * LIMIT, || handle_write_retrying(&fs, busy_write));
    let at = rig.manual.now();
    let delta = rig.counters();
    finish(&rig, script);
    assert!(matches!(r, WriteResult::Error(libc::EIO)), "the retry got {r:?} at {at:?}");
    assert!(
        at_limit(at, last_round()),
        "the retry ended at {at:?}, not {LIMIT:?} (+{STEP:?}) after the last progress at {:?}",
        last_round()
    );
    assert_eq!(delta, BusySnapshot { busy_limit: before.busy_limit + 1, ..before }, "one busy_limit");
}

/// WAIT-03, criterion 3: a busy retry on a thread of the request pool ticks
/// the pool watchdog once for each change of the store progress (3 changes
/// at 10, 20 and 30 s), and ends `LIMIT` after the last one. On the base:
/// no tick, and the end at 60 s.
#[test]
fn w03_each_progress_step_of_a_busy_retry_ticks_the_pool_watchdog() {
    let rig = rig();
    let last = Duration::from_secs(30);
    let events = [10, 20, 30].into_iter().map(|t| (Duration::from_secs(t), rig.bumper())).collect();
    let script = script(&rig, events);
    let pp = Arc::new(Progress::default());
    let fs = Arc::clone(&rig.fs);
    let r = pool::with_current_progress(&pp, || rig.manual.drive(STEP, last + 2 * LIMIT, || busy_retrying(&fs, "flush", busy_empty)));
    let at = rig.manual.now();
    let ticks = pp.read().0;
    finish(&rig, script);
    assert!(matches!(r, EmptyResult::Error(libc::EIO)), "the retry got {r:?} at {at:?}");
    assert!(at_limit(at, last), "the retry ended at {at:?}, not {LIMIT:?} (+{STEP:?}) after the last progress at {last:?}");
    assert_eq!(ticks, 3, "one pool tick for each change of the store progress");
}

// ── Criterion 4: a stop ends each wait at once ───────────────────────────────

/// What a stop test saw: the result of the wait (or the bound of `EVENT`),
/// and the clock and the counters at the stop and after the result. Each
/// test sets the own stop flag of the mount while the wait is blocked.
struct AtStop<T> {
    got: Result<T, RecvTimeoutError>,
    at: Duration,
    after: Duration,
    snap: BusySnapshot,
    snap_after: BusySnapshot,
}

/// The clock and the counters just before a stop.
struct Mark {
    at: Duration,
    snap: BusySnapshot,
}

impl Mark {
    fn now(rig: &Rig) -> Mark {
        Mark { at: rig.manual.now(), snap: rig.counters() }
    }

    /// After the stop: move no clock, and wait (real time, `EVENT`) for the
    /// result in `rx`.
    fn wait<T>(self, rig: &Rig, rx: &Receiver<T>) -> AtStop<T> {
        let got = rt::within(rx);
        AtStop { got, at: self.at, after: rig.manual.now(), snap: self.snap, snap_after: rig.counters() }
    }
}

impl<T> AtStop<T> {

    /// The result; it fails the test when the wait did not end. It checks
    /// that the clock did not move and that the stop counted nothing.
    fn result(self) -> T {
        let r = self.got.expect("the wait did not end at the stop");
        assert_eq!(self.after, self.at, "the wait ended with a clock advance");
        assert_eq!(self.snap_after, self.snap, "a stop counts nothing");
        r
    }
}

/// An attempt that counts its calls; it meets a busy store until `quit`.
fn counting(calls: &Arc<AtomicUsize>, quit: &Arc<AtomicBool>) -> impl FnMut() -> WriteResult + Send + 'static {
    let (calls, quit) = (Arc::clone(calls), Arc::clone(quit));
    move || {
        calls.fetch_add(1, Ordering::SeqCst);
        if quit.load(Ordering::SeqCst) { WriteResult::Ok(0) } else { busy_write() }
    }
}

/// Criterion 4: a stop ends a step wait at once with EIO. On the base the
/// wait goes on (it reads no stop flag). The stop comes while the waiter is
/// blocked in its wait (its stall deadline is on the clock), not before its
/// first check: a check of the flag only before the wait does not pass.
#[test]
fn s04_a_stop_ends_a_step_wait_at_once() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let (tx, rx) = channel();
    let (fs, other) = (Arc::clone(&rig.fs), held.other);
    std::thread::spawn(move || {
        tx.send(fs.test_write(other, 2 * CHUNK as u64, &seeded(3, CHUNK))).ok();
    });
    rt::until("the waiter is blocked in its wait for the held step", || {
        rig.fs.test_step_waiters() == 1 && rig.manual.next_deadline() == Some(LIMIT)
    });
    let mark = Mark::now(&rig);
    rig.fs.stop_flag().stop_own();
    let s = mark.wait(&rig, &rx);
    let holder = held.join(&rig);
    assert_eq!(s.result(), Err(libc::EIO), "the step wait ends with EIO at the stop");
    assert_eq!(holder, Ok(CHUNK as u32), "the holder write");
}

/// [Failed start]: `Started::stop` with no `destroy` before it (the path of
/// a mount whose start failed) sets the own stop flag of that mount, and
/// not the flag of the process. On the base the flag stays clear.
#[test]
fn s04_a_failed_start_sets_the_own_stop_flag() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"seed").unwrap();
    let store = dir.path().join("store");
    let plain = crate::App::builder(crate::Config::default()).build().unwrap();
    crate::test_flow::create_seed_clone(&plain, &store, &src, "base", None).unwrap();
    let manual = ManualClock::new();
    let app = crate::App::builder(crate::Config::default()).clock(manual.clone()).build().unwrap();
    // The lines of the start go nowhere. (The seed above still prints a
    // commit id from a thread that libtest does not capture.)
    let quiet: crate::lease::Sink = Arc::new(|_: &str| {});
    let started = crate::mount::start_with_lines(&app, &store, &crate::mount::StartArgs::default(), None, quiet).unwrap();
    let flag = started.fs.stop_flag();
    let set_before = flag.is_set();
    started.stop();
    assert!(!set_before, "the flag is clear while the mount runs");
    assert!(flag.is_set(), "Started::stop with no destroy sets the own stop flag of the mount");
    assert!(!app.stop_flag().is_set(), "only the own part: the stop flag of the process stays clear");
}

/// Criterion 4: a stop ends a wait for the commit gate at once with EIO and
/// counts no `gate_deadline`. The wait is in a request scope (with no scope,
/// as for `release`, the stop ends it too:
/// `sc5_a_release_gate_wait_ends_at_a_stop_with_no_clock_move`). On the
/// base the poll sleeps on the clock until the deadline, which never comes
/// with no advance.
#[test]
fn s04_a_stop_ends_a_gate_wait_at_once() {
    let rig = rig();
    let (held_tx, held_rx) = channel::<()>();
    let (go, go_rx) = channel::<()>();
    let fs = Arc::clone(&rig.fs);
    let holder = std::thread::spawn(move || {
        let _x = fs.gate_exclusive();
        held_tx.send(()).ok();
        rt::hold(&go_rx);
    });
    rt::within(&held_rx).expect("the gate is held exclusive");
    let (tx, rx) = channel();
    let fs = Arc::clone(&rig.fs);
    let waiter = std::thread::spawn(move || {
        let _scope = RequestScope::enter(fs.clock(), LIMIT);
        tx.send(fs.gate_shared_bounded().map(|_| ())).ok();
    });
    // The waiter sleeps on the clock until its stall limit and deadline
    // (`GateWake::wait`, a slice wait, not a sleeper): it is blocked in it.
    rt::until("the gate waiter sleeps on the clock", || rig.manual.next_deadline() == Some(LIMIT));
    let mark = Mark::now(&rig);
    rig.fs.stop_flag().stop_own();
    let s = mark.wait(&rig, &rx);
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    end_thread(&rig, &waiter);
    assert_eq!(s.result(), Err(libc::EIO), "the gate wait ends with EIO at the stop");
}

/// Criterion 4: a stop ends a blocking busy-retry that pauses between two
/// attempts at once, with EIO and no new attempt. On the base the pause
/// sleeps on the clock (it reads no stop flag).
#[test]
fn s04_a_stop_ends_a_blocking_busy_retry_at_once() {
    let rig = rig();
    let (calls, quit) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let (tx, rx) = channel();
    let (fs, attempt) = (Arc::clone(&rig.fs), counting(&calls, &quit));
    let retry = std::thread::spawn(move || {
        tx.send(handle_write_retrying(&fs, attempt)).ok();
    });
    // The first pause of the retry (`PAUSE_MIN`) is a slice wait on the
    // clock (`pause_watch`, not a sleeper): it is blocked in it.
    rt::until("the retry pauses after a busy attempt", || {
        calls.load(Ordering::SeqCst) >= 1 && rig.manual.next_deadline() == Some(PAUSE_MIN)
    });
    let n = calls.load(Ordering::SeqCst);
    let mark = Mark::now(&rig);
    rig.fs.stop_flag().stop_own();
    let s = mark.wait(&rig, &rx);
    let after = calls.load(Ordering::SeqCst);
    quit.store(true, Ordering::SeqCst);
    end_thread(&rig, &retry);
    let r = s.result();
    assert!(matches!(r, WriteResult::Error(libc::EIO)), "the retry ends with EIO at the stop: {r:?}");
    assert_eq!(after, n, "no attempt after the stop");
}

/// Criterion 4: a stop that comes before a blocking busy-retry starts
/// allows its first attempt (research assumption A4) and no second one:
/// EIO, one call, no clock advance, no count. On the base the retry pauses
/// on the clock after the first attempt.
#[test]
fn s04_a_stop_before_a_busy_retry_allows_one_attempt() {
    let rig = rig();
    let (calls, quit) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let mark = Mark::now(&rig);
    rig.fs.stop_flag().stop_own();
    let (tx, rx) = channel();
    let (fs, attempt) = (Arc::clone(&rig.fs), counting(&calls, &quit));
    let retry = std::thread::spawn(move || {
        tx.send(handle_write_retrying(&fs, attempt)).ok();
    });
    let s = mark.wait(&rig, &rx);
    let n = calls.load(Ordering::SeqCst);
    quit.store(true, Ordering::SeqCst);
    end_thread(&rig, &retry);
    let r = s.result();
    assert!(matches!(r, WriteResult::Error(libc::EIO)), "the retry ends with EIO: {r:?}");
    assert_eq!(n, 1, "the first attempt runs, and no other");
}

/// Criterion 4: a stop ends a wait for park space at once: the request gives
/// up with EIO and counts no `parked_queue_space`. On the base the wait goes
/// on to the request deadline.
#[test]
fn s04_a_stop_ends_a_wait_for_park_space_at_once() {
    let rig = rig();
    let park = Arc::new(small_park(&rig, 1024));
    let filler = Filler::start(&rig, &park);
    let (done, reply) = reply::<EmptyResult>(&rig);
    let (fs, p) = (Arc::clone(&rig.fs), Arc::clone(&park));
    std::thread::spawn(move || {
        let _scope = RequestScope::enter(fs.clock(), LIMIT);
        retry_or_park(&fs, &p, "write", 2, 512, busy_empty, || Box::new(busy_empty), done);
    });
    rt::until("the request waits for park space", || park.space_waits() >= 1);
    let mark = Mark::now(&rig);
    rig.fs.stop_flag().stop_own();
    let s = mark.wait(&rig, &reply);
    let filled = filler.finish(&rig);
    drain(&rig, &park);
    let (r, _) = s.result();
    assert!(matches!(r, EmptyResult::Error(libc::EIO)), "the request gives up at the stop: {r:?}");
    assert!(matches!(filled, EmptyResult::Ok), "the filler ends well: {filled:?}");
}

/// Criterion 4: a stop ends a parked item whose next attempt is not due (a
/// pause of 10 s): it gives up with EIO at once and counts nothing. On the
/// base the item waits for its due time.
#[test]
fn s04_a_stop_ends_a_parked_item_at_once() {
    let rig = rig();
    let fs = &rig.fs;
    let pause = Duration::from_secs(10);
    let park = RetryPark::with_limits(Arc::new(Progress::default()), fs.clock(), pause, pause, crate::pool::QUEUE_BYTES, fs.busy_counters()).unwrap();
    let (done, reply) = reply::<EmptyResult>(&rig);
    retry_or_park(fs, &park, "flush", 3, 0, busy_empty, || Box::new(busy_empty), done);
    rt::until("the item is parked", || !park.is_empty());
    let mark = Mark::now(&rig);
    rig.fs.stop_flag().stop_own();
    let s = mark.wait(&rig, &reply);
    drain(&rig, &park);
    let (r, _) = s.result();
    assert!(matches!(r, EmptyResult::Error(libc::EIO)), "the parked item gives up at the stop: {r:?}");
}

// ── End to end: a mount (`mount::start`) with a slow backend ────────────────

/// The directory backend with its packs and values in RAM, but while the
/// hold is on each pack write waits on the manual clock (in sleeps of
/// `STEP`) until the test ends the hold: an upload that takes as long as the
/// test wants, in virtual time. In the shape of the `ReplayHook` of the `mount.rs` tests.
struct SlowBackend {
    clock: Arc<ManualClock>,
    /// The packs and values of the store (#842): in RAM, not in the store
    /// directory. A pack or value write in a directory is a file and a
    /// `rename` on the real disk. On a loaded machine one such write took
    /// more than the 10 s of `rt::EVENT`: a pack write while its track
    /// (`before_write`) held the clock, and the value write of the lease at
    /// `close` of a front. Every open of the store (the seed, each mount)
    /// gets these packs and values.
    mem: Arc<storage::mem_shared::MemShared>,
    hold: AtomicBool,
    /// With `event` on, a held write waits for the end of the hold as an
    /// event (a std condvar), not on the clock: the test can end a hold, see
    /// the upload end and hold again with no move of the clock.
    event: AtomicBool,
    lock: Mutex<()>,
    changed: std::sync::Condvar,
    /// The pack writes that wait in the hold now.
    held: AtomicUsize,
    /// The names of the threads of the held writes (for a failure text).
    held_by: Mutex<Vec<String>>,
    /// While on, each pack write on the thread named [`COMMIT_THREAD`] waits
    /// on the clock (in sleeps of `STEP`) until it is off. The other threads
    /// do not see it: their uploads end while the commit stays in its upload.
    commit_hold: AtomicBool,
    /// Test hook of the rig test: a write that waited in the hold sends on
    /// the first channel after it left the hold, then waits for a message on
    /// the second before it goes on to the disk.
    after_hold: Mutex<Option<(Sender<()>, Receiver<()>)>>,
}

/// The name of the thread of the commit whose uploads `commit_hold` holds.
const COMMIT_THREAD: &str = "the commit of the test";

/// The name of the thread of the writer of
/// `commit_retry_ends_with_success_while_writers_keep_the_slots_busy`: its
/// pack writes do not wait in the hold. The writer holds the shared gate
/// while it writes, and the exclusive gate wait of a commit is not a wait on
/// the clock: a write that waited on the clock under the shared gate would
/// stop the clock behind the commit.
const WRITER_THREAD: &str = "the writer of the test";

/// The name of the thread of the `root commit` of the WR-01 tests: its pack
/// writes do not wait in the hold. The hold makes the uploads of the helpers
/// slow; the gate hold of a cut then counts only its wait for a slot, not
/// the time of its own upload (review WR-01, plan 71-16).
const CUT_THREAD: &str = "the cut of the test";

impl SlowBackend {
    /// No hold, on the clock `clock`.
    fn on(clock: &Arc<ManualClock>) -> SlowBackend {
        SlowBackend {
            clock: Arc::clone(clock),
            mem: Arc::new(storage::mem_shared::MemShared::new()),
            hold: AtomicBool::new(false),
            event: AtomicBool::new(false),
            lock: Mutex::new(()),
            changed: std::sync::Condvar::new(),
            held: AtomicUsize::new(0),
            held_by: Mutex::new(Vec::new()),
            commit_hold: AtomicBool::new(false),
            after_hold: Mutex::new(None),
        }
    }

    fn hold(&self, on: bool) {
        let _g = self.lock.lock().unwrap();
        self.hold.store(on, Ordering::SeqCst);
        self.changed.notify_all();
    }

    fn held(&self) -> usize {
        self.held.load(Ordering::SeqCst)
    }

    /// The held writes (with the names of their threads) and the waits of
    /// the clock, for the failure text of an event wait.
    fn state(&self) -> String {
        let names = self.held_by.lock().unwrap().clone();
        format!("hold {}; held writes: {} {names:?}; {}", self.hold.load(Ordering::SeqCst), self.held(), self.clock.describe())
    }

    /// The hold of a pack write, then the track of the write on the clock.
    /// The caller keeps the track until the write of the inner backend has
    /// returned.
    ///
    /// D70-04-1: the write after the hold ran on the real disk (a temporary
    /// file, a rename; since #842 it is in RAM, see `mem`). An upload thread
    /// of the store has no track of its own, so with no track here the clock
    /// moved on while the write ran. On a loaded machine the write on the
    /// disk took seconds of real time (one sample showed `rename`), the test
    /// moved the clock 66 s in that time, and a parked write saw no upload
    /// end for its stall limit. With the track, a write outside the hold
    /// takes no time of the clock, as the rig means. The track starts after
    /// the hold: the clock must move while a write is held.
    fn before_write(&self) -> Option<Box<dyn LoopTrack>> {
        self.wait_in_hold();
        self.clock.track(PACK_WRITE)
    }

    /// The hold of a pack write (and the commit hold).
    ///
    /// The count of held writes changes only under the lock of the hold, the
    /// lock that `hold` takes: a write checks the hold and counts itself in
    /// one step, and a write that leaves the hold takes itself off the count
    /// before it lets the lock go. So after `hold(true)` returns, `held()`
    /// counts only writes that wait in the hold until the next `hold(false)`.
    /// `end_held_uploads` needs this (#850 CI): it waits until two writes are
    /// held, which then hold both upload slots, so its own fill of the open
    /// pack finds no free slot. Before, a write left the wait and took itself
    /// off the count later, with no lock. A write that was slow in that gap
    /// still counted after the next hold, and then freed its upload slot; the
    /// fill of the script sealed a pack into that slot and uploaded it on the
    /// thread of the script into the hold, which only the script ends: the
    /// clock stopped for good.
    fn wait_in_hold(&self) {
        // The writer of the sustained-writes test holds the shared gate
        // while it writes: its pack writes never wait (see `WRITER_THREAD`).
        if matches!(std::thread::current().name(), Some(WRITER_THREAD | CUT_THREAD)) {
            return;
        }
        if self.commit_hold.load(Ordering::SeqCst) && std::thread::current().name() == Some(COMMIT_THREAD) {
            self.held.fetch_add(1, Ordering::SeqCst);
            while self.commit_hold.load(Ordering::SeqCst) {
                self.clock.sleep(STEP);
            }
            self.held.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let mut g = self.lock.lock().unwrap();
        if !self.hold.load(Ordering::SeqCst) {
            return;
        }
        let name = std::thread::current().name().unwrap_or("unnamed").to_string();
        self.held_by.lock().unwrap().push(name.clone());
        self.held.fetch_add(1, Ordering::SeqCst);
        if self.event.load(Ordering::SeqCst) {
            g = rt::wait_while(g, &self.changed, || self.hold.load(Ordering::SeqCst));
        } else {
            while self.hold.load(Ordering::SeqCst) {
                drop(g);
                self.clock.sleep(STEP);
                g = self.lock.lock().unwrap();
            }
        }
        self.held.fetch_sub(1, Ordering::SeqCst);
        {
            let mut by = self.held_by.lock().unwrap();
            if let Some(i) = by.iter().position(|n| *n == name) {
                by.remove(i);
            }
        }
        drop(g);
        self.after_hold_pause();
    }

    /// The pause of the test hook `after_hold` (no hook: nothing).
    fn after_hold_pause(&self) {
        if let Some((left, go)) = self.after_hold.lock().unwrap().as_ref() {
            let _ = left.send(());
            rt::hold(go);
        }
    }
}

/// #850 CI: `e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back`
/// stopped the clock at 118 s (round 2 of its script). The count of held
/// writes of the slow backend must count only writes that wait in the hold:
/// a write that left the hold (here it waits in the pause of the test hook,
/// after the hold and before the disk) must not count after the next
/// `hold(true)`. Else `end_held_uploads` sees two held writes while one of
/// them is about to free its upload slot (see `SlowBackend::wait_in_hold`).
#[test]
fn the_slow_backend_does_not_count_a_write_that_left_the_hold() {
    let manual = ManualClock::new();
    let slow = Arc::new(SlowBackend::on(&manual));
    slow.event.store(true, Ordering::SeqCst);
    let (left_tx, left) = channel();
    let (go, go_rx) = channel();
    *slow.after_hold.lock().unwrap() = Some((left_tx, go_rx));
    slow.hold(true);
    let writer = {
        let slow = Arc::clone(&slow);
        std::thread::spawn(move || slow.wait_in_hold())
    };
    rt::until("the write waits in the hold", || slow.held() == 1);
    slow.hold(false);
    let left_the_hold = rt::within(&left);
    slow.hold(true);
    let counted = slow.held();
    go.send(()).unwrap_or(());
    writer.join().expect("the writer ended");
    assert!(left_the_hold.is_ok(), "the write did not leave the hold");
    assert_eq!(counted, 0, "a write that left the hold must not count as held after the next hold");
}

impl crate::Backend for Arc<SlowBackend> {
    fn scheme(&self) -> &str {
        crate::DirBackend.scheme()
    }

    fn home_key(&self, at: &crate::Location) -> Vec<u8> {
        crate::DirBackend.home_key(at)
    }

    fn connect(&self, at: &crate::Location, home: &std::path::Path) -> std::io::Result<crate::Parts> {
        let inner = crate::DirBackend.connect_with(at, home, storage::FileSync::Skip)?;
        let packs: Arc<dyn storage::SharedPacks> = self.mem.clone();
        Ok(crate::Parts { packs: Arc::new(SlowPacks { inner: packs, slow: Arc::clone(self) }), values: self.mem.clone(), scratch: inner.scratch })
    }
}

struct SlowPacks {
    inner: Arc<dyn storage::SharedPacks>,
    slow: Arc<SlowBackend>,
}

impl storage::SharedPacks for SlowPacks {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: storage::PackName, data: &[u8]) -> storage::Result<()> {
        let _write = self.slow.before_write();
        self.inner.write(name, data)
    }
    fn write_shared(&self, name: storage::PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
        let _write = self.slow.before_write();
        self.inner.write_shared(name, data)
    }
    fn read(&self, name: storage::PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.inner.read(name, off, buf)
    }
    fn remove(&self, names: &[storage::PackName]) -> storage::Result<()> {
        self.inner.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.each(f)
    }
    fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.inner.snap_write(name, from)
    }
    fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.inner.snap_read(name, off, buf)
    }
    fn snap_copy(&self, name: storage::SnapName, to: &mut dyn FnMut(u64, &[u8]) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.snap_copy(name, to)
    }
    fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.snap_each(f)
    }
    fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
        self.inner.snap_remove(names)
    }
}

/// A store with a slow backend, seeded, and the `App` of its mounts (on a
/// manual clock, with packs of four objects so a write of 64 KiB fills packs).
pub(crate) struct SlowMount {
    pub(crate) manual: Arc<ManualClock>,
    slow: Arc<SlowBackend>,
    pub(crate) app: crate::App,
    pub(crate) store: std::path::PathBuf,
    /// The journals of the branches (the write log) of every mount of the
    /// store (#862): in RAM, not in the `local/` folder of the store. On the
    /// disk the open of a journal and its cut at each commit are a `rename`
    /// and an `F_FULLFSYNC`, and an append is a `pwrite`. On a loaded machine
    /// the closure of a `drive` (the final commit of an unmount, a write) sat
    /// in such a call (stack samples), and the 60 s real-time watchdog of
    /// `ManualClock::advance` fired. The seed and each mount get this home.
    home: Arc<storage_engine::conformance::MemHome>,
    _dir: TempDir,
}

fn slow_mount() -> SlowMount {
    // No slot wait in the tuning: each thread of a test that must get the
    // busy error while both upload slots wait in the held backend has a
    // short hand-back (`RIG_HAND_BACK`: a park with that `slot_yield`, or a
    // `HandBack` scope on the thread).
    slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() })
}

/// [`slow_mount`] with the tuning `tuning` of the engine store.
fn slow_mount_with(tuning: storage_engine::Tuning) -> SlowMount {
    slow_mount_on(crate::Config::default(), tuning)
}

/// [`slow_mount_with`] with the config `config` of the `App`.
fn slow_mount_on(config: crate::Config, tuning: storage_engine::Tuning) -> SlowMount {
    slow_mount_full(config, tuning, None)
}

/// [`slow_mount_on`] with the chunk profile `profile` of the store (`None`:
/// the default profile).
fn slow_mount_full(config: crate::Config, tuning: storage_engine::Tuning, profile: Option<chunk_store::ChunkProfile>) -> SlowMount {
    slow_mount_built(config, tuning, profile, None)
}

/// [`slow_mount_full`] with the step policy `policy` injected through the
/// `App` builder (`None`: the policy of the config).
fn slow_mount_built(
    config: crate::Config,
    tuning: storage_engine::Tuning,
    profile: Option<chunk_store::ChunkProfile>,
    policy: Option<Arc<dyn crate::step_policy::StepPolicy>>,
) -> SlowMount {
    let dir = tempfile::tempdir().unwrap();
    let manual = ManualClock::new();
    let slow = Arc::new(SlowBackend::on(&manual));
    let home = Arc::new(storage_engine::conformance::MemHome::new(862));
    let mut builder = crate::App::builder(config)
        .clock(manual.clone())
        .tuning(tuning)
        .backend(Arc::new(Arc::clone(&slow)))
        .host_ids(storage_engine::LogHome::ids(&*home))
        .log_home(home.clone());
    if let Some(p) = policy {
        // The tests here inject `AlwaysLocked`, which the public builder
        // refuses (it locks the first step).
        builder = builder.step_policy_unchecked(p);
    }
    let app = builder.build().unwrap();
    let (src, store) = (dir.path().join("src"), dir.path().join("store"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    crate::test_flow::create_seed_clone_with(&app, &store, &src, "base", None, profile).unwrap();
    SlowMount { manual, slow, app, store, home, _dir: dir }
}

impl SlowMount {
    /// `mount::start` with no FUSE; the lines of the start go nowhere.
    pub(crate) fn start(&self) -> crate::mount::Started {
        let quiet: crate::lease::Sink = Arc::new(|_: &str| {});
        crate::mount::start_with_lines(&self.app, &self.store, &crate::mount::StartArgs::default(), None, quiet).unwrap()
    }

    /// A clean unmount (the final commit, with the clock moved) and the stop.
    pub(crate) fn unmount(&self, started: crate::mount::Started) -> bool {
        let fs = Arc::clone(&started.fs);
        let ok = self.manual.drive(STEP, LIMIT, || fs.shutdown());
        drop(fs);
        started.stop();
        ok
    }

    /// Mount again and read the file `name` of the root.
    fn read_back(&self, name: &str) -> Vec<u8> {
        let started = self.start();
        let ino = match crate::handlers::handle_lookup(&started.fs, 1, name) {
            crate::handlers::EntryResult::Ok(ino, _) => ino,
            crate::handlers::EntryResult::Error(e) => panic!("lookup {name}: errno {e}"),
        };
        let data = started.fs.test_read(ino, 0, 1 << 20).unwrap();
        assert!(self.unmount(started), "the second unmount commits");
        data
    }

    /// Mount again and read the first `len` bytes of each file of `names`
    /// of the root, in parts of 1 MiB.
    fn read_back_all(&self, names: &[&str], len: usize) -> Vec<Vec<u8>> {
        const PART: usize = 1 << 20;
        let started = self.start();
        let files = names
            .iter()
            .map(|name| {
                let ino = match crate::handlers::handle_lookup(&started.fs, 1, name) {
                    crate::handlers::EntryResult::Ok(ino, _) => ino,
                    crate::handlers::EntryResult::Error(e) => panic!("lookup {name}: errno {e}"),
                };
                let mut data = Vec::with_capacity(len);
                while data.len() < len {
                    let want = (len - data.len()).min(PART) as u32;
                    let part = started.fs.test_read(ino, data.len() as u64, want).unwrap();
                    if part.is_empty() {
                        break;
                    }
                    data.extend_from_slice(&part);
                }
                data
            })
            .collect();
        assert!(self.unmount(started), "the second unmount commits");
        files
    }
}

/// #842: the slow backend keeps the packs and values of its store in RAM.
/// The seed of a slow mount puts its packs and values there, and no file in
/// the store directory. There each pack or value write was a file and a
/// `rename` on the real disk, which on a loaded machine took more than the
/// 10 s of `rt::EVENT`: a pack write while its track held the clock
/// (`e2e_a_parked_write...`), the lease write of `close`
/// (`e2e_eng02_close_of_the_mount_front...`).
#[test]
fn rig_the_slow_backend_writes_its_packs_and_values_to_ram_not_to_the_disk() {
    let m = slow_mount();
    assert!(m.slow.mem.pack_count() > 0, "the seed wrote its packs to the RAM store of the slow backend");
    // Only the lock files of the directory backend (made at its open, empty)
    // are in the store directory: no pack and no value.
    let lock = |p: &std::path::Path| p.parent() == Some(m.store.as_path()) && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("lock-"));
    let on_disk: Vec<_> = files_outside(&m.store, None).into_iter().filter(|p| !lock(p)).collect();
    assert!(on_disk.is_empty(), "the slow backend wrote no pack or value file to the disk: {on_disk:?}");
}

/// The paths of journal files (the write log of a branch and its lock)
/// below `dir`: a part of the path that ends in `.journal`, or a `.lock`
/// file that is not the lock of a lease and not in a `ctl` folder (the
/// control files of a mount stay on the disk) (a test of the rig).
fn journal_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    files_outside(dir, None)
        .into_iter()
        .filter(|p| {
            let journal = p.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".journal"));
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let ctl = p.components().any(|c| c.as_os_str() == crate::ctl::CTL_DIR);
            journal || (name.ends_with(".lock") && !name.starts_with(storage_engine::liveness::LOCK_PREFIX) && !ctl)
        })
        .collect()
}

/// #862: the slow mount keeps the journal of its branch (the write log) in
/// the `MemHome` of the rig. A write on a mount puts its records there, the
/// unmount commits, the next mount reads the file back, and no journal file
/// and no journal lock is on the disk. On the disk the open of the journal
/// and its cut at a commit are a `rename` and an `F_FULLFSYNC`; on a loaded
/// machine the closure of a `drive` sat in such a call for the 60 s of the
/// watchdog of `ManualClock::advance`.
#[test]
fn rig_the_slow_mount_keeps_its_write_log_in_ram_not_on_the_disk() {
    let m = slow_mount();
    let branch = crate::HostPlaces::branch(&m.app).unwrap();
    let data = seeded(862, CHUNK);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = create_logged(&fs, "logged.bin");
    write_logged(&fs, fh, 0, &data);
    let mut records = 0usize;
    storage::Journal::read(&*m.home.mem(&branch), storage::Lsn(0), &mut |_, _| {
        records += 1;
        Ok(true)
    })
    .unwrap();
    assert!(records >= 2, "the create and the write are in the RAM journal of the rig: {records} records");
    let on_disk = journal_files(m._dir.path());
    assert!(on_disk.is_empty(), "the mount wrote no journal file to the disk: {on_disk:?}");
    assert!(matches!(crate::handlers::handle_release(&fs, ino, fh), EmptyResult::Ok), "the release");
    drop(fs);
    assert!(m.unmount(started), "the unmount commits");
    assert_eq!(m.read_back("logged.bin"), data, "the next mount reads the file back");
    let on_disk = journal_files(m._dir.path());
    assert!(on_disk.is_empty(), "no journal file on the disk after two mounts: {on_disk:?}");
}

/// The name of the track of a pack write of the slow backend on the clock.
const PACK_WRITE: &str = "a pack write of the slow backend";

/// The rig (D70-04-1): a pack write of the slow backend takes no time of the
/// clock after its hold, through `write` and through `write_shared` (the call
/// of the upload threads). Here the write of the inner backend (the disk)
/// waits for an event, as a write on the disk did for seconds on a loaded
/// machine. The write runs on a thread with no track of its own, as an
/// upload thread of the store. While the write runs, `advance` must not move
/// the clock: else a waiter of the store sees no upload end for its stall
/// limit while the upload still runs.
#[test]
fn rig_a_pack_write_on_a_slow_disk_holds_the_clock_until_it_ends() {
    for shared in [false, true] {
        let manual = ManualClock::new();
        let disk = Arc::new(storage::mem_shared::MemShared::new());
        disk.hold_writes(true);
        let inner: Arc<dyn storage::SharedPacks> = disk.clone();
        let packs = SlowPacks { inner, slow: Arc::new(SlowBackend::on(&manual)) };
        let data = seeded(11, 64);
        let name = storage::PackName { key: storage::PackKey([7; storage::PACK_KEY]), len: data.len() as u64 };
        let writer = std::thread::spawn(move || match shared {
            false => storage::SharedPacks::write(&packs, name, &data),
            true => storage::SharedPacks::write_shared(&packs, name, Arc::new(data)),
        });
        rt::until("the write waits on the disk", || disk.held_writes() == 1);
        let advancer = {
            let manual = Arc::clone(&manual);
            std::thread::spawn(move || manual.advance(STEP))
        };
        // A clock that waits for the write lists it as not settled (the
        // part of `describe` before the loops); a clock that does not wait
        // for it ends the advance.
        let unsettled = || manual.describe().split("; loops: ").next().is_some_and(|s| s.contains(PACK_WRITE));
        rt::until_with("the clock moved, or it waits for the write", || manual.describe(), || advancer.is_finished() || unsettled());
        let moved = manual.now();
        disk.hold_writes(false);
        let wrote = writer.join().expect("the writer thread");
        rt::until("the advance ended", || advancer.is_finished());
        advancer.join().expect("the advance");
        assert!(wrote.is_ok(), "the write (write_shared: {shared}): {wrote:?}");
        assert_eq!(moved, Duration::ZERO, "the clock moved to {moved:?} while a pack write (write_shared: {shared}) ran on the disk");
        assert_eq!(manual.now(), STEP, "the advance ended after the write (write_shared: {shared})");
    }
}

/// WAIT-01 end to end: on a mount (`mount::start`), the holder write's stream
/// step uploads a pack that the slow backend holds for 40 s of the clock;
/// the waiter on a second handle gets no EIO. After a clean unmount, a new
/// mount reads back both writes. On the base: EIO at 15 s.
#[test]
fn e2e_a_step_waiter_on_a_mount_with_a_40_s_upload_gets_no_eio_and_reads_back() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "e2e", 0o644, 0, 0, 0).unwrap();
    let first = seeded(1, CHUNK);
    assert_eq!(fs.test_write(fh, 0, &first), Ok(CHUNK as u32));
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    m.slow.hold(true);
    let holder = seeded(2, CHUNK);
    let (result_tx, result) = channel();
    let (fs2, data, clock) = (Arc::clone(&fs), holder.clone(), fs.clock());
    let holder_thread = std::thread::spawn(move || {
        // The clock waits for the holder while it runs (not while its upload sleeps).
        let _track = clock.track("the holder of the step");
        result_tx.send(fs2.test_write(fh, CHUNK as u64, &data)).ok();
    });
    rt::until("the holder step uploads a pack into the held backend", || m.slow.held() >= 1);
    let free_at = Duration::from_secs(40);
    let slow = Arc::clone(&m.slow);
    let script = script_on(&m.manual, vec![(free_at, Box::new(move || slow.hold(false)))]);
    let waiter = seeded(3, CHUNK);
    let got = m.manual.drive(STEP, 2 * LIMIT, || fs.test_write(other, 2 * CHUNK as u64, &waiter));
    let at = m.manual.now();
    m.manual.advance_until(STEP, 2 * LIMIT, || script.ended());
    let mut held = None;
    m.manual.advance_until(STEP, LIMIT, || {
        held = held.take().or_else(|| result.try_recv().ok());
        held.is_some()
    });
    holder_thread.join().expect("the holder thread");
    let released = (fs.test_release(ino, other), fs.test_release(ino, fh));
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("e2e");
    assert_eq!(got, Ok(CHUNK as u32), "the waiter got {got:?} at {at:?}: it must wait while the upload takes 40 s");
    assert!(at >= free_at, "the waiter ended at {at:?}, before the upload ended at {free_at:?}");
    assert_eq!(held, Some(Ok(CHUNK as u32)), "the holder write");
    assert_eq!(released, (Ok(()), Ok(())), "the releases");
    assert!(committed, "the unmount commits");
    let mut model = first;
    model.extend_from_slice(&holder);
    model.extend_from_slice(&waiter);
    assert!(content == model, "a new mount reads back both writes");
}

/// The step of the clock while a round looks for the end of a busy attempt.
const LOOK: Duration = Duration::from_millis(10);

/// Two helper threads that put until each upload slot that they can take (all
/// of them, or all but a reserved one) waits in a held upload of the
/// slow backend (event hold), so the store has no free slot for them. They
/// are not tracked by the clock (they block on a std condvar).
pub(crate) struct Helpers {
    slow: Arc<SlowBackend>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Helpers {
    pub(crate) fn start(m: &SlowMount, fs: &Arc<SliceFsFilesystem>) -> Helpers {
        Helpers::start_with(m, fs, 4 << 10)
    }

    /// [`Helpers::start`] with objects of `len` bytes (a large object fills
    /// the large slots).
    fn start_with(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, len: usize) -> Helpers {
        Helpers::spawn(m, fs, len, Some(RIG_HAND_BACK))
    }

    /// [`Helpers::start_with`] with no hand-back: a put of a helper waits for
    /// a slot by the rule of the engine. For large objects: their uploads
    /// run in the background, so a helper does not wait in a held upload,
    /// and a short hand-back would hand back at each step of the clock.
    fn start_waiting(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, len: usize) -> Helpers {
        Helpers::spawn(m, fs, len, None)
    }

    /// The helpers, each one in the hand-back scope `hand_back`.
    fn spawn(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, len: usize, hand_back: Option<Duration>) -> Helpers {
        Helpers::spawn_on(&m.slow, fs, len, hand_back)
    }

    /// [`Helpers::spawn`] on the slow backend `slow` (for a pause hook of a
    /// commit, which has no `SlowMount`).
    fn spawn_on(slow: &Arc<SlowBackend>, fs: &Arc<SliceFsFilesystem>, len: usize, hand_back: Option<Duration>) -> Helpers {
        Helpers::spawn_slots(slow, fs, len, hand_back, 2)
    }

    /// [`Helpers::spawn_on`] on a store with `slots` upload slots of the
    /// packs of many objects (`Tuning::seals_in_flight`).
    fn spawn_slots(slow: &Arc<SlowBackend>, fs: &Arc<SliceFsFilesystem>, len: usize, hand_back: Option<Duration>, slots: usize) -> Helpers {
        slow.event.store(true, Ordering::SeqCst);
        slow.hold(true);
        let stop = Arc::new(AtomicBool::new(false));
        let threads = (0..2u64)
            .map(|h| {
                let (fs, stop) = (Arc::clone(fs), Arc::clone(&stop));
                std::thread::spawn(move || {
                    // With `RIG_HAND_BACK`, a put that finds no free slot gives up quickly.
                    let _hand_back = storage_engine::HandBack::enter(hand_back);
                    let mut n = 0u64;
                    while !stop.load(Ordering::SeqCst) {
                        // An error is a busy store: the loop looks at `stop` and goes on.
                        let _ = fs.content().put(&seeded(1000 * (h + 1) + n, len));
                        n += 1;
                    }
                })
            })
            .collect();
        // A slot reservation of a `root commit` (plan 71-16) keeps one slot
        // from the helpers: they then hold the other one.
        rt::until("each upload slot open to the helpers waits in the held backend", || slow.held() >= slots - usize::from(fs.content().slot_reserved(false)));
        Helpers { slow: Arc::clone(slow), stop, threads }
    }

    /// Stop the helpers, end the hold, and wait until the helpers ended.
    pub(crate) fn free(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.slow.hold(false);
        let threads = std::mem::take(&mut self.threads);
        rt::until("the helpers ended", || threads.iter().all(JoinHandle::is_finished));
        for t in threads {
            t.join().expect("a helper panicked");
        }
    }
}

impl Drop for Helpers {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            self.free();
        }
    }
}

/// The short hand-back of the rig threads that put to fill the store: a put
/// that waits for a slot gives the busy result after it.
const RIG_HAND_BACK: Duration = Duration::from_millis(150);

/// Put small objects until a put meets the busy store (the open pack is
/// full and both upload slots wait): the next put of a request then needs a
/// slot too. The put that meets it waits `RIG_HAND_BACK` on the clock.
pub(crate) fn fill_open_pack(fs: &SliceFsFilesystem, seed: u64) {
    let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
    for i in 0u64..64 {
        if let Err(e) = fs.content().put(&seeded(seed * 1_000_003 + i, 4 << 10)) {
            assert!(chunk_store::is_store_busy(&e), "put {i}: {e}");
            return;
        }
    }
    panic!("the store never met the cap of its upload slots");
}

/// One round of real uploads (an event of a script): just after a busy
/// attempt of the request ended (the count of busy retries moved; the
/// request then sleeps its pause, 50 ms or more, on the clock, which does
/// not move in the round), the held uploads end (progress of the store),
/// the hold comes back, the helpers fill both slots again, and the open
/// pack is filled to the cap. With no busy attempt for 5 s of the clock,
/// the round runs anyway.
fn slow_round(manual: &ManualClock, slow: &SlowBackend, fs: &SliceFsFilesystem, seed: u64) {
    let seen = fs.store_busy_retries();
    for _ in 0..500 {
        if fs.store_busy_retries() != seen {
            break;
        }
        manual.sleep(LOOK);
    }
    end_held_uploads(slow, fs, seed);
}

/// The held uploads of the helpers end (progress of the store); then the
/// hold comes back, the helpers fill both slots again, and the open pack is
/// filled to the cap. An event of a script: the clock does not move in it.
fn end_held_uploads(slow: &SlowBackend, fs: &SliceFsFilesystem, seed: u64) {
    let before = fs.content().progress();
    slow.hold(false);
    rt::until_with("a held upload ended", || slow.state(), || fs.content().progress() != before);
    slow.hold(true);
    rt::until_with("the helpers fill both upload slots again", || slow.state(), || slow.held() >= 2);
    fill_open_pack(fs, seed);
}

/// The script of the busy end-to-end tests: real uploads end at 59 s and
/// 118 s (past the old 60 s busy window), the disk is free at 150 s.
const FREE_AT: Duration = Duration::from_secs(150);

fn slow_script(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, mut helpers: Helpers) -> Script {
    let round = |n: u64| -> (Duration, Box<dyn FnOnce() + Send>) {
        let (manual, slow, fs) = (Arc::clone(&m.manual), Arc::clone(&m.slow), Arc::clone(fs));
        (ROUND * n as u32, Box::new(move || slow_round(&manual, &slow, &fs, 100 + n)))
    };
    script_on(&m.manual, vec![round(1), round(2), (FREE_AT, Box::new(move || helpers.free()))])
}

/// WAIT-03 end to end: on a mount, a flush of a dirty file meets a store whose
/// upload slots wait in the slow backend; uploads end at 59 s and 118 s; the
/// disk is free at 150 s. The flush gets no EIO (not at 60 s), and a new
/// mount reads the file back. On the base: EIO 60 s after the first busy
/// attempt.
#[test]
fn e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "flushed", 0o644, 0, 0, 0).unwrap();
    let data = seeded(5, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let script = slow_script(&m, &fs, helpers);
    let retries = fs.store_busy_retries();
    // The flush has no park here: its thread gets the short hand-back.
    let r = m.manual.drive(STEP, 4 * LIMIT, || {
        let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
        crate::handlers::handle_flush(&fs, ino, fh)
    });
    let at = m.manual.now();
    m.manual.advance_until(STEP, 4 * LIMIT, || script.ended());
    let met_busy = fs.store_busy_retries() > retries;
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("flushed");
    assert!(matches!(r, EmptyResult::Ok), "the flush got {r:?} at {at:?}: it must wait while uploads end");
    assert!(met_busy, "the flush did not meet a busy store: the test did not run the case");
    assert!(at >= FREE_AT, "the flush ended at {at:?}, before the disk was free at {FREE_AT:?}");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// WAIT-02 end to end: on a mount, a write whose first attempt meets the busy
/// store is parked (`retry_or_park` with the park of the mount's file
/// system); uploads end at 59 s and 118 s; the disk is free at 150 s. The
/// parked write completes with no EIO, and a new mount reads the file back.
/// On the base: EIO 60 s after the first attempt.
#[test]
fn e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap().with_slot_yield(Some(RIG_HAND_BACK));
    let (ino, fh) = fs.test_create(1, "parked", 0o644, 0, 0, 0).unwrap();
    let first = seeded(1, CHUNK);
    assert_eq!(fs.test_write(fh, 0, &first), Ok(CHUNK as u32));
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let script = slow_script(&m, &fs, helpers);
    let data = seeded(6, CHUNK);
    let attempt = move |fs: &SliceFsFilesystem, data: &[u8]| {
        let admit = fs.throttle_write();
        let _op = fs.gate_shared();
        crate::handlers::handle_write_admitted(fs, fh, CHUNK as u64, data, 0, admit)
    };
    let (done, reply) = {
        let (tx, rx) = channel();
        let clock = fs.clock();
        (move |r: WriteResult| tx.send((r, clock.now())).unwrap_or(()), rx)
    };
    let (fs2, d2) = (Arc::clone(&fs), data.clone());
    m.manual.drive(STEP, LIMIT, || {
        retry_or_park(&fs, &park, "write", ino, data.len(), || attempt(&fs, &data), move || Box::new(move || attempt(&fs2, &d2)), done);
    });
    let parked = reply.try_recv().is_err();
    let mut got = None;
    m.manual.advance_until(STEP, 4 * LIMIT, || {
        got = got.take().or_else(|| reply.try_recv().ok());
        got.is_some()
    });
    m.manual.advance_until(STEP, 4 * LIMIT, || script.ended());
    m.manual.advance_until(STEP, LIMIT, || park.is_empty());
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("parked");
    let (r, at) = got.unwrap();
    assert!(parked, "the first attempt did not meet a busy store: the test did not run the case");
    assert!(matches!(r, WriteResult::Ok(n) if n as usize == CHUNK), "the parked write got {r:?} at {at:?}: it must wait while uploads end");
    assert!(at >= FREE_AT, "the parked write completed at {at:?}, before the disk was free at {FREE_AT:?}");
    assert_eq!(drained, Ok(()), "the park drained");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    let mut model = first;
    model.extend_from_slice(&data);
    assert!(content == model, "a new mount reads back both writes");
}

/// The script of the end-to-end tests of WAIT-02: the held uploads of the
/// helpers end at 50 s and 100 s (`UPLOADS`: an upload of 50 s, and the
/// second one past the first 60 s of a request); at `LET_GO` the disk is
/// free (the helpers stop), then `after` runs.
fn upload_script(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, mut helpers: Helpers, after: Box<dyn FnOnce() + Send>) -> Script {
    let mut events: Vec<(Duration, Box<dyn FnOnce() + Send>)> = UPLOADS
        .iter()
        .map(|&t| {
            let (slow, fs) = (Arc::clone(&m.slow), Arc::clone(fs));
            let event: Box<dyn FnOnce() + Send> = Box::new(move || end_held_uploads(&slow, &fs, 400 + t));
            (Duration::from_secs(t), event)
        })
        .collect();
    events.push((LET_GO, Box::new(move || {
        helpers.free();
        after();
    })));
    script_on(&m.manual, events)
}

/// WAIT-02 end to end, the request deadline: on a mount (`mount::start`), a
/// request (`fuse_callbacks::request_scope`, a deadline of `stall_limit`)
/// waits for a held step of another writer of the file. The slow backend
/// holds the uploads of the store; they end at 50 s and 100 s, and the disk
/// is free and the holder lets go at 130 s. The deadline of the request
/// slides with each upload end, so the request gets no EIO (not at 60 s).
/// After a clean unmount, a new mount reads back the three writes.
#[test]
fn e2e_a_request_waits_for_a_held_step_while_slow_uploads_end_and_reads_back() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let mut held = Held::start_on(&fs);
    let before = fs.busy_counters().snapshot();
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let release = held.take_release();
    let script = upload_script(&m, &fs, helpers, Box::new(move || release.run()));
    let waiter = seeded(3, CHUNK);
    let r = m.manual.drive(STEP, LET_GO + 2 * LIMIT, || {
        let _scope = crate::fuse_callbacks::request_scope(&fs);
        fs.test_write(held.other, 2 * CHUNK as u64, &waiter)
    });
    let at = m.manual.now();
    let delta = fs.busy_counters().snapshot();
    m.manual.advance_until(STEP, 2 * LIMIT, || script.ended());
    script.join();
    let holder = held.join_on(&m.manual, &fs);
    let released = (fs.test_release(held.ino, held.other), fs.test_release(held.ino, held.fh));
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("held");
    assert_eq!(r, Ok(CHUNK as u32), "the request got {r:?} at {at:?}: its deadline must slide while slow uploads end");
    assert!(at >= LET_GO, "the request ended at {at:?}, before the holder let go at {LET_GO:?}");
    assert_eq!(
        (delta.request_deadline, delta.step_wait),
        (before.request_deadline, before.step_wait),
        "a wait that ends well counts no request_deadline and no step_wait"
    );
    assert_eq!(holder, Ok(CHUNK as u32), "the holder write");
    assert_eq!(released, (Ok(()), Ok(())), "the releases");
    assert!(committed, "the unmount commits");
    assert!(content == held.model(Some(&waiter)), "a new mount reads back the three writes");
}

/// WAIT-02 end to end, the commit-gate wait: on a mount, a commit (as
/// `file_fence` does it: the head, the exclusive gate, `commit_cut`) holds
/// the gate while the slow backend holds its pack upload until 130 s. A
/// request (`request_scope`) waits for the gate, then writes. Other uploads
/// of the store end at 50 s and 100 s. The gate wait goes on while they end,
/// gets the gate when the commit ends, and the write completes. After a
/// clean unmount, a new mount reads back both writes.
#[test]
fn e2e_a_request_waits_for_the_gate_behind_a_commit_with_slow_uploads_and_reads_back() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "gated", 0o644, 0, 0, 0).unwrap();
    let first = seeded(1, CHUNK);
    assert_eq!(fs.test_write(fh, 0, &first), Ok(CHUNK as u32));
    // An object in the open pack: the sync of the commit uploads a pack.
    fs.content().put(&seeded(7, 4 << 10)).expect("a put before the commit");
    let before = fs.busy_counters().snapshot();
    m.slow.commit_hold.store(true, Ordering::SeqCst);
    let (gate_tx, gate) = channel::<()>();
    let (result_tx, result) = channel();
    let (f, clock) = (Arc::clone(&fs), fs.clock());
    let commit = std::thread::Builder::new()
        .name(COMMIT_THREAD.to_string())
        .spawn(move || {
            // The clock waits for the commit while it runs (not while its upload sleeps).
            let _track = clock.track("the commit of the test");
            let r = {
                let _head = f.hold_head();
                let _all = f.gate_exclusive();
                gate_tx.send(()).ok();
                f.commit_cut().map(|_| ()).map_err(|e| format!("{e:?}"))
            };
            result_tx.send(r).ok();
        })
        .unwrap();
    rt::within(&gate).expect("the commit holds the gate");
    rt::until("the commit uploads a pack into the held backend", || m.slow.held() >= 1);
    // The commit holds one upload slot; the helpers fill the other one.
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let slow = Arc::clone(&m.slow);
    let script = upload_script(&m, &fs, helpers, Box::new(move || slow.commit_hold.store(false, Ordering::SeqCst)));
    let second = seeded(2, CHUNK);
    let r = m.manual.drive(STEP, LET_GO + 2 * LIMIT, || {
        let _scope = crate::fuse_callbacks::request_scope(&fs);
        let admit = fs.throttle_write();
        match fs.gate_shared_bounded() {
            Ok(_op) => crate::handlers::handle_write_admitted(&fs, fh, CHUNK as u64, &second, 0, admit),
            Err(e) => WriteResult::Error(e),
        }
    });
    let at = m.manual.now();
    let delta = fs.busy_counters().snapshot();
    // The script first: a request that ended early (a bug) does not keep
    // the commit in its hold.
    m.manual.advance_until(STEP, 2 * LIMIT, || script.ended());
    script.join();
    let committed_first = await_on(&m.manual, &result, LIMIT);
    rt::until("the commit thread ended", || commit.is_finished());
    commit.join().expect("the commit thread");
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("gated");
    assert!(matches!(r, WriteResult::Ok(n) if n as usize == CHUNK), "the request got {r:?} at {at:?}: its gate wait must go on while slow uploads end");
    assert!(at >= LET_GO, "the request ended at {at:?}, before the commit let go of the gate at {LET_GO:?}");
    assert_eq!(delta.gate_deadline, before.gate_deadline, "a gate wait that ends well counts no gate_deadline");
    assert_eq!(committed_first, Ok(()), "the commit that held the gate");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    let mut model = first;
    model.extend_from_slice(&second);
    assert!(content == model, "a new mount reads back both writes");
}

/// WAIT-02 end to end, the wait for park space: on a mount, the park of the
/// test is full (a filler of 1024 bytes in a park of 1024 bytes). A write
/// in a request (`request_scope`) meets the busy store (both upload slots
/// wait in the slow backend), so it must be parked, and it waits for space.
/// The held uploads end at 50 s and 100 s; at 130 s the disk is free and the
/// filler ends. The write is admitted (not given up at 60 s), its retry
/// completes, and a new mount reads back both writes.
#[test]
fn e2e_a_write_that_waits_for_park_space_while_slow_uploads_end_completes_and_reads_back() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let park = small_park_on(&fs, 1024).with_slot_yield(Some(RIG_HAND_BACK));
    let filler = Filler::start_on(&fs, &m.manual, &park);
    let (ino, fh) = fs.test_create(1, "spaced", 0o644, 0, 0, 0).unwrap();
    let first = seeded(1, CHUNK);
    assert_eq!(fs.test_write(fh, 0, &first), Ok(CHUNK as u32));
    let before = fs.busy_counters().snapshot();
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let end = Arc::clone(&filler.end);
    let script = upload_script(&m, &fs, helpers, Box::new(move || end.store(true, Ordering::SeqCst)));
    let data = seeded(6, CHUNK);
    let attempt = move |fs: &SliceFsFilesystem, data: &[u8]| {
        let admit = fs.throttle_write();
        let _op = fs.gate_shared();
        crate::handlers::handle_write_admitted(fs, fh, CHUNK as u64, data, 0, admit)
    };
    let (done, reply) = reply_on::<WriteResult>(&fs);
    let (fs2, d2) = (Arc::clone(&fs), data.clone());
    m.manual.drive(STEP, LET_GO + 2 * LIMIT, || {
        let _scope = crate::fuse_callbacks::request_scope(&fs);
        retry_or_park(&fs, &park, "write", ino, data.len(), || attempt(&fs, &data), move || Box::new(move || attempt(&fs2, &d2)), done);
    });
    let admitted = m.manual.now();
    let space_waits = park.space_waits();
    let (r, at) = await_on(&m.manual, &reply, LIMIT);
    let delta = fs.busy_counters().snapshot();
    m.manual.advance_until(STEP, 2 * LIMIT, || script.ended());
    script.join();
    let filled = filler.finish_on(&m.manual);
    drain_on(&m.manual, &park);
    drop(park);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("spaced");
    assert!(space_waits >= 1, "the write did not wait for park space: the test did not run the case");
    assert!(admitted >= LET_GO, "the wait for space ended at {admitted:?}, before the filler ended at {LET_GO:?}");
    assert!(matches!(r, WriteResult::Ok(n) if n as usize == CHUNK), "the write got {r:?} at {at:?}: its wait for park space must go on while slow uploads end");
    assert_eq!(
        (delta.parked_queue_space, delta.request_deadline, delta.busy_limit),
        (before.parked_queue_space, before.request_deadline, before.busy_limit),
        "a wait that ends well counts no parked_queue_space, request_deadline or busy_limit"
    );
    assert!(matches!(filled, EmptyResult::Ok), "the filler ends well: {filled:?}");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    let mut model = first;
    model.extend_from_slice(&data);
    assert!(content == model, "a new mount reads back both writes");
}

// ── Phase 70 (#734): the engine slot wait on a mount ─────────────────────────

/// The hand-back of the park of a mount (ENG-03, owner decision 2026-12-23):
/// a request whose put waits this long for a slot goes to the park.
const HAND_BACK: Duration = Duration::from_secs(10);

/// The name of the thread of the first attempt of a parked write.
const FIRST: &str = "the first attempt of the test";

/// One held upload ends (progress of the store), the hold comes back, and
/// the helpers fill both slots again. An event of a script: the clock does
/// not move in it.
fn end_one_upload(slow: &SlowBackend, fs: &SliceFsFilesystem) {
    let before = fs.content().progress();
    slow.hold(false);
    rt::until_with("a held upload ended", || slow.state(), || fs.content().progress() != before);
    slow.hold(true);
    rt::until_with("the helpers fill both upload slots again", || slow.state(), || slow.held() >= 2);
}

/// The script of the Phase 70 end-to-end tests, from `t0`: one held upload
/// ends at 59 s and one at 118 s, and the disk is free at 150 s.
fn eng_script(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, t0: Duration, mut helpers: Helpers) -> Script {
    let end = |n: u32| -> (Duration, Box<dyn FnOnce() + Send>) {
        let (slow, fs) = (Arc::clone(&m.slow), Arc::clone(fs));
        (t0 + ROUND * n, Box::new(move || end_one_upload(&slow, &fs)))
    };
    script_on(&m.manual, vec![end(1), end(2), (t0 + FREE_AT, Box::new(move || helpers.free()))])
}

/// ENG-03 end to end, case 2 of `store_in` (a large object with background
/// uploads): on a mount, both large slots wait in the slow backend. A write
/// of 64 KiB (chunks of 8 KiB and more are large objects) runs through
/// `retry_or_park` with the park of the mount. Its first attempt hands back
/// at 10 s: `retry_or_park` returns with no reply, and the request thread is
/// free. Held uploads end at 59 s and 118 s; the disk is free at 150 s. The
/// parked write completes, and a new mount reads the file back. On the base
/// the first attempt waits with no limit, off the clock, on the request
/// thread, and is not parked.
#[test]
fn e2e_eng03_a_big_chunk_write_hands_back_parks_completes_and_reads_back() {
    // The default pack size: no ordinary pack fills in this test, so no
    // request or park thread uploads into the held backend (a wait off the
    // clock); only the large slots are full.
    let m = slow_mount_with(storage_engine::Tuning {
        large_object_min: 8 << 10,
        large_seals_in_flight: Some(2),
        ..storage_engine::Tuning::default()
    });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let park = Arc::new(RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap());
    let (ino, fh) = fs.test_create(1, "big", 0o644, 0, 0, 0).unwrap();
    // Large objects of the helpers fill both large slots. The helpers have
    // no hand-back, so only the first attempt can hand back.
    let helpers = Helpers::start_waiting(&m, &fs, 16 << 10);
    let data = seeded(7, CHUNK);
    let attempt = move |fs: &SliceFsFilesystem, data: &[u8]| {
        let admit = fs.throttle_write();
        let _op = fs.gate_shared();
        crate::handlers::handle_write_admitted(fs, fh, 0, data, 0, admit)
    };
    let (done, reply) = {
        let (tx, rx) = channel();
        let clock = fs.clock();
        (move |r: WriteResult| tx.send((r, clock.now())).unwrap_or(()), rx)
    };
    let retries = fs.store_busy_retries();
    let yields = fs.content().slot_yields();
    let t0 = m.manual.now();
    let (back_tx, back) = channel();
    let (fs1, park1, d1, clock) = (Arc::clone(&fs), Arc::clone(&park), data.clone(), fs.clock());
    let first = std::thread::Builder::new()
        .name(FIRST.to_string())
        .spawn(move || {
            let (fs2, d2) = (Arc::clone(&fs1), d1.clone());
            retry_or_park(&fs1, &park1, "write", ino, d1.len(), || attempt(&fs1, &d1), move || Box::new(move || attempt(&fs2, &d2)), done);
            back_tx.send(clock.now()).ok();
        })
        .unwrap();
    let waits = || m.manual.describe().contains(&format!("{FIRST} until"));
    rt::until("the first attempt did not hand back at 10 s: it does not wait for a slot on the clock (a wait with no limit)", || {
        waits() || first.is_finished()
    });
    assert!(waits(), "the first attempt returned with no wait for a slot: the test did not run the case");
    let script = eng_script(&m, &fs, t0, helpers);
    // The clock moves one step at a time while the first attempt waits on
    // it; when it has left its wait, the test waits for its return.
    let mut back_at = None;
    for _ in 0..(HAND_BACK + 2 * STEP).as_secs() {
        if !waits() {
            back_at = rt::within(&back).ok();
            break;
        }
        m.manual.advance(STEP);
    }
    let back_at = back_at.unwrap_or_else(|| panic!("the first attempt did not hand back at 10 s: it still waits at {:?}", m.manual.now() - t0));
    let parked = reply.try_recv().is_err();
    let met_busy = fs.store_busy_retries() > retries;
    let yielded = fs.content().slot_yields() - yields;
    let mut got = None;
    // The held writes and the clock waits when the reply came (for the
    // failure text).
    let mut at_reply = String::new();
    let state = || format!("progress {}; busy {:?}; failed {}; {}", fs.content().progress(), fs.busy_counters().snapshot(), fs.content().is_failed(), m.slow.state());
    for _ in 0..(4 * LIMIT).as_secs() {
        got = got.take().or_else(|| reply.try_recv().ok());
        if got.is_some() {
            at_reply = state();
            break;
        }
        m.manual.advance(STEP);
    }
    assert!(got.is_some(), "the parked write did not reply in {:?}: {}", 4 * LIMIT, state());
    m.manual.advance_until(STEP, 4 * LIMIT, || script.ended());
    m.manual.advance_until(STEP, LIMIT, || park.is_empty());
    let drained = park.close_and_drain(LIMIT);
    first.join().expect("the thread of the first attempt");
    drop(park);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("big");
    let (r, at) = got.unwrap();
    let handed = back_at - t0;
    assert!(handed >= HAND_BACK && handed <= HAND_BACK + STEP, "the first attempt returned at {handed:?}: the hand-back is at {HAND_BACK:?}");
    assert!(parked, "the first attempt replied: it must hand back and park");
    assert!(met_busy, "the first attempt did not meet a busy store: the test did not run the case");
    assert_eq!(yielded, 1, "one put handed back when the first attempt returned");
    assert!(matches!(r, WriteResult::Ok(n) if n as usize == CHUNK), "the parked write got {r:?} at {at:?}; at the reply: {at_reply}");
    assert!(at >= t0 + ROUND, "the parked write completed at {at:?}, before the first upload end");
    assert_eq!(drained, Ok(()), "the park drained");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// ENG-03 / D-07 end to end (Phase 70 D-10, rewritten by Plan 71-06): a
/// release now has a park, so it hands back like write, flush and fsync.
/// Both upload slots wait in the slow backend and the open pack is full;
/// the release of a dirty file must put. The release request runs with the
/// park of the mount (`SLOT_YIELD`). Its first attempt hands back at 10 s:
/// one put hands back, the release parks the rest of its work and replies
/// `Ok` (no error, no wait for the uploads). At 59 s the held uploads end,
/// the helpers stop, and the disk is free. The parked item then finalizes
/// the file, and a new mount reads it back. Phase 70 had the one-try
/// release here: no hand-back, `Ok` only after the upload end at 59 s.
///
/// The event at 59 s does not wait for the release. While an event runs, the
/// clock does not move. In one run of the full suite, an event that waited
/// for the release reached its bound (10 s of real time), and the release
/// returned only after the clock moved again. After this event no upload is
/// held and no helper puts, so the parked item uploads its own pack on the
/// retry thread with no wait off the clock.
#[test]
fn e2e_eng03_a_release_on_a_mount_hands_back_parks_and_reads_back() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
    let (ino, fh) = fs.test_create(1, "released", 0o644, 0, 0, 0).unwrap();
    let data = seeded(8, CHUNK);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(CHUNK as u32));
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, 2 * LIMIT, || fill_open_pack(&fs, 1));
    let t0 = m.manual.now();
    // The helpers end in the event, so no put of a helper hands back after it.
    let script = script_on(&m.manual, vec![(t0 + ROUND, Box::new(move || helpers.free()))]);
    // Up to the event the helpers wait in their held uploads: only the
    // release can hand back.
    let yields = fs.content().slot_yields();
    let r = m.manual.drive(STEP, 4 * LIMIT, || crate::fuse_callbacks::release_request_parked(&fs, &park, ino, fh));
    let handed = m.manual.now() - t0;
    let yielded = fs.content().slot_yields() - yields;
    let parked = (park.len(), fs.handle(fh).is_some());
    m.manual.advance_until(STEP, 4 * LIMIT, || script.ended());
    script.join();
    m.manual.advance_until(STEP, 4 * LIMIT, || park.is_empty());
    let done_at = m.manual.now() - t0;
    let cell = fs.test_cell_of(ino);
    let drained = park.close_and_drain(LIMIT);
    let slot_yield = park.slot_yield();
    drop(park);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("released");
    assert_eq!(slot_yield, Some(SLOT_YIELD), "the park of a mount has the hand-back SLOT_YIELD");
    assert!(matches!(r, EmptyResult::Ok), "the release gave {r:?} after {handed:?}: it must hand back, park and reply Ok");
    assert!(handed >= SLOT_YIELD && handed <= SLOT_YIELD + STEP, "the release replied after {handed:?}: the hand-back is at {SLOT_YIELD:?}");
    assert_eq!(yielded, 1, "one put of the release handed back");
    assert_eq!(parked, (1, false), "the release parked the rest of its work and freed its handle");
    assert!(done_at >= ROUND, "the parked item ended after {done_at:?}, before the upload end at {ROUND:?}");
    assert_eq!(cell, None, "the parked item finalized the file");
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// ENG-03 end to end, case 1 of `store_in` (a full pack of many objects): on
/// a mount, both upload slots wait in the slow backend and the open pack is
/// full. A write runs through `retry_or_park` with the park of the mount,
/// whose hand-back is `SLOT_YIELD`. Its first attempt hands back at 10 s:
/// `retry_or_park` returns with no reply, and the request thread is free.
/// At 59 s the held uploads end; a parked attempt waits in the engine and
/// takes a slot that this end frees (the disk stays free until the write
/// replied, so no upload of the parked attempt waits in the hold off the
/// clock). One more held upload ends at 118 s, and the disk is free at
/// 150 s. The write completes, and a new mount reads the file back.
#[test]
fn e2e_eng03_a_write_on_a_mount_hands_back_at_the_park_hand_back_and_reads_back() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
    let (ino, fh) = fs.test_create(1, "handed", 0o644, 0, 0, 0).unwrap();
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let data = seeded(9, CHUNK);
    let attempt = move |fs: &SliceFsFilesystem, data: &[u8]| {
        let admit = fs.throttle_write();
        let _op = fs.gate_shared();
        crate::handlers::handle_write_admitted(fs, fh, 0, data, 0, admit)
    };
    let replied = Arc::new(AtomicBool::new(false));
    let (done, reply) = {
        let (tx, rx) = channel();
        let (clock, replied) = (fs.clock(), Arc::clone(&replied));
        (
            move |r: WriteResult| {
                tx.send((r, clock.now())).unwrap_or(());
                replied.store(true, Ordering::SeqCst);
            },
            rx,
        )
    };
    let yields = fs.content().slot_yields();
    let slot_waits = fs.busy_counters().snapshot().slot_wait;
    let t0 = m.manual.now();
    let first_end: Box<dyn FnOnce() + Send> = {
        let (slow, replied) = (Arc::clone(&m.slow), Arc::clone(&replied));
        Box::new(move || {
            slow.hold(false);
            rt::until("the parked write replied after the held uploads ended", || replied.load(Ordering::SeqCst));
            slow.hold(true);
            rt::until("the helpers fill both upload slots again", || slow.held() >= 2);
        })
    };
    let second_end: Box<dyn FnOnce() + Send> = {
        let (slow, fs) = (Arc::clone(&m.slow), Arc::clone(&fs));
        Box::new(move || end_one_upload(&slow, &fs))
    };
    let mut helpers = helpers;
    let script = script_on(
        &m.manual,
        vec![(t0 + ROUND, first_end), (t0 + 2 * ROUND, second_end), (t0 + FREE_AT, Box::new(move || helpers.free()))],
    );
    let (fs2, d2) = (Arc::clone(&fs), data.clone());
    m.manual.drive(STEP, LIMIT, || {
        retry_or_park(&fs, &park, "write", ino, data.len(), || attempt(&fs, &data), move || Box::new(move || attempt(&fs2, &d2)), done);
    });
    let handed = m.manual.now() - t0;
    let parked = reply.try_recv().is_err();
    let yielded = fs.content().slot_yields() - yields;
    let counted = fs.busy_counters().snapshot().slot_wait - slot_waits;
    let mut got = None;
    m.manual.advance_until(STEP, 4 * LIMIT, || {
        got = got.take().or_else(|| reply.try_recv().ok());
        got.is_some()
    });
    m.manual.advance_until(STEP, 4 * LIMIT, || script.ended());
    m.manual.advance_until(STEP, LIMIT, || park.is_empty());
    let drained = park.close_and_drain(LIMIT);
    let slot_yield = park.slot_yield();
    drop(park);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("handed");
    let (r, at) = got.unwrap();
    assert_eq!(slot_yield, Some(SLOT_YIELD), "the park of a mount has the hand-back SLOT_YIELD");
    assert!(handed >= SLOT_YIELD && handed <= SLOT_YIELD + STEP, "the first attempt returned at {handed:?}: the hand-back is at {SLOT_YIELD:?}");
    assert!(parked, "the first attempt replied: it must hand back and park");
    assert_eq!(yielded, 1, "one put handed back when retry_or_park returned");
    assert!(counted >= 1, "the hand-back did not count on busy.slot_wait");
    assert!(matches!(r, WriteResult::Ok(n) if n as usize == CHUNK), "the parked write got {r:?} at {at:?}");
    assert!(at >= t0 + ROUND, "the parked write completed at {at:?}, before the first upload end");
    assert_eq!(drained, Ok(()), "the park drained");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// ENG-01 / D-02 end to end (the tracer of Plan 70-03): `mount.stall_limit`
/// of the config ends the slot wait of a put. The config sets 7 s. Both
/// upload slots wait in the slow backend, the open pack is full, and no
/// upload ends. The release of a dirty file must put. The test runs the
/// one-try `test_release` (D-04 of Phase 71 keeps it): it has no park, so
/// it has no hand-back (the release request of a mount has a park and
/// hands back since Plan 71-06, D-07). It gives an error at exactly 7 s
/// after its start (one step of the clock), and the stall counts once on
/// `busy.slot_wait`, with no hand-back. The content of the failed release
/// is not checked here (the rel01 tests check it).
#[test]
fn e2e_eng01_the_stall_limit_of_the_config_ends_the_slot_wait_of_a_release_on_a_mount() {
    const STALL: Duration = Duration::from_secs(7);
    let config = crate::Config::builder().mount_stall_limit(STALL.as_secs()).build().unwrap();
    let m = slow_mount_on(config, storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "stalled", 0o644, 0, 0, 0).unwrap();
    assert_eq!(fs.test_write(fh, 0, &seeded(10, CHUNK)), Ok(CHUNK as u32));
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    // After the fill: its hand-back counts on both counts too.
    let yields = fs.content().slot_yields();
    let slot_waits = fs.busy_counters().snapshot().slot_wait;
    let t0 = m.manual.now();
    let r = m.manual.drive(STEP, 4 * STALL, || fs.test_release(ino, fh));
    let at = m.manual.now() - t0;
    let yielded = fs.content().slot_yields() - yields;
    let counted = fs.busy_counters().snapshot().slot_wait - slot_waits;
    helpers.free();
    drop(fs);
    let committed = m.unmount(started);
    assert!(r.is_err(), "the release gave {r:?} after {at:?}: with no upload end it must end at the stall limit of the config");
    assert!(at >= STALL && at <= STALL + STEP, "the release ended after {at:?}: the stall limit of the config is {STALL:?}");
    assert_eq!(counted, 1, "the stall did not count once on busy.slot_wait");
    assert_eq!(yielded, 0, "the one-try release has no park: it must not hand back");
    assert!(committed, "the unmount commits");
}

/// A forced take-over of the branch of the mount of `m`, as the
/// `--force-takeover` open of another process: a second engine store of the
/// same location from the `App` of the rig, and an engine writer that takes
/// the branch of the mount at once. The mount sees it at its next renewal.
/// The caller closes the writer, so the branch is free again.
fn take_over_branch(m: &SlowMount) -> storage_engine::Writer {
    use crate::{HostPlaces, StoreOpener};
    let at = crate::store_spec::StoreSpec::parse(&m.store).unwrap().location();
    let store = m.app.open_store(&at, &crate::OpenMode::bare()).unwrap();
    let branch = m.app.branch().unwrap();
    let take = storage_engine::Take { force: true, ..storage_engine::Take::plain() };
    storage_engine::Writer::open_branch_with(&store, &branch, &mut |_, _| Ok(()), &take).unwrap()
}

/// The name of the thread of the release of the ENG-02 lost-lease test.
const RELEASE: &str = "the release of the test";

/// ENG-02 end to end: a lost lease ends a release that waits for a slot. On
/// a mount, file A is written, released and committed, and file B is dirty.
/// Both upload slots wait in the slow backend and the open pack is full, so
/// the release of B must wait for a slot. The test runs the one-try
/// `test_release` (D-04 of Phase 71 keeps it): it has no park, so no
/// hand-back.
/// At 5 s another writer takes the branch by force. The renew thread of the
/// mount sees the lost lease at its next renewal, and the release ends with
/// an error then: at most `renew_every` and one step after the take-over,
/// not at the stall limit (60 s). The clock stops when the front is failed,
/// so the release must end with no more move of the clock. After the mount
/// stops and the other writer lets the branch go, a new mount reads file A
/// back. On the code before the wake, the release does not end until the
/// stall limit.
#[test]
fn e2e_eng02_a_release_that_waits_for_a_slot_ends_at_the_lease_loss_of_the_mount() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino_a, fh_a) = fs.test_create(1, "kept", 0o644, 0, 0, 0).unwrap();
    let kept = seeded(21, CHUNK);
    assert_eq!(fs.test_write(fh_a, 0, &kept), Ok(CHUNK as u32));
    assert_eq!(fs.test_release(ino_a, fh_a), Ok(()));
    slicefs_traits::MetadataStore::commit(&**fs.meta()).unwrap();
    let (ino_b, fh_b) = fs.test_create(1, "dirty", 0o644, 0, 0, 0).unwrap();
    assert_eq!(fs.test_write(fh_b, 0, &seeded(22, CHUNK)), Ok(CHUNK as u32));
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, 2 * LIMIT, || fill_open_pack(&fs, 1));
    let t0 = m.manual.now();
    let (tx, released) = channel();
    let (fs1, clock) = (Arc::clone(&fs), fs.clock());
    let release = std::thread::Builder::new()
        .name(RELEASE.to_string())
        .spawn(move || {
            let r = fs1.test_release(ino_b, fh_b);
            tx.send((r, clock.now())).ok();
        })
        .unwrap();
    let waits = || m.manual.describe().contains(&format!("{RELEASE} until"));
    rt::until_with("the release waits for a slot on the clock", || m.manual.describe(), || waits() || release.is_finished());
    assert!(waits(), "the release returned with no wait for a slot: the test did not run the case");
    let take_at = t0 + 5 * STEP;
    while m.manual.now() < take_at {
        m.manual.advance(STEP);
    }
    let taker = take_over_branch(&m);
    // The clock moves one step at a time until the renew thread has seen the
    // lost lease (the front is failed); then it stops.
    let every = storage_engine::Tuning::default().renew_every();
    let mut steps = 0u32;
    while !fs.content().is_failed() {
        assert!(m.manual.now() < take_at + every + STEP, "the mount did not see the lost lease within {every:?} of the take-over: {}", m.manual.describe());
        m.manual.advance(STEP);
        steps += 1;
    }
    let seen_at = m.manual.now();
    let (r, at) = match rt::within(&released) {
        Ok(got) => got,
        Err(_) => {
            // For the failure text: the clock moves on (the holds stay) until
            // the release ends.
            let mut late = None;
            m.manual.advance_until(STEP, 2 * LIMIT, || {
                late = late.take().or_else(|| released.try_recv().ok());
                late.is_some()
            });
            panic!(
                "the release did not end when the mount saw the lost lease at {seen_at:?} ({steps} steps after the take-over at {take_at:?}); it ended with {:?}",
                late
            );
        }
    };
    helpers.free();
    release.join().expect("the release thread");
    drop(fs);
    // The final commit of the stop meets the lost lease: not asserted.
    let _ = m.unmount(started);
    taker.close().unwrap();
    let content = m.read_back("kept");
    assert!(r.is_err(), "the release gave {r:?} at {at:?}: the lease of the mount is lost");
    assert!(at >= take_at && at <= take_at + every + STEP, "the release ended at {at:?}: the take-over was at {take_at:?}, the renewal at most {every:?} later");
    assert_eq!(at, seen_at, "the release ended at {at:?}, not when the mount saw the lost lease at {seen_at:?}");
    assert!(content == kept, "a new mount reads file A back");
}

/// The name of the thread of the put of the ENG-02 close test.
const PUT: &str = "the put of the test";

/// ENG-02 end to end: `close()` of the front of a mount wakes a put that
/// waits for a slot. On a mount, file A is written, released and committed.
/// Both upload slots wait in the slow backend and the open pack is full. A
/// test thread puts an object through the front of the mount; it waits for
/// a slot. Another thread calls `close()` of that front. The put ends with
/// an error at once, with no move of the clock. When the hold ends,
/// `close()` returns Ok. A new mount reads file A back. A real unmount stops
/// each request and the flusher before `close()`, so only a thread that
/// uses the front itself (a program, a test) can wait in `close()`. On the
/// code before the wake, the put does not end.
#[test]
fn e2e_eng02_close_of_the_mount_front_wakes_a_waiting_put_and_the_committed_data_reads_back() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino_a, fh_a) = fs.test_create(1, "kept", 0o644, 0, 0, 0).unwrap();
    let kept = seeded(31, CHUNK);
    assert_eq!(fs.test_write(fh_a, 0, &kept), Ok(CHUNK as u32));
    assert_eq!(fs.test_release(ino_a, fh_a), Ok(()));
    slicefs_traits::MetadataStore::commit(&**fs.meta()).unwrap();
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, 2 * LIMIT, || fill_open_pack(&fs, 1));
    let (tx, put_done) = channel();
    let (fs1, clock) = (Arc::clone(&fs), fs.clock());
    let put = std::thread::Builder::new()
        .name(PUT.to_string())
        .spawn(move || {
            let r = fs1.content().put(&seeded(32, 4 << 10)).map(|_| ()).map_err(|e| e.to_string());
            tx.send((r, clock.now())).ok();
        })
        .unwrap();
    let waits = || m.manual.describe().contains(&format!("{PUT} until"));
    rt::until_with("the put waits for a slot on the clock", || m.manual.describe(), || waits() || put.is_finished());
    assert!(waits(), "the put returned with no wait for a slot: the test did not run the case");
    let t = m.manual.now();
    let (ctx, closed) = channel();
    let fs2 = Arc::clone(&fs);
    let closer = std::thread::Builder::new().name("the close of the test".to_string()).spawn(move || ctx.send(fs2.content().close().map_err(|e| e.to_string())).ok()).unwrap();
    let (r, at) = match rt::within(&put_done) {
        Ok(got) => got,
        Err(_) => panic!("the put did not end at close() of the front: {}", m.manual.describe()),
    };
    helpers.free();
    let c = rt::within(&closed);
    put.join().expect("the put thread");
    closer.join().expect("the close thread");
    drop(fs);
    // The final commit of the stop meets a closed front: not asserted.
    let _ = m.unmount(started);
    let content = m.read_back("kept");
    assert!(r.is_err(), "the put gave {r:?} at {at:?}: close() must end it with an error");
    assert_eq!(at, t, "the put ended at {at:?}: the clock moved from {t:?}");
    assert_eq!(c, Ok(Ok(())), "close() did not return Ok after the hold ended");
    assert!(content == kept, "a new mount reads file A back");
}

/// 1 MiB.
const MIB: usize = 1 << 20;

/// The names of the threads of the two writes of the `WINDOW` test.
const WRITES: [&str; 2] = ["the first big-chunk write of the test", "the second big-chunk write of the test"];

/// ENG-02 / SC3 end to end (`WINDOW`): two big-chunk writes on a mount do
/// not wait one behind the other. The store has the chunk profile
/// 1/2/4 MiB, so each chunk is a large object and each cut copies its window
/// through `WINDOW`. While the slots are free, each of two files gets 4 MiB
/// less 64 KiB: no cut yet. Then helpers fill both large slots with held
/// uploads. A write of 128 KiB to each file (each on its own thread, through
/// `retry_or_park` with the park of the mount) brings the held bytes past
/// the largest chunk, so its cut needs a large slot. Both writes wait for a
/// slot on the clock at the same time, and both hand back at 10 s: no thread
/// waits behind `WINDOW`. Held uploads end at 59 s and 118 s, and the disk
/// is free at 150 s. Both parked writes complete, and a new mount reads both
/// files back. Before the `WINDOW` loop, the cut of the first write held
/// `WINDOW` while its put waited, so the second write waited off the clock,
/// on the `WINDOW` lock.
#[test]
fn e2e_eng02_two_big_chunk_writes_on_a_mount_both_hand_back_at_10_s_and_read_back() {
    const HEAD: usize = 4 * MIB - CHUNK;
    const TAIL: usize = 2 * CHUNK;
    let profile = chunk_store::ChunkProfile::new(MIB as u32, 2 * MIB as u32, 4 * MIB as u32).unwrap();
    let m = slow_mount_full(
        crate::Config::default(),
        storage_engine::Tuning { large_seals_in_flight: Some(2), ..storage_engine::Tuning::default() },
        Some(profile),
    );
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let park = Arc::new(RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap());
    let names = ["first", "second"];
    let files: Vec<(u64, u64)> = names.iter().map(|n| fs.test_create(1, n, 0o644, 0, 0, 0).unwrap()).collect();
    let heads: Vec<Vec<u8>> = (0..2).map(|i| seeded(40 + i, HEAD)).collect();
    for ((_, fh), head) in files.iter().zip(&heads) {
        assert_eq!(fs.test_write(*fh, 0, head), Ok(HEAD as u32), "the first write (no cut yet)");
    }
    // Large objects of the helpers fill both large slots. The helpers have
    // no hand-back, so only the two writes can hand back.
    let helpers = Helpers::start_waiting(&m, &fs, MIB + (4 << 10));
    let tails: Vec<Vec<u8>> = (0..2).map(|i| seeded(50 + i, TAIL)).collect();
    let yields = fs.content().slot_yields();
    let t0 = m.manual.now();
    let mut backs = Vec::new();
    let mut replies = Vec::new();
    let mut threads = Vec::new();
    for (i, &(ino, fh)) in files.iter().enumerate() {
        let attempt = move |fs: &SliceFsFilesystem, data: &[u8]| {
            let admit = fs.throttle_write();
            let _op = fs.gate_shared();
            crate::handlers::handle_write_admitted(fs, fh, HEAD as u64, data, 0, admit)
        };
        let (tx, reply) = channel();
        let clock = fs.clock();
        let done = move |r: WriteResult| tx.send((r, clock.now())).unwrap_or(());
        let (back_tx, back) = channel();
        let (fs1, park1, d1, clock) = (Arc::clone(&fs), Arc::clone(&park), tails[i].clone(), fs.clock());
        threads.push(
            std::thread::Builder::new()
                .name(WRITES[i].to_string())
                .spawn(move || {
                    let (fs2, d2) = (Arc::clone(&fs1), d1.clone());
                    retry_or_park(&fs1, &park1, "write", ino, d1.len(), || attempt(&fs1, &d1), move || Box::new(move || attempt(&fs2, &d2)), done);
                    back_tx.send(clock.now()).ok();
                })
                .unwrap(),
        );
        backs.push(back);
        replies.push(reply);
    }
    let waits = |i: usize| m.manual.describe().contains(&format!("{} until", WRITES[i]));
    // Both writes wait for a large slot on the clock before the clock moves.
    // A write that waits for `WINDOW` waits off the clock.
    rt::until_with(
        "both big-chunk writes wait for a large slot on the clock (a write that waits for WINDOW behind the other does not)",
        || m.manual.describe(),
        || (waits(0) || threads[0].is_finished()) && (waits(1) || threads[1].is_finished()),
    );
    assert!(waits(0) && waits(1), "a write returned with no wait for a slot: the test did not run the case");
    let script = eng_script(&m, &fs, t0, helpers);
    // The clock moves one step at a time while a write waits on it; when a
    // write has left its wait, the test waits for its return.
    let mut back_at: [Option<Duration>; 2] = [None, None];
    let mut parked = [false; 2];
    for _ in 0..(2 * HAND_BACK + 2 * STEP).as_secs() {
        for i in 0..2 {
            if back_at[i].is_none() && !waits(i) {
                back_at[i] = rt::within(&backs[i]).ok();
                parked[i] = replies[i].try_recv().is_err();
            }
        }
        if back_at.iter().all(Option::is_some) {
            break;
        }
        m.manual.advance(STEP);
    }
    let handed: Vec<Duration> = back_at
        .iter()
        .enumerate()
        .map(|(i, b)| b.unwrap_or_else(|| panic!("write {i} did not hand back: it still waits at {:?}", m.manual.now() - t0)) - t0)
        .collect();
    let yielded = fs.content().slot_yields() - yields;
    let mut got: [Option<(WriteResult, Duration)>; 2] = [None, None];
    let state = || format!("progress {}; busy {:?}; failed {}; {}", fs.content().progress(), fs.busy_counters().snapshot(), fs.content().is_failed(), m.slow.state());
    m.manual.advance_until(STEP, 4 * LIMIT, || {
        for i in 0..2 {
            got[i] = got[i].take().or_else(|| replies[i].try_recv().ok());
        }
        got.iter().all(Option::is_some)
    });
    let at_reply = state();
    m.manual.advance_until(STEP, 4 * LIMIT, || script.ended());
    m.manual.advance_until(STEP, LIMIT, || park.is_empty());
    let drained = park.close_and_drain(LIMIT);
    for t in threads {
        t.join().expect("the thread of a write");
    }
    drop(park);
    let released: Vec<_> = files.iter().map(|&(ino, fh)| fs.test_release(ino, fh)).collect();
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back_all(&names, HEAD + TAIL);
    for (i, h) in handed.iter().enumerate() {
        assert!(*h >= HAND_BACK && *h <= HAND_BACK + STEP, "write {i} returned at {h:?}: the hand-back is at {HAND_BACK:?} for both writes");
    }
    assert_eq!(parked, [true, true], "a write replied: each must hand back and park");
    assert_eq!(yielded, 2, "each write handed back once");
    for (i, g) in got.iter().enumerate() {
        let (r, at) = g.as_ref().unwrap();
        assert!(matches!(r, WriteResult::Ok(n) if *n as usize == TAIL), "parked write {i} got {r:?} at {at:?}; at the reply: {at_reply}");
    }
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(released.iter().all(Result::is_ok), "the releases: {released:?}");
    assert!(committed, "the unmount commits");
    for i in 0..2 {
        let mut want = heads[i].clone();
        want.extend_from_slice(&tails[i]);
        assert!(content[i] == want, "a new mount reads file {} back", names[i]);
    }
}

// ── The final commit at destroy on a busy store (D-28) ──────────────────────

/// The stall limit of the destroy tests (`mount.stall_limit` of the config):
/// the slot wait of a put on the destroy thread ends after it.
const DESTROY_STALL: Duration = Duration::from_secs(7);

/// The time after the start of [`busy_destroy`] at which the disk is free:
/// after the give-up of the first finalize (one stall limit and the first
/// step of the drive), and long before a second finalize would give up.
const DESTROY_FREE: Duration = Duration::from_secs(DESTROY_STALL.as_secs() + 4);

/// A slow mount whose config stall limit is [`DESTROY_STALL`].
fn destroy_mount() -> SlowMount {
    let config = crate::Config::builder().mount_stall_limit(DESTROY_STALL.as_secs()).build().unwrap();
    slow_mount_on(config, storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() })
}

/// What [`busy_destroy`] saw.
struct BusyDestroy {
    /// The result of `shutdown` (the final commit was made).
    committed: bool,
    /// The slot waits that ended at the stall limit in the destroy work.
    slot_waits: u64,
    /// The clock time of the destroy work.
    took: Duration,
}

/// The destroy work of a mount: the FUSE `destroy` callback
/// (`MountedFs::destroy`: the own stop flag, the drains, then `shutdown`),
/// while both upload slots wait in the held backend of `helpers` and the
/// open pack is full. The disk is free four steps after one stall limit
/// ([`DESTROY_FREE`]): a put of the finalize of an open file gives up at the
/// stall limit (no upload ends), and a put of the final commit after it
/// waits for the free disk and succeeds (a slow upload), well within its
/// own stall limit.
fn busy_destroy(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, helpers: Helpers) -> BusyDestroy {
    busy_destroy_with(m, fs, helpers, Vec::new())
}

/// `busy_destroy` with more events of the script: each runs at its time
/// after the start of the destroy work (before [`DESTROY_FREE`]).
fn busy_destroy_with(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, helpers: Helpers, events: Vec<(Duration, Box<dyn FnOnce() + Send>)>) -> BusyDestroy {
    busy_destroy_freed_at(m, fs, helpers, events, DESTROY_FREE)
}

/// [`busy_destroy_with`] with the free of the disk at `free_at` after the
/// start of the destroy work.
fn busy_destroy_freed_at(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, mut helpers: Helpers, events: Vec<(Duration, Box<dyn FnOnce() + Send>)>, free_at: Duration) -> BusyDestroy {
    m.manual.drive(STEP, LIMIT, || fill_open_pack(fs, 7));
    let before = fs.busy_counters().snapshot().slot_wait;
    let t0 = m.manual.now();
    let mut events: Vec<(Duration, Box<dyn FnOnce() + Send>)> = events.into_iter().map(|(at, e)| (t0 + at, e)).collect();
    events.push((t0 + free_at, Box::new(move || helpers.free())));
    let script = script_on(&m.manual, events);
    let committed = m.manual.drive(STEP, 4 * DESTROY_STALL, || {
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(fs), None));
        fs.final_commit_ok()
    });
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 4 * DESTROY_STALL, || script.ended());
    script.join();
    BusyDestroy { committed, slot_waits: fs.busy_counters().snapshot().slot_wait - before, took }
}

/// A create through the handler (its record goes into the write log).
fn create_logged(fs: &SliceFsFilesystem, name: &str) -> (u64, u64) {
    match crate::handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        crate::handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        crate::handlers::CreateResult::Error(e) => panic!("create {name}: errno {e}"),
    }
}

/// A write through the handler (its record goes into the write log).
fn write_logged(fs: &SliceFsFilesystem, fh: u64, offset: u64, data: &[u8]) {
    let r = crate::handlers::handle_write(fs, fh, offset, data);
    assert!(matches!(r, WriteResult::Ok(n) if n as usize == data.len()), "write at {offset}: {r:?}");
}

impl SlowMount {
    /// `mount::start` with the arguments `args` and no FUSE; the lines of
    /// the start go nowhere.
    fn start_args(&self, args: &crate::mount::StartArgs) -> crate::mount::Started {
        let quiet: crate::lease::Sink = Arc::new(|_: &str| {});
        crate::mount::start_with_lines(&self.app, &self.store, args, None, quiet).unwrap()
    }

    /// Mount again (the start replays a write log that a mount left) and
    /// read the file `name` of the root, then unmount. An error is a text,
    /// so the failure text of a test shows what the next mount saw.
    fn try_read_back(&self, name: &str) -> Result<Vec<u8>, String> {
        self.try_read_back_to(name, Arc::new(|_: &str| {}))
    }

    /// [`SlowMount::try_read_back`] that gives each line of the start to
    /// `lines` (for example the `Replayed` line of a replay).
    fn try_read_back_to(&self, name: &str, lines: crate::lease::Sink) -> Result<Vec<u8>, String> {
        let args = crate::mount::StartArgs::default();
        let started = self
            .manual
            .drive(STEP, LIMIT, || crate::mount::start_with_lines(&self.app, &self.store, &args, None, lines))
            .map_err(|e| format!("the next mount failed: {e}"))?;
        let r = match crate::handlers::handle_lookup(&started.fs, 1, name) {
            crate::handlers::EntryResult::Ok(ino, _) => started.fs.test_read(ino, 0, 1 << 20).map_err(|e| format!("read {name}: errno {e}")),
            crate::handlers::EntryResult::Error(e) => Err(format!("lookup {name}: errno {e}")),
        };
        let committed = self.unmount(started);
        if !committed {
            return Err(format!("the unmount after the read of {name} did not commit (read: {r:?})"));
        }
        r
    }
}

/// D-28 end to end: a program still has two written files open when the
/// mount ends (a stop signal, a forced unmount). The destroy work finalizes
/// the open files, and the put of the first one meets a busy store: both
/// upload slots wait in the slow backend and no upload ends for the stall
/// limit. The disk is free after that, so the final commit could be made.
/// It must not be made: a commit covers the write log, and the bytes of the
/// open file are in no commit. The destroy work stops at the first error
/// (one stall limit, not one for each file). The mount must end with the
/// final commit failed ("the next mount replays a write log"), and the next
/// mount reads both whole files.
#[test]
fn e2e_a_busy_finalize_at_destroy_keeps_the_write_log_and_the_next_mount_reads_back() {
    let m = destroy_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    // The flusher is not the subject: with no pass it does not store the
    // files before the destroy work, and its join in `shutdown` does not
    // wait for a step of its own on the busy store.
    fs.test_pause_flusher(true);
    let files = [("open.bin", seeded(21, CHUNK)), ("other.bin", seeded(22, CHUNK))];
    for (name, data) in &files {
        let (_ino, fh) = create_logged(&fs, name);
        write_logged(&fs, fh, 0, data);
    }
    // No release: the program still has the files open at the unmount.
    let helpers = Helpers::start(&m, &fs);
    let d = busy_destroy(&m, &fs, helpers);
    drop(fs);
    let report = started.stop();
    // #846 review IN-05: the log stays for the next mount, and so does the
    // lease of the branch, as after a crash.
    let lease = lease_of_the_branch(&m);
    let contents: Vec<_> = files.iter().map(|(name, _)| m.try_read_back(name)).collect();
    let seen = |i: usize| match &contents[i] {
        Ok(c) => format!("{}: {} bytes, equal={}", files[i].0, c.len(), *c == files[i].1),
        Err(e) => format!("{}: {e}", files[i].0),
    };
    eprintln!("busy destroy: committed={} slot_waits={} took={:?}; report={report:?}; next mount: {}; {}", d.committed, d.slot_waits, d.took, seen(0), seen(1));
    // The case ran: the finalize waited one stall limit and gave up.
    assert!(d.slot_waits >= 1 && d.took >= DESTROY_STALL, "no put of the destroy work met the stall limit: the store was not busy for it ({} slot waits in {:?})", d.slot_waits, d.took);
    assert!(!d.committed, "the final commit was made after a finalize that failed: it covers the write log of the open file");
    // One stall limit and the first step of the drive; a second finalize
    // would end at the free disk (`DESTROY_FREE`) or later.
    assert!(d.took <= DESTROY_STALL + 2 * STEP, "the destroy work took {:?}: after the first error it must not finalize the other file", d.took);
    assert!(report.final_commit_failed, "the stop must report the failed final commit (exit code 1): {report:?}");
    let text = report.result().expect_err("a failed final commit is an error of the mount").to_string();
    assert!(text.contains("the next mount replays a write log"), "{text}");
    for (i, (_, data)) in files.iter().enumerate() {
        assert!(contents[i].as_ref().is_ok_and(|c| c == data), "the next mount must read back the {} bytes of each open file: {}", data.len(), seen(i));
    }
    assert!(lease.is_some(), "an unmount that leaves the write log must keep the lease of the branch (#846 review IN-05)");
    assert!(text.contains(crate::filesystem::LEASE_STAYS), "{text}");
}

/// The writer of the lease of the branch of the mounts of `m` now (`None`:
/// no lease).
fn lease_of_the_branch(m: &SlowMount) -> Option<String> {
    let branch = crate::HostPlaces::branch(&m.app).unwrap();
    let refs = crate::open::ref_map(&m.app, &m.store).unwrap();
    let info = refs.list(&[metadata::names::RefKind::Branch]).unwrap().into_iter().find(|i| i.engine_name == branch)?;
    refs.writer(&info).map(|w| format!("{w:?}"))
}

/// D-28 end to end, fsync'd bytes: a program changes the start of an
/// existing file (an overlay), fsyncs (the bytes are durable only through
/// the write log: an fsync puts no overlay into the manifest), and closes.
/// The release meets a busy store and fails, so the dirty file stays in the
/// map (WR-04) for the destroy work. The finalize at destroy meets the busy
/// store too: since plan 71-18 it ends busy at once, because the store made
/// no progress since the release gave up. The final commit must not be
/// made, and the next mount reads the fsync'd bytes.
#[test]
fn e2e_fsynced_overlay_bytes_survive_a_busy_release_and_a_busy_destroy() {
    const PATCH: usize = 4 << 10;
    let m = destroy_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    // The flusher is not the subject (see the test above): no pass of it
    // stores the dirty file that the failed release leaves.
    fs.test_pause_flusher(true);
    let base = seeded(31, CHUNK);
    let (ino, fh) = create_logged(&fs, "db.bin");
    write_logged(&fs, fh, 0, &base);
    assert!(matches!(crate::handlers::handle_release(&fs, ino, fh), EmptyResult::Ok), "the release of the first version");
    let crate::handlers::OpenResult::Ok(fh, true) = crate::handlers::handle_open(&fs, ino, libc::O_RDWR) else { panic!("open db.bin for write") };
    let patch = seeded(32, PATCH);
    write_logged(&fs, fh, 0, &patch);
    let synced = crate::handlers::handle_fsync(&fs, ino, fh);
    assert!(matches!(synced, EmptyResult::Ok), "the fsync: {synced:?}");
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    // The close of the program: the release waits one stall limit for a slot.
    let released = m.manual.drive(STEP, 4 * DESTROY_STALL, || crate::handlers::handle_release(&fs, ino, fh));
    let d = busy_destroy(&m, &fs, helpers);
    drop(fs);
    let report = started.stop();
    let content = m.try_read_back("db.bin");
    let mut model = base;
    model[..PATCH].copy_from_slice(&patch);
    eprintln!(
        "busy release + busy destroy: release={released:?} committed={} slot_waits={} took={:?}; report={report:?}; next mount: {}",
        d.committed,
        d.slot_waits,
        d.took,
        match &content { Ok(c) => format!("{} bytes, equal={}, patch kept={}", c.len(), *c == model, c.get(..PATCH) == Some(&patch[..])), Err(e) => e.clone() }
    );
    assert!(matches!(released, EmptyResult::Error(_)), "the release must meet the busy store: the test did not run the case ({released:?})");
    // Plan 71-18: the release gave up at the stall limit, and the store made
    // no progress since. So the finalize at destroy ends busy at once (its
    // put ends at its first turn), not after a second stall limit.
    assert!(d.slot_waits >= 1, "no put of the destroy work ended busy: the store was not busy for it ({} slot waits in {:?})", d.slot_waits, d.took);
    assert!(d.took < DESTROY_STALL, "the destroy work waited {:?} after the give-up of the release with no progress since: it must end at once", d.took);
    assert!(!d.committed, "the final commit was made after a finalize that failed: it covers the fsync'd bytes in the write log");
    assert!(report.final_commit_failed, "the stop must report the failed final commit: {report:?}");
    assert!(content.as_ref().is_ok_and(|c| *c == model), "the next mount must read the fsync'd bytes: {}", match &content { Ok(c) => format!("{} bytes, patch kept={}", c.len(), c.get(..PATCH) == Some(&patch[..])), Err(e) => e.clone() });
}

/// Plan 71-18, owner decision: at the unmount with no write log that can
/// give the changes back (`no-wal`), the whole final step waits its own
/// stall limit, also when an earlier wait gave up with no progress since.
/// The release of `saved.bin` gives up on the busy store (the give-up
/// state); then the destroy work finalizes it, and the disk is free 4 s
/// into that finalize (within its own limit of 7 s). The bytes are stored and
/// the final commit keeps them. With the plain 71-18 rule the finalize ended
/// busy at once, and with `no-wal` the bytes of the file were lost.
#[test]
fn e2e_no_wal_a_destroy_after_a_busy_release_waits_its_own_limit_and_keeps_the_bytes() {
    let m = destroy_mount();
    let args = crate::mount::StartArgs { wal_strategy: Some("no-wal".into()), ..crate::mount::StartArgs::default() };
    let started = m.start_args(&args);
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let data = seeded(71, CHUNK);
    let (ino, fh) = create_logged(&fs, "saved.bin");
    write_logged(&fs, fh, 0, &data);
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 3));
    // The close of the program: the release gives up at the stall limit.
    let released = m.manual.drive(STEP, 4 * DESTROY_STALL, || crate::handlers::handle_release(&fs, ino, fh));
    assert!(matches!(released, EmptyResult::Error(_)), "the release must meet the busy store: the test did not run the case ({released:?})");
    assert!(fs.content().in_give_up(), "the release left the store in the give-up state");
    let d = busy_destroy_freed_at(&m, &fs, helpers, Vec::new(), Duration::from_secs(4));
    drop(fs);
    let report = started.stop();
    let content = m.try_read_back("saved.bin");
    eprintln!(
        "no-wal destroy after a busy release: committed={} slot_waits={} took={:?}; report={report:?}; next mount: {}",
        d.committed,
        d.slot_waits,
        d.took,
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(d.committed, "the final commit was not made: {report:?}");
    assert!(!report.final_commit_failed, "the unmount must keep the bytes: {report:?}");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "the next mount must read the bytes of saved.bin: {}", match &content { Ok(c) => format!("{} bytes, not equal", c.len()), Err(e) => e.clone() });
}

/// D-28 end to end, a buffered write log (`--wal-strategy flush-on-fsync`):
/// the records of the create and of the write are in RAM, not in the
/// journal, until a sync or a commit. The destroy work meets the busy store
/// as in the first test and makes no final commit. It must write out and
/// sync the log: else the records go with the process, and the next mount
/// does not even find the file.
#[test]
fn e2e_a_busy_destroy_writes_out_a_buffered_write_log() {
    let m = destroy_mount();
    let args = crate::mount::StartArgs { wal_strategy: Some("flush-on-fsync".into()), ..crate::mount::StartArgs::default() };
    let started = m.start_args(&args);
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let data = seeded(41, CHUNK);
    let (_ino, fh) = create_logged(&fs, "buffered.bin");
    write_logged(&fs, fh, 0, &data);
    let helpers = Helpers::start(&m, &fs);
    let d = busy_destroy(&m, &fs, helpers);
    drop(fs);
    let report = started.stop();
    let content = m.try_read_back("buffered.bin");
    eprintln!(
        "busy destroy, flush-on-fsync: committed={} slot_waits={} took={:?}; report={report:?}; next mount: {}",
        d.committed,
        d.slot_waits,
        d.took,
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(d.slot_waits >= 1 && d.took >= DESTROY_STALL, "no put of the destroy work met the stall limit ({} slot waits in {:?})", d.slot_waits, d.took);
    assert!(!d.committed, "the final commit was made after a finalize that failed");
    assert!(report.final_commit_failed, "the stop must report the failed final commit: {report:?}");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "the next mount must replay the buffered log and read the file: {}", match &content { Ok(c) => format!("{} bytes, not equal", c.len()), Err(e) => e.clone() });
}

/// CR-01 of the #846 review, `--wal-strategy no-wal`: the write log keeps no
/// requests, so only a commit keeps the changes of the mount. A program
/// wrote `kept.bin` and closed it (the release stored it; no commit timer
/// runs), and it still has `open.bin` open at the unmount. The finalize of
/// `open.bin` meets the busy store. The unmount must make the final commit
/// of all that is stored, name the inode of `open.bin` and exit with code 1.
/// It must not say that the next mount replays a write log: there is none.
/// Before the fix the unmount made no commit, so the next mount had none of
/// the changes of the session.
#[test]
fn e2e_no_wal_a_busy_destroy_commits_what_is_stored_and_names_the_file() {
    let m = destroy_mount();
    let args = crate::mount::StartArgs { wal_strategy: Some("no-wal".into()), ..crate::mount::StartArgs::default() };
    let started = m.start_args(&args);
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let kept = seeded(51, CHUNK);
    let (kept_ino, fh) = create_logged(&fs, "kept.bin");
    write_logged(&fs, fh, 0, &kept);
    assert!(matches!(crate::handlers::handle_release(&fs, kept_ino, fh), EmptyResult::Ok), "the release of kept.bin");
    let (open_ino, fh) = create_logged(&fs, "open.bin");
    write_logged(&fs, fh, 0, &seeded(52, CHUNK));
    let helpers = Helpers::start(&m, &fs);
    let d = busy_destroy(&m, &fs, helpers);
    drop(fs);
    let report = started.stop();
    let kept_back = m.try_read_back("kept.bin");
    let open_back = m.try_read_back("open.bin");
    let text = report.result().err().map(|e| e.to_string());
    eprintln!(
        "busy destroy, no-wal: committed={} slot_waits={} took={:?}; report={report:?}; next mount: kept.bin: {}; open.bin: {}",
        d.committed,
        d.slot_waits,
        d.took,
        match &kept_back { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == kept), Err(e) => e.clone() },
        match &open_back { Ok(c) => format!("{} bytes", c.len()), Err(e) => e.clone() }
    );
    assert!(d.slot_waits >= 1 && d.took >= DESTROY_STALL, "no put of the destroy work met the stall limit ({} slot waits in {:?})", d.slot_waits, d.took);
    assert!(kept_back.as_ref().is_ok_and(|c| *c == kept), "no-wal: the final commit must keep the stored file: {}", match &kept_back { Ok(c) => format!("{} bytes, not equal", c.len()), Err(e) => e.clone() });
    assert!(report.final_commit_failed, "the stop must report the bytes that were not stored (exit code 1): {report:?}");
    let text = text.expect("a file whose bytes were not stored is an error of the mount");
    assert!(text.contains(&format!("inode {open_ino}")) && text.contains("no-wal"), "the error must name the file and the mode: {text}");
    assert!(!text.contains("replay"), "no-wal keeps no write log: the error must not promise a replay: {text}");
    // The commit keeps the name and the size of the file, but none of its
    // bytes were stored: a read of it fails (EIO), as the docs say.
    assert_eq!(open_back.as_ref().err().map(String::as_str), Some("read open.bin: errno 5"), "the file whose bytes were not stored");
}

/// WR-01 of the #846 review: an append of the write log failed earlier in
/// the session (here the create record of `hole.bin`), so the log has a
/// hole, and the commit is the only way back for the changes after it.
/// Then `open.bin` is still open at the unmount, and its finalize meets the
/// busy store. The unmount must make the final commit of all that is stored
/// (`hole.bin` is stored: its release wrote it), name the inode of
/// `open.bin`, say that the write log is not complete, and exit with code 1.
/// Before the fix the unmount made no commit and promised a replay, and the
/// replay of the log with the hole lost `hole.bin`.
#[test]
fn e2e_failed_log_a_busy_destroy_commits_what_is_stored_and_names_the_file() {
    let m = destroy_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let hole = seeded(61, CHUNK);
    fs.meta().test_fail_next_log_append();
    let (hole_ino, fh) = create_logged(&fs, "hole.bin");
    write_logged(&fs, fh, 0, &hole);
    assert!(matches!(crate::handlers::handle_release(&fs, hole_ino, fh), EmptyResult::Ok), "the release of hole.bin");
    let (open_ino, fh) = create_logged(&fs, "open.bin");
    write_logged(&fs, fh, 0, &seeded(62, CHUNK));
    let helpers = Helpers::start(&m, &fs);
    let d = busy_destroy(&m, &fs, helpers);
    drop(fs);
    let report = started.stop();
    let hole_back = m.try_read_back("hole.bin");
    let text = report.result().err().map(|e| e.to_string());
    eprintln!(
        "busy destroy, failed log: committed={} slot_waits={} took={:?}; report={report:?}; next mount: hole.bin: {}",
        d.committed,
        d.slot_waits,
        d.took,
        match &hole_back { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == hole), Err(e) => e.clone() }
    );
    assert!(d.slot_waits >= 1 && d.took >= DESTROY_STALL, "no put of the destroy work met the stall limit ({} slot waits in {:?})", d.slot_waits, d.took);
    assert!(hole_back.as_ref().is_ok_and(|c| *c == hole), "a log with a hole: the final commit must keep the stored file: {}", match &hole_back { Ok(c) => format!("{} bytes, not equal", c.len()), Err(e) => e.clone() });
    assert!(report.final_commit_failed, "the stop must report the bytes that were not stored (exit code 1): {report:?}");
    let text = text.expect("a file whose bytes were not stored is an error of the mount");
    assert!(text.contains(&format!("inode {open_ino} (errno")) && text.contains("the write log is not complete"), "the error must name the file and the log: {text}");
    assert!(!text.contains("replay"), "a log with a hole: the error must not promise a replay: {text}");
}

/// IN-01 of the #846 review, a buffered write log (`flush-on-fsync`): the
/// destroy work writes out and syncs the log before the first finalize,
/// which can wait one stall limit on a busy store. A stop that kills the
/// process in that wait (for example, a container stop with a 10 s grace
/// time) then keeps the records. The test reads the journal of the branch
/// in the middle of that wait: it must hold the records of the create and
/// of the write. Before, they were only in RAM until the finalize gave up.
#[test]
fn e2e_a_busy_destroy_syncs_a_buffered_write_log_before_the_finalize_waits() {
    let m = destroy_mount();
    let args = crate::mount::StartArgs { wal_strategy: Some("flush-on-fsync".into()), ..crate::mount::StartArgs::default() };
    let started = m.start_args(&args);
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let (_ino, fh) = create_logged(&fs, "buffered.bin");
    write_logged(&fs, fh, 0, &seeded(71, CHUNK));
    let log = fs.meta().branch_log().expect("the write log of the branch");
    let in_journal = Arc::new(AtomicUsize::new(usize::MAX));
    let probe = {
        let in_journal = Arc::clone(&in_journal);
        Box::new(move || {
            let mut n = 0usize;
            log.replay(&mut |_, _| {
                n += 1;
                Ok(())
            })
            .expect("read the journal");
            in_journal.store(n, Ordering::SeqCst);
        }) as Box<dyn FnOnce() + Send>
    };
    let helpers = Helpers::start(&m, &fs);
    let d = busy_destroy_with(&m, &fs, helpers, vec![(DESTROY_STALL / 2, probe)]);
    drop(fs);
    let report = started.stop();
    let n = in_journal.load(Ordering::SeqCst);
    eprintln!("busy destroy, flush-on-fsync: records in the journal in the finalize wait: {n}; slot_waits={} took={:?}; report={report:?}", d.slot_waits, d.took);
    assert!(d.slot_waits >= 1 && d.took >= DESTROY_STALL, "no put of the destroy work met the stall limit ({} slot waits in {:?})", d.slot_waits, d.took);
    assert_ne!(n, usize::MAX, "the probe did not run in the finalize wait");
    assert!(n >= 2, "the journal must hold the create and the write before the finalize waits: {n} records");
}

// ── REL-01: the release in two steps (D-05) ─────────────────────────────────

/// The time of the release request in the tests of the second step.
const RELEASE_TIME: (i64, u32) = (1_700_000_000, 7);

/// The times of the `Release` records of `ino` in the journal of the branch
/// of `fs`.
fn release_times(fs: &SliceFsFilesystem, ino: u64) -> Vec<(i64, u32)> {
    let log = fs.meta().branch_log().expect("the write log of the branch");
    let mut times = Vec::new();
    metadata::wal::replay(&log, &mut |rec| {
        match rec {
            metadata::wal::Record::Op(bytes) => {
                if let Some(crate::oplog::Record { time, op: crate::oplog::Op::Release { ino: of } }) = crate::oplog::Record::decode(bytes)
                    && of == ino
                {
                    times.push(time);
                }
            }
        }
        Ok(())
    })
    .expect("read the journal");
    times
}

/// D-05, D-09: the first step of a release takes the handle from the table
/// once. A second write handle of the inode stays open, so each wrong
/// decrement shows. The first detach gives the handle and takes one off the
/// write handles of the cell and off the open count. A second detach of the
/// same handle gives `None` and changes nothing. On the base the step does
/// not exist (a stub that gives `None`).
#[test]
fn rel01_a_second_detach_is_a_no_op() {
    let rig = rig();
    let (ino, fh) = rig.fs.test_create(1, "detached", 0o644, 0, 0, 0).unwrap();
    assert_eq!(rig.fs.test_write(fh, 0, &seeded(1, 100)), Ok(100));
    let (other, _) = rig.fs.test_open(ino, libc::O_RDWR).unwrap();
    let state = || (rig.fs.test_cell_of(ino), rig.fs.test_open_count(ino));
    let before = state();
    let first = rig.fs.release_detach(fh);
    let after_first = state();
    let second = rig.fs.release_detach(fh);
    let after_second = state();
    let cell = |write_handles| Some(crate::filesystem::CellView { write_handles, dirty: true });
    assert_eq!(before, (cell(2), 2), "the rig: two write handles of one dirty file");
    assert_eq!(first, Some(crate::filesystem::Detached { ino, write: true }), "the first detach gives the write handle");
    assert_eq!(after_first, (cell(1), 1), "the first detach takes one off the write handles and off the open count");
    assert_eq!(second, None, "a second detach of the same handle gives nothing");
    assert_eq!(after_second, after_first, "a second detach of the same handle changes nothing");
    assert_eq!(rig.fs.test_release(ino, other), Ok(()), "the release of the other handle");
}

/// D-05, pitfall 3: after the detach of the last write handle, a new writer
/// opens the file before the second step runs. The second step gives `Ok`
/// and leaves the cell to the new writer: not retired, still dirty, one
/// write handle (its last release finalizes). On the base the detach does
/// not take the handle off, so the cell has two write handles.
#[test]
fn rel01_finalize_released_leaves_a_cell_that_a_new_writer_owns() {
    let rig = rig();
    let (ino, fh) = rig.fs.test_create(1, "owned", 0o644, 0, 0, 0).unwrap();
    assert_eq!(rig.fs.test_write(fh, 0, &seeded(2, 100)), Ok(100));
    let detached = rig.fs.release_detach(fh);
    let (writer, _) = rig.fs.test_open(ino, libc::O_RDWR).unwrap();
    let r = rig.fs.finalize_released(ino, None);
    let cell = rig.fs.test_cell_of(ino);
    assert_eq!(detached, Some(crate::filesystem::Detached { ino, write: true }), "the detach gives the write handle");
    assert_eq!(r, (Ok(()), None), "the second step gives Ok and logs nothing");
    assert_eq!(cell, Some(crate::filesystem::CellView { write_handles: 1, dirty: true }), "the new writer owns the cell: not retired, dirty, one write handle");
    assert_eq!(rig.fs.test_release(ino, writer), Ok(()), "the release of the new writer");
    assert_eq!(rig.fs.test_cell_of(ino), None, "the last release of the new writer finalized and retired the cell");
}

/// D-05, WR-04: the second step of a release can run again. The store is
/// busy for it: both upload slots wait in the held backend, the open pack
/// is full, and the test thread hands back after `RIG_HAND_BACK`. The first
/// call gives EIO with the busy mark, logs nothing, and the dirty cell stays
/// in the map. After the store is free, the second call gives `Ok`, retires
/// the cell and appends the one `Release` record of the inode, with the
/// time of the release request (both calls get that time, as the park of
/// Plan 71-06 keeps it). A new mount reads the file back. On the base the
/// steps do not exist (stubs).
#[test]
fn rel01_finalize_released_runs_again_after_a_busy_finalize_and_retires_the_cell() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    // The flusher is not the subject: no pass of it stores the file.
    fs.test_pause_flusher(true);
    let (ino, fh) = create_logged(&fs, "again.bin");
    let data = seeded(41, 16 << 10);
    write_logged(&fs, fh, 0, &data);
    let detached = fs.release_detach(fh);
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let (first, busy) = m.manual.drive(STEP, LIMIT, || {
        let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
        crate::filesystem::clear_store_busy();
        let r = fs.finalize_released(ino, Some(RELEASE_TIME));
        (r, crate::filesystem::take_store_busy())
    });
    let after_first = fs.test_cell_of(ino);
    let logged_first = release_times(&fs, ino);
    helpers.free();
    let (second, lsn) = m.manual.drive(STEP, LIMIT, || fs.finalize_released(ino, Some(RELEASE_TIME)));
    fs.log_write_out(lsn);
    let after_second = fs.test_cell_of(ino);
    let logged = release_times(&fs, ino);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("again.bin");
    assert_eq!(detached, Some(crate::filesystem::Detached { ino, write: true }), "the detach gives the write handle");
    assert_eq!(first, (Err(libc::EIO), None), "the first finalize meets the busy store and logs nothing");
    assert!(busy, "the first finalize sets the busy mark of its thread");
    assert_eq!(after_first, Some(crate::filesystem::CellView { write_handles: 0, dirty: true }), "after the busy finalize the dirty cell stays in the map (WR-04)");
    assert!(logged_first.is_empty(), "no Release record before the cell is retired: {logged_first:?}");
    assert_eq!(second, Ok(()), "the second finalize stores the file");
    assert!(lsn.is_some(), "the second finalize appends the Release record");
    assert_eq!(after_second, None, "the second finalize retires the cell");
    assert_eq!(logged, vec![RELEASE_TIME], "one Release record, with the time of the release request");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// D-05, research P8: the file is unlinked while it is open (an orphan).
/// The detach of its last handle reclaims the orphan and drops its dirty
/// cell: its bytes belong to a deleted inode, so no store work is due. The
/// store is busy (both upload slots wait, the open pack is full, the test
/// thread hands back), and the second step still gives `Ok` with no store
/// call. On the base the detach does not exist (a stub): the orphan stays.
#[test]
fn rel01_an_orphan_release_on_a_busy_store_is_reclaimed_at_detach() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let (ino, fh) = create_logged(&fs, "orphan.bin");
    write_logged(&fs, fh, 0, &seeded(42, 16 << 10));
    assert!(matches!(crate::handlers::handle_unlink(&fs, 1, "orphan.bin"), EmptyResult::Ok), "the unlink of the open file");
    let orphans = fs.test_orphan_count();
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 2));
    let busy_retries = fs.store_busy_retries();
    let (detached, finalized, busy) = m.manual.drive(STEP, LIMIT, || {
        let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
        crate::filesystem::clear_store_busy();
        let d = fs.release_detach(fh);
        let f = fs.finalize_released(ino, Some(RELEASE_TIME));
        (d, f, crate::filesystem::take_store_busy())
    });
    let after = (fs.test_orphan_count(), fs.test_cell_of(ino), fs.test_open_count(ino));
    let retried = fs.store_busy_retries() - busy_retries;
    helpers.free();
    drop(fs);
    let committed = m.unmount(started);
    assert_eq!(orphans, 1, "the rig: the unlinked open file is an orphan");
    assert_eq!(detached, Some(crate::filesystem::Detached { ino, write: true }), "the detach gives the write handle");
    assert_eq!(after, (0, None, 0), "the detach reclaims the orphan and drops its dirty cell");
    assert_eq!(finalized, (Ok(()), None), "the second step of an orphan gives Ok and logs nothing");
    assert!(!busy && retried == 0, "no store call met the busy store (busy mark {busy}, busy retries {retried})");
    assert!(committed, "the unmount commits");
}

/// D-04 guard: `handle_release` keeps its meaning. One try of both steps,
/// EIO on a busy store, the handle is gone and the dirty cell stays in the
/// map (WR-04). The unmount (destroy) then stores it, and a new mount reads
/// the file back. It passes on the base too.
#[test]
fn handle_release_on_a_busy_store_gives_eio_and_keeps_the_cell_dirty() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let (ino, fh) = create_logged(&fs, "kept.bin");
    let data = seeded(43, 16 << 10);
    write_logged(&fs, fh, 0, &data);
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 3));
    let r = m.manual.drive(STEP, LIMIT, || {
        let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
        crate::handlers::handle_release(&fs, ino, fh)
    });
    let after = (fs.test_cell_of(ino), fs.test_open_count(ino), fs.handle(fh).is_some());
    helpers.free();
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("kept.bin");
    assert!(matches!(r, EmptyResult::Error(libc::EIO)), "the release on a busy store gives EIO: {r:?}");
    assert_eq!(after, (Some(crate::filesystem::CellView { write_handles: 0, dirty: true }), 0, false), "the handle is gone and the dirty cell stays in the map");
    assert!(committed, "the unmount commits");
    assert!(content == data, "the unmount stored the dirty cell, and a new mount reads the file back");
}

// ── SC5: the gate wait of release and releasedir (D-08) ─────────────────────

/// A release or releasedir gate wait on its own thread, which the clock does
/// not track: `gate_shared_bounded` with no deadline
/// (`request::without_deadline`, as `release_attempt` and
/// `releasedir_request` run it). It sends the result and the time of the
/// clock at the result.
struct ReleaseGateWaiter {
    rx: Timed<Result<(), i32>>,
    h: JoinHandle<()>,
}

impl ReleaseGateWaiter {
    /// The waiter; `before` runs first on its thread.
    fn start(fs: &Arc<SliceFsFilesystem>, before: impl FnOnce() + Send + 'static) -> ReleaseGateWaiter {
        let (tx, rx) = channel();
        let fs = Arc::clone(fs);
        let h = std::thread::spawn(move || {
            before();
            let r = crate::request::without_deadline(|| fs.gate_shared_bounded().map(|_| ()));
            tx.send((r, fs.clock().now())).ok();
        });
        ReleaseGateWaiter { rx, h }
    }

    /// Wait (real time, `EVENT`) for the end of the thread.
    fn join(self) {
        rt::until("the release gate waiter ended", || self.h.is_finished());
        self.h.join().expect("the release gate waiter ended with no panic");
    }
}

/// True when a thread waits for the commit gate on the clock of `manual`
/// with its stall limit at `at` (within `EVENT` of real time). On the base a
/// release gate wait is a plain hold of the gate: nothing on the clock.
fn gate_wait_on_the_clock(manual: &ManualClock, at: Duration) -> bool {
    rt::seen(|| manual.next_deadline() == Some(at))
}

/// SC5, D-08: a release gate wait (no deadline) behind an exclusive hold of
/// the gate ends with EIO at exactly the stall limit when the store makes no
/// progress, and counts one `gate_deadline`. The clock moves in steps; no
/// result comes one step before the limit. On the base the wait is a plain
/// hold with no limit: no result at the stall limit.
#[test]
fn sc5_a_release_gate_wait_ends_at_the_stall_limit_with_no_progress() {
    let rig = rig();
    let before = rig.counters();
    let (go, holder) = hold_gate(&rig);
    let waiter = ReleaseGateWaiter::start(&rig.fs, || {});
    let on_clock = gate_wait_on_the_clock(&rig.manual, LIMIT);
    rig.manual.advance(LIMIT - STEP);
    let early = waiter.rx.try_recv().ok();
    rig.manual.advance(STEP);
    let got = rt::within(&waiter.rx);
    let delta = rig.counters();
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    waiter.join();
    assert_eq!(early, None, "the release gate wait ended one step before the stall limit");
    assert_eq!(got, Ok((Err(libc::EIO), LIMIT)), "no result at the stall limit: the release gate wait must end with EIO at {LIMIT:?} (it waited on the clock: {on_clock})");
    assert_eq!(delta, BusySnapshot { gate_deadline: before.gate_deadline + 1, ..before }, "one gate_deadline, no other count");
}

/// SC5, D-08, D-24: a stop ends a release gate wait at once, with EIO, no
/// clock move and no count. On the base the plain hold does not see the
/// stop flag.
#[test]
fn sc5_a_release_gate_wait_ends_at_a_stop_with_no_clock_move() {
    let rig = rig();
    let (go, holder) = hold_gate(&rig);
    let waiter = ReleaseGateWaiter::start(&rig.fs, || {});
    let on_clock = gate_wait_on_the_clock(&rig.manual, LIMIT);
    let mark = Mark::now(&rig);
    rig.fs.stop_flag().stop_own();
    let s = mark.wait(&rig, &waiter.rx);
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    waiter.join();
    let (r, at) = s.result();
    assert_eq!(r, Err(libc::EIO), "the release gate wait ends with EIO at the stop (it waited on the clock: {on_clock})");
    assert_eq!(at, Duration::ZERO, "the release gate wait ended with no clock move");
}

/// A store clock that passes each call to a `ManualClock` and, when armed
/// for a thread, adds 1 to the progress count of the store inside the next
/// `now()` of that thread, before it reads the time (the clock of
/// `request::tests::patience_sees_a_change_between_its_reads_of_the_key_and_the_clock`,
/// armed for one thread as in `storage-engine/tests/seal.rs`): a change
/// that comes between the read of the count of a wait and its read of the
/// clock.
struct BumpClock {
    clock: Arc<ManualClock>,
    progress: Arc<AtomicU64>,
    armed: Mutex<Option<std::thread::ThreadId>>,
    bumped: AtomicBool,
}

impl BumpClock {
    /// Arm the bump for the calling thread.
    fn arm(&self) {
        *self.armed.lock().unwrap() = Some(std::thread::current().id());
    }
}

impl Clock for BumpClock {
    fn now(&self) -> Duration {
        let mut armed = self.armed.lock().unwrap();
        if *armed == Some(std::thread::current().id()) {
            *armed = None;
            self.progress.fetch_add(1, Ordering::AcqRel);
            self.bumped.store(true, Ordering::SeqCst);
        }
        drop(armed);
        self.clock.now()
    }

    fn sleep(&self, d: Duration) {
        self.clock.sleep(d);
    }

    fn slice(&self, left: Duration, s: storage_engine::InScope) -> Duration {
        self.clock.slice(left, s)
    }

    fn wait_ends(&self, s: storage_engine::InScope) {
        self.clock.wait_ends(s);
    }

    fn track(&self, name: &str) -> Option<Box<dyn LoopTrack>> {
        self.clock.track(name)
    }
}

/// SC5, #853: the release gate wait reads the progress count and the clock
/// as one snapshot when it starts (`Patience::start`, `progress_at`). The
/// store clock of the rig adds 1 to the count inside the first clock read of
/// the waiter thread. In `gate_shared_bounded` with no deadline, no clock is
/// read before that start: `request::deadline()` is a thread-local read, and
/// `hold_shared_until` reads only the gate and the count of ended holds.
/// So the change comes between the read of the count and the read of the
/// clock of the start: it is a change before the start, not progress of the
/// wait. The wait then counts no progress (no tick of the pool of its job)
/// and ends with EIO at exactly the stall limit, with one `gate_deadline`.
/// On the base the wait is a plain hold: no result at the stall limit.
#[test]
fn sc5_a_release_gate_wait_sees_progress_between_its_reads_of_the_count_and_the_clock() {
    let bump: Arc<Mutex<Option<Arc<BumpClock>>>> = Arc::new(Mutex::new(None));
    let made = Arc::clone(&bump);
    let rig = rig_on(move |manual, progress| {
        let b = Arc::new(BumpClock { clock: manual, progress: Arc::clone(progress), armed: Mutex::new(None), bumped: AtomicBool::new(false) });
        *made.lock().unwrap() = Some(Arc::clone(&b));
        b
    });
    let bump = bump.lock().unwrap().take().expect("the bump clock of the rig");
    let before = rig.counters();
    let (go, holder) = hold_gate(&rig);
    let record = Arc::new(Progress::default());
    let (arm, job) = (Arc::clone(&bump), Arc::clone(&record));
    let (tx, rx) = channel();
    let fs = Arc::clone(&rig.fs);
    let waiter = std::thread::spawn(move || {
        arm.arm();
        let r = pool::with_current_progress(&job, || crate::request::without_deadline(|| fs.gate_shared_bounded().map(|_| ())));
        tx.send((r, fs.clock().now())).ok();
    });
    let on_clock = gate_wait_on_the_clock(&rig.manual, LIMIT);
    rig.manual.advance(LIMIT - STEP);
    let early = rx.try_recv().ok();
    rig.manual.advance(STEP);
    let got = rt::within(&rx);
    let (ticks, _, _) = record.read();
    let delta = rig.counters();
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    rt::until("the waiter ended", || waiter.is_finished());
    waiter.join().expect("the waiter ended with no panic");
    assert_eq!(early, None, "the release gate wait ended one step before the stall limit");
    assert_eq!(got, Ok((Err(libc::EIO), LIMIT)), "no result at the stall limit: the release gate wait must end with EIO at {LIMIT:?} (it waited on the clock: {on_clock})");
    assert!(bump.bumped.load(Ordering::SeqCst), "the clock added 1 to the count in the first clock read of the waiter");
    assert_eq!(ticks, 0, "the change came between the reads of the start: it is not progress of the wait (no tick of the pool)");
    assert_eq!(delta, BusySnapshot { gate_deadline: before.gate_deadline + 1, ..before }, "one gate_deadline, no other count");
}

/// SC5, D-08: progress of the store keeps a release gate wait. The store
/// makes progress every 59 s for five rounds while the gate is held; the
/// wait does not end. Then the hold ends, and the wait gets the gate with
/// no clock move and no count. It passes on the base too (a plain hold
/// waits for ever); with the stall limit it shows that progress, not the
/// time, decides.
#[test]
fn sc5_a_release_gate_wait_goes_on_while_the_store_makes_progress() {
    let rig = rig();
    let before = rig.counters();
    let (go, holder) = hold_gate(&rig);
    let waiter = ReleaseGateWaiter::start(&rig.fs, || {});
    let on_clock = gate_wait_on_the_clock(&rig.manual, LIMIT);
    let script = script(&rig, rounds(&rig));
    rig.manual.advance_until(STEP, last_round() + STEP, || script.ended());
    script.join();
    let at = rig.manual.now();
    let early = waiter.rx.try_recv().ok();
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    let got = rt::within(&waiter.rx);
    waiter.join();
    assert!(on_clock, "the release gate wait waits on the clock with its stall limit");
    assert_eq!(at, last_round(), "the script ran its five rounds");
    assert_eq!(early, None, "the release gate wait ended while the store made progress");
    assert_eq!(got, Ok((Ok(()), last_round())), "the release gate wait gets the gate when the hold ends, with no clock move");
    assert_eq!(rig.counters(), before, "a wait that gets the gate counts nothing");
}

/// SC5, D-08, D-28, D-06: a release request whose gate wait ends at the
/// stall limit detaches nothing and parks its work: it replies `Ok` at the
/// limit, with one item in the park that did not detach yet. The handle
/// stays in the table and counts as a write handle, so no other release
/// finalizes the cell, and its bytes stay in the dirty cell. Then the mount
/// stops with the gate still held (the stop flag first, then the park
/// close, as `destroy` does): the last attempt of the item meets the held
/// gate and ends at once, so the handle stays. After the hold ends, the
/// unmount (destroy) stores the bytes, and a new mount reads them back.
/// Plan 71-05 had the one-try release here (EIO at the limit); Plan 71-06
/// parks the release (D-06), so the reply is `Ok` and the park holds the
/// item until the stop. On the base the gate wait is a plain hold: no
/// result at the stall limit.
#[test]
fn sc5_a_release_whose_gate_wait_gave_up_keeps_its_handle_and_loses_no_byte() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = Arc::new(RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap());
    let (ino, fh) = create_logged(&fs, "gate.bin");
    let data = seeded(51, CHUNK);
    write_logged(&fs, fh, 0, &data);
    let limit = fs.stall_limit();
    let t0 = m.manual.now();
    let (go, holder) = hold_gate_on(&fs);
    let (tx, rx) = channel();
    let (f, p, clock) = (Arc::clone(&fs), Arc::clone(&park), fs.clock());
    let waiter = std::thread::spawn(move || {
        let r = crate::fuse_callbacks::release_request_parked(&f, &p, ino, fh);
        tx.send((r, clock.now())).ok();
    });
    let on_clock = rt::seen(|| m.manual.describe().contains("a wait for the commit gate"));
    m.manual.advance(limit);
    let got = rt::within(&rx);
    let after = (fs.handle(fh).is_some(), fs.test_cell_of(ino), fs.test_open_count(ino), park.len());
    rt::until("the release thread ended", || waiter.is_finished());
    waiter.join().expect("the release thread ended with no panic");
    fs.stop_flag().stop_own();
    let drained = m.manual.drive(STEP, LIMIT, || park.close_and_drain(LIMIT));
    let at_stop = (fs.handle(fh).is_some(), fs.test_cell_of(ino), fs.test_open_count(ino), park.len());
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    drop(park);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("gate.bin");
    let gave = got.map(|(r, at)| (matches!(r, EmptyResult::Ok), at - t0));
    let kept = (true, Some(crate::filesystem::CellView { write_handles: 1, dirty: true }), 1);
    assert_eq!(gave, Ok((true, limit)), "no result at the stall limit: the release must park its work and reply Ok when its gate wait ends (it waited on the clock: {on_clock})");
    assert_eq!(after, (kept.0, kept.1, kept.2, 1), "the release detached nothing: the handle stays and counts as a write handle, and the park holds the item");
    assert_eq!(drained, Ok(()), "the park drained at the stop");
    assert_eq!(at_stop, (kept.0, kept.1, kept.2, 0), "the last attempt at the stop met the held gate: the item ended and detached nothing");
    assert!(committed, "the unmount commits");
    assert!(content == data, "the unmount stored the bytes of the open file, and a new mount reads them back");
}

/// A directory handle of the root of `fs` with a resume cursor: a file in
/// the root, and one listing of the root through the handle.
fn dir_handle_with_a_cursor(fs: &SliceFsFilesystem) -> u64 {
    fs.test_create(1, "listed", 0o644, 0, 0, 0).unwrap();
    let fh = fs.alloc_dir_handle();
    fs.readdir_handle(1, fh, 0, &mut |_, _, _, _| std::ops::ControlFlow::Continue(())).expect("the listing of the root");
    assert!(fs.test_has_dir_cursor(fh), "the rig: the listing keeps a resume cursor for the handle");
    fh
}

/// The results of a request thread, each with the time of the clock at
/// the result.
type Timed<R> = Receiver<(R, Duration)>;

/// A `releasedir_request` of `fh` on its own thread, which the clock does
/// not track. It sends the result and the time of the clock at the result.
fn releasedir_waiter(fs: &Arc<SliceFsFilesystem>, fh: u64) -> (Timed<Result<(), i32>>, JoinHandle<()>) {
    let (tx, rx) = channel();
    let fs = Arc::clone(fs);
    let h = std::thread::spawn(move || {
        let r = crate::fuse_callbacks::releasedir_request(&fs, fh);
        tx.send((r, fs.clock().now())).ok();
    });
    (rx, h)
}

/// SC5, D-08, A8: a releasedir whose gate wait ends at the stall limit (no
/// progress, the gate held exclusive) frees its handle with no gate: the
/// result is `Ok` at exactly the stall limit, one `gate_deadline` counts,
/// and the resume cursor of the handle is gone. On the base the gate wait
/// gives EIO at the limit and the cursor stays (a leak).
#[test]
fn sc5_releasedir_frees_its_handle_when_the_gate_wait_ends_at_the_stall() {
    let rig = rig();
    let fh = dir_handle_with_a_cursor(&rig.fs);
    let before = rig.counters();
    let (go, holder) = hold_gate(&rig);
    let (rx, waiter) = releasedir_waiter(&rig.fs, fh);
    let on_clock = gate_wait_on_the_clock(&rig.manual, LIMIT);
    rig.manual.advance(LIMIT - STEP);
    let early = rx.try_recv().ok();
    rig.manual.advance(STEP);
    let got = rt::within(&rx);
    let kept = rig.fs.test_has_dir_cursor(fh);
    let delta = rig.counters();
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    rt::until("the releasedir thread ended", || waiter.is_finished());
    waiter.join().expect("the releasedir thread ended with no panic");
    assert_eq!(early, None, "the releasedir gate wait ended one step before the stall limit");
    assert_eq!(got, Ok((Ok(()), LIMIT)), "the releasedir gives Ok when its gate wait ends at the stall limit {LIMIT:?} (it waited on the clock: {on_clock})");
    assert!(!kept, "the releasedir frees the cursor of its handle when its gate wait ends");
    assert_eq!(delta, BusySnapshot { gate_deadline: before.gate_deadline + 1, ..before }, "one gate_deadline, no other count");
}

/// SC5, D-08, D-24, A8: a stop ends the gate wait of a releasedir at once,
/// with no clock move and no count, and the releasedir frees its handle
/// with no gate: `Ok`, and the cursor is gone. On the base the gate wait
/// gives EIO at the stop and the cursor stays.
#[test]
fn sc5_releasedir_ends_at_a_stop_with_no_clock_move_and_frees_its_handle() {
    let rig = rig();
    let fh = dir_handle_with_a_cursor(&rig.fs);
    let (go, holder) = hold_gate(&rig);
    let (rx, waiter) = releasedir_waiter(&rig.fs, fh);
    let on_clock = gate_wait_on_the_clock(&rig.manual, LIMIT);
    let mark = Mark::now(&rig);
    rig.fs.stop_flag().stop_own();
    let s = mark.wait(&rig, &rx);
    let kept = rig.fs.test_has_dir_cursor(fh);
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    rt::until("the releasedir thread ended", || waiter.is_finished());
    waiter.join().expect("the releasedir thread ended with no panic");
    let (r, at) = s.result();
    assert_eq!(r, Ok(()), "the releasedir gives Ok at the stop (it waited on the clock: {on_clock})");
    assert_eq!(at, Duration::ZERO, "the releasedir ended with no clock move");
    assert!(!kept, "the releasedir frees the cursor of its handle at the stop");
}

/// A push hook whose first call (a step of a write or a flush, in its I/O
/// with the cell unlocked) sends on `parked` and blocks until `go` has a
/// message. Later calls do not block.
fn hold_first_push(fs: &SliceFsFilesystem) -> (Receiver<()>, Sender<()>) {
    let (parked_tx, parked) = channel::<()>();
    let (go, go_rx) = channel::<()>();
    let (once, parked_tx, go_rx) = (AtomicBool::new(true), Mutex::new(parked_tx), Mutex::new(go_rx));
    fs.test_set_push_hook(Some(Arc::new(move || {
        if once.swap(false, Ordering::SeqCst) {
            parked_tx.lock().unwrap().send(()).ok();
            rt::hold(&go_rx.lock().unwrap());
        }
    })));
    (parked, go)
}

/// `finalize_released(ino, RELEASE_TIME)` on its own thread, which the clock
/// does not track; it sends the result.
fn finalize_on_a_thread(fs: &Arc<SliceFsFilesystem>, ino: u64) -> (Receiver<Result<(), i32>>, JoinHandle<()>) {
    let (tx, rx) = channel();
    let fs = Arc::clone(fs);
    let h = std::thread::spawn(move || {
        let (r, lsn) = fs.finalize_released(ino, Some(RELEASE_TIME));
        fs.log_write_out(lsn);
        tx.send(r).ok();
    });
    (rx, h)
}

/// D-05, the `Release` record: two releases of one inode detach before
/// either one finalizes (two write handles), so both run the second step.
/// The first finalize is held in the I/O of its flush step (the cell
/// unlocked); the second waits for that step. Then the step ends: one of
/// the two retires the cell, and the other finds it retired. Only the call
/// that retired the cell appends the `Release` record: one record, with
/// the time of the release request. Before, each call that found the cell
/// retired after its finalize appended one (two records). A new mount
/// reads the file back.
#[test]
fn rel01_two_finalizes_of_one_cell_append_one_release_record() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let (ino, fh) = create_logged(&fs, "twice.bin");
    let data = seeded(44, 16 << 10);
    write_logged(&fs, fh, 0, &data);
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let detached = (fs.release_detach(fh), fs.release_detach(other));
    let (parked, go) = hold_first_push(&fs);
    let (first_rx, first) = finalize_on_a_thread(&fs, ino);
    rt::within(&parked).expect("the first finalize holds its flush step in its I/O");
    let (second_rx, second) = finalize_on_a_thread(&fs, ino);
    rt::until("the second finalize waits for the step of the first", || fs.test_step_waiters() == 1);
    go.send(()).ok();
    let results = (rt::within(&first_rx), rt::within(&second_rx));
    rt::until("both finalize threads ended", || first.is_finished() && second.is_finished());
    first.join().expect("the first finalize thread");
    second.join().expect("the second finalize thread");
    fs.test_set_push_hook(None);
    let cell = fs.test_cell_of(ino);
    let logged = release_times(&fs, ino);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("twice.bin");
    let w = crate::filesystem::Detached { ino, write: true };
    assert_eq!(detached, (Some(w), Some(w)), "both detaches give their write handle");
    assert_eq!(results, (Ok(Ok(())), Ok(Ok(()))), "both finalizes give Ok");
    assert_eq!(cell, None, "the cell is retired");
    assert_eq!(logged, vec![RELEASE_TIME], "only the finalize that retired the cell appends the Release record");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// D-05, research P8, the order change: the detach takes the open count
/// down before the finalize, so an unlink of the last link while the
/// finalize stores the file (its flush step held in its I/O, the cell
/// unlocked) reclaims the inode at once. The finalize then finds the cell
/// retired: it gives `Ok`, installs nothing and appends no `Release`
/// record (it did not retire the cell). No orphan and no live cell stay,
/// and the inode is gone.
#[test]
fn rel01_an_unlink_during_the_finalize_reclaims_the_inode_and_logs_no_release() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let (ino, fh) = create_logged(&fs, "unlinked.bin");
    write_logged(&fs, fh, 0, &seeded(45, 16 << 10));
    let detached = fs.release_detach(fh);
    let (parked, go) = hold_first_push(&fs);
    let (rx, finalize) = finalize_on_a_thread(&fs, ino);
    rt::within(&parked).expect("the finalize holds its flush step in its I/O");
    let unlinked = crate::handlers::handle_unlink(&fs, 1, "unlinked.bin");
    let reclaimed = (fs.test_orphan_count(), fs.test_cell_of(ino));
    go.send(()).ok();
    let r = rt::within(&rx);
    rt::until("the finalize thread ended", || finalize.is_finished());
    finalize.join().expect("the finalize thread");
    fs.test_set_push_hook(None);
    let gone = matches!(fs.test_getattr(ino), Err(slicefs_traits::metadata::MetaError::NotFound(_)));
    let logged = release_times(&fs, ino);
    drop(fs);
    let committed = m.unmount(started);
    assert_eq!(detached, Some(crate::filesystem::Detached { ino, write: true }), "the detach gives the write handle");
    assert!(matches!(unlinked, EmptyResult::Ok), "the unlink: {unlinked:?}");
    assert_eq!(reclaimed, (0, None), "the unlink reclaims the inode at once: no orphan, no live cell");
    assert_eq!(r, Ok(Ok(())), "the finalize gives Ok on the reclaimed inode");
    assert!(gone, "the inode is gone");
    assert!(logged.is_empty(), "a finalize that did not retire the cell appends no Release record: {logged:?}");
    assert!(committed, "the unmount commits");
}

// ── REL-01: a busy release goes to the park (Plan 71-06, D-06, D-07) ───────

/// The rounds of the rel01 end-to-end tests: the held uploads end every
/// `REL_ROUND`. A round waits for a busy attempt of the parked release
/// first (`slow_round`, up to the pause and the hand-back of one attempt,
/// about 1.2 s), so a round of 59 s can come more than one stall limit
/// after the previous change that the item saw. 50 s keeps each round
/// well within the stall limit.
const REL_ROUND: Duration = Duration::from_secs(50);

/// The time after `t0` at which the disk of [`rel_script`] is free: one and
/// a half stall limits after the last round. So the parked release meets
/// exactly one stall period with no progress (at the last round + `LIMIT`),
/// counts it, and goes on.
fn rel_free_at() -> Duration {
    REL_ROUND * ROUNDS + LIMIT + LIMIT / 2
}

/// The script of the rel01 end-to-end tests, from `t0`: five rounds of
/// real uploads (`slow_round`, each just after a busy attempt), then no
/// progress for more than one stall limit, then the disk is free
/// ([`rel_free_at`]).
fn rel_script(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, t0: Duration, mut helpers: Helpers) -> Script {
    let mut events: Vec<(Duration, Box<dyn FnOnce() + Send>)> = (1..=ROUNDS)
        .map(|n| {
            let (manual, slow, fs) = (Arc::clone(&m.manual), Arc::clone(&m.slow), Arc::clone(fs));
            let event: Box<dyn FnOnce() + Send> = Box::new(move || slow_round(&manual, &slow, &fs, 600 + u64::from(n)));
            (t0 + REL_ROUND * n, event)
        })
        .collect();
    events.push((t0 + rel_free_at(), Box::new(move || helpers.free())));
    script_on(&m.manual, events)
}

/// REL-01 / SC1, D-06, D-07: a release on a busy store frees its handle
/// once, replies at once and finishes later in the park. On a mount, a file
/// of 64 KiB is written; both upload slots wait in the slow backend and the
/// open pack is full. The release request runs with a park of the mount
/// (hand-back `RIG_HAND_BACK`). Its first attempt detaches the handle, then
/// the finalize hands back: the request replies `Ok` at once (no clock move
/// after the hand-back), the handle is gone, and the park holds one item
/// with no bytes. The dirty cell stays. Uploads end every 50 s for five
/// rounds; then no upload ends for more than one stall limit (the item
/// counts one `busy_limit` and goes on); then the disk is free. The item
/// finalizes the cell and appends the one `Release` record with the time
/// of the request. After a clean unmount, a new mount reads the file back.
/// On the plan start commit the release has no park and no hand-back: it
/// waits on the request thread and gives EIO at the stall limit, and no
/// item is parked.
#[test]
fn rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap().with_slot_yield(Some(RIG_HAND_BACK));
    let (ino, fh) = create_logged(&fs, "rel01.bin");
    let data = seeded(61, CHUNK);
    write_logged(&fs, fh, 0, &data);
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let busy_limit = fs.busy_counters().snapshot().busy_limit;
    let t0 = m.manual.now();
    let r = m.manual.drive(STEP, 2 * LIMIT, || {
        let _time = crate::oplog::Clock::freeze_at(RELEASE_TIME);
        crate::fuse_callbacks::release_request_parked(&fs, &park, ino, fh)
    });
    let at = m.manual.now() - t0;
    let after_reply = (fs.handle(fh).is_some(), fs.test_open_count(ino), fs.test_cell_of(ino), park.len(), park.bytes());
    let logged_at_reply = release_times(&fs, ino);
    // The script starts after the reply: before it, no upload ends, so no
    // thread under test uploads into the held disk.
    let script = rel_script(&m, &fs, t0, helpers);
    m.manual.advance_until(STEP, 8 * LIMIT, || park.is_empty());
    let finished_at = m.manual.now() - t0;
    m.manual.advance_until(STEP, 8 * LIMIT, || script.ended());
    script.join();
    let stalls = fs.busy_counters().snapshot().busy_limit - busy_limit;
    let cell = fs.test_cell_of(ino);
    let logged = release_times(&fs, ino);
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("rel01.bin");
    assert!(matches!(r, EmptyResult::Ok), "the release gave {r:?} after {at:?}: on a busy store it must park and reply Ok at once");
    assert!(at >= RIG_HAND_BACK && at <= STEP, "the release replied after {at:?}: it must reply at its hand-back ({RIG_HAND_BACK:?}), with no wait for the item");
    assert_eq!(
        after_reply,
        (false, 0, Some(crate::filesystem::CellView { write_handles: 0, dirty: true }), 1, 0),
        "at the reply: the handle is gone, the dirty cell stays, and the park holds one item with no bytes"
    );
    assert!(logged_at_reply.is_empty(), "no Release record before the cell is retired: {logged_at_reply:?}");
    assert!(finished_at >= rel_free_at(), "the item finished at {finished_at:?}, before the disk was free at {:?}", rel_free_at());
    assert_eq!(stalls, 1, "the item counts busy_limit once for the one stall period with no progress, and goes on");
    assert_eq!(cell, None, "the item finalized and retired the cell");
    assert_eq!(logged, vec![RELEASE_TIME], "one Release record, with the time of the release request");
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// The time of the second release request of a rel01 test.
const RELEASE_TIME_2: (i64, u32) = (1_700_000_100, 9);

/// A write handle of `ino` through the handler.
fn open_rw(fs: &SliceFsFilesystem, ino: u64) -> u64 {
    match crate::handlers::handle_open(fs, ino, libc::O_RDWR) {
        crate::handlers::OpenResult::Ok(fh, _) => fh,
        crate::handlers::OpenResult::Error(e) => panic!("open {ino}: errno {e}"),
    }
}

/// A release request through the park `park`, with the oplog time `time`,
/// on the calling thread while the clock moves (`drive`); the result and
/// the clock time after `t0` at the reply.
fn release_on(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, park: &RetryPark, ino: u64, fh: u64, time: (i64, u32)) -> (EmptyResult, Duration) {
    let t0 = m.manual.now();
    let r = m.manual.drive(STEP, 2 * LIMIT, || {
        let _time = crate::oplog::Clock::freeze_at(time);
        crate::fuse_callbacks::release_request_parked(fs, park, ino, fh)
    });
    (r, m.manual.now() - t0)
}

/// D-06, D-09, M33: two releases of one inode finish in the order of the
/// requests (the FIFO of the inode in the park). On a busy store (both
/// upload slots wait, the open pack is full) the release of the first
/// write handle parks its finalize. Then a second write handle of the file
/// is opened and written, and released: the inode has a parked item, so the
/// second release goes behind it with no attempt of its own and replies
/// `Ok` at once (no clock move). Its handle stays in the table until its
/// item runs. The first item then finds a write handle (the second one) and
/// ends with no finalize and no record. The second item detaches its
/// handle, finalizes when the disk is free, and appends the one `Release`
/// record, with the time of the second request. A new mount reads both
/// writes back. If the second release ran its own first attempt (M33), it
/// would detach at once, and the first item would retire the cell with the
/// time of the first request.
#[test]
fn rel01_two_releases_of_one_inode_finish_in_order() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap().with_slot_yield(Some(RIG_HAND_BACK));
    let (ino, fh1) = create_logged(&fs, "order.bin");
    let first = seeded(71, CHUNK);
    write_logged(&fs, fh1, 0, &first);
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let (r1, _) = release_on(&m, &fs, &park, ino, fh1, RELEASE_TIME);
    let parked_first = park.len();
    let fh2 = open_rw(&fs, ino);
    let second = seeded(72, 1000);
    write_logged(&fs, fh2, CHUNK as u64, &second);
    let (r2, at2) = release_on(&m, &fs, &park, ino, fh2, RELEASE_TIME_2);
    let after_second = (park.len(), fs.handle(fh1).is_some(), fs.handle(fh2).is_some());
    helpers.free();
    m.manual.advance_until(STEP, 4 * LIMIT, || park.is_empty());
    let cell = fs.test_cell_of(ino);
    let logged = release_times(&fs, ino);
    let handles = (fs.handle(fh1).is_some(), fs.handle(fh2).is_some(), fs.test_open_count(ino));
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("order.bin");
    assert!(matches!(r1, EmptyResult::Ok), "the first release: {r1:?}");
    assert_eq!(parked_first, 1, "the first release parked its finalize");
    assert!(matches!(r2, EmptyResult::Ok), "the second release: {r2:?}");
    assert_eq!(at2, Duration::ZERO, "the second release replied with no clock move: it goes behind the item of its inode");
    assert_eq!(after_second, (2, false, true), "both items are parked in order; the second handle stays until its item runs");
    assert_eq!(cell, None, "the last item retired the cell");
    assert_eq!(logged, vec![RELEASE_TIME_2], "one Release record, appended by the last item, with the time of the second request");
    assert_eq!(handles, (false, false, 0), "both handles are freed once");
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "the unmount commits");
    let mut model = first;
    model.extend_from_slice(&second);
    assert!(content == model, "a new mount reads both writes back");
}

/// Review CR-02 (REL-01, D-06, D-08): a file has a write handle and a read
/// handle. On a busy store the release of the write handle parks its
/// finalize (detached). The file is unlinked (an orphan: the read handle is
/// open). Then the read handle is released: it goes behind the parked item
/// with no attempt. The store makes no progress for one and a half stall
/// limits, then the disk is free. The release of the read handle must not
/// end at its own stall limit (it has no caller that waits): it runs after
/// the first item, frees its handle, and the orphan is reclaimed. Before
/// the fix the second item was given up at its stall limit: its handle
/// stayed in the table, the open count stayed 1 and the unlinked file
/// stayed until the unmount.
#[test]
fn cr02_a_read_handle_released_behind_a_parked_release_is_freed_and_its_orphan_reclaimed() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap().with_slot_yield(Some(RIG_HAND_BACK));
    let (ino, writer) = create_logged(&fs, "gone.bin");
    write_logged(&fs, writer, 0, &seeded(87, CHUNK));
    let reader = match crate::handlers::handle_open(&fs, ino, libc::O_RDONLY) {
        crate::handlers::OpenResult::Ok(fh, _) => fh,
        crate::handlers::OpenResult::Error(e) => panic!("open: errno {e}"),
    };
    let helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let (r1, _) = release_on(&m, &fs, &park, ino, writer, RELEASE_TIME);
    let parked_first = park.len();
    let unlinked = crate::handlers::handle_unlink(&fs, 1, "gone.bin");
    let orphans = fs.test_orphan_count();
    let (r2, at2) = release_on(&m, &fs, &park, ino, reader, RELEASE_TIME_2);
    let after_second = (park.len(), fs.handle(reader).is_some());
    let busy_limit = fs.busy_counters().snapshot().busy_limit;
    let t1 = m.manual.now();
    let mut helpers = Some(helpers);
    let script = script_on(&m.manual, vec![(t1 + LIMIT + LIMIT / 2, Box::new(move || helpers.take().unwrap().free()))]);
    m.manual.advance_until(STEP, 4 * LIMIT, || script.ended());
    script.join();
    m.manual.advance_until(STEP, 4 * LIMIT, || park.is_empty());
    let stalls = fs.busy_counters().snapshot().busy_limit - busy_limit;
    let handles = (fs.handle(writer).is_some(), fs.handle(reader).is_some(), fs.test_open_count(ino), fs.test_orphan_count());
    let gone = matches!(fs.test_getattr(ino), Err(slicefs_traits::metadata::MetaError::NotFound(_)));
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    drop(fs);
    let committed = m.unmount(started);
    assert!(matches!(r1, EmptyResult::Ok), "the release of the writer: {r1:?}");
    assert_eq!(parked_first, 1, "the release of the writer parked its finalize");
    assert!(matches!(unlinked, EmptyResult::Ok), "the unlink: {unlinked:?}");
    assert_eq!(orphans, 1, "the open read handle keeps the unlinked file as an orphan");
    assert!(matches!(r2, EmptyResult::Ok), "the release of the reader: {r2:?}");
    assert_eq!(at2, Duration::ZERO, "the release of the reader replied with no clock move: it goes behind the item of its inode");
    assert_eq!(after_second, (2, true), "both items are parked in order; the read handle stays until its item runs");
    assert!(stalls >= 1, "no stall period with no progress: the test did not run the case");
    assert_eq!(handles, (false, false, 0, 0), "both handles are freed once, and the orphan is reclaimed");
    assert!(gone, "the unlinked inode is gone");
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "the unmount commits");
}

/// D-06, D-09, pitfall 3, M34: a release is parked on a busy store. While
/// it waits, the file is opened again and written (a new writer owns the
/// cell: one write handle). Then the disk is free. The parked item finds
/// the new writer and ends with no finalize: the cell lives on with one
/// write handle and no record. The new writer writes again and is
/// released: its release stores the cell and appends the one `Release`
/// record. A new mount reads back the bytes of all three writes. If the
/// parked finalize retired the cell of the new writer (M34), the cell
/// would be gone while the new handle is open.
#[test]
fn rel01_a_release_then_a_new_open_and_write_of_the_same_file() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap().with_slot_yield(Some(RIG_HAND_BACK));
    let (ino, fh1) = create_logged(&fs, "again.bin");
    let first = seeded(73, CHUNK);
    write_logged(&fs, fh1, 0, &first);
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let (r1, _) = release_on(&m, &fs, &park, ino, fh1, RELEASE_TIME);
    let parked = (park.len(), fs.test_cell_of(ino));
    let fh2 = open_rw(&fs, ino);
    let second = seeded(74, 1000);
    write_logged(&fs, fh2, CHUNK as u64, &second);
    let opened = fs.test_cell_of(ino);
    helpers.free();
    m.manual.advance_until(STEP, 4 * LIMIT, || park.is_empty());
    let after_item = (fs.test_cell_of(ino), release_times(&fs, ino));
    let third = seeded(75, 1000);
    write_logged(&fs, fh2, (CHUNK + second.len()) as u64, &third);
    let (r2, _) = release_on(&m, &fs, &park, ino, fh2, RELEASE_TIME_2);
    let after_release = (park.len(), fs.test_cell_of(ino), release_times(&fs, ino));
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("again.bin");
    let view = |write_handles| Some(crate::filesystem::CellView { write_handles, dirty: true });
    assert!(matches!(r1, EmptyResult::Ok), "the first release: {r1:?}");
    assert_eq!(parked, (1, view(0)), "the first release parked its finalize; the dirty cell stays");
    assert_eq!(opened, view(1), "the new writer owns the cell: one write handle");
    assert_eq!(after_item, (view(1), Vec::new()), "the parked item left the cell of the new writer: not retired, one write handle, no record");
    assert!(matches!(r2, EmptyResult::Ok), "the release of the new writer: {r2:?}");
    assert_eq!(after_release, (0, None, vec![RELEASE_TIME_2]), "the release of the new writer retired the cell and appended the one Release record");
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "the unmount commits");
    let mut model = first;
    model.extend_from_slice(&second);
    model.extend_from_slice(&third);
    assert!(content == model, "a new mount reads back the bytes of all three writes");
}

/// D-06, D-08, M29: a release whose gate wait ends (the gate is held
/// exclusive past the stall limit, no progress) replies `Ok` and parks
/// with its handle not detached. A second write handle of the file is
/// open, so the detach shows in `write_handles` (2, then 1). Until the
/// gate is free the handle stays in the table. Then the item gets the
/// gate, detaches the handle once (`write_handles` goes down by one) and
/// ends (the other handle owns the cell). The release of the other handle
/// stores the file, and a new mount reads it back.
#[test]
fn rel01_a_parked_release_after_a_gate_wait_give_up_detaches_once_when_it_gets_the_gate() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = Arc::new(RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap());
    let (ino, fh1) = create_logged(&fs, "gated.bin");
    let data = seeded(76, CHUNK);
    write_logged(&fs, fh1, 0, &data);
    let fh2 = open_rw(&fs, ino);
    let limit = fs.stall_limit();
    let t0 = m.manual.now();
    let (go, holder) = hold_gate_on(&fs);
    let (tx, rx) = channel();
    let (f, p, clock) = (Arc::clone(&fs), Arc::clone(&park), fs.clock());
    let waiter = std::thread::spawn(move || {
        let r = crate::fuse_callbacks::release_request_parked(&f, &p, ino, fh1);
        tx.send((r, clock.now())).ok();
    });
    let on_clock = rt::seen(|| m.manual.describe().contains("a wait for the commit gate"));
    m.manual.advance(limit);
    let got = rt::within(&rx);
    let held = (fs.handle(fh1).is_some(), fs.test_cell_of(ino), park.len());
    go.send(()).ok();
    holder.join().expect("the holder of the gate ended");
    rt::until("the release thread ended", || waiter.is_finished());
    waiter.join().expect("the release thread ended with no panic");
    m.manual.advance_until(STEP, LIMIT, || park.is_empty());
    let after_item = (fs.handle(fh1).is_some(), fs.test_cell_of(ino), fs.test_open_count(ino));
    let (r2, _) = release_on(&m, &fs, &park, ino, fh2, RELEASE_TIME_2);
    let after_release = (fs.test_cell_of(ino), release_times(&fs, ino));
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("gated.bin");
    let view = |write_handles| Some(crate::filesystem::CellView { write_handles, dirty: true });
    let gave = got.map(|(r, at)| (matches!(r, EmptyResult::Ok), at - t0));
    assert_eq!(gave, Ok((true, limit)), "the release must reply Ok when its gate wait ends at the stall limit (it waited on the clock: {on_clock})");
    assert_eq!(held, (true, view(2), 1), "until the gate is free the handle stays, both write handles count, and the park holds the item");
    assert_eq!(after_item, (false, view(1), 1), "the item got the gate and detached its handle once: one write handle and one open handle left");
    assert!(matches!(r2, EmptyResult::Ok), "the release of the other handle: {r2:?}");
    assert_eq!(after_release, (None, vec![RELEASE_TIME_2]), "the release of the other handle retired the cell and appended the one Release record");
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// D-06, a `follow` mount: a release request through the park frees the
/// view of its handle as the one-try release does (`release_logged` on a
/// `follow` mount): the decoded-chunk slot of the inode in that view is
/// free after the reply, and nothing is parked. A release that took the
/// path of a write cell (the detach and the finalize) would keep the view
/// and its slot.
#[test]
fn rel01_a_release_on_a_follow_mount_frees_the_slot_of_its_view() {
    let m = slow_mount();
    let started = m.start();
    let (ino, fh) = started.fs.test_create(1, "followed", 0o644, 0, 0, 0).unwrap();
    let data = seeded(77, CHUNK);
    assert_eq!(started.fs.test_write(fh, 0, &data), Ok(CHUNK as u32));
    assert_eq!(started.fs.test_release(ino, fh), Ok(()));
    assert!(m.unmount(started), "the writer mount commits");
    let args = crate::mount::StartArgs { read_only: true, follow_interval_secs: Some(60), ..crate::mount::StartArgs::default() };
    let follower = m.start_args(&args);
    let fs = Arc::clone(&follower.fs);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
    let ino = match crate::handlers::handle_lookup(&fs, 1, "followed") {
        crate::handlers::EntryResult::Ok(ino, _) => ino,
        crate::handlers::EntryResult::Error(e) => panic!("lookup: errno {e}"),
    };
    let fh = match crate::handlers::handle_open(&fs, ino, libc::O_RDONLY) {
        crate::handlers::OpenResult::Ok(fh, _) => fh,
        crate::handlers::OpenResult::Error(e) => panic!("open: errno {e}"),
    };
    // 1 KiB: every chunk of the default profile is larger, so its slot is kept.
    let read = match crate::handlers::handle_read_fh(&fs, ino, fh, 0, 1024) {
        crate::handlers::DataResult::Ok(d) => d,
        crate::handlers::DataResult::Error(e) => panic!("read: errno {e}"),
    };
    let slots = Arc::clone(m.app.buffers().slots());
    let held_before = slots.stats().held;
    let r = crate::fuse_callbacks::release_request_parked(&fs, &park, ino, fh);
    let held_after = slots.stats().held;
    let parked = park.len();
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    drop(fs);
    follower.stop();
    assert!(read == data[..1024], "the follower reads the file");
    assert!(held_before >= 1, "the rig: the read keeps the slot of its chunk");
    assert!(matches!(r, EmptyResult::Ok), "the release: {r:?}");
    assert_eq!(held_after, 0, "the release freed the slot of the inode in the view of its handle");
    assert_eq!(parked, 0, "nothing is parked");
    assert_eq!(drained, Ok(()), "the park drained");
}

/// D-06, D-28, T-71-11: a parked release that already detached its handle
/// ends at a stop with no finalize. On a busy store (both upload slots
/// wait, the open pack is full) the release parks its finalize. Then the
/// mount stops (the stop flag first, then the park close, as `destroy`
/// does): the item gets its last attempt, which meets the busy store, and
/// ends. The dirty cell stays in the map with no write handle and no
/// `Release` record. After the disk is free, the unmount (destroy) stores
/// the cell, and a new mount reads the file back.
#[test]
fn rel01_a_parked_release_that_ends_at_a_stop_leaves_its_dirty_cell_for_the_unmount() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap().with_slot_yield(Some(RIG_HAND_BACK));
    let (ino, fh) = create_logged(&fs, "stopped.bin");
    let data = seeded(78, CHUNK);
    write_logged(&fs, fh, 0, &data);
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let (r, _) = release_on(&m, &fs, &park, ino, fh, RELEASE_TIME);
    let parked = (park.len(), fs.handle(fh).is_some(), fs.test_cell_of(ino));
    fs.stop_flag().stop_own();
    let drained = m.manual.drive(STEP, LIMIT, || park.close_and_drain(LIMIT));
    let at_stop = (park.len(), fs.test_cell_of(ino), release_times(&fs, ino));
    helpers.free();
    drop(park);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("stopped.bin");
    let dirty = Some(crate::filesystem::CellView { write_handles: 0, dirty: true });
    assert!(matches!(r, EmptyResult::Ok), "the release: {r:?}");
    assert_eq!(parked, (1, false, dirty), "the release detached its handle and parked its finalize; the dirty cell stays");
    assert_eq!(drained, Ok(()), "the park drained at the stop");
    assert_eq!(at_stop, (0, dirty, Vec::new()), "the item ended at the stop with no finalize: the dirty cell stays, and no Release record");
    assert!(committed, "the unmount commits");
    assert!(content == data, "the unmount stored the dirty cell, and a new mount reads the file back");
}

/// A flush request of `fh` (inode `ino`) through the park `park`, in the
/// shape of the FUSE flush (`fuse_callbacks::flush_request`: the request
/// scope, then `retry_or_park` with one gate hold for each attempt). It
/// returns at once when the request is parked. The reply comes on `Timed`
/// with the clock time and the state of the cell of `ino` at the reply.
fn flush_parked(fs: &Arc<SliceFsFilesystem>, park: &RetryPark, ino: u64, fh: u64) -> Timed<(EmptyResult, Option<crate::filesystem::CellView>)> {
    let (tx, rx) = channel();
    let _scope = crate::fuse_callbacks::request_scope(fs);
    let (done_fs, attempt_fs) = (Arc::clone(fs), Arc::clone(fs));
    let attempt = move |fs: &SliceFsFilesystem| {
        let _op = fs.gate_shared();
        crate::handlers::flush_once(fs, ino, fh)
    };
    retry_or_park(
        fs,
        park,
        "flush",
        ino,
        0,
        || attempt(fs),
        move || Box::new(move || attempt(&attempt_fs)),
        move |r| {
            // The reply can run on the retry thread: a cell lock there needs the gate.
            let cell = {
                let _op = done_fs.gate_shared();
                done_fs.test_cell_of(ino)
            };
            tx.send(((r, cell), done_fs.clock().now())).ok();
        },
    );
    rx
}

/// D-01, D-06 (orchestrator decision (b)): a flush that waits behind a
/// parked release of its inode keeps its own wait. On a busy store (both
/// upload slots wait, the open pack is full, no upload ends) a release
/// parks its finalize. A flush of a second handle of the file then goes
/// behind it (no attempt of its own, no clock move). With no progress of
/// the store the flush ends with EIO at its stall limit, counted once as a
/// request exit (`request_deadline`: its deadline and its stall limit end
/// at the same time, and the deadline wins the tie). The release stays
/// parked and counts its own stall period (`busy_limit`). After the disk is
/// free the release finalizes, and a new mount reads the file back. Before
/// decision (b) the flush waited as long as the release.
#[test]
fn rel01_a_flush_behind_a_parked_release_ends_at_its_stall_limit_with_no_progress() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap().with_slot_yield(Some(RIG_HAND_BACK));
    let (ino, fh) = create_logged(&fs, "behind.bin");
    let data = seeded(79, CHUNK);
    write_logged(&fs, fh, 0, &data);
    let reader = match crate::handlers::handle_open(&fs, ino, libc::O_RDONLY) {
        crate::handlers::OpenResult::Ok(fh, _) => fh,
        crate::handlers::OpenResult::Error(e) => panic!("open: errno {e}"),
    };
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let (r, _) = release_on(&m, &fs, &park, ino, fh, RELEASE_TIME);
    let before = fs.busy_counters().snapshot();
    let t1 = m.manual.now();
    let reply = flush_parked(&fs, &park, ino, reader);
    let parked = (park.len(), reply.try_recv().is_err(), m.manual.now() - t1);
    let mut got = None;
    m.manual.advance_until(STEP, 2 * LIMIT, || {
        got = got.take().or_else(|| reply.try_recv().ok());
        got.is_some()
    });
    let counted = fs.busy_counters().snapshot();
    let release_parked = (park.len(), fs.test_cell_of(ino));
    helpers.free();
    m.manual.advance_until(STEP, LIMIT, || park.is_empty());
    let logged = release_times(&fs, ino);
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    assert!(matches!(crate::handlers::handle_release(&fs, ino, reader), EmptyResult::Ok), "the release of the reader");
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("behind.bin");
    let ((flushed, _), at) = got.unwrap();
    let dirty = Some(crate::filesystem::CellView { write_handles: 0, dirty: true });
    assert!(matches!(r, EmptyResult::Ok), "the release: {r:?}");
    assert_eq!(parked, (2, true, Duration::ZERO), "the flush went behind the release with no attempt and no clock move");
    assert!(matches!(flushed, EmptyResult::Error(libc::EIO)), "the flush behind the release got {flushed:?} at {at:?}: with no progress it must end with EIO at its stall limit");
    assert!(at_limit(at, t1), "the flush ended at {at:?}: its stall limit is {:?} after {t1:?}", LIMIT);
    assert_eq!(
        (counted.request_deadline - before.request_deadline, counted.busy_limit - before.busy_limit),
        (1, 1),
        "one request exit for the flush, one stall period of the release"
    );
    assert_eq!(release_parked, (1, dirty), "the release stays parked, and its dirty cell stays");
    assert_eq!(logged, vec![RELEASE_TIME], "the release finalized after the disk was free");
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// D-06, the order per inode with progress: a flush that waits behind a
/// parked release runs after it. On a busy store a release parks its
/// finalize, and a flush of a second handle goes behind it. Then the disk
/// is free: the release finalizes (the cell is retired, its `Release`
/// record is written), and only then the flush runs and replies `Ok`: at
/// its reply the cell is gone.
#[test]
fn rel01_a_flush_behind_a_parked_release_runs_after_it_when_the_store_is_free() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap().with_slot_yield(Some(RIG_HAND_BACK));
    let (ino, fh) = create_logged(&fs, "after.bin");
    let data = seeded(80, CHUNK);
    write_logged(&fs, fh, 0, &data);
    let reader = match crate::handlers::handle_open(&fs, ino, libc::O_RDONLY) {
        crate::handlers::OpenResult::Ok(fh, _) => fh,
        crate::handlers::OpenResult::Error(e) => panic!("open: errno {e}"),
    };
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));
    let (r, _) = release_on(&m, &fs, &park, ino, fh, RELEASE_TIME);
    let reply = flush_parked(&fs, &park, ino, reader);
    let parked = park.len();
    let t1 = m.manual.now();
    let script = script_on(&m.manual, vec![(t1 + 10 * STEP, Box::new(move || helpers.free()))]);
    let mut got = None;
    m.manual.advance_until(STEP, LIMIT, || {
        got = got.take().or_else(|| reply.try_recv().ok());
        got.is_some()
    });
    m.manual.advance_until(STEP, LIMIT, || script.ended());
    script.join();
    let logged = release_times(&fs, ino);
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    assert!(matches!(crate::handlers::handle_release(&fs, ino, reader), EmptyResult::Ok), "the release of the reader");
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("after.bin");
    let ((flushed, cell_at_reply), at) = got.unwrap();
    assert!(matches!(r, EmptyResult::Ok), "the release: {r:?}");
    assert_eq!(parked, 2, "the flush went behind the release");
    assert!(matches!(flushed, EmptyResult::Ok), "the flush behind the release got {flushed:?} at {at:?}");
    assert!(at >= t1 + 10 * STEP, "the flush replied at {at:?}, before the disk was free");
    assert_eq!(cell_at_reply, None, "the flush ran after the release: at its reply the release had retired the cell");
    assert_eq!(logged, vec![RELEASE_TIME], "one Release record");
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

// ── Phase 71 (#422, REL-03): the commit retry of `root commit` ───────────────

/// The stall limit (`mount.stall_limit`) of the rel03 tests.
pub(crate) const REL03_STALL: Duration = Duration::from_secs(7);

/// The engine stall (`Tuning::slot_stall`) of a test whose try ends busy at
/// an engine stall with no store progress in it. It is below the stall limit
/// of the retry: the no-progress time of the retry starts before its first
/// try, so a try that ends busy at a stall of the full limit gives up at once.
const SHORT_SLOT_STALL: Duration = Duration::from_secs(2);

/// The bound (on the clock) of the wait of a rel03 script for the first busy
/// try of a commit. It is below `REL03_STALL`: when the commit does not hand
/// back (the red runs), its cut waits for a slot under the gate and gets the
/// slot at the free, so no slot wait of the cut ends.
const FIRST_RETRY_BOUND: Duration = Duration::from_secs(5);

/// A slow mount for the rel03 tests: stall limit `REL03_STALL`, packs of four
/// objects, and the engine stall `slot_stall` (`None`: the stall limit).
pub(crate) fn rel03_mount(slot_stall: Option<Duration>) -> SlowMount {
    let config = crate::Config::builder().mount_stall_limit(REL03_STALL.as_secs()).build().unwrap();
    let mut tuning = storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() };
    if let Some(s) = slot_stall {
        tuning.slot_stall = s;
    }
    slow_mount_on(config, tuning)
}

/// `root commit` of the mounted branch through the control request of the
/// mount (`ctl::handle`), as the CLI sends it.
fn root_commit(m: &SlowMount, fs: &SliceFsFilesystem) -> Result<crate::ctl::Reply, String> {
    crate::ctl::handle(&m.app, fs, &m.store, crate::ctl::Op::Commit { sel: None, message: None, snapshot: false, name: None }).0.map_err(|e| e.to_string())
}

/// The helpers that a pause hook of a commit started (`None`: none yet, or
/// freed).
type HelperSlot = Arc<Mutex<Option<Helpers>>>;

/// What the pause hook of [`busy_at`] saw of the commits of the test.
#[derive(Default)]
struct CommitSeen {
    /// The `Pause::CommitGateWait` points: one for each whole commit that
    /// passed its pre-gate sync and asks for the gate.
    gate_waits: AtomicUsize,
    /// The `Pause::CommitGateReleased` points: one for each made cut.
    made: AtomicUsize,
    /// The exclusive gate hold of each try before the last one
    /// (`test_last_gate_hold`, read at the gate wait of the next try).
    holds: Mutex<Vec<Duration>>,
    /// `busy.slot_wait` when the hook had made the store busy.
    armed_slot_wait: AtomicU64,
    /// The clock time of the last gate wait, until a gate watch takes it.
    asked: Mutex<Option<Duration>>,
}

impl CommitSeen {
    fn gate_waits(&self) -> usize {
        self.gate_waits.load(Ordering::SeqCst)
    }

    fn made(&self) -> usize {
        self.made.load(Ordering::SeqCst)
    }

    /// The exclusive gate hold of each try of the commit of `fs`, in order
    /// (call it after the commit).
    fn holds(&self, fs: &SliceFsFilesystem) -> Vec<Duration> {
        let mut holds = self.holds.lock().unwrap().clone();
        holds.push(fs.test_last_gate_hold());
        holds
    }

    /// The slot waits that ended after the hook made the store busy.
    fn slot_waits_since_armed(&self, fs: &SliceFsFilesystem) -> u64 {
        fs.busy_counters().snapshot().slot_wait - self.armed_slot_wait.load(Ordering::SeqCst)
    }
}

/// A pause hook on `fs` that counts the commit points and keeps the gate
/// holds (see [`CommitSeen`]). At the first point `at` (`None`: never), on
/// the commit thread, it makes the store busy: helpers hold both upload slots
/// (event hold) and the open pack is full, so the next put of the commit
/// thread needs a slot. The helpers go into the slot that it returns.
fn busy_at(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, at: Option<crate::filesystem::Pause>) -> (Arc<CommitSeen>, HelperSlot) {
    let slot: HelperSlot = Arc::new(Mutex::new(None));
    let (h, slow) = (Arc::clone(&slot), Arc::clone(&m.slow));
    let seen = commit_hook(fs, at, Box::new(move |fs| {
        let helpers = Helpers::spawn_on(&slow, fs, 4 << 10, Some(RIG_HAND_BACK));
        fill_open_pack(fs, 71);
        *h.lock().unwrap() = Some(helpers);
    }));
    (seen, slot)
}

/// The action of [`commit_hook`] that makes the store busy (on the commit
/// thread).
type Arm = Box<dyn Fn(&Arc<SliceFsFilesystem>) + Send + Sync>;

/// The pause hook of [`busy_at`] with the action `arm` at the first point
/// `at` (on the commit thread).
fn commit_hook(fs: &Arc<SliceFsFilesystem>, at: Option<crate::filesystem::Pause>, arm: Arm) -> Arc<CommitSeen> {
    use crate::filesystem::Pause;
    let seen = Arc::new(CommitSeen::default());
    let (s, weak) = (Arc::clone(&seen), Arc::downgrade(fs));
    fs.test_set_pause_hook(Some(Arc::new(move |p| {
        let Some(fs) = weak.upgrade() else { return };
        let n = match p {
            Pause::CommitGateWait => {
                let n = s.gate_waits.fetch_add(1, Ordering::SeqCst);
                if n > 0 {
                    s.holds.lock().unwrap().push(fs.test_last_gate_hold());
                }
                *s.asked.lock().unwrap() = Some(fs.clock().now());
                n
            }
            Pause::CommitGateReleased => s.made.fetch_add(1, Ordering::SeqCst),
            _ => return,
        };
        if Some(p) == at && n == 0 {
            arm(&fs);
            s.armed_slot_wait.store(fs.busy_counters().snapshot().slot_wait, Ordering::SeqCst);
        }
    })));
    seen
}

/// A read and a write of other files of a mount, each through the gate as a
/// FUSE request takes it (`gate_shared_bounded`), on a thread of their own:
/// a check that a commit does not block the requests of the mount.
#[derive(Clone)]
struct Others {
    fs: Arc<SliceFsFilesystem>,
    manual: Arc<ManualClock>,
    /// The file that a check reads (the seed file).
    read_ino: u64,
    /// The file and handle that a check writes (a few bytes: no put).
    write: (u64, u64),
    /// The failure texts of the checks.
    failed: Arc<Mutex<Vec<String>>>,
    /// The threads of the checks.
    threads: Arc<Mutex<Vec<JoinHandle<()>>>>,
    /// The checks so far.
    checks: Arc<AtomicUsize>,
}

/// The bytes of one write of a check of [`Others`].
const OTHER_WRITE: usize = 16;

impl Others {
    fn new(m: &SlowMount, fs: &Arc<SliceFsFilesystem>) -> Others {
        let read_ino = match crate::handlers::handle_lookup(fs, 1, "seed.txt") {
            crate::handlers::EntryResult::Ok(ino, _) => ino,
            crate::handlers::EntryResult::Error(e) => panic!("lookup seed.txt: errno {e}"),
        };
        let write = fs.test_create(1, "other", 0o644, 0, 0, 0).unwrap();
        Others {
            fs: Arc::clone(fs),
            manual: Arc::clone(&m.manual),
            read_ino,
            write,
            failed: Arc::new(Mutex::new(Vec::new())),
            threads: Arc::new(Mutex::new(Vec::new())),
            checks: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Read the seed file and write `OTHER_WRITE` bytes to the other file,
    /// now. Call it with the clock held (an event of a script). Each must end
    /// within `rt::EVENT` with no move of the clock; else the failure text
    /// is kept, and the thread is joined later. After a failure it does
    /// nothing (one failure fails the test; each blocked check costs
    /// `rt::EVENT` of real time).
    fn check(&self, when: &str) {
        if !self.failed.lock().unwrap().is_empty() {
            return;
        }
        let n = self.checks.fetch_add(1, Ordering::SeqCst);
        let t = self.manual.now();
        let (tx, rx) = channel();
        let (fs, ino, fh) = (Arc::clone(&self.fs), self.read_ino, self.write.1);
        let h = std::thread::spawn(move || {
            let read = match fs.gate_shared_bounded() {
                Ok(_op) => match crate::handlers::handle_read(&fs, ino, 0, 4096) {
                    crate::handlers::DataResult::Ok(d) if d == b"seed" => Ok(()),
                    crate::handlers::DataResult::Ok(d) => Err(format!("{} bytes that are not the seed", d.len())),
                    crate::handlers::DataResult::Error(e) => Err(format!("errno {e}")),
                },
                Err(e) => Err(format!("the gate wait gave errno {e}")),
            };
            tx.send(("read", read)).ok();
            let admit = fs.throttle_write();
            let write = match fs.gate_shared_bounded() {
                Ok(_op) => match crate::handlers::handle_write_admitted(&fs, fh, (n * OTHER_WRITE) as u64, &[n as u8; OTHER_WRITE], 0, admit) {
                    WriteResult::Ok(k) if k as usize == OTHER_WRITE => Ok(()),
                    r => Err(format!("{r:?}")),
                },
                Err(e) => Err(format!("the gate wait gave errno {e}")),
            };
            tx.send(("write", write)).ok();
        });
        self.threads.lock().unwrap().push(h);
        for _ in 0..2 {
            match rt::within(&rx) {
                Ok((_, Ok(()))) => {}
                Ok((what, Err(e))) => self.failed.lock().unwrap().push(format!("{when}: the {what}: {e}")),
                Err(_) => {
                    self.failed.lock().unwrap().push(format!("{when}: the reader is blocked behind the retry"));
                    return;
                }
            }
        }
        if self.manual.now() != t {
            self.failed.lock().unwrap().push(format!("{when}: the clock moved from {t:?} to {:?}", self.manual.now()));
        }
    }

    /// The failure texts of the checks so far.
    fn failures(&self) -> Vec<String> {
        self.failed.lock().unwrap().clone()
    }

    /// Wait for the end of the threads of the checks (real time, after the
    /// commit), and release the handle of the other file.
    fn finish(&self) {
        let threads = std::mem::take(&mut *self.threads.lock().unwrap());
        rt::until("the threads of the checks ended", || threads.iter().all(JoinHandle::is_finished));
        for t in threads {
            t.join().expect("a check thread panicked");
        }
        assert_eq!(self.fs.test_release(self.write.0, self.write.1), Ok(()), "the release of the other file");
    }
}

/// A script that waits on the clock (at most `FIRST_RETRY_BOUND`) for the
/// first busy try of a commit, so that the retry sleeps its pause. Then,
/// with the clock held, it runs `during` and frees the helpers of `slot`
/// (the held uploads end: store progress, and the store is free).
fn free_at_first_retry(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, slot: &HelperSlot, during: Box<dyn FnOnce() + Send>) -> Script {
    let (manual, fs, slot) = (Arc::clone(&m.manual), Arc::clone(fs), Arc::clone(slot));
    let seen = fs.store_busy_retries();
    let event: Box<dyn FnOnce() + Send> = Box::new(move || {
        let start = manual.now();
        while fs.store_busy_retries() == seen && manual.now() - start < FIRST_RETRY_BOUND {
            manual.sleep(LOOK);
        }
        during();
        let helpers = slot.lock().unwrap().take();
        if let Some(mut helpers) = helpers {
            helpers.free();
        }
    });
    script_on(&m.manual, vec![(m.manual.now(), event)])
}

/// REL-03 / D-14 (the tracer of Plan 71-08): `root commit` on a mount with a
/// dirty file. The cut is made (`Pause::CommitGateReleased`), and then the
/// store is busy: helpers hold both upload slots and the open pack is full.
/// The finish meets the busy store in a stall wait of the engine and ends
/// with `MetaError::Busy` at `SHORT_SLOT_STALL` (no upload ends). The retry
/// pauses, the store is free in the pause, and the retry runs a new whole
/// commit (a second cut), which succeeds. A new mount reads the file back.
/// On the plan start the root commit returns the busy error at the first
/// busy result.
#[test]
fn rel03_a_root_commit_whose_finish_meets_a_busy_store_after_a_made_cut_runs_a_new_whole_commit() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "made", 0o644, 0, 0, 0).unwrap();
    let data = seeded(81, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let (seen, slot) = busy_at(&m, &fs, Some(crate::filesystem::Pause::CommitGateReleased));
    let retries = fs.store_busy_retries();
    let script = free_at_first_retry(&m, &fs, &slot, Box::new(|| {}));
    let reply = m.manual.drive(STEP, 4 * REL03_STALL, || root_commit(&m, &fs));
    let at = m.manual.now();
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    fs.test_set_pause_hook(None);
    let tries = fs.store_busy_retries() - retries;
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("made");
    assert!(
        matches!(reply, Ok(crate::ctl::Reply::Committed { new: true, .. })),
        "the root commit got {reply:?} at {at:?}: a finish that is busy after a made cut must be followed by a new whole commit"
    );
    assert_eq!((seen.gate_waits(), seen.made()), (2, 2), "the first try and the new whole commit each asked for the gate and made a cut");
    assert!(tries >= 1, "the commit did not meet a busy store: the test did not run the case");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// Review CR-01: wrap the pre-root sync of the commits of `fs` (the content
/// sync, the last step before the head write). The first time, after the
/// real sync, it makes the store busy on the commit thread, as
/// [`busy_at`] does: helpers hold both upload slots and the open pack is
/// full. So the next flush of the commit is the flush of the head write
/// (`ChunkStore::commit_branch`), and it waits in the slot wait of the
/// flush. The helpers go into the slot that it returns.
fn busy_at_the_head_write(m: &SlowMount, fs: &Arc<SliceFsFilesystem>) -> HelperSlot {
    let slot: HelperSlot = Arc::new(Mutex::new(None));
    let (h, slow, weak, armed) = (Arc::clone(&slot), Arc::clone(&m.slow), Arc::downgrade(fs), Arc::new(AtomicBool::new(false)));
    let cs = Arc::clone(fs.content());
    fs.meta().set_pre_root_sync(Arc::new(move || {
        cs.sync().map_err(std::io::Error::other)?;
        if let Some(fs) = weak.upgrade()
            && !armed.swap(true, Ordering::SeqCst)
        {
            let helpers = Helpers::spawn_on(&slow, &fs, 4 << 10, Some(RIG_HAND_BACK));
            fill_open_pack(&fs, 85);
            *h.lock().unwrap() = Some(helpers);
        }
        Ok(())
    }));
    slot
}

/// Review CR-01 (SC3, REL-03): the store is busy only after the content
/// sync of a `root commit`, so the busy wait is in the flush of the head
/// write (`commit_branch`). The head write ends busy at the engine stall
/// (`SHORT_SLOT_STALL`, no upload ends). The try must end with
/// `MetaError::Busy`, so the retry pauses; the store is free in the pause,
/// and a new whole commit (a second cut) succeeds. A new mount reads the
/// file back. Before the fix the head write gave
/// `Corrupted("commit: head write failed: ..")`: no retry, and the root
/// commit failed.
#[test]
fn cr01_a_root_commit_whose_head_write_meets_a_busy_store_runs_a_new_whole_commit() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "head", 0o644, 0, 0, 0).unwrap();
    let data = seeded(85, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let (seen, _) = busy_at(&m, &fs, None);
    let slot = busy_at_the_head_write(&m, &fs);
    let retries = fs.store_busy_retries();
    let script = free_at_first_retry(&m, &fs, &slot, Box::new(|| {}));
    let reply = m.manual.drive(STEP, 4 * REL03_STALL, || root_commit(&m, &fs));
    let at = m.manual.now();
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    fs.test_set_pause_hook(None);
    let tries = fs.store_busy_retries() - retries;
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("head");
    assert!(
        matches!(reply, Ok(crate::ctl::Reply::Committed { new: true, .. })),
        "the root commit got {reply:?} at {at:?}: a busy head write must be followed by a new whole commit"
    );
    assert_eq!(seen.made(), 2, "the first try and the new whole commit each made a cut");
    assert!(tries >= 1, "the commit did not meet a busy store: the test did not run the case");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// Review CR-01 (SC3, D-18): as
/// `cr01_a_root_commit_whose_head_write_meets_a_busy_store_runs_a_new_whole_commit`,
/// with no progress: the engine stall is the stall limit, and no upload
/// ends. `root commit` gives up with the busy error at the stall limit (the
/// text of `MetaError::Busy`, which the CLI maps to exit 75), not with
/// "corrupted". Its source is the slot wait of the flush of the head write.
/// After the store is free, the unmount commits and a new mount reads the
/// file back.
#[test]
fn cr01_a_root_commit_whose_head_write_meets_a_stalled_store_gives_meta_error_busy() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "head", 0o644, 0, 0, 0).unwrap();
    let data = seeded(86, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let slot = busy_at_the_head_write(&m, &fs);
    let head = fs.meta().head_commit();
    let before = fs.busy_counters().snapshot();
    let t0 = m.manual.now();
    let r = m.manual.drive(STEP, 4 * REL03_STALL, || {
        let head = fs.hold_head();
        crate::commit_timer::commit_retrying(&fs, &fs.commit_gate(), None, &head, Some(Duration::ZERO), root_commit_opts())
    });
    let waited = m.manual.now() - t0;
    let after = fs.busy_counters().snapshot();
    let moved = fs.meta().head_commit() != head;
    let helpers = slot.lock().unwrap().take();
    if let Some(mut helpers) = helpers {
        helpers.free();
    }
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("head");
    let e = match r {
        Err(e) => e,
        Ok(o) => panic!("the commit gave {o:?} on a store with no progress"),
    };
    let text = e.to_string();
    match e {
        slicefs_traits::metadata::MetaError::Busy { stall, source, .. } => {
            assert_eq!(stall, Some(REL03_STALL), "the busy error names the stall limit");
            let source = source.expect("the busy error has the store error of the head write as its source");
            assert!(chunk_store::is_store_busy(&source), "the source is not a busy store error: {source}");
        }
        other => panic!("not MetaError::Busy: {other:?}"),
    }
    assert!(text.contains("made no progress for") && !text.contains("corrupt"), "the text: {text}");
    // The first try made progress of its own (the uploads of its object
    // sync ended before the store was busy), so the retry starts its
    // no-progress time again after that try: it gives up one stall limit
    // after the first try ended busy, not one stall limit after its start.
    assert!(
        waited >= 2 * REL03_STALL && waited <= 2 * REL03_STALL + 2 * PAUSE_MAX,
        "the commit gave up after {waited:?}: the first try ends busy at the engine stall {REL03_STALL:?}, and the retry gives up one stall limit later"
    );
    assert!(!moved, "the head moved after a busy head write");
    assert_eq!(after.busy_limit, before.busy_limit + 1, "one busy_limit");
    assert!(after.slot_wait > before.slot_wait, "the head write did not end at a slot wait");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// The options of the retry of `root commit` (D-03: the head lock is the one
/// lock that a pause may hold).
fn root_commit_opts() -> crate::handlers::RetryOpts {
    crate::handlers::RetryOpts { allow_ranks: &[chunk_store::sync::Rank::Head], ..crate::handlers::RetryOpts::default() }
}

/// SC3 / D-18 / D-20, research P4: a store with no progress. Helpers hold
/// both upload slots and the open pack is full, so the pre-gate sync of the
/// commit waits in the slot wait of the flush and ends busy at the stall
/// limit. The commit (`commit_retrying` with the hand-back of `root commit`)
/// gives `MetaError::Busy` at the stall limit: its stall is the limit, its
/// text says that the store made no progress and that the call can be tried
/// again, and its source is the busy error of the sync. It counts one
/// `busy_limit`. Each try ended at its sync: the commit never asked for the
/// exclusive gate. A read and a write of other files during the wait end
/// with no move of the clock. On the base the sync was swallowed, and the
/// cut then waited under the gate.
#[test]
fn rel03_root_commit_with_no_progress_gives_meta_error_busy_at_the_stall_limit() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "stuck", 0o644, 0, 0, 0).unwrap();
    let data = seeded(82, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let others = Others::new(&m, &fs);
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 82));
    let (seen, _slot) = busy_at(&m, &fs, None);
    let before = fs.busy_counters().snapshot();
    let t0 = m.manual.now();
    let o = others.clone();
    let script = script_on(&m.manual, vec![(t0 + 3 * STEP, Box::new(move || o.check("in the pre-gate sync")))]);
    let r = m.manual.drive(STEP, 4 * REL03_STALL, || {
        let head = fs.hold_head();
        crate::commit_timer::commit_retrying(&fs, &fs.commit_gate(), None, &head, Some(Duration::ZERO), root_commit_opts())
    });
    let waited = m.manual.now() - t0;
    let after = fs.busy_counters().snapshot();
    let gate_waits = seen.gate_waits();
    m.manual.advance_until(STEP, LIMIT, || script.ended());
    script.join();
    helpers.free();
    others.finish();
    let failures = others.failures();
    drop(others);
    fs.test_set_pause_hook(None);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    assert_eq!(gate_waits, 0, "the commit asked for the exclusive gate: a busy pre-gate sync must end the try before the gate ({r:?} after {waited:?})");
    let e = match r {
        Err(e) => e,
        Ok(o) => panic!("the commit gave {o:?} on a store with no progress"),
    };
    let text = e.to_string();
    match e {
        slicefs_traits::metadata::MetaError::Busy { stall, source, .. } => {
            assert_eq!(stall, Some(REL03_STALL), "the busy error names the stall limit");
            let source = source.expect("the busy error has the store error of the sync as its source");
            assert!(chunk_store::is_store_busy(&source), "the source is not a busy store error: {source}");
            assert!(source.to_string().contains("no pack upload of the store ended for"), "the source is not the flush stall of the sync: {source}");
        }
        other => panic!("not MetaError::Busy: {other:?}"),
    }
    assert!(text.contains("made no progress for") && text.contains("try"), "the text: {text}");
    assert!(waited >= REL03_STALL && waited <= REL03_STALL + PAUSE_MAX, "the commit gave up after {waited:?}, not at the stall limit {REL03_STALL:?}");
    assert_eq!(after.busy_limit, before.busy_limit + 1, "one busy_limit");
    assert_eq!(failures, Vec::<String>::new(), "a read and a write of other files during the wait");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
}

/// D-15: the cut of a `root commit` try runs in a hand-back scope. The
/// pre-gate sync passes (no pack in flight); then, at the gate wait of the
/// first try, helpers fill both upload slots and the open pack. The cut ends
/// busy at its hand-back under the gate. The retry lets go of the gate,
/// pauses, the store is free in the pause, and a new try succeeds. The cut
/// counts one slot wait, and the first try held the gate for at most the
/// hand-back (zero) plus one step. On the base the cut waited for a slot
/// under the gate until an upload ended: no slot wait, a long hold.
#[test]
fn rel03_a_root_commit_whose_cut_hands_back_is_retried() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "handed", 0o644, 0, 0, 0).unwrap();
    let data = seeded(83, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let (seen, slot) = busy_at(&m, &fs, Some(crate::filesystem::Pause::CommitGateWait));
    let script = free_at_first_retry(&m, &fs, &slot, Box::new(|| {}));
    let reply = m.manual.drive(STEP, 4 * REL03_STALL, || root_commit(&m, &fs));
    let at = m.manual.now();
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    let holds = seen.holds(&fs);
    let slot_waits = seen.slot_waits_since_armed(&fs);
    fs.test_set_pause_hook(None);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("handed");
    assert!(matches!(reply, Ok(crate::ctl::Reply::Committed { new: true, .. })), "the root commit got {reply:?} at {at:?}");
    assert!(holds[0] <= STEP, "the first try held the exclusive gate for {:?} (holds of the tries: {holds:?}): its cut must hand back at once", holds[0]);
    assert!(slot_waits >= 1, "the cut did not end at its hand-back: no slot wait after the store was busy");
    assert!(seen.gate_waits() >= 2, "no new try after the busy cut");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// Review WR-01 (D-15): the clock time after each arm of
/// [`refill_at_every_cut`] at which its helpers are freed: their uploads end
/// (store progress), and the writers fill the slots again at the next cut.
const REFILL_FREE: Duration = Duration::from_secs(1);

/// Review WR-01: the most cuts that [`refill_at_every_cut`] makes busy.
/// After them the store stays free, so a commit that never gets a slot at a
/// busy cut still ends, and the test fails on the count, not on a hang.
const REFILL_MAX: usize = 12;

/// The rig of [`refill_at_every_cut`].
struct Refill {
    /// The cuts that the hook made busy.
    arms: Arc<AtomicUsize>,
    /// The exclusive gate hold of each try before the last one (read at the
    /// gate wait of the next try).
    holds: Arc<Mutex<Vec<Duration>>>,
    /// The helpers of the last arm, until the thread frees them.
    slot: HelperSlot,
    /// The made cuts that still had a slot reservation at the gate release
    /// (a made cut releases it, plan 71-16).
    kept_after_cut: Arc<AtomicUsize>,
    /// Set by the test: the thread ends.
    done: Arc<AtomicBool>,
    /// Set by the thread before its track ends.
    ended: Arc<AtomicBool>,
    h: JoinHandle<()>,
}

/// Review WR-01 (D-15, "with steady writes the slots can be full at every
/// cut while the store makes progress"): a pause hook that makes the store
/// busy at the gate wait of each try of a commit (helpers take each upload
/// slot that they can take, and the open pack is full), at most
/// [`REFILL_MAX`] times, and a tracked thread that frees the helpers of each
/// arm [`REFILL_FREE`] later (their uploads end). So writers fill the slots
/// again before every cut, and the store makes progress between the cuts.
/// The hook keeps the gate hold of each try.
fn refill_at_every_cut(m: &SlowMount, fs: &Arc<SliceFsFilesystem>) -> Refill {
    let slot: HelperSlot = Arc::new(Mutex::new(None));
    let arms = Arc::new(AtomicUsize::new(0));
    let holds = Arc::new(Mutex::new(Vec::new()));
    let kept_after_cut = Arc::new(AtomicUsize::new(0));
    let (h_slot, slow, weak, a, kept, after) = (Arc::clone(&slot), Arc::clone(&m.slow), Arc::downgrade(fs), Arc::clone(&arms), Arc::clone(&holds), Arc::clone(&kept_after_cut));
    fs.test_set_pause_hook(Some(Arc::new(move |p| {
        let Some(fs) = weak.upgrade() else { return };
        if p == crate::filesystem::Pause::CommitGateReleased && fs.content().slot_reserved(false) {
            after.fetch_add(1, Ordering::SeqCst);
        }
        if p != crate::filesystem::Pause::CommitGateWait {
            return;
        }
        let n = a.load(Ordering::SeqCst);
        if n > 0 {
            kept.lock().unwrap().push(fs.test_last_gate_hold());
        }
        if n >= REFILL_MAX {
            return;
        }
        a.store(n + 1, Ordering::SeqCst);
        let helpers = Helpers::spawn_on(&slow, &fs, 4 << 10, Some(RIG_HAND_BACK));
        fill_open_pack(&fs, 90 + n as u64);
        *h_slot.lock().unwrap() = Some(helpers);
    })));
    let (done, ended) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let clock: Arc<dyn Clock> = m.manual.clone();
    let (s2, d2, e2) = (Arc::clone(&slot), Arc::clone(&done), Arc::clone(&ended));
    let (ready_tx, ready) = channel();
    let h = std::thread::Builder::new()
        .name("frees the helpers of each cut".to_string())
        .spawn(move || {
            let _track = clock.track("frees the helpers of each cut");
            ready_tx.send(()).ok();
            while !d2.load(Ordering::SeqCst) {
                if s2.lock().unwrap().is_none() {
                    clock.sleep(LOOK);
                    continue;
                }
                clock.sleep(REFILL_FREE);
                let helpers = s2.lock().unwrap().take();
                if let Some(mut helpers) = helpers {
                    helpers.free();
                }
            }
            e2.store(true, Ordering::SeqCst);
        })
        .unwrap();
    rt::within(&ready).expect("the thread that frees the helpers is tracked");
    Refill { arms, holds, slot, kept_after_cut, done, ended, h }
}

impl Refill {
    /// End the thread (the clock moves until it ends its track) and free
    /// the helpers that are left. It gives the busy cuts, the gate hold of
    /// each try (the last one from `fs`), and the made cuts that kept a
    /// reservation.
    fn end(self, m: &SlowMount, fs: &SliceFsFilesystem) -> (usize, Vec<Duration>, usize) {
        let mut holds = self.holds.lock().unwrap().clone();
        holds.push(fs.test_last_gate_hold());
        self.done.store(true, Ordering::SeqCst);
        let ended = Arc::clone(&self.ended);
        m.manual.advance_until(STEP, LIMIT, || ended.load(Ordering::SeqCst));
        rt::until("the thread that frees the helpers ended", || self.h.is_finished());
        self.h.join().expect("the thread that frees the helpers");
        let left = self.slot.lock().unwrap().take();
        if let Some(mut helpers) = left {
            helpers.free();
        }
        (self.arms.load(Ordering::SeqCst), holds, self.kept_after_cut.load(Ordering::SeqCst))
    }
}

/// `root commit` of `fs` on a thread of the name [`CUT_THREAD`] (its pack
/// writes do not wait in the hold), with the clock driven by steps of `STEP`
/// up to `limit`.
fn root_commit_on_the_cut_thread(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, limit: Duration) -> Result<crate::ctl::Reply, String> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name(CUT_THREAD.to_string())
            .spawn_scoped(scope, || m.manual.drive(STEP, limit, || root_commit(m, fs)))
            .unwrap()
            .join()
            .expect("the root commit thread")
    })
}

/// Review WR-01 (D-15), with progress: writers fill the upload slots and the
/// open pack again before each cut of a `root commit`, and their uploads end
/// after each cut ([`refill_at_every_cut`]). The store makes progress, so
/// the retry does not give up. The cut hands back at once at each try (D-15:
/// no wait for a slot under the exclusive gate), so with no reservation it
/// never gets a slot: the commit would try again while the store makes
/// progress, with the head lock held. With the reservation (plan 71-16),
/// the first busy cut keeps the next free slot for the commit: the second
/// try gets it, and the made cut releases it. No try holds the gate for a wait (each hold is below
/// `PAUSE_MIN` on the clock; the doubled hand-back of 71-15 held it for up
/// to 10 s). Then a timer commit works (the head lock is free), and a new
/// mount reads the file back.
#[test]
fn wr01_a_root_commit_whose_slots_are_full_at_every_cut_while_the_store_makes_progress_ends() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "refilled", 0o644, 0, 0, 0).unwrap();
    let data = seeded(88, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let refill = refill_at_every_cut(&m, &fs);
    let reply = root_commit_on_the_cut_thread(&m, &fs, 8 * LIMIT);
    fs.test_set_pause_hook(None);
    let (arms, holds, kept_after_cut) = refill.end(&m, &fs);
    let timed = m.manual.drive(STEP, LIMIT, || crate::commit_timer::timed_commit(&fs, &fs.commit_gate()));
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("refilled");
    assert!(matches!(reply, Ok(crate::ctl::Reply::Committed { new: true, .. })), "the root commit got {reply:?} after {arms} busy cuts");
    assert!(holds.iter().all(|h| *h < PAUSE_MIN), "a try held the exclusive gate for a wait (holds of the tries: {holds:?}): the cut must not wait for a slot under the gate");
    assert_eq!(arms, 2, "the root commit needed {arms} tries with full slots at each cut (holds {holds:?}): the second try must get the slot that the first busy cut reserved");
    assert_eq!(kept_after_cut, 0, "a made cut kept its slot reservation: the finish must keep no slot from the writers");
    assert!(matches!(timed, Ok(Some(_))), "a timer commit after the root commit: {timed:?}");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// Review WR-01 (D-15, SC3), with no progress: the slots are full at the
/// first cut of a `root commit` and no upload ends. The first try ends busy
/// at its cut; the next tries end at the pre-gate sync, which waits in the
/// slot wait of the flush until the stall limit. `root commit` gives the
/// busy error at the stall limit (the CLI exits 75 for it:
/// `root_commit_on_a_busy_mount_exits_75`), and only the first try asked
/// for the gate. The busy cut registered the slot reservation of the retry
/// (plan 71-16), and the busy end released it: no slot leaks, so helpers
/// fill both upload slots again. The head lock is free after it: a timer
/// commit works when the store is free, and a new mount reads the file back.
#[test]
fn wr01_a_root_commit_whose_cut_meets_full_slots_with_no_progress_gives_busy_at_the_stall_limit() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "stuck-cut", 0o644, 0, 0, 0).unwrap();
    let data = seeded(89, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let (seen, slot) = busy_at(&m, &fs, Some(crate::filesystem::Pause::CommitGateWait));
    let (reserved, script) = reserved_at_first_retry(&m, &fs);
    let t0 = m.manual.now();
    let reply = m.manual.drive(STEP, 4 * REL03_STALL, || root_commit(&m, &fs));
    let waited = m.manual.now() - t0;
    m.manual.advance_until(STEP, LIMIT, || script.ended());
    script.join();
    fs.test_set_pause_hook(None);
    let helpers = slot.lock().unwrap().take();
    if let Some(mut helpers) = helpers {
        helpers.free();
    }
    let (left, filled) = slots_after_the_retry(&m, &fs);
    let timed = m.manual.drive(STEP, LIMIT, || crate::commit_timer::timed_commit(&fs, &fs.commit_gate()));
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("stuck-cut");
    let Err(e) = &reply else { panic!("the root commit gave {reply:?} on a store with no progress") };
    assert!(e.contains("the store is busy: it made no progress for 7 s"), "the reply: {e}");
    assert_eq!(seen.gate_waits(), 1, "a later try asked for the gate: it must end at its pre-gate sync");
    assert!(waited >= REL03_STALL && waited <= REL03_STALL + 2 * PAUSE_MAX, "the root commit gave up after {waited:?}, not at the stall limit {REL03_STALL:?}");
    assert_eq!(reserved.load(Ordering::SeqCst), 1, "the busy cut did not register the reservation: the test did not run the case");
    assert!(!left, "the busy end of the retry left its slot reservation");
    assert_eq!(filled, 2, "helpers filled {filled} upload slots after the busy end: the reservation leaked a slot");
    assert!(matches!(timed, Ok(Some(_))), "a timer commit after the store is free: {timed:?}");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// A script that waits on the clock (at most `FIRST_RETRY_BOUND`) for the
/// first busy try of a commit and notes (1) or not (2) that the retry has a
/// slot reservation (plan 71-16). 0: the script did not run yet.
fn reserved_at_first_retry(m: &SlowMount, fs: &Arc<SliceFsFilesystem>) -> (Arc<AtomicUsize>, Script) {
    let (manual, fs) = (Arc::clone(&m.manual), Arc::clone(fs));
    let (noted, seen) = (Arc::new(AtomicUsize::new(0)), fs.store_busy_retries());
    let n = Arc::clone(&noted);
    let event: Box<dyn FnOnce() + Send> = Box::new(move || {
        let start = manual.now();
        while fs.store_busy_retries() == seen && manual.now() - start < FIRST_RETRY_BOUND {
            manual.sleep(LOOK);
        }
        n.store(if fs.content().slot_reserved(false) { 1 } else { 2 }, Ordering::SeqCst);
    });
    (noted, script_on(&m.manual, vec![(m.manual.now(), event)]))
}

/// After a retry of a commit ended: is a slot reservation left, and how many
/// upload slots do new helpers fill (2 when no slot leaked)?
fn slots_after_the_retry(m: &SlowMount, fs: &Arc<SliceFsFilesystem>) -> (bool, usize) {
    let left = fs.content().slot_reserved(false);
    let mut again = Helpers::start(m, fs);
    let filled = m.slow.held();
    again.free();
    (left, filled)
}

/// Plan 71-16, the stop: a stop signal at the gate wait of the first try of a
/// `root commit`, when the store is full. Phase 73.1 (rule 1: `root commit`
/// runs in the stop rule, `storage_engine::StopEnds`): the cut then ends at
/// the stop in its first slot wait turn and does not hand back (before Phase
/// 73.1 it handed back and registered the reservation, and the retry ended
/// at the stop). The commit ends with the stop error (not busy, not
/// `Corrupted`), and no reservation is left: helpers fill both upload slots
/// again. The unmount commits, and a new mount reads the file back.
#[test]
fn wr01_a_root_commit_stopped_after_a_busy_cut_leaves_no_reserved_slot() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "stopped-cut", 0o644, 0, 0, 0).unwrap();
    let data = seeded(91, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let slot: HelperSlot = Arc::new(Mutex::new(None));
    // The hand-backs of the store when the hook made it busy (the put of
    // `fill_open_pack` that met the full store hands back too).
    let armed_yields = Arc::new(AtomicU64::new(u64::MAX));
    let (h, slow, armed) = (Arc::clone(&slot), Arc::clone(&m.slow), Arc::clone(&armed_yields));
    let seen = commit_hook(&fs, Some(crate::filesystem::Pause::CommitGateWait), Box::new(move |fs| {
        let helpers = Helpers::spawn_on(&slow, fs, 4 << 10, Some(RIG_HAND_BACK));
        fill_open_pack(fs, 92);
        *h.lock().unwrap() = Some(helpers);
        armed.store(fs.content().slot_yields(), Ordering::SeqCst);
        fs.stop_flag().stop_own();
    }));
    let reply = m.manual.drive(STEP, 4 * REL03_STALL, || root_commit(&m, &fs));
    let (yields, armed_yields) = (fs.content().slot_yields(), armed_yields.load(Ordering::SeqCst));
    fs.test_set_pause_hook(None);
    let helpers = slot.lock().unwrap().take();
    if let Some(mut helpers) = helpers {
        helpers.free();
    }
    let (left, filled) = slots_after_the_retry(&m, &fs);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("stopped-cut");
    let Err(e) = &reply else { panic!("the root commit gave {reply:?} after a stop") };
    assert!(e.contains("a stop signal came while the store was busy"), "the reply: {e}");
    assert_eq!(seen.gate_waits(), 1, "one try: the retry ends at the stop");
    assert_ne!(armed_yields, u64::MAX, "the hook did not make the store busy: the test did not run the case");
    assert!(!e.contains("Corrupted"), "the reply of a stopped cut must not say Corrupted: {e}");
    assert_eq!(yields, armed_yields, "the cut handed back after the stop: the stop rule must end its slot wait (Phase 73.1)");
    assert!(!left, "the stop of the retry left its slot reservation");
    assert_eq!(filled, 2, "helpers filled {filled} upload slots after the stop: the reservation leaked a slot");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// Plan 71-16, one upload slot: the reservation of a `root commit` keeps the
/// only slot, so the owner must be able to use it in its own pre-gate sync
/// (else that sync waits for its own reservation, with no upload in flight,
/// and the commit ends busy at the stall limit). Helpers fill the slot and
/// the open pack at the gate wait of the first try; the cut hands back and
/// registers the reservation; the helpers are freed in the pause. The second
/// try seals the full open pack in its pre-gate sync and succeeds, with no
/// stall wait.
#[test]
fn wr01_with_one_slot_the_pre_gate_sync_of_the_owner_uses_its_kept_slot() {
    let config = crate::Config::builder().mount_stall_limit(REL03_STALL.as_secs()).build().unwrap();
    let m = slow_mount_on(config, storage_engine::Tuning { pack_objects: 4, seals_in_flight: 1, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "one-slot", 0o644, 0, 0, 0).unwrap();
    let data = seeded(95, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let slot: HelperSlot = Arc::new(Mutex::new(None));
    let (h, slow) = (Arc::clone(&slot), Arc::clone(&m.slow));
    let seen = commit_hook(&fs, Some(crate::filesystem::Pause::CommitGateWait), Box::new(move |fs| {
        let helpers = Helpers::spawn_slots(&slow, fs, 4 << 10, Some(RIG_HAND_BACK), 1);
        fill_open_pack(fs, 96);
        *h.lock().unwrap() = Some(helpers);
    }));
    // In the pause after the busy cut: the held upload ends (store
    // progress), and the helpers stop. The helper that waits for the kept
    // slot waits on the clock, so the helpers are joined after the commit.
    let (manual, f2, slot2, seen_retries) = (Arc::clone(&m.manual), Arc::clone(&fs), Arc::clone(&slot), fs.store_busy_retries());
    let event: Box<dyn FnOnce() + Send> = Box::new(move || {
        let start = manual.now();
        while f2.store_busy_retries() == seen_retries && manual.now() - start < FIRST_RETRY_BOUND {
            manual.sleep(LOOK);
        }
        let g = slot2.lock().unwrap();
        let Some(helpers) = g.as_ref() else { return };
        let before = f2.content().progress();
        helpers.stop.store(true, Ordering::SeqCst);
        helpers.slow.hold(false);
        rt::until_with("the held upload ended", || helpers.slow.state(), || f2.content().progress() != before);
    });
    let script = script_on(&m.manual, vec![(m.manual.now(), event)]);
    let t0 = m.manual.now();
    let reply = m.manual.drive(STEP, 4 * REL03_STALL, || root_commit(&m, &fs));
    let waited = m.manual.now() - t0;
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    let helpers = slot.lock().unwrap().take();
    if let Some(mut helpers) = helpers {
        // A helper put that still waits for the kept slot ends at its
        // hand-back (`RIG_HAND_BACK`, below one step); the helpers then see
        // the stop and end.
        m.manual.advance(STEP);
        helpers.free();
    }
    let yields = fs.content().slot_yields();
    fs.test_set_pause_hook(None);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("one-slot");
    assert!(matches!(reply, Ok(crate::ctl::Reply::Committed { new: true, .. })), "the root commit got {reply:?} after {waited:?}: with one slot the owner sync must use the kept slot");
    assert!(yields >= 1, "the cut did not hand back: the test did not run the case");
    assert_eq!(seen.gate_waits(), 2, "two tries: the busy cut and the made one");
    assert!(waited < REL03_STALL, "the root commit took {waited:?}: a sync waited for the stall limit");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// Plan 71-16, no writer starvation: while a `root commit` waits in its
/// pause after a busy cut (its reservation keeps one of the two slots), the
/// held uploads end and a writer of the mount stores: its puts seal packs
/// into the other slot and upload them, with the reservation in place. Then
/// the commit ends with success, and a new mount reads the file back.
#[test]
fn wr01_a_writer_stores_while_a_root_commit_waits_for_its_reserved_slot() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "waiting-cut", 0o644, 0, 0, 0).unwrap();
    let data = seeded(93, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let (_seen, slot) = busy_at(&m, &fs, Some(crate::filesystem::Pause::CommitGateWait));
    // (reserved before, reserved after, the results of the puts, the store progress before and after)
    type Saw = (bool, bool, Vec<Result<(), String>>, u64, u64);
    let saw: Arc<Mutex<Option<Saw>>> = Arc::new(Mutex::new(None));
    let (manual, f2, s2, slot2) = (Arc::clone(&m.manual), Arc::clone(&fs), Arc::clone(&saw), Arc::clone(&slot));
    let seen_retries = fs.store_busy_retries();
    let event: Box<dyn FnOnce() + Send> = Box::new(move || {
        let start = manual.now();
        while f2.store_busy_retries() == seen_retries && manual.now() - start < FIRST_RETRY_BOUND {
            manual.sleep(LOOK);
        }
        let helpers = slot2.lock().unwrap().take();
        if let Some(mut helpers) = helpers {
            helpers.free();
        }
        let before = f2.content().slot_reserved(false);
        let p0 = f2.content().progress();
        let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
        let puts = (0..8u64).map(|i| f2.content().put(&seeded(9300 + i, 4 << 10)).map(drop).map_err(|e| e.to_string())).collect();
        let after = f2.content().slot_reserved(false);
        *s2.lock().unwrap() = Some((before, after, puts, p0, f2.content().progress()));
    });
    let script = script_on(&m.manual, vec![(m.manual.now(), event)]);
    let reply = m.manual.drive(STEP, 4 * REL03_STALL, || root_commit(&m, &fs));
    m.manual.advance_until(STEP, LIMIT, || script.ended());
    script.join();
    fs.test_set_pause_hook(None);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("waiting-cut");
    let (before, after, puts, p0, p1) = saw.lock().unwrap().take().expect("the writer of the script ran");
    assert!(before && after, "no reservation while the writer stored (before {before}, after {after}): the test did not run the case");
    assert!(puts.iter().all(Result::is_ok), "a put of the writer failed while a root commit waited for its reserved slot: {puts:?}");
    assert!(p1 > p0, "the writer uploaded no pack while the reservation was in place");
    assert!(matches!(reply, Ok(crate::ctl::Reply::Committed { new: true, .. })), "the root commit got {reply:?}");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content == data, "a new mount reads the file back");
}

/// SC3 / D-20: a read and a write of other files of the mount end with no
/// move of the clock while a `root commit` retry waits in its pause (the
/// rig of `rel03_a_root_commit_whose_cut_hands_back_is_retried`; the wait in
/// the pre-gate sync is the check of
/// `rel03_root_commit_with_no_progress_gives_meta_error_busy_at_the_stall_limit`).
/// On the base the cut waited for a slot with the gate held, so the read
/// waited behind it.
#[test]
fn rel03_a_reader_and_a_writer_are_not_blocked_while_a_root_commit_retry_waits() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "paused", 0o644, 0, 0, 0).unwrap();
    let data = seeded(84, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let others = Others::new(&m, &fs);
    let (_seen, slot) = busy_at(&m, &fs, Some(crate::filesystem::Pause::CommitGateWait));
    let o = others.clone();
    let script = free_at_first_retry(&m, &fs, &slot, Box::new(move || o.check("in a retry pause")));
    let reply = m.manual.drive(STEP, 4 * REL03_STALL, || root_commit(&m, &fs));
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    others.finish();
    let (failures, checks) = (others.failures(), others.checks.load(Ordering::SeqCst));
    drop(others);
    fs.test_set_pause_hook(None);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    assert_eq!(failures, Vec::<String>::new(), "a read and a write of other files while the retry waits");
    assert_eq!(checks, 1, "the check ran");
    assert!(matches!(reply, Ok(crate::ctl::Reply::Committed { new: true, .. })), "the root commit got {reply:?}");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
}

/// The time between two rounds of store progress in
/// `rel03_root_commit_waits_outside_the_gate_while_the_store_makes_progress_and_succeeds`.
/// A round waits for the next busy try of the commit (it ends its uploads
/// only while the retry pauses), and the retry checks its stall after each
/// try, before its pause: so a round comes up to one try
/// (`SHORT_SLOT_STALL`) and one pause (`PAUSE_MAX`) after its time, and the
/// rounds must be that much below the stall limit (60 s).
const COMMIT_ROUND: Duration = Duration::from_secs(55);

/// SC3 / D-20: `root commit` on a store that is busy for five rounds of 55 s
/// (past the stall limit of 60 s several times) and makes progress. Helpers
/// hold both upload slots and the open pack is full; each try ends busy at
/// the pre-gate sync (`SHORT_SLOT_STALL`). In each round, while the retry
/// pauses, a read and a write of other files end with no clock move, then
/// the held uploads end and the store is busy again. After round 5 the store
/// is free and the commit succeeds; a new mount reads the file back. A gate
/// watch also reads and writes one step after each gate wait of the commit:
/// on the base the cut then waited for a slot with the gate held.
#[test]
fn rel03_root_commit_waits_outside_the_gate_while_the_store_makes_progress_and_succeeds() {
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, slot_stall: SHORT_SLOT_STALL, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "rounds", 0o644, 0, 0, 0).unwrap();
    let data = seeded(85, 16 << 10);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let others = Others::new(&m, &fs);
    let helpers = Arc::new(Mutex::new(Some(Helpers::start(&m, &fs))));
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 85));
    let (seen, _slot) = busy_at(&m, &fs, None);
    let t0 = m.manual.now();
    let mut events: Vec<(Duration, Box<dyn FnOnce() + Send>)> = Vec::new();
    for s in 1..=(COMMIT_ROUND.as_secs() as u32 * ROUNDS + 10) {
        let at = t0 + STEP * s;
        let (o, fs2, manual, slow, seen2, helpers2) = (others.clone(), Arc::clone(&fs), Arc::clone(&m.manual), Arc::clone(&m.slow), Arc::clone(&seen), Arc::clone(&helpers));
        let event: Box<dyn FnOnce() + Send> = if s % COMMIT_ROUND.as_secs() as u32 == 0 {
            let n = s / COMMIT_ROUND.as_secs() as u32;
            Box::new(move || {
                let tries = fs2.store_busy_retries();
                let start = manual.now();
                while fs2.store_busy_retries() == tries {
                    assert!(manual.now() - start < LIMIT, "round {n}: no busy try of the commit");
                    manual.sleep(LOOK);
                }
                o.check(&format!("round {n}, in a retry pause"));
                if n < ROUNDS {
                    end_held_uploads(&slow, &fs2, 850 + u64::from(n));
                } else if let Some(mut h) = helpers2.lock().unwrap().take() {
                    h.free();
                }
            })
        } else {
            Box::new(move || {
                let asked = seen2.asked.lock().unwrap().take_if(|t| manual.now() > *t);
                if asked.is_some() {
                    o.check("one step after a gate wait of the commit");
                }
            })
        };
        events.push((at, event));
    }
    let script = script_on(&m.manual, events);
    let reply = m.manual.drive(STEP, 6 * LIMIT, || root_commit(&m, &fs));
    let at = m.manual.now() - t0;
    m.manual.advance_until(STEP, 2 * LIMIT, || script.ended());
    script.join();
    if let Some(mut h) = helpers.lock().unwrap().take() {
        h.free();
    }
    others.finish();
    let (failures, checks) = (others.failures(), others.checks.load(Ordering::SeqCst));
    // `others` holds the file system: the unmount must be the last holder.
    drop(others);
    fs.test_set_pause_hook(None);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.try_read_back("rounds");
    eprintln!("rel03 rounds: the root commit got {reply:?} at {at:?}; checks {checks}; failures {failures:?}");
    assert_eq!(failures, Vec::<String>::new(), "reads and writes of other files while the commit waits");
    assert!(checks >= ROUNDS as usize, "a check in each round");
    assert!(matches!(reply, Ok(crate::ctl::Reply::Committed { new: true, .. })), "the root commit got {reply:?} at {at:?}: it must wait while the store makes progress");
    assert!(at >= COMMIT_ROUND * ROUNDS, "the commit ended at {at:?}, before the store was free at {:?}", COMMIT_ROUND * ROUNDS);
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content.as_deref() == Ok(data.as_slice()), "a new mount reads the file back");
}

/// The time between two ends of held uploads in the sustained-writes test
/// (an upload interval).
const UPLOAD_EVERY: Duration = Duration::from_secs(5);

/// The part of each upload interval in which the slow backend holds no
/// write (from its start).
const UPLOAD_FREE: Duration = Duration::from_secs(2);

/// D-15, the sustained-writes test of the research: does a `root commit`
/// retry with the hand-back of `ctl` end with success while writers keep the
/// upload slots busy (no livelock)?
///
/// The rig, all on the clock: the slow backend holds each pack write on the
/// clock (no event hold), and lets them go for `UPLOAD_FREE` at the start of
/// each `UPLOAD_EVERY`. Two filler threads put small objects (one each 50 ms
/// of the clock), so they keep the upload slots held. A writer thread
/// writes 4 KiB to a file each 100 ms of the clock through the gate, as a
/// FUSE write (`gate_shared_bounded`, with a zero hand-back: it never waits
/// on the clock under the gate; its own pack writes are not held, see
/// `WRITER_THREAD`). At the gate wait of the first try, the hook fills both
/// slots and the open pack, so the first cut must meet a full store. Then
/// `root commit` runs through `ctl`.
///
/// It asserts: (a) the commit returns `Ok` within 10 upload intervals while
/// the writer still runs; (b) the writer wrote during the retry; (c) each
/// try held the exclusive gate for less than one upload interval; (d) the
/// cut handed back (a slot wait for each busy try, and busy tries counted);
/// (e) the writer file reads back in full after the commit and after a new
/// mount, and its manifest digest is not ZERO (research P17). The test
/// prints one line `D15 ...` with the gate hold of each try.
#[test]
fn commit_retry_ends_with_success_while_writers_keep_the_slots_busy() {
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let clock = fs.clock();
    m.slow.event.store(false, Ordering::SeqCst);
    m.slow.hold(true);
    let stop = Arc::new(AtomicBool::new(false));
    let fillers: Vec<JoinHandle<()>> = (0..2u64)
        .map(|f| {
            let (fs, stop, clock) = (Arc::clone(&fs), Arc::clone(&stop), Arc::clone(&clock));
            std::thread::spawn(move || {
                let _hand_back = storage_engine::HandBack::enter(Some(Duration::ZERO));
                let mut n = 0u64;
                while !stop.load(Ordering::SeqCst) {
                    let _ = fs.content().put(&seeded(9000 * (f + 1) + n, 4 << 10));
                    n += 1;
                    clock.sleep(5 * LOOK);
                }
            })
        })
        .collect();
    // The fillers sleep on the clock between their puts: move it.
    m.manual.advance_until(LOOK, LIMIT, || m.slow.held() >= 2);
    assert!(m.slow.held() >= 2, "the fillers hold both upload slots: {}", m.slow.state());
    // The writer: a file of the mount, written as a FUSE write.
    let (ino, fh) = fs.test_create(1, "sustained", 0o644, 0, 0, 0).unwrap();
    let written = Arc::new(Mutex::new(Vec::<u8>::new()));
    let writer = {
        let (fs, stop, clock, written) = (Arc::clone(&fs), Arc::clone(&stop), Arc::clone(&clock), Arc::clone(&written));
        std::thread::Builder::new()
            .name(WRITER_THREAD.to_string())
            .spawn(move || {
                let _hand_back = storage_engine::HandBack::enter(Some(Duration::ZERO));
                let mut n = 0u64;
                while !stop.load(Ordering::SeqCst) {
                    let off = written.lock().unwrap().len() as u64;
                    let data = seeded(7000 + n, 4 << 10);
                    let admit = fs.throttle_write();
                    let r = match fs.gate_shared_bounded() {
                        Ok(_op) => crate::handlers::handle_write_admitted(&fs, fh, off, &data, 0, admit),
                        Err(e) => WriteResult::Error(e),
                    };
                    match r {
                        WriteResult::Ok(k) => {
                            assert_eq!(k as usize, data.len(), "a short write");
                            written.lock().unwrap().extend_from_slice(&data);
                            n += 1;
                        }
                        // A busy store: the write applied nothing; it tries again.
                        WriteResult::Error(libc::EIO) => {}
                        WriteResult::Error(e) => panic!("the writer: errno {e}"),
                    }
                    clock.sleep(10 * LOOK);
                }
            })
            .unwrap()
    };
    // The slots are full at the gate wait of the first try.
    let slow = Arc::clone(&m.slow);
    let seen = commit_hook(&fs, Some(crate::filesystem::Pause::CommitGateWait), Box::new(move |fs| {
        slow.hold(true);
        let done = Arc::new(AtomicBool::new(false));
        let plugs: Vec<JoinHandle<()>> = (0..2u64)
            .map(|p| {
                let (fs, done) = (Arc::clone(fs), Arc::clone(&done));
                std::thread::spawn(move || {
                    let _hand_back = storage_engine::HandBack::enter(Some(Duration::ZERO));
                    let mut n = 0u64;
                    while !done.load(Ordering::SeqCst) {
                        let _ = fs.content().put(&seeded(8000 * (p + 1) + n, 4 << 10));
                        n += 1;
                    }
                })
            })
            .collect();
        rt::until_with("the plugs hold both upload slots", || slow.state(), || slow.held() >= 2);
        done.store(true, Ordering::SeqCst);
        // The open pack to its object count: the next put needs a slot.
        let _hand_back = storage_engine::HandBack::enter(Some(Duration::ZERO));
        for i in 0u64..64 {
            if fs.content().put(&seeded(8500 + i, 4 << 10)).is_err() {
                break;
            }
        }
        // The plugs end at the next end of the held writes.
        drop(plugs);
    }));
    // The held writes end for `UPLOAD_FREE` at the start of each interval.
    // The intervals end with the commit (`rounds_on`): then the disk is free.
    let t0 = m.manual.now();
    let rounds_on = Arc::new(AtomicBool::new(true));
    let mut events: Vec<(Duration, Box<dyn FnOnce() + Send>)> = Vec::new();
    for k in 1..=20u32 {
        let (on, off, run, run2) = (Arc::clone(&m.slow), Arc::clone(&m.slow), Arc::clone(&rounds_on), Arc::clone(&rounds_on));
        events.push((t0 + UPLOAD_EVERY * k, Box::new(move || on.hold(!run.load(Ordering::SeqCst)))));
        events.push((t0 + UPLOAD_EVERY * k + UPLOAD_FREE, Box::new(move || off.hold(run2.load(Ordering::SeqCst)))));
    }
    let script = script_on(&m.manual, events);
    let wrote_before = written.lock().unwrap().len();
    let retries = fs.store_busy_retries();
    let reply = m.manual.drive(STEP, 10 * UPLOAD_EVERY, || root_commit(&m, &fs));
    let took = m.manual.now() - t0;
    let writer_ran = !writer.is_finished();
    let wrote_during = written.lock().unwrap().len() - wrote_before;
    let tries = fs.store_busy_retries() - retries;
    let holds = seen.holds(&fs);
    let slot_waits = seen.slot_waits_since_armed(&fs);
    fs.test_set_pause_hook(None);
    println!(
        "D15 hand_back=ctl took_s={:.1} tries={} busy_tries={tries} holds_ms={:?} slot_waits_since_armed={slot_waits} writer_bytes_during={wrote_during}",
        took.as_secs_f64(),
        holds.len(),
        holds.iter().map(Duration::as_millis).collect::<Vec<_>>()
    );
    // The end: the writer and the fillers stop, the disk is free.
    rounds_on.store(false, Ordering::SeqCst);
    stop.store(true, Ordering::SeqCst);
    m.slow.hold(false);
    m.manual.advance_until(STEP, LIMIT, || writer.is_finished() && fillers.iter().all(JoinHandle::is_finished));
    writer.join().expect("the writer");
    for f in fillers {
        f.join().expect("a filler");
    }
    m.manual.advance_until(STEP, 30 * UPLOAD_EVERY, || script.ended());
    script.join();
    let model = written.lock().unwrap().clone();
    let live = fs.test_read(ino, 0, model.len() as u32 + 1);
    let released = fs.test_release(ino, fh);
    let digest = fs.meta().manifest_digest(ino);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back_all(&["sustained"], model.len() + 1).remove(0);
    assert!(matches!(reply, Ok(crate::ctl::Reply::Committed { new: true, .. })), "the root commit got {reply:?} after {took:?}: it must end with success while writers keep the slots busy");
    assert!(writer_ran, "the writer stopped before the commit ended");
    assert!(wrote_during > 0, "the writer wrote nothing during the retry: it was starved");
    for (i, h) in holds.iter().enumerate() {
        assert!(*h < UPLOAD_EVERY, "try {i} held the exclusive gate for {h:?} (holds {holds:?}): not below one upload interval");
    }
    assert!(tries > 0, "the commit met no busy store: the test did not run the case");
    assert!(slot_waits >= tries, "{tries} busy tries but {slot_waits} slot waits after the store was busy at the cut");
    assert!(live.as_deref() == Ok(model.as_slice()), "the writer file does not read back after the commit");
    assert_eq!(released, Ok(()), "the release");
    assert!(digest.is_some_and(|d| d != slicefs_traits::key::ObjectKey::ZERO), "the manifest digest of the writer file: {digest:?}");
    assert!(committed, "the unmount commits");
    assert!(content == model, "a new mount reads back every byte of the writer ({} of {} bytes)", content.len(), model.len());
}

// ── Phase 71 (#422, REL-03): the final unit at the unmount (Plan 71-09) ─────

/// The FUSE `destroy` of a mount (`MountedFs::destroy`: the own stop flag,
/// the drains, then `shutdown`), with the clock moved for at most `bound`.
/// It gives `final_commit_ok` after the destroy.
fn destroy_on(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, bound: Duration) -> bool {
    m.manual.drive(STEP, bound, || {
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(fs), None));
        fs.final_commit_ok()
    })
}

/// A new mount of `m` reads the file `name` (see
/// [`SlowMount::try_read_back`]); also the `Replayed` lines of its start (a
/// replay of a write log that the last mount left).
fn read_back_replayed(m: &SlowMount, name: &str) -> (Result<Vec<u8>, String>, Vec<String>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let keep = Arc::clone(&lines);
    let r = m.try_read_back_to(name, Arc::new(move |l: &str| keep.lock().unwrap().push(l.to_string())));
    let replayed = lines.lock().unwrap().iter().filter(|l| l.starts_with("Replayed ")).cloned().collect();
    (r, replayed)
}

/// Helpers that hold both upload slots of `m` and an open pack at its
/// object count, so the next put of a thread needs a slot. The helpers go
/// into the slot that it returns.
fn busy_store(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, seed: u64) -> HelperSlot {
    let slot: HelperSlot = Arc::new(Mutex::new(Some(Helpers::start(m, fs))));
    m.manual.drive(STEP, LIMIT, || fill_open_pack(fs, seed));
    slot
}

/// REL-03 / D-14 / D-17 (the tracer of Plan 71-09): a file is written and
/// released before the unmount, so no cell is live at the destroy and the
/// first busy step of the final unit is the final commit. The store is busy
/// (helpers hold both upload slots, the open pack is at its object count),
/// so the commit waits in a stall wait of the engine and ends busy at
/// `SHORT_SLOT_STALL` with no upload end. The destroy set the own stop flag
/// first. The final unit must try again in spite of the flag: the store is
/// free in the pause of the retry, the next try commits, and a new mount
/// reads the file with no replay to do. On the plan start the final commit
/// fails at the first busy result.
#[test]
fn rel03_the_final_commit_retries_after_the_stop_flag_while_the_store_makes_progress() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let data = seeded(91, CHUNK);
    let (ino, fh) = create_logged(&fs, "final");
    write_logged(&fs, fh, 0, &data);
    assert!(matches!(crate::handlers::handle_release(&fs, ino, fh), EmptyResult::Ok), "the release before the unmount");
    let slot = busy_store(&m, &fs, 91);
    let slot_waits = fs.busy_counters().snapshot().slot_wait;
    let retries = fs.store_busy_retries();
    let script = free_at_first_retry(&m, &fs, &slot, Box::new(|| {}));
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    let stopped = fs.stop_flag().is_set();
    let (waits, tries) = (fs.busy_counters().snapshot().slot_wait - slot_waits, fs.store_busy_retries() - retries);
    let failure = fs.final_failure();
    drop(fs);
    let report = started.stop();
    let (content, replayed) = read_back_replayed(&m, "final");
    eprintln!(
        "final unit with progress: committed={committed} took={took:?} slot_waits={waits} busy_tries={tries} stop={stopped} failure={failure:?}; report={report:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(committed, "the final commit failed after {took:?} ({waits} slot waits): a busy final commit must be tried again after the stop flag while the store makes progress");
    assert!(waits >= 1 && tries >= 1, "the final commit met no busy store: the test did not run the case ({waits} slot waits, {tries} busy tries)");
    assert!(stopped, "the destroy sets the own stop flag before the final commit");
    assert_eq!(failure, None, "a final unit that succeeds has no failure text");
    assert!(!report.final_commit_failed, "{report:?}");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(replayed.is_empty(), "the final commit covers the write log: the next mount must replay nothing: {replayed:?}");
}

/// A file written and released through the handlers (its records go into
/// the write log) before the unmount: no cell of it is live at the destroy.
fn released_file(fs: &SliceFsFilesystem, name: &str, data: &[u8]) {
    let (ino, fh) = create_logged(fs, name);
    write_logged(fs, fh, 0, data);
    assert!(matches!(crate::handlers::handle_release(fs, ino, fh), EmptyResult::Ok), "the release of {name} before the unmount");
}

/// Free the helpers of `slot` (if a hook or a script did not free them yet).
fn free_slot(slot: &HelperSlot) {
    let helpers = slot.lock().unwrap().take();
    if let Some(mut helpers) = helpers {
        helpers.free();
    }
}

/// A script that frees the helpers of `slot` (with the clock held) when the
/// count `count` of the busy counters of `fs` moves. It waits on the clock
/// for at most `bound`.
fn free_at_count(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, slot: &HelperSlot, bound: Duration, count: fn(&BusySnapshot) -> u64) -> Script {
    let (manual, fs, slot) = (Arc::clone(&m.manual), Arc::clone(fs), Arc::clone(slot));
    let seen = count(&fs.busy_counters().snapshot());
    let event: Box<dyn FnOnce() + Send> = Box::new(move || {
        let start = manual.now();
        while count(&fs.busy_counters().snapshot()) == seen && manual.now() - start < bound {
            manual.sleep(LOOK);
        }
        free_slot(&slot);
    });
    script_on(&m.manual, vec![(m.manual.now(), event)])
}

/// [`free_at_count`] at the give-up of a busy retry (the `busy_limit` count
/// moved): a commit after the give-up would then find a free store and move
/// the head (M36).
fn free_at_give_up(m: &SlowMount, fs: &Arc<SliceFsFilesystem>, slot: &HelperSlot, bound: Duration) -> Script {
    free_at_count(m, fs, slot, bound, |b| b.busy_limit)
}

/// SC3 / D-17 / D-18: the final commit on a store with no progress. The
/// final unit tries again after the stop flag, and gives up after the stall
/// limit with no progress (one try of the retry at most after it). It
/// makes no final commit; the record of the final failure is busy and says
/// why (the store made no progress), that the next mount replays the write
/// log, and that the lease stays. The lease stays at the drop. The store is
/// free from the give-up on, so a commit after the give-up would move the
/// head. A new mount replays the log and reads the file in full. On the plan
/// start (and at the commit of Task 1) the record has no busy kind and no
/// text (#850 leaves the text to the default of the stop report).
#[test]
fn rel03_the_final_commit_with_no_progress_gives_up_at_the_stall_and_keeps_the_write_log() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let data = seeded(92, CHUNK);
    released_file(&fs, "stalled", &data);
    let head = fs.meta().head_commit();
    let slot = busy_store(&m, &fs, 92);
    let slot_waits = fs.busy_counters().snapshot().slot_wait;
    let script = free_at_give_up(&m, &fs, &slot, 4 * REL03_STALL);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let (waits, busy, failure) = (fs.busy_counters().snapshot().slot_wait - slot_waits, fs.final_failure_is_busy(), fs.final_failure());
    let moved = fs.meta().head_commit() != head;
    free_slot(&slot);
    drop(fs);
    let report = started.stop();
    let lease = lease_of_the_branch(&m);
    let (content, replayed) = read_back_replayed(&m, "stalled");
    eprintln!(
        "final unit with no progress: committed={committed} took={took:?} slot_waits={waits} busy={busy} head_moved={moved} failure={failure:?}; report={report:?}; lease={lease:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(!committed && waits >= 1, "the final commit must fail on a store with no progress ({waits} slot waits)");
    assert!(busy, "the record of the final failure must be busy after a give-up on a busy store: {failure:?}");
    let text = failure.expect("a busy give-up keeps a failure text");
    assert!(text.contains("made no progress for"), "the text names the busy reason: {text}");
    assert!(text.contains("the next mount replays a write log that the mount left"), "{text}");
    assert!(text.contains(crate::filesystem::LEASE_STAYS), "{text}");
    // The retry checks the stall after each try, and a try that runs at the
    // stall limit ends at its own engine stall (`SHORT_SLOT_STALL`): the
    // give-up comes at most one try and one step of the drive after the limit.
    assert!(took >= REL03_STALL && took <= REL03_STALL + SHORT_SLOT_STALL + STEP, "the give-up must come at the stall limit {REL03_STALL:?} (after the start of the retry), not at {took:?}");
    assert!(!moved, "no final commit after a give-up: the head moved");
    assert!(report.final_commit_failed && report.failure.as_deref() == Some(text.as_str()), "{report:?}");
    assert!(lease.is_some(), "a give-up that leaves the write log must keep the lease of the branch");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount replays the log and reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(!replayed.is_empty(), "the next mount must replay the write log that the give-up left");
}

/// D-14 / D-28 / #849: a file is still open at the unmount, so its cell is
/// live at the destroy. Its finalize meets the busy store (helpers hold both
/// upload slots, the open pack is at its object count) and ends busy at
/// `SHORT_SLOT_STALL`. The try ends there with no commit and no keep of the
/// lease. The store is free at the end of that slot wait (the `slot_wait`
/// count moved), so a commit in the same try would be made with the cell not
/// stored (M28). The next try of the retry finalizes the cell and commits. The final commit is made, there is no
/// failure text, and the drop gives the lease back (a success after a busy
/// try resets the keep of #849). A new mount reads the bytes with nothing
/// to replay. On the commit of Task 1 (#850 rule) the busy finalize gives up
/// at once: no commit, the log and the lease stay.
#[test]
fn rel03_the_final_unit_finalizes_a_busy_cell_and_commits_together() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    // The flusher is not the subject: with no pass it does not store the
    // open file before the destroy work.
    fs.test_pause_flusher(true);
    let data = seeded(93, CHUNK);
    let (_ino, fh) = create_logged(&fs, "open.bin");
    write_logged(&fs, fh, 0, &data);
    // No release: the program still has the file open at the unmount.
    let slot = busy_store(&m, &fs, 93);
    let slot_waits = fs.busy_counters().snapshot().slot_wait;
    let retries = fs.store_busy_retries();
    let script = free_at_count(&m, &fs, &slot, 2 * FIRST_RETRY_BOUND, |b| b.slot_wait);
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    let (waits, tries, failure) = (fs.busy_counters().snapshot().slot_wait - slot_waits, fs.store_busy_retries() - retries, fs.final_failure());
    let open = fs.has_open_writes();
    drop(fs);
    let report = started.stop();
    let lease = lease_of_the_branch(&m);
    let (content, replayed) = read_back_replayed(&m, "open.bin");
    eprintln!(
        "final unit with a busy cell: committed={committed} slot_waits={waits} busy_tries={tries} open_writes={open} failure={failure:?}; report={report:?}; lease={lease:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(waits >= 1, "the finalize met no busy store: the test did not run the case");
    assert!(committed, "a busy finalize at the destroy must be tried again with its commit while the store makes progress: {failure:?}");
    assert!(tries >= 1, "the final unit made no busy try");
    assert!(!open, "the cell was stored");
    assert_eq!(failure, None, "a final unit that succeeds has no failure text");
    assert!(!report.final_commit_failed, "{report:?}");
    assert_eq!(lease, None, "a success after a busy try must give the lease back at the drop (#849 keep reset)");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount reads the bytes of the open file: {:?}", content.as_ref().map(Vec::len));
    assert!(replayed.is_empty(), "nothing to replay after the final commit: {replayed:?}");
}

/// Owner answer Q2, D-17 (Plan 71-12): the rig of
/// `rel03_the_final_commit_with_no_progress_gives_up_at_the_stall_and_keeps_the_write_log`
/// (helpers hold both upload slots, the open pack is at its object count,
/// the disk is free from the give-up on). The final commit of the unmount
/// gives up at the stall limit. The stop of the mount gives the busy kind
/// (read before the drop of the file system); `StopReport` keeps its v2.9.2
/// fields, and its `failure` has the busy text. The end result of the mount
/// process has `MetaError::Busy` in its chain (the CLI exits 75) and the
/// text of `StopReport::result`.
#[test]
fn a_mount_whose_final_commit_gives_up_busy_reports_it() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let data = seeded(95, CHUNK);
    released_file(&fs, "busy-end", &data);
    let slot = busy_store(&m, &fs, 95);
    let slot_waits = fs.busy_counters().snapshot().slot_wait;
    let script = free_at_give_up(&m, &fs, &slot, 4 * REL03_STALL);
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let waits = fs.busy_counters().snapshot().slot_wait - slot_waits;
    free_slot(&slot);
    drop(fs);
    let (report, busy) = started.stop_with_busy();
    let end = crate::mount::end_result(&report, busy);
    let (content, replayed) = read_back_replayed(&m, "busy-end");
    eprintln!("a busy final commit at the stop: committed={committed} slot_waits={waits} busy={busy} report={report:?} end={end:?} replayed={replayed:?}");
    assert!(!committed && waits >= 1, "the final commit must give up on a store with no progress ({waits} slot waits)");
    assert!(busy, "the stop must give the busy kind of a final unit that gave up on a busy store: {report:?}");
    let crate::mount::StopReport { temp, final_commit_failed, failure } = &report;
    assert!(temp.is_none() && *final_commit_failed, "{report:?}");
    let text = failure.as_deref().expect("a busy give-up keeps a failure text");
    assert!(text.contains("made no progress for") && text.contains("the next mount replays a write log that the mount left"), "{text}");
    let e = end.expect_err("a busy give-up ends the mount with an error");
    assert!(crate::is_busy_error(&*e), "the end result of a busy give-up has no busy type: {e:?}");
    assert_eq!(e.to_string(), report.result().expect_err("the same failure").to_string(), "the end keeps the text of StopReport::result");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount replays the log and reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(!replayed.is_empty(), "the next mount must replay the write log that the give-up left");
}

/// The gap of Plan 71-09 (closed in Plan 71-12): a file is still open at the
/// unmount, so the first busy step of the final unit is the finalize of
/// its cell, not the commit (the rig of
/// `rel03_the_final_unit_finalizes_a_busy_cell_and_commits_together`, with
/// no progress: the disk is free only from the give-up on). The final unit
/// gives up at the stall limit. Its record is busy and names the busy
/// reason, the open file, the replay and `LEASE_STAYS`; the lease stays; the
/// stop gives the busy kind and the end result is busy (exit 75). A new
/// mount replays the log and reads every byte of the open file.
#[test]
fn a_mount_whose_open_file_meets_a_busy_store_at_the_unmount_reports_it_busy() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    // The flusher is not the subject: with no pass it does not store the
    // open file before the destroy work.
    fs.test_pause_flusher(true);
    let data = seeded(96, CHUNK);
    let (ino, fh) = create_logged(&fs, "open-busy.bin");
    write_logged(&fs, fh, 0, &data);
    // No release: the program still has the file open at the unmount.
    let head = fs.meta().head_commit();
    let slot = busy_store(&m, &fs, 96);
    let slot_waits = fs.busy_counters().snapshot().slot_wait;
    let script = free_at_give_up(&m, &fs, &slot, 4 * REL03_STALL);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let (waits, record_busy, failure) = (fs.busy_counters().snapshot().slot_wait - slot_waits, fs.final_failure_is_busy(), fs.final_failure());
    let moved = fs.meta().head_commit() != head;
    free_slot(&slot);
    drop(fs);
    let (report, busy) = started.stop_with_busy();
    let end = crate::mount::end_result(&report, busy);
    let lease = lease_of_the_branch(&m);
    let (content, replayed) = read_back_replayed(&m, "open-busy.bin");
    eprintln!(
        "a busy finalize at the unmount with no progress: committed={committed} took={took:?} slot_waits={waits} record_busy={record_busy} busy={busy} head_moved={moved} failure={failure:?}; report={report:?}; end={end:?}; lease={lease:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(!committed && waits >= 1, "the final unit must fail on a store with no progress ({waits} slot waits)");
    assert!(record_busy, "the record of the final failure must be busy after a busy finalize gave up: {failure:?}");
    let text = failure.expect("a busy give-up keeps a failure text");
    assert!(text.contains("made no progress for"), "the text names the busy reason: {text}");
    assert!(text.contains(&format!("the store of open file inode {ino} failed at the unmount")), "the text names the open file: {text}");
    assert!(text.contains("the next mount replays a write log that the mount left"), "{text}");
    assert!(text.contains(crate::filesystem::LEASE_STAYS), "{text}");
    assert!(took >= REL03_STALL && took <= REL03_STALL + SHORT_SLOT_STALL + STEP, "the give-up must come at the stall limit {REL03_STALL:?}, not at {took:?}");
    assert!(!moved, "no final commit after a give-up: the head moved");
    assert!(busy, "the stop must give the busy kind: {report:?}");
    assert!(report.final_commit_failed && report.failure.as_deref() == Some(text.as_str()), "{report:?}");
    let e = end.expect_err("a busy give-up ends the mount with an error");
    assert!(crate::is_busy_error(&*e), "the end result has no busy type: {e:?}");
    assert!(lease.is_some(), "a give-up that leaves the write log must keep the lease of the branch");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount replays the log and reads the open file: {:?}", content.as_ref().map(Vec::len));
    assert!(!replayed.is_empty(), "the next mount must replay the write log that the give-up left");
}

/// A pause hook on `fs`: at `Pause::FinalCommitMade` (the first one), on the
/// destroy thread, the close of the chunk store is made busy. Helpers hold
/// both upload slots, and one small object goes into the open pack (with a
/// zero hand-back, so the put does not wait), so the flush of the close
/// waits for a slot (`flush_wait_slot`). The helpers go into the slot that
/// it returns.
fn busy_close_at_commit_made(m: &SlowMount, fs: &Arc<SliceFsFilesystem>) -> HelperSlot {
    use crate::filesystem::Pause;
    let slot: HelperSlot = Arc::new(Mutex::new(None));
    let (h, slow, weak) = (Arc::clone(&slot), Arc::clone(&m.slow), Arc::downgrade(fs));
    let armed = AtomicBool::new(false);
    fs.test_set_pause_hook(Some(Arc::new(move |p| {
        if p != Pause::FinalCommitMade || armed.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(fs) = weak.upgrade() else { return };
        let helpers = Helpers::spawn_on(&slow, &fs, 4 << 10, Some(RIG_HAND_BACK));
        {
            let _hand_back = storage_engine::HandBack::enter(Some(Duration::ZERO));
            let _ = fs.content().put(&seeded(9400, 4 << 10));
        }
        *h.lock().unwrap() = Some(helpers);
    })));
    slot
}

/// True when a put on the chunk store of `fs` gives the error of a closed
/// store (the close ended).
fn store_is_closed(fs: &SliceFsFilesystem) -> bool {
    fs.content().put(&seeded(9401, 4 << 10)).is_err_and(|e| e.to_string().contains("the chunk store is closed"))
}

/// R3-W2: the final commit is made, and then the close of the chunk store
/// meets a busy store (see [`busy_close_at_commit_made`]) and ends busy at
/// `SHORT_SLOT_STALL`. One held upload ends in the pause of the retry, and
/// the disk is free. The next try runs only the close, which ends: a put
/// after the unit gives the error of a closed store. `final_commit_ok` is
/// true. On the commit of Task 1 the close is one try: its busy error is
/// printed, the writer stays, and a put still works.
#[test]
fn rel03_a_busy_close_after_the_final_commit_is_tried_again_and_ends() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let data = seeded(94, CHUNK);
    released_file(&fs, "closed", &data);
    let slot = busy_close_at_commit_made(&m, &fs);
    let retries = fs.store_busy_retries();
    let script = free_at_first_retry(&m, &fs, &slot, Box::new(|| {}));
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    fs.test_set_pause_hook(None);
    free_slot(&slot);
    let tries = fs.store_busy_retries() - retries;
    let closed = store_is_closed(&fs);
    let failure = fs.final_failure();
    drop(fs);
    let report = started.stop();
    let (content, replayed) = read_back_replayed(&m, "closed");
    eprintln!(
        "busy close after the final commit: committed={committed} busy_tries={tries} closed={closed} failure={failure:?}; report={report:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(committed, "the final commit is made: {failure:?}");
    assert!(closed, "a busy close after the final commit must be tried again and end ({tries} busy tries)");
    assert!(tries >= 1, "the close met no busy store: the test did not run the case");
    assert!(!report.final_commit_failed, "{report:?}");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(replayed.is_empty(), "nothing to replay after the final commit: {replayed:?}");
}

/// R3-W2 (a guard: green on the base, where #850 prints a close error after
/// a made commit and returns true): the rig of the test above with no
/// progress. The close gives up at the stall. The final commit is made, so
/// `final_commit_ok` stays true and the record is not busy: the mount must
/// not say that the next mount replays a write log, and must not exit 75.
/// The head moved to the final commit, and a new mount (after the disk is
/// free) reads the file with nothing to replay.
#[test]
fn rel03_a_busy_close_after_the_final_commit_keeps_final_commit_ok() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let data = seeded(95, CHUNK);
    released_file(&fs, "kept", &data);
    let head = fs.meta().head_commit();
    let slot = busy_close_at_commit_made(&m, &fs);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    fs.test_set_pause_hook(None);
    let (ok, busy, failure) = (fs.final_commit_ok(), fs.final_failure_is_busy(), fs.final_failure());
    let moved = fs.meta().head_commit() != head;
    free_slot(&slot);
    drop(fs);
    let report = started.stop();
    let (content, replayed) = read_back_replayed(&m, "kept");
    eprintln!(
        "busy close with no progress: committed={committed} took={took:?} busy={busy} head_moved={moved} failure={failure:?}; report={report:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(committed && ok, "the final commit is made: a close that gives up after it must keep final_commit_ok");
    assert!(!busy && failure.is_none(), "a close give-up after the final commit is not a busy final failure: {failure:?}");
    assert!(moved, "the head must move to the final commit");
    assert!(!report.final_commit_failed, "{report:?}");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(replayed.is_empty(), "nothing to replay after the final commit: {replayed:?}");
}

/// The give-up of the final unit with no usable write log (`no-wal`): the
/// rule of #850 (the commit is the only copy of the changes; a give-up of
/// it loses them). The record is not busy: a new try cannot give the lost
/// changes back (exit code 1, not 75). The text names the time with no
/// pack upload (plan 73.1-09: not the busy words "try the call again") and
/// the mode, and promises no replay. The lease is given back.
#[test]
fn rel03_with_no_write_log_a_final_commit_that_gives_up_is_not_busy() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let args = crate::mount::StartArgs { wal_strategy: Some("no-wal".into()), ..crate::mount::StartArgs::default() };
    let started = m.start_args(&args);
    let fs = Arc::clone(&started.fs);
    released_file(&fs, "lost", &seeded(96, CHUNK));
    let slot = busy_store(&m, &fs, 96);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    let (busy, failure) = (fs.final_failure_is_busy(), fs.final_failure());
    free_slot(&slot);
    drop(fs);
    let report = started.stop();
    let lease = lease_of_the_branch(&m);
    eprintln!("final unit with no progress, no-wal: committed={committed} took={took:?} busy={busy} failure={failure:?}; report={report:?}; lease={lease:?}");
    assert!(!committed, "the final commit cannot be made on a store with no progress");
    assert!(took >= REL03_STALL, "the retry gives up at the stall limit, not at {took:?}");
    assert!(!busy, "no usable log: the record is not busy (a new try cannot give the changes back)");
    let text = failure.expect("the failure text");
    assert!(text.contains(&format!("the final commit at the unmount failed (no pack upload ended for {}); the changes since the last commit are lost", crate::filesystem::limit_words(SHORT_SLOT_STALL))) && text.contains("no-wal"), "{text}");
    assert!(!text.contains("try the call again"), "no-wal: the end is not busy: {text}");
    assert!(!text.contains("replay") && !text.contains(crate::filesystem::LEASE_STAYS), "no write log: no replay and no kept lease: {text}");
    assert!(report.final_commit_failed && report.failure.as_deref() == Some(text.as_str()), "{report:?}");
    assert_eq!(lease, None, "no usable log stays: the drop gives the lease back");
}

/// #849 under the retry (M47): a busy finalize ends the first try, the next
/// try finalizes the cell and commits, and then the close of the chunk store
/// gives up (no progress after the commit, see
/// [`busy_close_at_commit_made`]). The drop of the front then decides the
/// lease (a close that ended gives it back in any case). The final commit is
/// made, so the drop must give the lease back: the keep of a busy try must
/// not stay after the try. A new mount reads the bytes with nothing to
/// replay.
#[test]
fn rel03_a_success_after_a_busy_try_gives_the_lease_back_when_the_close_gives_up() {
    let m = rel03_mount(Some(SHORT_SLOT_STALL));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let data = seeded(97, CHUNK);
    let (_ino, fh) = create_logged(&fs, "kept.bin");
    write_logged(&fs, fh, 0, &data);
    // No release: the cell is live at the destroy.
    let slot = busy_store(&m, &fs, 97);
    let close_slot = busy_close_at_commit_made(&m, &fs);
    let retries = fs.store_busy_retries();
    let script = free_at_count(&m, &fs, &slot, 2 * FIRST_RETRY_BOUND, |b| b.slot_wait);
    let committed = destroy_on(&m, &fs, 8 * REL03_STALL);
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    fs.test_set_pause_hook(None);
    let (tries, closed, failure) = (fs.store_busy_retries() - retries, store_is_closed(&fs), fs.final_failure());
    free_slot(&close_slot);
    drop(fs);
    let report = started.stop();
    let lease = lease_of_the_branch(&m);
    let (content, replayed) = read_back_replayed(&m, "kept.bin");
    eprintln!(
        "busy finalize, then a close give-up: committed={committed} busy_tries={tries} closed={closed} failure={failure:?}; report={report:?}; lease={lease:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(committed && tries >= 2, "a busy finalize, then a commit, then busy closes ({tries} busy tries): the test did not run the case");
    assert!(!closed, "the close gave up: the writer stays for the drop");
    assert_eq!(failure, None, "{failure:?}");
    assert!(!report.final_commit_failed, "{report:?}");
    assert_eq!(lease, None, "the final commit is made: the drop must give the lease back (the keep of a busy try must not stay)");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount reads the bytes: {:?}", content.as_ref().map(Vec::len));
    assert!(replayed.is_empty(), "nothing to replay after the final commit: {replayed:?}");
}

// ── Phase 72 (#655): the fallback step holds the cell lock ───────────────────

/// A test policy that asks for the locked fallback step at every step
/// (`StepDecision::Locked`), so a write runs its in-order stream step locked
/// with no drop hook.
#[derive(Debug)]
struct AlwaysLocked;

impl crate::step_policy::StepPolicy for AlwaysLocked {
    fn decide(&self, _dropped: usize) -> crate::step_policy::StepDecision {
        crate::step_policy::StepDecision::Locked
    }
}

/// D-02 part (b): a locked fallback step of file A, parked in its I/O with the
/// cell lock of A held, blocks only file A. A read of file B ends at once and
/// the clock does not move. A reader of A waits on the cell lock, and a queued
/// commit (`gate_exclusive`) waits on the gate that the write request holds
/// shared. Both are seen as waiters, and both end after the release.
///
/// This is a design check: there is no locked step on the code base, so the
/// test cannot be red there. Its red evidence is mutation M19 (the locked step
/// also holds the `readers` lock that every read of any file takes).
#[test]
fn step_fallback_spike_b_a_parked_locked_step_blocks_only_its_own_file() {
    let rig = rig_with(Some(Arc::new(AlwaysLocked)));
    let fs = Arc::clone(&rig.fs);
    let t0 = rig.manual.now();

    // File B: 64 KiB, closed. File A: one chunk in order (a locked step; no
    // hook is set yet).
    let b_data = seeded(11, CHUNK);
    let (ino_b, fh_b) = fs.test_create(1, "b", 0o644, 0, 0, 0).unwrap();
    assert_eq!(fs.test_write(fh_b, 0, &b_data), Ok(CHUNK as u32));
    fs.test_release(ino_b, fh_b).unwrap();
    let a_first = seeded(12, CHUNK);
    let (ino_a, fh_a) = fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
    assert_eq!(fs.test_write(fh_a, 0, &a_first), Ok(CHUNK as u32));
    assert!(fs.test_is_streaming(fh_a), "file A is a stream");

    // Controls (a failure here is a fault of the rig, not of D-02): with no
    // step parked, a read of A and a read of B end at once and wait for no
    // cell lock.
    for (ino, want) in [(ino_a, &a_first), (ino_b, &b_data)] {
        let (tx, rx) = channel();
        let f = Arc::clone(&fs);
        std::thread::spawn(move || {
            tx.send(f.test_read(ino, 0, 1 << 20)).ok();
        });
        assert_eq!(&rt::within(&rx).expect("control read ends").unwrap(), want, "control read of ino {ino}");
        assert_eq!(fs.test_cell_waiters(), 0, "control: no cell waiter");
    }

    // The hook parks the first locked step (after its I/O, cell locked).
    let (parked_tx, parked) = channel::<()>();
    let (go, go_rx) = channel::<()>();
    let (once, go_rx, parked_tx) = (AtomicBool::new(true), Mutex::new(go_rx), Mutex::new(parked_tx));
    fs.test_set_push_hook(Some(Arc::new(move || {
        if once.swap(false, Ordering::SeqCst) {
            parked_tx.lock().unwrap().send(()).ok();
            rt::hold(&go_rx.lock().unwrap());
        }
    })));

    let before = rig.counters();
    let more = seeded(13, CHUNK);
    // The writer holds the gate shared for its whole request, as `serve` does.
    let (write_tx, write_rx) = channel();
    {
        let (f, data) = (Arc::clone(&fs), more.clone());
        std::thread::Builder::new()
            .name("the writer of file A".to_string())
            .spawn(move || {
                let _gate = f.gate_shared();
                let r = f.test_write(fh_a, CHUNK as u64, &data);
                write_tx.send(r).ok();
            })
            .unwrap();
    }
    rt::within(&parked).expect("the locked step reached its I/O with the cell held");
    assert_eq!(fs.test_cell_waiters(), 0, "no waiter yet");

    // A read of another file ends at once, with no move of the clock.
    let (b_tx, b_rx) = channel();
    {
        let f = Arc::clone(&fs);
        std::thread::spawn(move || {
            b_tx.send(f.test_read(ino_b, 0, 1 << 20)).ok();
        });
    }
    assert_eq!(rt::within(&b_rx).expect("the read of B ends while A is parked").unwrap(), b_data);
    assert_eq!(rig.manual.now(), t0, "the read of B did not move the clock");

    // A reader of A waits on the cell lock. A queued commit waits on the gate.
    let (a_tx, a_rx) = channel();
    {
        let f = Arc::clone(&fs);
        std::thread::spawn(move || {
            a_tx.send(f.test_read(ino_a, 0, 1 << 20)).ok();
        });
    }
    let (commit_tx, commit_rx) = channel::<()>();
    {
        let f = Arc::clone(&fs);
        std::thread::spawn(move || {
            let _gate = f.gate_exclusive();
            commit_tx.send(()).ok();
        });
    }
    rt::until("the reader of A waits on the cell lock", || fs.test_cell_waiters() >= 1);
    rt::until("the commit waits on the gate", || fs.test_gate_exclusive_waiters() == 1);
    assert!(a_rx.try_recv().is_err(), "the reader of A is still blocked");
    assert!(commit_rx.try_recv().is_err(), "the commit is still queued");
    assert!(write_rx.try_recv().is_err(), "the write is still parked");

    // Release: everything ends.
    go.send(()).ok();
    assert_eq!(rt::within(&write_rx).expect("the write ends").unwrap(), CHUNK as u32);
    let mut model = a_first.clone();
    model.extend_from_slice(&more);
    assert!(rt::within(&a_rx).expect("the reader of A ends").unwrap() == model, "the reader of A sees both chunks");
    rt::within(&commit_rx).expect("the commit got the gate");
    rt::until("the reader of A was released", || fs.test_cell_waiters() == 0);
    rt::until("the commit left the queue", || fs.test_gate_exclusive_waiters() == 0);
    assert_eq!(rig.manual.now(), t0, "no move of the clock in the whole test");
    let after = rig.counters();
    assert_eq!(
        after,
        BusySnapshot { step_fallbacks: before.step_fallbacks + 1, ..before },
        "one fallback step; no step_wait, slot_wait or step_tries"
    );
    fs.test_set_push_hook(None);
}

/// D-02 part (a) (Plan 72-02): on a mount whose upload slots stay full with no
/// upload end, a locked fallback step ends at the stall limit of the config
/// (`mount.stall_limit`, here 7 s) with an error, so the cell lock is given
/// back. The reader of the same file (a waiter on the cell lock) and a queued
/// commit (a waiter on the gate, which the write request holds shared) are
/// both seen waiting before the clock moves, and both end within one clock
/// step after the stall.
///
/// This is a design check: there is no locked step on the code base, so the
/// test cannot be red there. Its red evidence is mutation M25 (the locked step
/// tries its put again after a busy error, so it never gives the cell back).
#[test]
fn step_fallback_spike_a_a_locked_step_with_no_store_progress_ends_at_the_stall_limit() {
    const STALL: Duration = Duration::from_secs(7);
    const WRITER: &str = "the writer of file A";
    let config = crate::Config::builder().mount_stall_limit(STALL.as_secs()).build().unwrap();
    let tuning = storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() };
    let m = slow_mount_built(config, tuning, None, Some(Arc::new(AlwaysLocked)));
    let started = m.start();
    let fs = Arc::clone(&started.fs);

    // File A: one chunk in order (the store is free; its step is locked).
    let (ino_a, fh_a) = fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
    let first = seeded(41, CHUNK);
    assert_eq!(fs.test_write(fh_a, 0, &first), Ok(CHUNK as u32));
    assert!(fs.test_is_streaming(fh_a), "file A is a stream");
    // A read of a stream finishes a clone of its writer: the tail of the file
    // is put to the store. Read A once while the store is free, so the tail
    // is stored: a read with no free slot then finds it there and needs none.
    assert!(fs.test_read(ino_a, 0, 1 << 20).unwrap() == first, "the first read of A gives the first chunk");
    // Both upload slots wait in the held backend and the open pack is full.
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 1));

    // Control (a failure here is a fault of the rig, not of D-02): with the
    // hold on and no writer, a read of A needs no upload slot. It ends at once
    // with the first chunk and waits for no cell lock.
    {
        let (tx, rx) = channel();
        let f = Arc::clone(&fs);
        std::thread::spawn(move || {
            tx.send(f.test_read(ino_a, 0, 1 << 20)).ok();
        });
        let got = match rt::within(&rx) {
            Ok(got) => got,
            Err(_) => panic!("control read did not end: {}", m.slow.state()),
        };
        assert!(got.unwrap() == first, "control: the read of A gives the first chunk");
        assert_eq!(fs.test_cell_waiters(), 0, "control: no cell waiter");
    }

    // The writer holds the gate shared for its whole request, as `serve` does.
    // Its first step is locked (the fake); its put needs a slot and waits in
    // the engine with the cell lock held.
    let more = seeded(42, CHUNK);
    let before = fs.busy_counters().snapshot();
    let (write_tx, write_rx) = channel();
    let writer = {
        let (f, data, clock) = (Arc::clone(&fs), more.clone(), fs.clock());
        std::thread::Builder::new()
            .name(WRITER.to_string())
            .spawn(move || {
                // A tracked thread: a step of the clock returns only when the
                // writer waits on the clock again or has sent its result. So
                // the clock never moves after the stall ended the step, and
                // the times below are exact, not a race.
                let _track = clock.track(WRITER);
                let _gate = f.gate_shared();
                let r = f.test_write(fh_a, CHUNK as u64, &data);
                write_tx.send((r, clock.now())).ok();
            })
            .unwrap()
    };
    let waits = || m.manual.describe().contains(&format!("{WRITER} until"));
    rt::until_with("the locked step waits for a slot on the clock", || m.manual.describe(), || waits() || writer.is_finished());
    assert!(waits(), "the writer returned with no wait for a slot: the test did not run the case");

    // The reader of A and a queued commit, seen waiting before the clock moves.
    let (read_tx, read_rx) = channel();
    let reader = {
        let (f, clock) = (Arc::clone(&fs), fs.clock());
        std::thread::spawn(move || {
            let r = f.test_read(ino_a, 0, 1 << 20);
            read_tx.send((r, clock.now())).ok();
        })
    };
    let (commit_tx, commit_rx) = channel();
    let commit = {
        let (f, clock) = (Arc::clone(&fs), fs.clock());
        std::thread::spawn(move || {
            let _gate = f.gate_exclusive();
            commit_tx.send(clock.now()).ok();
        })
    };
    rt::until("the reader of A waits on the cell lock", || fs.test_cell_waiters() >= 1);
    rt::until("the commit waits on the gate", || fs.test_gate_exclusive_waiters() == 1);
    assert!(write_rx.try_recv().is_err() && read_rx.try_recv().is_err() && commit_rx.try_recv().is_err(), "nothing has ended before the clock moves");
    let t0 = m.manual.now();

    // The clock moves until the writer has its result: the slot stall ends the
    // locked step's put.
    let mut written = None;
    m.manual.advance_until(STEP, 4 * STALL, || {
        written = written.take().or_else(|| write_rx.try_recv().ok());
        written.is_some()
    });
    let (result, at) = written.unwrap();
    let (read, read_at) = rt::within(&read_rx).expect("the reader of A ends after the locked step gave the cell back");
    let commit_at = rt::within(&commit_rx).expect("the commit gets the gate after the write request ended");
    rt::until("the reader of A was released from the cell lock", || fs.test_cell_waiters() == 0);
    rt::until("the commit left the queue", || fs.test_gate_exclusive_waiters() == 0);
    let after = fs.busy_counters().snapshot();
    eprintln!("spike a: writer {result:?} at {:?}, reader at {:?}, commit at {:?} (stall {STALL:?}, step {STEP:?})", at - t0, read_at - t0, commit_at - t0);

    // Free the store, end the threads and the mount.
    helpers.free();
    writer.join().expect("the writer thread");
    reader.join().expect("the reader thread");
    commit.join().expect("the commit thread");
    let released = fs.test_release(ino_a, fh_a);
    drop(fs);
    let committed = m.unmount(started);

    assert!(result.is_err(), "the locked step gave {result:?}: with no upload end it must end with an error at the stall limit");
    assert!(at - t0 >= STALL && at - t0 <= STALL + STEP, "the locked step ended after {:?}: the stall limit of the config is {STALL:?}", at - t0);
    assert!(read.unwrap() == first, "the reader of A sees the first chunk");
    assert!(read_at <= t0 + STALL + 2 * STEP, "the reader of A ended at {:?} after the start", read_at - t0);
    assert!(commit_at <= t0 + STALL + 2 * STEP, "the commit got the gate at {:?} after the start", commit_at - t0);
    assert_eq!(after.slot_wait, before.slot_wait + 1, "the stall counts once on busy.slot_wait");
    assert!(after.step_fallbacks > before.step_fallbacks, "no locked fallback step was counted");
    assert_eq!(released, Ok(()), "the release of file A");
    assert!(committed, "the unmount commits");
}

/// STEP-01, SC1 (#655, D-09): a REAL store error keeps its errno through a
/// locked step. The store writes each object to its packs at once
/// (`pack_objects: 1`), so `fail_writes` and `fail_reads` reach the step.
/// Three shapes, each first as a control under the default policy (the error
/// reaches the write as `EIO` with an unlocked step) and then under
/// `AlwaysLocked`: an in-order write (the locked stream step stores a chunk),
/// a random write on a stream (the locked switch stores the base), and a
/// random write on a file with committed content and a fresh stream (the locked
/// switch reads the committed size). Each gives `EIO`, drops no step, moves
/// no counter of a busy source, and changes nothing in the file; after the
/// store recovers, the same write gives `Ok` and the content of the model.
#[test]
fn step_fallback_locked_steps_keep_the_errno_of_a_store_error() {
    #[derive(Clone, Copy, Debug)]
    enum Shape {
        InOrder,
        Switch,
        CommittedSwitch,
    }
    let tuning = storage_engine::Tuning { pack_objects: 1, ..storage_engine::Tuning::default() };
    for locked in [false, true] {
        for shape in [Shape::InOrder, Shape::Switch, Shape::CommittedSwitch] {
            let what = format!("{shape:?}, locked={locked}");
            let policy: Option<Arc<dyn crate::step_policy::StepPolicy>> = locked.then(|| Arc::new(AlwaysLocked) as _);
            let rig = rig_tuned(policy, tuning.clone());
            let fs = Arc::clone(&rig.fs);
            let (ino, mut fh) = fs.test_create(1, "e", 0o644, 0, 0, 0).unwrap();
            let first = seeded(1, CHUNK);
            assert_eq!(fs.test_write(fh, 0, &first), Ok(CHUNK as u32), "{what}: the first write");
            if matches!(shape, Shape::CommittedSwitch) {
                fs.test_release(ino, fh).unwrap();
                fh = fs.test_open(ino, libc::O_RDWR).unwrap().0;
            }
            let (offset, data) = match shape {
                Shape::InOrder => (CHUNK as u64, seeded(2, CHUNK)),
                Shape::Switch | Shape::CommittedSwitch => (0, seeded(2, 4096)),
            };
            let mut model = first.clone();
            let before = rig.counters();
            match shape {
                Shape::CommittedSwitch => rig.mem.fail_reads(true),
                _ => rig.mem.fail_writes(true),
            }
            let failed = fs.test_write(fh, offset, &data);
            rig.mem.fail_reads(false);
            rig.mem.fail_writes(false);
            let after = rig.counters();
            assert_eq!(failed, Err(libc::EIO), "{what}: the store error keeps its errno");
            assert_eq!(
                (after.steps_dropped, after.step_tries, after.slot_wait, after.step_wait),
                (before.steps_dropped, before.step_tries, before.slot_wait, before.step_wait),
                "{what}: no dropped step, no give-up, no busy source moved"
            );
            if locked {
                assert!(after.step_fallbacks > before.step_fallbacks, "{what}: the locked step ran");
            }
            assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "{what}: the failed write changed nothing");
            // The store is back: the same write works, and the content is right.
            assert_eq!(fs.test_write(fh, offset, &data), Ok(data.len() as u32), "{what}: the write after the recovery");
            let end = offset as usize + data.len();
            if model.len() < end {
                model.resize(end, 0);
            }
            model[offset as usize..end].copy_from_slice(&data);
            assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "{what}: content with the handle open");
            fs.test_release(ino, fh).unwrap();
            assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "{what}: content after the release");
        }
    }
}

// ── Plan 72-09 (CR-01 of the Phase 72 review): a read error of the committed state ──

/// How a read of the committed state of the file fails in a CR-01 case.
#[derive(Clone, Copy, Debug)]
enum ReadFault {
    /// The next `n` reads of the inode fail (`test_fail_inode_reads`), as a
    /// failed read of a cold inode-tree node does.
    Inode(u64),
    /// Every pack read fails. The file was committed before it was opened
    /// again, so its manifest node is not in RAM: the manifest read fails.
    Manifest,
}

/// The request that meets the read error in a CR-01 case.
#[derive(Clone, Copy, Debug)]
enum Cr01Op {
    /// A 4 KiB write through a handle opened with `O_APPEND`: the size read of
    /// the append, then the content check of the fresh stream.
    Append,
    /// A 4 KiB write at offset 0: the content check of the fresh stream.
    WriteAt0,
    /// A size change to twice the size: the content check of an extension
    /// of the fresh stream.
    Extend,
}

/// The committed size of the file of a CR-01 case.
const CR01_OLD: usize = 64 << 10;

/// One CR-01 case: a file with 64 KiB of committed content is opened again
/// (its stream is fresh). The read of the committed state fails (`fault`)
/// while `op` runs, through the file system call or the FUSE handler, with
/// the default policy (the unlocked steps) or `AlwaysLocked` (the locked
/// twins). The request must give EIO, and the file must keep its content
/// and size, with the handle open and after the release (`None`; else what
/// was wrong). Before the fix the
/// read error was taken as "size 0" or "no content": the request returned
/// success and the old bytes were overwritten or lost.
fn cr01_case(locked: bool, fault: ReadFault, op: Cr01Op, handler: bool) -> Option<String> {
    use crate::handlers::{handle_setattr, handle_write_flags, AttrResult};
    let what = format!("{op:?}, {fault:?}, locked={locked}, handler={handler}");
    let tuning = storage_engine::Tuning { pack_objects: 1, ..storage_engine::Tuning::default() };
    let policy: Option<Arc<dyn crate::step_policy::StepPolicy>> = locked.then(|| Arc::new(AlwaysLocked) as _);
    let rig = rig_tuned(policy, tuning);
    let fs = Arc::clone(&rig.fs);
    let (ino, fh) = fs.test_create(1, "c", 0o644, 0, 0, 0).unwrap();
    let old = seeded(31, CR01_OLD);
    assert_eq!(fs.test_write(fh, 0, &old), Ok(CR01_OLD as u32), "{what}: the first write");
    fs.test_release(ino, fh).unwrap();
    if matches!(fault, ReadFault::Manifest) {
        rig.manual.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.commit_cut()).expect("the commit of the file");
    }
    let flags = libc::O_RDWR | if matches!(op, Cr01Op::Append) { libc::O_APPEND } else { 0 };
    let fh = fs.test_open(ino, flags).unwrap().0;
    let data = seeded(32, 4096);
    let before = rig.counters();
    match fault {
        ReadFault::Inode(n) => fs.meta().test_fail_inode_reads(ino, n),
        ReadFault::Manifest => rig.mem.fail_reads(true),
    }
    let r: Result<(), i32> = match (op, handler) {
        (Cr01Op::Append | Cr01Op::WriteAt0, false) => fs.test_write(fh, 0, &data).map(|_| ()),
        (Cr01Op::Append | Cr01Op::WriteAt0, true) => match handle_write_flags(&fs, fh, 0, &data, flags) {
            WriteResult::Ok(_) => Ok(()),
            WriteResult::Error(e) => Err(e),
        },
        (Cr01Op::Extend, false) => fs.test_setattr(ino, None, None, None, Some(2 * CR01_OLD as u64), Some(fh), None).map(|_| ()),
        (Cr01Op::Extend, true) => match handle_setattr(&fs, ino, None, None, None, Some(2 * CR01_OLD as u64), Some(fh), None, None) {
            AttrResult::Ok(_) => Ok(()),
            AttrResult::Error(e) => Err(e),
        },
    };
    rig.mem.fail_reads(false);
    fs.meta().test_fail_inode_reads(ino, 0);
    let after = rig.counters();
    let open_read = fs.test_read(ino, 0, 1 << 20);
    let released = fs.test_release(ino, fh);
    let closed_read = fs.test_read(ino, 0, 1 << 20);
    let size = fs.test_getattr(ino).ok().map(|a| a.size);
    eprintln!(
        "cr01 {what}: result {r:?}; open read {:?}; release {released:?}; closed read {:?}; size {size:?}; fallbacks {}",
        open_read.as_ref().map(|b| (b.len(), *b == old)),
        closed_read.as_ref().map(|b| (b.len(), *b == old)),
        after.step_fallbacks - before.step_fallbacks
    );
    let mut wrong = Vec::new();
    if r != Err(libc::EIO) {
        wrong.push(format!("the result is {r:?}, not EIO"));
    }
    // Whether the old bytes are still at the start of the file: an append
    // that went to the end kept them, a stream from scratch lost them.
    let kept = |b: &Result<Vec<u8>, i32>| b.as_ref().is_ok_and(|b| b.len() >= old.len() && b[..old.len()] == old[..]);
    if !open_read.as_ref().is_ok_and(|b| *b == old) {
        wrong.push(format!("the content changed (handle open; old bytes kept: {})", kept(&open_read)));
    }
    if released != Ok(()) {
        wrong.push(format!("the release gave {released:?}"));
    }
    if !closed_read.as_ref().is_ok_and(|b| *b == old) {
        wrong.push(format!("the content changed (after the release; old bytes kept: {})", kept(&closed_read)));
    }
    if size != Some(CR01_OLD as u64) {
        wrong.push(format!("the size is {size:?}"));
    }
    (!wrong.is_empty()).then(|| format!("{what}: {}", wrong.join("; ")))
}

/// Run the CR-01 cases of `op` and `faults`, unlocked and locked, through the
/// call and the handler. Every case runs; the test fails with the list of the
/// wrong ones.
fn cr01_cases(op: Cr01Op, faults: &[ReadFault]) {
    let mut wrong = Vec::new();
    for locked in [false, true] {
        for handler in [false, true] {
            for &fault in faults {
                wrong.extend(cr01_case(locked, fault, op, handler));
            }
        }
    }
    for w in &wrong {
        eprintln!("CR01 WRONG {w}");
    }
    assert!(wrong.is_empty(), "{} of {} cases are wrong:\n{}", wrong.len(), 4 * faults.len(), wrong.join("\n"));
}

/// CR-01 at the size read of an append (`write_in_cell`), unlocked and
/// locked, through the call and the handler: one failed inode read (the size
/// read) and two (the size read and the content check).
#[test]
fn cr01_a_read_error_at_the_size_read_of_an_append_gives_eio_and_keeps_the_file() {
    cr01_cases(Cr01Op::Append, &[ReadFault::Inode(1), ReadFault::Inode(2), ReadFault::Manifest]);
}

/// CR-01 at the content check of a write on a fresh stream (`write_in_cell`),
/// unlocked and locked, through the call and the handler: a failed inode read
/// and a failed manifest read.
#[test]
fn cr01_a_read_error_at_the_content_check_of_a_write_gives_eio_and_keeps_the_file() {
    cr01_cases(Cr01Op::WriteAt0, &[ReadFault::Inode(1), ReadFault::Manifest]);
}

/// CR-01 at the content check of a size extension of a fresh stream
/// (`setattr_size_open`), unlocked and locked, through the call and the
/// handler: a failed inode read and a failed manifest read.
#[test]
fn cr01_a_read_error_at_the_content_check_of_a_size_change_gives_eio_and_keeps_the_file() {
    cr01_cases(Cr01Op::Extend, &[ReadFault::Inode(1), ReadFault::Manifest]);
}

/// The same class as CR-01 in the empty-file rule of the last release
/// (`empty_rule`): a file with committed content is opened for writing again
/// (FUSE-T opens files with `O_RDWR` also to read them, #15) and closed with
/// no write. A failed manifest read was taken as "no manifest", and the
/// release installed an empty manifest: the file lost its content. The
/// release must give EIO and keep the file, also after a commit (the store
/// works again).
#[test]
fn cr01_a_read_error_in_the_empty_file_rule_of_a_release_keeps_the_file() {
    use crate::handlers::handle_release;
    for handler in [false, true] {
        let what = format!("handler={handler}");
        let tuning = storage_engine::Tuning { pack_objects: 1, ..storage_engine::Tuning::default() };
        let rig = rig_tuned(None, tuning);
        let fs = Arc::clone(&rig.fs);
        let (ino, fh) = fs.test_create(1, "r", 0o644, 0, 0, 0).unwrap();
        let old = seeded(33, CR01_OLD);
        assert_eq!(fs.test_write(fh, 0, &old), Ok(CR01_OLD as u32));
        fs.test_release(ino, fh).unwrap();
        rig.manual.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.commit_cut()).expect("the commit of the file");
        let fh = fs.test_open(ino, libc::O_RDWR).unwrap().0;
        rig.mem.fail_reads(true);
        let r = if handler {
            match handle_release(&fs, ino, fh) {
                EmptyResult::Ok => Ok(()),
                EmptyResult::Error(e) => Err(e),
            }
        } else {
            fs.test_release(ino, fh)
        };
        rig.mem.fail_reads(false);
        let read = fs.test_read(ino, 0, 1 << 20);
        eprintln!("cr01 empty rule {what}: release {r:?}; read {:?}", read.as_ref().map(|b| (b.len(), *b == old)));
        assert_eq!(r, Err(libc::EIO), "{what}: a failed manifest read in the release keeps its errno");
        assert!(read.as_ref().is_ok_and(|b| *b == old), "{what}: the file kept its content");
        rig.manual.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.commit_cut()).expect("a commit after the failed release");
        assert!(fs.test_read(ino, 0, 1 << 20).is_ok_and(|b| b == old), "{what}: the file kept its content after a commit");
        assert_eq!(fs.test_getattr(ino).ok().map(|a| a.size), Some(CR01_OLD as u64), "{what}: the file kept its size");
    }
}

/// The same class as CR-01 in the empty-file rule of the destroy work
/// (`destroy_steps`): a file with committed content is open for writing at
/// the unmount, with no write. A failed manifest read was taken as "no
/// manifest", and the destroy installed an empty manifest and committed it:
/// the file lost its content (the destroy said it ended well). The destroy
/// must report the file as not stored; it installs no empty manifest, so the
/// final commit keeps the old one.
#[test]
fn cr01_a_read_error_in_the_empty_file_rule_of_the_destroy_keeps_the_file() {
    let tuning = storage_engine::Tuning { pack_objects: 1, ..storage_engine::Tuning::default() };
    let rig = rig_tuned(None, tuning);
    let fs = Arc::clone(&rig.fs);
    let (ino, fh) = fs.test_create(1, "d", 0o644, 0, 0, 0).unwrap();
    let old = seeded(34, CR01_OLD);
    assert_eq!(fs.test_write(fh, 0, &old), Ok(CR01_OLD as u32));
    fs.test_release(ino, fh).unwrap();
    rig.manual.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.commit_cut()).expect("the commit of the file");
    let _fh = fs.test_open(ino, libc::O_RDWR).unwrap().0;
    rig.mem.fail_reads(true);
    let destroyed = rig.manual.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.test_destroy());
    rig.mem.fail_reads(false);
    // The destroy work ends the content store, so the test reads what it
    // reported: it failed, and the failure names the file.
    let failure = fs.final_failure();
    eprintln!("cr01 destroy: destroyed {destroyed}; failure {failure:?}");
    assert!(!destroyed, "a failed manifest read in the destroy work fails the destroy");
    assert!(failure.as_deref().is_some_and(|f| f.contains(&format!("inode {ino} "))), "the failure names the file: {failure:?}");
}

/// The e2e case of the test above, on a mount with the default write log
/// (`per-op`), for the text of whats-new (plan 72-10). A file with committed
/// content is open for writing at the unmount, with no write, and the store
/// reads fail. The unmount fails: the final unit gives false, the stop report
/// is an error that is not busy (so the mount exits with code 1, not 75),
/// and the error names the file. No empty manifest is stored: the next
/// mount reads the old content.
#[test]
fn review72_cr01_an_unmount_with_a_read_error_of_an_open_file_fails_and_keeps_the_file() {
    let tuning = storage_engine::Tuning { pack_objects: 1, ..storage_engine::Tuning::default() };
    let m = slow_mount_built(crate::Config::default(), tuning, None, None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "u", 0o644, 0, 0, 0).unwrap();
    let old = seeded(35, CR01_OLD);
    assert_eq!(fs.test_write(fh, 0, &old), Ok(CR01_OLD as u32));
    fs.test_release(ino, fh).unwrap();
    m.manual.drive(STEP, LIMIT, || fs.commit_cut()).expect("the commit of the file");
    let _fh = fs.test_open(ino, libc::O_RDWR).unwrap().0;
    m.slow.mem.fail_reads(true);
    let ok = m.manual.drive(STEP, LIMIT, || fs.shutdown());
    let failure = fs.final_failure();
    drop(fs);
    let (report, busy) = started.stop_with_busy();
    m.slow.mem.fail_reads(false);
    let result = crate::mount::end_result(&report, busy).map_err(|e| (crate::is_busy_error(&*e), e.to_string()));
    eprintln!("cr01 unmount: ok {ok}; busy {busy}; failure {failure:?}; result {result:?}");
    let content = m.read_back("u");
    assert!(!ok, "a failed manifest read of an open file fails the unmount");
    assert!(!busy, "a read error is not a busy store");
    assert!(result.as_ref().is_err_and(|(busy, _)| !busy), "the mount ends with an error that is not busy: {result:?}");
    assert!(failure.as_deref().is_some_and(|f| f.contains(&format!("inode {ino} "))), "the failure names the file: {failure:?}");
    assert!(content == old, "the next mount reads the old content: {} bytes, want {}", content.len(), old.len());
}

// ── Plan 72-09 (WR-01 of the Phase 72 review): no stripe is held while a cell is awaited ──

/// A request of another file, run on its own thread by the WR-01 test.
type OtherRequest = Box<dyn FnOnce(&SliceFsFilesystem) -> Result<(), i32> + Send>;

/// WR-01 of the Phase 72 review (SC4): a locked fallback step of file A holds
/// the cell of A across its store I/O. A chmod of A (the fields part of
/// setattr, `with_inode_locked`) waits for that cell. Before the fix it held
/// the namespace stripe of A while it waited, so an open, an unlink and a
/// create of other files whose stripe is the stripe of A (1 of 256) waited
/// for the store I/O of A too. Now the chmod waits for the cell with no
/// stripe held: those requests end at once, with no move of the clock, and
/// the chmod ends after the step of A.
#[test]
fn review72_wr01_a_chmod_of_a_file_in_a_locked_step_holds_no_stripe_while_it_waits() {
    use crate::locks::stripe;
    let rig = rig_with(Some(Arc::new(AlwaysLocked)));
    let fs = Arc::clone(&rig.fs);
    let t0 = rig.manual.now();
    let a_first = seeded(61, CHUNK);
    let (ino_a, fh_a) = fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
    assert_eq!(fs.test_write(fh_a, 0, &a_first), Ok(CHUNK as u32));
    // A file B and a directory D in the stripe of A (other inodes).
    let sa = stripe(ino_a);
    let (mut b, mut d) = (None, None);
    for i in 0..8192 {
        if b.is_none() {
            let (ino, fh) = fs.test_create(1, &format!("b{i}"), 0o644, 0, 0, 0).unwrap();
            fs.test_release(ino, fh).unwrap();
            if stripe(ino) == sa {
                b = Some((ino, format!("b{i}")));
            }
        }
        if d.is_none() {
            let (ino, _) = fs.test_mkdir_full(1, &format!("d{i}"), 0o755, 0, 0, 0).unwrap();
            if stripe(ino) == sa {
                d = Some(ino);
            }
        }
        if b.is_some() && d.is_some() {
            break;
        }
    }
    let ((ino_b, name_b), ino_d) = (b.expect("a file in the stripe of A"), d.expect("a directory in the stripe of A"));

    // The hook parks the next locked step of A (after its I/O, cell held).
    let (parked_tx, parked) = channel::<()>();
    let (go, go_rx) = channel::<()>();
    let (once, go_rx, parked_tx) = (AtomicBool::new(true), Mutex::new(go_rx), Mutex::new(parked_tx));
    fs.test_set_push_hook(Some(Arc::new(move || {
        if once.swap(false, Ordering::SeqCst) {
            parked_tx.lock().unwrap().send(()).ok();
            rt::hold(&go_rx.lock().unwrap());
        }
    })));
    let (write_tx, write_rx) = channel();
    {
        let f = Arc::clone(&fs);
        std::thread::spawn(move || {
            let _gate = f.gate_shared();
            write_tx.send(f.test_write(fh_a, CHUNK as u64, &seeded(62, CHUNK))).ok();
        });
    }
    rt::within(&parked).expect("the locked step of A reached its I/O with the cell held");

    // A chmod of A waits for the cell of A.
    let (chmod_tx, chmod_rx) = channel();
    {
        let f = Arc::clone(&fs);
        std::thread::spawn(move || {
            chmod_tx.send(f.test_setattr(ino_a, Some(0o600), None, None, None, None, None).map(|m| m.mode & 0o7777)).ok();
        });
    }
    rt::until("the chmod of A waits for the cell of A", || fs.test_cell_waiters() >= 1);

    // Other files in the stripe of A: an open of B, a create in D, an unlink of B.
    let ends = |what: &str, f: OtherRequest| -> Result<(), String> {
        let (tx, rx) = channel();
        let fs2 = Arc::clone(&fs);
        std::thread::spawn(move || {
            tx.send(f(&fs2)).ok();
        });
        match rt::within(&rx) {
            Ok(r) => r.map_err(|e| format!("{what}: errno {e}")),
            Err(_) => Err(format!("{what}: did not end while A is in its locked step")),
        }
    };
    let opened = ends("open of B", Box::new(move |fs| fs.test_open(ino_b, libc::O_RDONLY).map(|_| ())));
    let created = ends("create in D", Box::new(move |fs| fs.test_create(ino_d, "x", 0o644, 0, 0, 0).map(|_| ())));
    let unlinked = ends("unlink of B", Box::new(move |fs| fs.simulate_unlink(1, &name_b)));
    let clock_still = rig.manual.now() == t0;
    let chmod_waits = chmod_rx.try_recv().is_err();

    // Release: the write and the chmod end.
    go.send(()).ok();
    let written = rt::within(&write_rx).expect("the write of A ends");
    let chmod = rt::within(&chmod_rx).expect("the chmod of A ends");
    fs.test_set_push_hook(None);
    eprintln!("wr01: open {opened:?}, create {created:?}, unlink {unlinked:?}; clock still {clock_still}; chmod waited {chmod_waits}, then {chmod:?}; write {written:?}");
    assert_eq!(opened, Ok(()), "an open of another file in the stripe of A");
    assert_eq!(created, Ok(()), "a create in a directory in the stripe of A");
    assert_eq!(unlinked, Ok(()), "an unlink of another file in the stripe of A");
    assert!(clock_still, "the requests of other files did not move the clock");
    assert!(chmod_waits, "the chmod of A waited for the step of A");
    assert_eq!(written, Ok(CHUNK as u32), "the write of A");
    assert_eq!(chmod, Ok(0o600), "the chmod of A");
    assert_eq!(fs.test_getattr(ino_a).map(|m| m.mode & 0o7777).ok(), Some(0o600), "the mode of A");
}

// ── Plan 72-09 (IN-06 of the Phase 72 review): a stop during a wait behind a locked step ──

/// IN-06 of the Phase 72 review: a request that waits for the cell lock of
/// file A behind a locked fallback step has no stop flag of its own (a mutex
/// wait). Its bound is the bound of the holder. This checks that bound when
/// the stop comes during the wait: the upload slots stay full with no upload
/// end, the locked step of A waits for a slot with the cell of A held, a
/// reader of A waits for the cell, and the first stop signal of the process
/// comes. The locked step and the reader must end by the stall limit of the
/// config (`mount.stall_limit`, here 7 s) at the latest, on the virtual clock.
///
/// A design check, so not red on the code base: its red evidence is a
/// mutation that makes the locked step try its put again after the stall
/// (72-09-mutations.log), and then the reader never ends. Since plan 72-10
/// the stop ends the slot wait of the locked step at its next turn
/// (`review72_a_stop_ends_the_slot_wait_of_a_locked_step_with_no_move_of_the_clock`
/// checks that). This test keeps the outer bound.
#[test]
fn in06_a_stop_during_a_wait_behind_a_locked_step_ends_by_the_stall_limit() {
    const STALL: Duration = Duration::from_secs(7);
    const WRITER: &str = "the writer of file A";
    let config = crate::Config::builder().mount_stall_limit(STALL.as_secs()).build().unwrap();
    let tuning = storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() };
    let m = slow_mount_built(config, tuning, None, Some(Arc::new(AlwaysLocked)));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino_a, fh_a) = fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
    let first = seeded(81, CHUNK);
    assert_eq!(fs.test_write(fh_a, 0, &first), Ok(CHUNK as u32));
    // Store the tail of the stream while the store is free (see spike a), so
    // a read of A needs no upload slot.
    assert!(fs.test_read(ino_a, 0, 1 << 20).unwrap() == first, "the first read of A");
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 2));

    let (write_tx, write_rx) = channel();
    let writer = {
        let (f, data, clock) = (Arc::clone(&fs), seeded(82, CHUNK), fs.clock());
        std::thread::Builder::new()
            .name(WRITER.to_string())
            .spawn(move || {
                let _track = clock.track(WRITER);
                let _gate = f.gate_shared();
                let r = f.test_write(fh_a, CHUNK as u64, &data);
                write_tx.send((r, clock.now())).ok();
            })
            .unwrap()
    };
    let waits = || m.manual.describe().contains(&format!("{WRITER} until"));
    rt::until_with("the locked step waits for a slot on the clock", || m.manual.describe(), || waits() || writer.is_finished());
    assert!(waits(), "the writer returned with no wait for a slot: the test did not run the case");
    let (read_tx, read_rx) = channel();
    let reader = {
        let (f, clock) = (Arc::clone(&fs), fs.clock());
        std::thread::spawn(move || {
            let r = f.test_read(ino_a, 0, 1 << 20);
            read_tx.send((r, clock.now())).ok();
        })
    };
    rt::until("the reader of A waits on the cell lock", || fs.test_cell_waiters() >= 1);
    let t0 = m.manual.now();
    // The first stop signal of the process, while both wait.
    fs.stop_flag().stop_process();
    let mut written = None;
    m.manual.advance_until(STEP, 4 * STALL, || {
        written = written.take().or_else(|| write_rx.try_recv().ok());
        written.is_some()
    });
    let (result, at) = written.expect("the locked step ended");
    let (read, read_at) = rt::within(&read_rx).expect("the reader of A ends after the locked step gave the cell back");
    eprintln!("in06: writer {result:?} at {:?}, reader at {:?} after the stop (stall {STALL:?})", at - t0, read_at - t0);
    helpers.free();
    writer.join().expect("the writer thread");
    reader.join().expect("the reader thread");
    let _ = fs.test_release(ino_a, fh_a);
    drop(fs);
    let _ = m.unmount(started);
    assert!(result.is_err(), "the locked step gave {result:?}: with no upload end it ends with an error");
    assert!(at - t0 <= STALL + STEP, "the locked step ended {:?} after the stop: more than the stall limit {STALL:?}", at - t0);
    assert!(read_at - t0 <= STALL + 2 * STEP, "the reader of A ended {:?} after the stop: more than the stall limit {STALL:?}", read_at - t0);
    assert!(read.is_ok_and(|b| b == first), "the reader of A sees the first chunk");
}

/// Plan 72-10 (the owner answer to IN-06): the slot wait of a locked fallback
/// step ends at its next turn when the stop flag of the store is set. The
/// upload slots stay full with no upload end, the locked step of A waits for
/// a slot with the cell of A held, a reader of A waits for the cell, and the
/// first stop signal of the process comes. The clock does not move after the
/// stop: the locked step gives EIO, the reader of A gets the cell and reads
/// the stored chunk, and the stop exit counts no `slot_wait`. Before the fix
/// the step waited for the whole stall limit (IN-06), so this test was red.
#[test]
fn review72_a_stop_ends_the_slot_wait_of_a_locked_step_with_no_move_of_the_clock() {
    const STALL: Duration = Duration::from_secs(7);
    const WRITER: &str = "the writer of file A";
    let config = crate::Config::builder().mount_stall_limit(STALL.as_secs()).build().unwrap();
    let tuning = storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() };
    let m = slow_mount_built(config, tuning, None, Some(Arc::new(AlwaysLocked)));
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    let (ino_a, fh_a) = fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
    let first = seeded(83, CHUNK);
    assert_eq!(fs.test_write(fh_a, 0, &first), Ok(CHUNK as u32));
    // Store the tail of the stream while the store is free (see spike a), so
    // a read of A needs no upload slot.
    assert!(fs.test_read(ino_a, 0, 1 << 20).unwrap() == first, "the first read of A");
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 2));

    let (write_tx, write_rx) = channel();
    let writer = {
        let (f, data, clock) = (Arc::clone(&fs), seeded(84, CHUNK), fs.clock());
        std::thread::Builder::new()
            .name(WRITER.to_string())
            .spawn(move || {
                let _track = clock.track(WRITER);
                let _gate = f.gate_shared();
                let r = f.test_write(fh_a, CHUNK as u64, &data);
                write_tx.send((r, clock.now())).ok();
            })
            .unwrap()
    };
    let waits = || m.manual.describe().contains(&format!("{WRITER} until"));
    rt::until_with("the locked step waits for a slot on the clock", || m.manual.describe(), || waits() || writer.is_finished());
    assert!(waits(), "the writer returned with no wait for a slot: the test did not run the case");
    let (read_tx, read_rx) = channel();
    let reader = {
        let f = Arc::clone(&fs);
        std::thread::spawn(move || {
            read_tx.send(f.test_read(ino_a, 0, 1 << 20)).ok();
        })
    };
    rt::until("the reader of A waits on the cell lock", || fs.test_cell_waiters() >= 1);
    let (t0, before) = (m.manual.now(), fs.busy_counters().snapshot());
    // The first stop signal of the process, while both wait. The clock does
    // not move from here.
    fs.stop_flag().stop_process();
    let written = rt::within(&write_rx);
    let read = written.is_ok().then(|| rt::within(&read_rx));
    let after = fs.busy_counters().snapshot();
    eprintln!("stop ends a locked step: writer {written:?}; reader {:?}; clock {:?} after the stop", read.as_ref().map(|r| r.as_ref().map(|r| r.as_ref().map(Vec::len))), m.manual.now() - t0);
    helpers.free();
    writer.join().expect("the writer thread");
    reader.join().expect("the reader thread");
    let _ = fs.test_release(ino_a, fh_a);
    drop(fs);
    let _ = m.unmount(started);
    let (result, at) = written.expect("the locked step did not end at the stop with no move of the clock");
    assert_eq!(result, Err(libc::EIO), "the stopped locked step gives EIO");
    assert_eq!(at, t0, "the locked step ended after a move of the clock");
    let read = read.expect("the writer ended").expect("the reader of A ends after the locked step gave the cell back");
    assert!(read.is_ok_and(|b| b == first), "the reader of A sees the first chunk");
    assert_eq!(after.slot_wait, before.slot_wait, "the stop exit of the slot wait counts no slot_wait");
}

// ── Phase 73.1 (STALL-04): a stop bounds the final commit ─────────────────────

/// The `mount.unmount_limit` of the stop731 tests of the final commit. It is
/// below `REL03_STALL` (the bound applies) and it is not the engine stall of
/// `rel03_mount(None)` (that is `REL03_STALL`), so a hand-back exit and a
/// stall exit have different limits (Pitfall 2 of Phase 73.1).
const STOP731_BOUND: Duration = Duration::from_secs(2);

/// D-01 / D-05 of Phase 73.1 (the tracer of Plan 73.1-02): the rig of
/// `rel03_the_final_commit_with_no_progress_gives_up_at_the_stall_and_keeps_the_write_log`
/// with the engine stall at the stall limit (`rel03_mount(None)`) and the
/// unmount limit `STOP731_BOUND` on the file system. The destroy sets the own
/// stop flag first, so the final commit ends when no upload ends for the
/// unmount limit, not for the stall limit: its put hands back at the bound
/// (the hand-back exit), and the retry gives up at the bound. The give-up
/// path of #846 then runs: no commit, the record is busy and names the
/// bound, the write log and the lease stay, the end result of the mount is
/// busy (link 1 of exit 75; `exit_code_of_a_busy_mount_end_is_75` of
/// slicefs-cli is link 2). A new mount replays the log and reads the file.
#[test]
fn stop731_the_final_commit_with_no_progress_gives_up_at_the_unmount_limit_and_keeps_the_write_log() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.set_unmount_limit(STOP731_BOUND);
    let data = seeded(731, CHUNK);
    released_file(&fs, "bounded", &data);
    let head = fs.meta().head_commit();
    let slot = busy_store(&m, &fs, 731);
    let (slot_waits, yields, retries) = (fs.busy_counters().snapshot().slot_wait, fs.content().slot_yields(), fs.store_busy_retries());
    let script = free_at_give_up(&m, &fs, &slot, 4 * REL03_STALL);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let waits = fs.busy_counters().snapshot().slot_wait - slot_waits;
    let (yielded, tries) = (fs.content().slot_yields() - yields, fs.store_busy_retries() - retries);
    let (busy_record, failure) = (fs.final_failure_is_busy(), fs.final_failure());
    let moved = fs.meta().head_commit() != head;
    free_slot(&slot);
    drop(fs);
    let (report, busy) = started.stop_with_busy();
    let end = crate::mount::end_result(&report, busy);
    let lease = lease_of_the_branch(&m);
    let (content, replayed) = read_back_replayed(&m, "bounded");
    eprintln!(
        "bounded final unit with no progress: committed={committed} took={took:?} slot_waits={waits} yields={yielded} busy_tries={tries} busy={busy_record} head_moved={moved} failure={failure:?}; report={report:?}; end={end:?}; lease={lease:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(!committed && waits >= 1, "the final commit must fail on a store with no progress ({waits} slot waits)");
    assert!(busy_record, "the record of the final failure must be busy after a give-up on a busy store: {failure:?}");
    let text = failure.expect("a busy give-up keeps a failure text");
    let reason = format!("made no progress for {} (no pack upload ended)", crate::filesystem::limit_words(STOP731_BOUND));
    assert!(text.contains(&reason), "the text names the unmount limit that applied ({reason}): {text}");
    assert!(text.contains("the next mount replays a write log that the mount left"), "{text}");
    assert!(text.contains(crate::filesystem::LEASE_STAYS), "{text}");
    // The put hands back at the bound after its first wait turn and the
    // retry gives up when no upload ended for the bound: at most one more
    // hand-back turn and one step of the drive after the bound, far below
    // the stall limit.
    assert!(took >= STOP731_BOUND && took <= STOP731_BOUND + STOP731_BOUND + STEP, "after the stop the final commit must end at the unmount limit {STOP731_BOUND:?}, not at {took:?} (stall limit {REL03_STALL:?})");
    assert!(yielded >= 1, "the final commit must end its slot wait with the hand-back exit ({yielded} hand-backs)");
    assert!(!moved, "no final commit after a give-up: the head moved");
    assert!(busy, "the stop must give the busy kind: {report:?}");
    let e = end.expect_err("a busy give-up ends the mount with an error");
    assert!(crate::is_busy_error(&*e), "the end result of a busy give-up has no busy type: {e:?}");
    assert!(lease.is_some(), "a give-up that leaves the write log must keep the lease of the branch");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount replays the log and reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(!replayed.is_empty(), "the next mount must replay the write log that the give-up left");
}

/// D-04 of Phase 73.1: the bound of the final commit needs a set stop flag
/// (own part or process part) and a set unmount limit below the stall limit.
/// An unset limit, no stop, a limit equal to the stall limit or above it
/// give no bound, and `final_limit` is then the stall limit.
#[test]
fn stop731_the_stop_bound_needs_the_stop_flag_and_a_limit_below_the_stall() {
    let r = rig();
    r.fs.test_set_stall_limit(REL03_STALL);
    assert_eq!(r.fs.unmount_limit(), None, "a new file system has no unmount limit");
    r.fs.set_unmount_limit(STOP731_BOUND);
    assert_eq!(r.fs.unmount_limit(), Some(STOP731_BOUND));
    assert_eq!(r.fs.stop_bound(), None, "no stop: no bound");
    assert_eq!(r.fs.final_limit(), REL03_STALL, "no stop: the stall limit");
    r.fs.stop_flag().stop_own();
    assert_eq!(r.fs.stop_bound(), Some(STOP731_BOUND), "after the own stop: the unmount limit");
    assert_eq!(r.fs.final_limit(), STOP731_BOUND);
    r.fs.set_unmount_limit(REL03_STALL);
    assert_eq!(r.fs.stop_bound(), None, "a limit equal to the stall limit: no bound");
    assert_eq!(r.fs.final_limit(), REL03_STALL);
    r.fs.set_unmount_limit(REL03_STALL + STEP);
    assert_eq!(r.fs.stop_bound(), None, "a limit above the stall limit: no bound");
    assert_eq!(r.fs.final_limit(), REL03_STALL);
    let unset = rig();
    unset.fs.test_set_stall_limit(REL03_STALL);
    unset.fs.stop_flag().stop_own();
    assert_eq!(unset.fs.stop_bound(), None, "a stop with no unmount limit: no bound");
    let process = rig();
    process.fs.test_set_stall_limit(REL03_STALL);
    process.fs.set_unmount_limit(STOP731_BOUND);
    assert_eq!(process.fs.stop_bound(), None);
    process.fs.stop_flag().stop_process();
    assert_eq!(process.fs.stop_bound(), Some(STOP731_BOUND), "the process part of the stop (the first signal) gives the bound too");
}

/// How a stop731 control test ends its mount: the FUSE `destroy` (the own
/// stop flag first), or `shutdown` with no stop flag.
#[derive(Clone, Copy)]
enum Stop731End {
    Destroy,
    ShutdownNoStop,
}

/// The rig of the stop731 tracer test (a released file, a busy store that
/// is free from the give-up on) with the unmount limit `limit`, ended by
/// `end`. It gives (committed, took, hand-back exits, busy record, failure
/// text, the stop flag was set).
fn stop731_final_on_a_busy_store(limit: Duration, end: Stop731End, seed: u64) -> (bool, Duration, u64, bool, Option<String>, bool) {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.set_unmount_limit(limit);
    released_file(&fs, "control", &seeded(seed, CHUNK));
    let slot = busy_store(&m, &fs, seed);
    let yields = fs.content().slot_yields();
    let script = free_at_give_up(&m, &fs, &slot, 4 * REL03_STALL);
    let t0 = m.manual.now();
    let committed = match end {
        Stop731End::Destroy => destroy_on(&m, &fs, 4 * REL03_STALL),
        Stop731End::ShutdownNoStop => m.manual.drive(STEP, 4 * REL03_STALL, || fs.shutdown()),
    };
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let out = (committed, took, fs.content().slot_yields() - yields, fs.final_failure_is_busy(), fs.final_failure(), fs.stop_flag().is_set());
    free_slot(&slot);
    drop(fs);
    let _ = started.stop();
    eprintln!("stop731 control (limit {limit:?}): committed={} took={:?} yields={} busy={} failure={:?} stop={}", out.0, out.1, out.2, out.3, out.4, out.5);
    out
}

/// D-04 / Pitfall 2 of Phase 73.1: an unmount limit equal to the stall limit
/// gives no bound. The final commit after the stop gives up at the stall, as
/// before the phase: the stall text, no hand-back exit, a busy record.
#[test]
fn stop731_an_unmount_limit_equal_to_the_stall_limit_keeps_the_stall_exit() {
    let (committed, took, yields, busy, failure, stopped) = stop731_final_on_a_busy_store(REL03_STALL, Stop731End::Destroy, 733);
    assert!(stopped, "the destroy sets the own stop flag");
    assert!(!committed, "no final commit on a store with no progress");
    assert!(took >= REL03_STALL, "an unmount limit equal to the stall limit must keep the give-up at the stall, not at {took:?}");
    assert_eq!(yields, 0, "no hand-back exit with no bound");
    assert!(busy, "the record stays busy: {failure:?}");
    let text = failure.expect("a busy give-up keeps a failure text");
    let reason = format!("made no progress for {} (no pack upload ended)", crate::filesystem::limit_words(REL03_STALL));
    assert!(text.contains(&reason), "the text names the stall limit ({reason}): {text}");
}

/// D-04 of Phase 73.1: `shutdown` with no stop flag (as `SlowMount::unmount`)
/// keeps the stall limit, also with an unmount limit below it.
#[test]
fn stop731_a_shutdown_with_no_stop_keeps_the_stall_limit() {
    let (committed, took, yields, busy, failure, stopped) = stop731_final_on_a_busy_store(STOP731_BOUND, Stop731End::ShutdownNoStop, 734);
    assert!(!stopped, "the test did not run the case: the stop flag is set");
    assert!(!committed, "no final commit on a store with no progress");
    assert!(took >= REL03_STALL, "with no stop the final commit must keep the stall limit, not give up at {took:?}");
    assert_eq!(yields, 0, "no hand-back exit with no stop");
    assert!(busy, "the record stays busy: {failure:?}");
}

/// The patches of the live overlay cell of the stop731 tests with progress:
/// offset and seed of each 4 KiB patch.
const STOP731_PATCHES: [(u64, u64); 4] = [(0, 741), (64 << 10, 742), (128 << 10, 743), (192 << 10, 744)];

/// What one run of [`stop731_overlay_destroy`] saw.
struct Stop731OverlayRun {
    /// The final commit was made.
    committed: bool,
    /// The clock time of the destroy.
    took: Duration,
    /// The rebase steps of the destroy.
    rebases: u64,
    /// The rebase steps of the destroy before the store was busy (`None`:
    /// the store was not made busy).
    before_busy: Option<u64>,
    /// The slot waits that ended busy after the busy hook (App-wide count).
    waits: u64,
    /// The hand-back exits of the main writer from the busy hook to the
    /// first busy retry (`None`: no busy hook or no retry).
    yields: Option<u64>,
    /// The clock time from the start of the destroy to the first busy retry
    /// (`None`: no busy retry).
    first_retry: Option<Duration>,
    /// The busy tries of the destroy.
    tries: u64,
    /// The record of the final failure.
    failure: Option<String>,
    /// The lease of the branch after the stop of the mount.
    lease: Option<String>,
    /// What a new mount reads, and the `Replayed` lines of its start.
    content: Result<Vec<u8>, String>,
    replayed: Vec<String>,
    /// The bytes that the file must hold.
    model: Vec<u8>,
}

/// One run of the overlay rig of the stop731 tests with progress: a stored
/// file of four chunks, opened again with four 4 KiB patches far apart and
/// no release (a live overlay cell at the destroy), the step of the finalize
/// at 4 KiB (so the finalize takes several rebase steps), the engine stall at
/// the stall limit (`rel03_mount(None)`) and the unmount limit
/// `STOP731_BOUND`. With `busy` the store gets busy in the first rebase step
/// of the destroy (a hook on the final thread): first a sync of the store
/// (its upload ends: progress within the first try), then helpers hold both
/// upload slots and the open pack is at its object count. So the next step
/// of the try waits for a slot and hands back at the bound; the retry saw
/// progress, so it pauses, the store is free at its first retry, and the next
/// try goes on. With `busy` false: the reference run on a free store.
fn stop731_overlay_destroy(busy: bool) -> Stop731OverlayRun {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    fs.set_unmount_limit(STOP731_BOUND);
    let mut model = seeded(740, 4 * CHUNK);
    released_file(&fs, "overlay.bin", &model);
    let (ino, _) = fs.test_lookup(1, "overlay.bin").expect("the stored file");
    let crate::handlers::OpenResult::Ok(fh, true) = crate::handlers::handle_open(&fs, ino, libc::O_RDWR) else { panic!("open overlay.bin for write") };
    for (at, seed) in STOP731_PATCHES {
        let patch = seeded(seed, 4 << 10);
        write_logged(&fs, fh, at, &patch);
        model[at as usize..at as usize + patch.len()].copy_from_slice(&patch);
    }
    fs.test_set_final_step(4 << 10);
    let slot: HelperSlot = Arc::new(Mutex::new(None));
    let armed_at: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
    // The slot waits and the hand-backs of the main writer when the hook made
    // the store busy (after its own fill of the open pack).
    let armed_counts: Arc<Mutex<Option<(u64, u64)>>> = Arc::new(Mutex::new(None));
    if busy {
        let (h, at, counts, slow, weak) = (Arc::clone(&slot), Arc::clone(&armed_at), Arc::clone(&armed_counts), Arc::clone(&m.slow), Arc::downgrade(&fs));
        fs.test_set_rebase_hook(Some(Arc::new(move || {
            let Some(fs) = weak.upgrade() else { return };
            let mut at = at.lock().unwrap();
            if at.is_some() {
                return;
            }
            *at = Some(fs.test_rebase_count());
            fs.content().sync().expect("the sync of the store before it is busy");
            let helpers = Helpers::spawn_on(&slow, &fs, 4 << 10, Some(RIG_HAND_BACK));
            fill_open_pack(&fs, 745);
            *counts.lock().unwrap() = Some((fs.busy_counters().snapshot().slot_wait, fs.content().slot_yields()));
            *h.lock().unwrap() = Some(helpers);
        })));
    }
    let (retries, rebases) = (fs.store_busy_retries(), fs.test_rebase_count());
    let t0 = m.manual.now();
    // At the first busy retry (before the next try): the time, the slot
    // waits and the hand-backs of the main writer.
    let at_retry: Arc<Mutex<Option<(Duration, u64, u64)>>> = Arc::new(Mutex::new(None));
    let script = busy.then(|| {
        let (at, manual, f) = (Arc::clone(&at_retry), Arc::clone(&m.manual), Arc::clone(&fs));
        free_at_first_retry(
            &m,
            &fs,
            &slot,
            Box::new(move || {
                *at.lock().unwrap() = (f.store_busy_retries() != retries).then(|| (manual.now() - t0, f.busy_counters().snapshot().slot_wait, f.content().slot_yields()));
            }),
        )
    });
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    if let Some(script) = script {
        m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
        script.join();
    }
    fs.test_set_rebase_hook(None);
    let before_busy = armed_at.lock().unwrap().map(|n| n - rebases);
    let (rebases, tries) = (fs.test_rebase_count() - rebases, fs.store_busy_retries() - retries);
    let (armed, retried) = (*armed_counts.lock().unwrap(), *at_retry.lock().unwrap());
    let first_retry = retried.map(|r| r.0);
    let waits = armed.zip(retried).map_or(0, |(a, r)| r.1 - a.0);
    let yields = armed.zip(retried).map(|(a, r)| r.2 - a.1);
    let failure = fs.final_failure();
    free_slot(&slot);
    drop(fs);
    let _ = started.stop();
    let lease = lease_of_the_branch(&m);
    let (content, replayed) = read_back_replayed(&m, "overlay.bin");
    let run = Stop731OverlayRun { committed, took, rebases, before_busy, waits, yields, first_retry, tries, failure, lease, content, replayed, model };
    eprintln!(
        "stop731 overlay destroy (busy={busy}): committed={} took={:?} rebases={} before_busy={:?} slot_waits={} yields={:?} first_retry={:?} busy_tries={} failure={:?} lease={:?} replayed={:?}; next mount: {}",
        run.committed,
        run.took,
        run.rebases,
        run.before_busy,
        run.waits,
        run.yields,
        run.first_retry,
        run.tries,
        run.failure,
        run.lease,
        run.replayed,
        match &run.content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == run.model), Err(e) => e.clone() }
    );
    run
}

/// D-01 of Phase 73.1 with progress: after the stop the final commit ends
/// only when no upload ends for the unmount limit. In the first try an
/// upload ends (the sync of the busy hook), then a put waits for a slot and
/// hands back at the bound (the hand-back exit: one hand-back of the main
/// writer, read before the next try, because the front is closed after a
/// commit; and the first busy retry comes at the bound, far below the engine
/// stall of 7 s). The retry saw progress, so
/// it pauses and tries again; the store is free at its first retry, and the
/// next try finalizes the cell and commits. No failure text, the lease is
/// given back, and a new mount reads the file with nothing to replay.
#[test]
fn stop731_the_final_commit_retries_at_the_unmount_limit_while_the_store_makes_progress() {
    let run = stop731_overlay_destroy(true);
    assert!(run.before_busy.is_some(), "the busy hook did not run: the test did not run the case");
    assert!(run.waits >= 1, "no slot wait of the final commit ended busy after the store got busy: the test did not run the case ({} slot waits)", run.waits);
    assert!(run.yields.is_some_and(|y| y >= 1), "the busy try must end at the hand-back exit ({:?} hand-backs)", run.yields);
    assert!(run.tries >= 1, "the final commit made no second try after the hand-back: a busy try after progress must be tried again ({} busy tries)", run.tries);
    let first_retry = run.first_retry.expect("no busy retry");
    assert!(first_retry >= STOP731_BOUND && first_retry <= STOP731_BOUND + STEP, "the busy try must end at the hand-back exit at the bound {STOP731_BOUND:?} (the engine stall is {REL03_STALL:?}), not at {first_retry:?}");
    assert!(run.committed, "after the stop the final commit must be tried again while the store makes progress, also under the unmount limit (took {:?}): {:?}", run.took, run.failure);
    assert!(run.took < REL03_STALL, "the final commit took {:?}", run.took);
    assert_eq!(run.failure, None, "a final unit that succeeds has no failure text");
    assert_eq!(run.lease, None, "a final commit that is made gives the lease back");
    assert!(run.content.as_ref().is_ok_and(|c| *c == run.model), "a new mount reads the file equal to the model: {:?}", run.content.as_ref().map(Vec::len));
    assert!(run.replayed.is_empty(), "the final commit covers the write log: the next mount must replay nothing: {:?}", run.replayed);
}

/// Research C of Phase 73.1: a busy try of the bounded final commit does not
/// store again what an earlier try stored. The finalize works on clones and
/// installs a step only after it succeeded, so a new try goes on from the
/// stored steps. The rig of
/// `stop731_the_final_commit_retries_at_the_unmount_limit_while_the_store_makes_progress`:
/// the store gets busy after the first rebase step of the destroy is stored,
/// so the busy try stored at least one step. The test counts the rebases of
/// the destroy (`test_rebase_count`; the destroy steps do not count
/// `save_steps`). They equal those of a reference run on a free store with
/// the same seeds and tuning.
#[test]
fn stop731_a_second_final_try_does_not_store_the_stored_steps_again() {
    let reference = stop731_overlay_destroy(false);
    let run = stop731_overlay_destroy(true);
    assert!(reference.committed && reference.rebases >= 2, "the reference run must commit with several rebase steps (committed={}, {} rebases)", reference.committed, reference.rebases);
    assert!(reference.content.as_ref().is_ok_and(|c| *c == reference.model), "the reference run reads back the model");
    let before = run.before_busy.expect("the busy hook did not run: the test did not run the case");
    assert!(before >= 1, "the store got busy before a rebase step of the destroy was stored ({before}): the test did not run the case");
    assert!(run.tries >= 1 && run.committed, "the next try after the busy one must finalize and commit ({} busy tries, committed={})", run.tries, run.committed);
    assert_eq!(run.rebases, reference.rebases, "a new try stored a step again (or left one out): {} rebases, {before} before the busy try ended, the reference has {}", run.rebases, reference.rebases);
    assert!(run.content.as_ref().is_ok_and(|c| *c == run.model), "a new mount reads the file equal to the model: {:?}", run.content.as_ref().map(Vec::len));
}

// ── Phase 73.1 D-06 (rule 3): a request or a parked attempt ends its slot wait at the stop ──

/// A write request of `data` at `offset` of `fh` (inode `ino`) through the
/// park `park`, in the shape of the FUSE write (`fuse_callbacks::write_job`:
/// the request scope, then `retry_or_park` with the budget admission and one
/// gate hold for each attempt). It returns when the first attempt ended:
/// with the reply, or with the request parked. The reply comes on `Timed`
/// with the clock time at the reply.
fn write_parked(fs: &Arc<SliceFsFilesystem>, park: &RetryPark, ino: u64, fh: u64, offset: u64, data: Vec<u8>) -> Timed<WriteResult> {
    let (tx, rx) = channel();
    let _scope = crate::fuse_callbacks::request_scope(fs);
    let clock = fs.clock();
    let attempt = move |fs: &SliceFsFilesystem, data: &[u8]| {
        let admit = fs.throttle_write();
        let _op = fs.gate_shared();
        crate::handlers::handle_write_admitted(fs, fh, offset, data, 0, admit)
    };
    let (retry_fs, retry_data) = (Arc::clone(fs), data.clone());
    retry_or_park(
        fs,
        park,
        "write",
        ino,
        data.len(),
        || attempt(fs, &data),
        move || Box::new(move || attempt(&retry_fs, &retry_data)),
        move |r| {
            tx.send((r, clock.now())).ok();
        },
    );
    rx
}

/// [`write_parked`] on a new thread named `name` that the clock tracks (so
/// `describe` shows its clock wait as "`name` until"). The thread ends when
/// the first attempt ended; it gives the reply channel.
fn write_parked_on(name: &str, fs: &Arc<SliceFsFilesystem>, park: &Arc<RetryPark>, ino: u64, fh: u64, offset: u64, data: Vec<u8>) -> JoinHandle<Timed<WriteResult>> {
    let (fs, park, clock, track) = (Arc::clone(fs), Arc::clone(park), fs.clock(), name.to_string());
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let _track = clock.track(&track);
            write_parked(&fs, &park, ino, fh, offset, data)
        })
        .unwrap()
}

/// Rule 3 / D-06 of Phase 73.1 (the tracer of Plan 73.1-03): a write of a
/// request job that waits for an upload slot when the stop flag is set ends
/// at its next wait turn with EIO, with no move of the clock. On a busy store
/// (helpers hold both upload slots, the open pack is at its object count) the
/// second chunk of a file needs a slot; the write request (the request scope
/// and the park of the mount, with the hand-back `SLOT_YIELD`) waits for one
/// on the clock. The first stop signal of the process comes. The write
/// replies EIO at once: it is not parked, it counts no `store_busy` retry and
/// no `slot_wait`, and its data is not acknowledged. A second write on the
/// full store after the stop replies EIO with no wait on the clock. Before
/// D-06 the write waited until the hand-back and then parked.
#[test]
fn stop731_a_write_in_a_slot_wait_ends_at_the_stop_with_eio() {
    const WRITER: &str = "the stop731 writer";
    const SECOND: &str = "the stop731 second writer";
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = Arc::new(RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap());
    let (ino, fh) = fs.test_create(1, "stopped-write", 0o644, 0, 0, 0).unwrap();
    let (ino2, fh2) = fs.test_create(1, "after-the-stop", 0o644, 0, 0, 0).unwrap();
    assert_eq!(fs.test_write(fh, 0, &seeded(7311, CHUNK)), Ok(CHUNK as u32));
    assert_eq!(fs.test_write(fh2, 0, &seeded(7312, CHUNK)), Ok(CHUNK as u32));
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 731));
    let writer = write_parked_on(WRITER, &fs, &park, ino, fh, CHUNK as u64, seeded(7313, CHUNK));
    let waits = || m.manual.describe().contains(&format!("{WRITER} until"));
    rt::until_with("the write waits for a slot on the clock", || m.manual.describe(), || waits() || writer.is_finished());
    assert!(waits(), "the write returned with no wait for a slot: the test did not run the case");
    let (t0, before, retries) = (m.manual.now(), fs.busy_counters().snapshot(), fs.store_busy_retries());
    // The first stop signal of the process, while the write waits. The clock
    // does not move from here.
    fs.stop_flag().stop_process();
    rt::until("the write ends at the stop with no move of the clock", || writer.is_finished());
    let first = writer.join().expect("the writer thread").try_recv().ok();
    let at_stop = (park.len(), fs.store_busy_retries() - retries, fs.busy_counters().snapshot().slot_wait - before.slot_wait);
    let second = write_parked_on(SECOND, &fs, &park, ino2, fh2, CHUNK as u64, seeded(7314, CHUNK));
    rt::until("the write after the stop ends with no move of the clock", || second.is_finished());
    let second = second.join().expect("the second writer thread").try_recv().ok();
    let after = (park.len(), fs.store_busy_retries() - retries, fs.busy_counters().snapshot().slot_wait - before.slot_wait);
    let now = m.manual.now();
    eprintln!("stop731 write at the stop: first {:?}; second {:?}; at the stop (parked, busy retries, slot waits) {at_stop:?}; after {after:?}; clock {:?} after the stop", first.as_ref().map(|(r, at)| (r, *at - t0)), second.as_ref().map(|(r, at)| (r, *at - t0)), now - t0);
    helpers.free();
    let drained = park.close_and_drain(LIMIT);
    let _ = fs.test_release(ino, fh);
    let _ = fs.test_release(ino2, fh2);
    drop(park);
    drop(fs);
    let _ = m.unmount(started);
    let (r, at) = first.expect("the write did not reply at the stop: it was parked");
    assert!(matches!(r, WriteResult::Error(libc::EIO)), "the write in a slot wait at the stop must reply EIO (not acknowledged): {r:?}");
    assert_eq!(at, t0, "the write ended after a move of the clock");
    assert_eq!(at_stop, (0, 0, 0), "the write at the stop is not parked, counts no store_busy retry and no slot_wait (parked, busy retries, slot waits)");
    let (r2, at2) = second.expect("the write after the stop did not reply: it was parked");
    assert!(matches!(r2, WriteResult::Error(libc::EIO)), "a write that meets full slots after the stop must reply EIO: {r2:?}");
    assert_eq!(at2, t0, "the write after the stop waited on the clock");
    assert_eq!(after, (0, 0, 0), "the write after the stop is not parked, counts no store_busy retry and no slot_wait");
    assert_eq!(drained, Ok(()), "the park drained");
}

/// A flush request (`fsync` false, the shape of `fuse_callbacks::flush_request`)
/// or an fsync request (`fsync` true, the shape of
/// `fuse_callbacks::fsync_request`: after a flush that succeeded, the
/// durability step `fsync_wal` with one gate hold) of `fh` (inode `ino`)
/// through the park `park`, on a new thread named `name` that the clock
/// tracks. The thread ends when the first attempt ended; it gives the reply
/// channel (the result and the clock time at the reply).
fn flush_parked_on(name: &str, fs: &Arc<SliceFsFilesystem>, park: &Arc<RetryPark>, ino: u64, fh: u64, fsync: bool) -> JoinHandle<Timed<EmptyResult>> {
    let (fs, park, clock, track) = (Arc::clone(fs), Arc::clone(park), fs.clock(), name.to_string());
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let _track = clock.track(&track);
            let (tx, rx) = channel();
            let _scope = crate::fuse_callbacks::request_scope(&fs);
            let (done_fs, attempt_fs) = (Arc::clone(&fs), Arc::clone(&fs));
            let attempt = move |fs: &SliceFsFilesystem| {
                let _op = fs.gate_shared();
                crate::handlers::flush_once(fs, ino, fh)
            };
            retry_or_park(
                &fs,
                &park,
                if fsync { "fsync" } else { "flush" },
                ino,
                0,
                || attempt(&fs),
                move || Box::new(move || attempt(&attempt_fs)),
                move |r| {
                    let r = match r {
                        EmptyResult::Ok if fsync => {
                            let _op = done_fs.gate_shared();
                            crate::handlers::fsync_wal(&done_fs)
                        }
                        r => r,
                    };
                    tx.send((r, done_fs.clock().now())).ok();
                },
            );
            rx
        })
        .unwrap()
}

/// The time that the clock wait of the thread `name` has left, from the
/// `describe` text of `m` (its slice wait or sleep "`name` until <time>"):
/// `None` when the thread does not wait on the clock.
fn clock_wait_left(m: &SlowMount, name: &str) -> Option<Duration> {
    let text = m.manual.describe();
    let key = format!("{name} until ");
    let rest = &text[text.find(&key)? + key.len()..];
    let value = &rest[..rest.find([';', ']']).unwrap_or(rest.len())];
    let (number, unit) = value.split_at(value.find(|c: char| !(c.is_ascii_digit() || c == '.'))?);
    let scale = match unit {
        "s" => 1.0,
        "ms" => 1e-3,
        "µs" => 1e-6,
        "ns" => 1e-9,
        _ => return None,
    };
    let at = Duration::from_secs_f64(number.parse::<f64>().ok()? * scale);
    Some(at.saturating_sub(m.manual.now()))
}

/// Rule 3 / D-06 of Phase 73.1: a flush and an fsync of request jobs that
/// wait for an upload slot when the stop flag is set end at their next wait
/// turn with EIO, with no move of the clock. On a busy store (helpers hold
/// both upload slots, the open pack is at its object count) the flush of a
/// dirty file and the fsync of another dirty file (each a request scope and
/// the park of the mount, with the hand-back `SLOT_YIELD`) wait on the
/// clock. The first stop signal of the process comes. Both reply EIO at
/// once: not parked, no `store_busy` retry, no `slot_wait`. The dirty cells
/// stay for the final commit. Before D-06 both waited until the hand-back
/// and then parked.
#[test]
fn stop731_a_flush_and_an_fsync_in_a_slot_wait_end_at_the_stop_with_eio() {
    const FLUSH: &str = "the stop731 flush";
    const FSYNC: &str = "the stop731 fsync";
    let m = slow_mount();
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = Arc::new(RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap());
    let (ino_f, fh_f) = create_logged(&fs, "flushed-at-the-stop");
    let (ino_s, fh_s) = create_logged(&fs, "fsynced-at-the-stop");
    write_logged(&fs, fh_f, 0, &seeded(7321, 16 << 10));
    write_logged(&fs, fh_s, 0, &seeded(7322, 16 << 10));
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, 732));
    let flush = flush_parked_on(FLUSH, &fs, &park, ino_f, fh_f, false);
    let fsync = flush_parked_on(FSYNC, &fs, &park, ino_s, fh_s, true);
    let waits = |name: &str| m.manual.describe().contains(&format!("{name} until"));
    rt::until_with("the flush and the fsync wait for a slot on the clock", || m.manual.describe(), || (waits(FLUSH) || flush.is_finished()) && (waits(FSYNC) || fsync.is_finished()));
    assert!(waits(FLUSH) && waits(FSYNC), "the flush or the fsync returned with no wait for a slot: the test did not run the case");
    let (t0, before, retries) = (m.manual.now(), fs.busy_counters().snapshot(), fs.store_busy_retries());
    // The first stop signal of the process, while both wait. The clock does
    // not move from here.
    fs.stop_flag().stop_process();
    rt::until("the flush and the fsync end at the stop with no move of the clock", || flush.is_finished() && fsync.is_finished());
    let flushed = flush.join().expect("the flush thread").try_recv().ok();
    let fsynced = fsync.join().expect("the fsync thread").try_recv().ok();
    let at_stop = (park.len(), fs.store_busy_retries() - retries, fs.busy_counters().snapshot().slot_wait - before.slot_wait);
    let cells = {
        let _op = fs.gate_shared();
        (fs.test_cell_of(ino_f), fs.test_cell_of(ino_s))
    };
    eprintln!("stop731 flush and fsync at the stop: flush {:?}; fsync {:?}; (parked, busy retries, slot waits) {at_stop:?}; cells {cells:?}; clock {:?} after the stop", flushed.as_ref().map(|(r, at)| (r, *at - t0)), fsynced.as_ref().map(|(r, at)| (r, *at - t0)), m.manual.now() - t0);
    helpers.free();
    let drained = park.close_and_drain(LIMIT);
    let _ = fs.test_release(ino_f, fh_f);
    let _ = fs.test_release(ino_s, fh_s);
    drop(park);
    drop(fs);
    let _ = m.unmount(started);
    for (what, got) in [("flush", flushed), ("fsync", fsynced)] {
        let (r, at) = got.unwrap_or_else(|| panic!("the {what} did not reply at the stop: it was parked"));
        assert!(matches!(r, EmptyResult::Error(libc::EIO)), "the {what} in a slot wait at the stop must reply EIO: {r:?}");
        assert_eq!(at, t0, "the {what} ended after a move of the clock");
    }
    assert_eq!(at_stop, (0, 0, 0), "a flush and an fsync at the stop are not parked, count no store_busy retry and no slot_wait (parked, busy retries, slot waits)");
    let dirty = Some(crate::filesystem::CellView { write_handles: 1, dirty: true });
    assert_eq!(cells, (dirty, dirty), "the dirty cells stay for the final commit");
    assert_eq!(drained, Ok(()), "the park drained");
}

/// The hand-back of the park of the stop731 tests of a parked attempt: far
/// above `PAUSE_MAX`, so a clock wait of the retry thread with more than
/// `PAUSE_MAX` left is its slot wait, not its pause.
const STOP731_PARK_HAND_BACK: Duration = Duration::from_secs(20);

/// What a parked attempt of the stop731 tests does: a write, or the finalize
/// of a release.
#[derive(Clone, Copy, Debug)]
enum Stop731Parked {
    Write,
    Release,
}

/// One run of the rig of
/// `stop731_a_parked_attempt_in_a_slot_wait_ends_at_the_stop_and_keeps_the_dirty_cell`:
/// on a busy store the first attempt of the request `kind` hands back at
/// `STOP731_PARK_HAND_BACK` and parks; the clock moves until the next
/// attempt on the retry thread waits in its slot wait; then the first stop
/// signal of the process comes, and the clock does not move. It asserts the
/// outcome of `kind` (see the test).
fn stop731_parked_attempt_at_the_stop(kind: Stop731Parked, seed: u64) {
    const RETRY_THREAD: &str = "slicefs-retry-0";
    let m = slow_mount_with(storage_engine::Tuning { pack_objects: 4, ..storage_engine::Tuning::default() });
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let park = Arc::new(RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap().with_slot_yield(Some(STOP731_PARK_HAND_BACK)));
    let (ino, fh) = create_logged(&fs, "parked-at-the-stop");
    let data = seeded(seed, CHUNK);
    write_logged(&fs, fh, 0, &data);
    let mut helpers = Helpers::start(&m, &fs);
    m.manual.drive(STEP, LIMIT, || fill_open_pack(&fs, seed));
    let retries = fs.store_busy_retries();
    let reply = match kind {
        Stop731Parked::Write => Some(m.manual.drive(STEP, 2 * STOP731_PARK_HAND_BACK, || write_parked(&fs, &park, ino, fh, CHUNK as u64, seeded(seed + 1, CHUNK)))),
        Stop731Parked::Release => {
            let (r, _) = release_on(&m, &fs, &park, ino, fh, RELEASE_TIME);
            assert!(matches!(r, EmptyResult::Ok), "the release: {r:?}");
            None
        }
    };
    let parked = (park.len(), fs.store_busy_retries() - retries, reply.as_ref().is_some_and(|r| r.try_recv().is_err()));
    assert_eq!(parked, (1, 1, matches!(kind, Stop731Parked::Write)), "{kind:?}: the first attempt must hand back and park (parked, busy retries, no reply): the test did not run the case");
    let in_slot_wait = || clock_wait_left(&m, RETRY_THREAD).is_some_and(|left| left > 2 * PAUSE_MAX);
    m.manual.advance_until(STEP, STOP731_PARK_HAND_BACK, in_slot_wait);
    let (t0, before) = (m.manual.now(), fs.busy_counters().snapshot());
    let left = clock_wait_left(&m, RETRY_THREAD);
    // The first stop signal of the process, while the attempt on the retry
    // thread waits for a slot. The clock does not move from here.
    fs.stop_flag().stop_process();
    rt::until("the parked attempt ends at the stop with no move of the clock", || park.is_empty());
    let got = reply.as_ref().map(|r| rt::within(r).expect("the parked write replies"));
    let at_stop = (fs.store_busy_retries() - retries, fs.busy_counters().snapshot().slot_wait - before.slot_wait, m.manual.now() - t0);
    let cell = {
        let _op = fs.gate_shared();
        fs.test_cell_of(ino)
    };
    let records = release_times(&fs, ino);
    eprintln!("stop731 parked {kind:?} at the stop: slot wait left {left:?}; reply {:?}; (busy retries, slot waits, clock) {at_stop:?}; cell {cell:?}; release records {records:?}", got.as_ref().map(|(r, at)| (r, *at - t0)));
    helpers.free();
    let drained = park.close_and_drain(LIMIT);
    if matches!(kind, Stop731Parked::Write) {
        let _ = fs.test_release(ino, fh);
    }
    drop(park);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.read_back("parked-at-the-stop");
    assert!(left.is_some_and(|l| l > 2 * PAUSE_MAX), "{kind:?}: the retry thread did not wait in its slot wait before the stop ({left:?} left)");
    assert_eq!(at_stop, (1, 0, Duration::ZERO), "{kind:?}: the attempt at the stop counts no new store_busy retry and no slot_wait, and ends with no move of the clock (busy retries, slot waits, clock)");
    match kind {
        Stop731Parked::Write => {
            let (r, at) = got.expect("a write has a reply");
            assert!(matches!(r, WriteResult::Error(libc::EIO)), "the parked write at the stop must reply EIO (not acknowledged): {r:?}");
            assert_eq!(at, t0, "the parked write ended after a move of the clock");
            assert_eq!(cell, Some(crate::filesystem::CellView { write_handles: 1, dirty: true }), "the dirty cell of the earlier write stays");
        }
        Stop731Parked::Release => {
            assert_eq!(cell, Some(crate::filesystem::CellView { write_handles: 0, dirty: true }), "the parked release ended with no finalize: its dirty cell stays");
            assert_eq!(records, Vec::new(), "the parked release at the stop writes no Release record");
        }
    }
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "{kind:?}: the unmount commits");
    assert!(content[..CHUNK] == data[..], "{kind:?}: the unmount stored the dirty cell of the earlier write, and a new mount reads it back");
}

/// Rule 3 / D-06 / D-07 of Phase 73.1: a parked attempt (on the retry
/// thread) that waits for an upload slot when the stop flag is set ends at
/// its next wait turn, with no move of the clock. A parked write replies EIO
/// (its data is not acknowledged); a parked release ends with no finalize
/// and no `Release` record. In both cases the dirty cell of the earlier
/// write stays, and the unmount stores it. Before D-06 the attempt waited
/// until its hand-back.
#[test]
fn stop731_a_parked_attempt_in_a_slot_wait_ends_at_the_stop_and_keeps_the_dirty_cell() {
    stop731_parked_attempt_at_the_stop(Stop731Parked::Write, 7331);
    stop731_parked_attempt_at_the_stop(Stop731Parked::Release, 7333);
}

/// D-06 / D-07 of Phase 73.1: a write that ends at the stop does not take
/// the earlier acknowledged data with it. Write A of a file is acknowledged
/// and stays dirty in the cell (not stored). On a busy store write B of the
/// same file waits for a slot; the first stop signal of the process comes,
/// and B replies EIO with no move of the clock. Then the destroy of the
/// mount (unmount limit `STOP731_BOUND`) runs its final commit; the helpers
/// free the slots one second into its first try (an upload end: progress),
/// so the final commit is made. A new mount reads A's bytes at A's range.
#[test]
fn stop731_a_write_that_ends_at_the_stop_keeps_the_earlier_dirty_data_for_the_final_commit() {
    const WRITER: &str = "the stop731 writer of B";
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    fs.set_unmount_limit(STOP731_BOUND);
    let park = Arc::new(RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap());
    let (ino, fh) = create_logged(&fs, "earlier");
    let a = seeded(7341, CHUNK);
    write_logged(&fs, fh, 0, &a);
    let acknowledged = {
        let _op = fs.gate_shared();
        fs.test_cell_of(ino)
    };
    let slot = busy_store(&m, &fs, 734);
    let writer = write_parked_on(WRITER, &fs, &park, ino, fh, CHUNK as u64, seeded(7342, CHUNK));
    let waits = || m.manual.describe().contains(&format!("{WRITER} until"));
    rt::until_with("write B waits for a slot on the clock", || m.manual.describe(), || waits() || writer.is_finished());
    assert!(waits(), "write B returned with no wait for a slot: the test did not run the case");
    let t0 = m.manual.now();
    fs.stop_flag().stop_process();
    rt::until("write B ends at the stop with no move of the clock", || writer.is_finished());
    let b = writer.join().expect("the writer thread").try_recv().ok();
    let after_b = {
        let _op = fs.gate_shared();
        fs.test_cell_of(ino)
    };
    let drained = park.close_and_drain(LIMIT);
    drop(park);
    // The helpers free the slots one second into the first try of the final
    // commit (its put waits for a slot then; the bound is two seconds).
    let free = {
        let slot = Arc::clone(&slot);
        script_on(&m.manual, vec![(m.manual.now() + STEP, Box::new(move || free_slot(&slot)) as Box<dyn FnOnce() + Send>)])
    };
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    m.manual.advance_until(STEP, 4 * REL03_STALL, || free.ended());
    free.join();
    let failure = fs.final_failure();
    free_slot(&slot);
    drop(fs);
    let _ = started.stop();
    let (content, replayed) = read_back_replayed(&m, "earlier");
    eprintln!(
        "stop731 earlier dirty data: acknowledged cell {acknowledged:?}; B {:?}; cell after B {after_b:?}; committed={committed} failure={failure:?}; next mount: {} replayed={replayed:?}",
        b.as_ref().map(|(r, at)| (r, *at - t0)),
        match &content { Ok(c) => format!("{} bytes, A equal={}", c.len(), c.len() >= CHUNK && c[..CHUNK] == a[..]), Err(e) => e.clone() }
    );
    let dirty = Some(crate::filesystem::CellView { write_handles: 1, dirty: true });
    assert_eq!(acknowledged, dirty, "write A is acknowledged and stays dirty in the cell");
    let (r, at) = b.expect("write B did not reply at the stop: it was parked");
    assert!(matches!(r, WriteResult::Error(libc::EIO)), "write B at the stop must reply EIO: {r:?}");
    assert_eq!(at, t0, "write B ended after a move of the clock");
    assert_eq!(after_b, dirty, "the dirty cell of write A stays after B ended at the stop");
    assert_eq!(drained, Ok(()), "the park drained");
    assert!(committed, "the final commit must be made once the store makes progress: {failure:?}");
    let content = content.expect("a new mount reads the file");
    assert!(content.len() >= CHUNK && content[..CHUNK] == a[..], "a new mount must read A's bytes at A's range ({} bytes)", content.len());
    assert_eq!(content.len(), CHUNK, "B's bytes are not in the file: B was not acknowledged");
}

/// Pitfall 1 of Phase 73.1 (T-73.1-07): the stop rule of a request job does
/// not stay on the thread that ran the job. With no pool the reader thread
/// runs the jobs and later `destroy`. The test emulates that on one thread
/// (`ManualClock::drive` runs its closure on the calling thread): a job
/// scope (`request_scope`) around a write of a file that stays open, then,
/// after the scope ended, a busy store, the unmount limit `STOP731_BOUND` and
/// the destroy. The final commit ends with the busy give-up (busy record,
/// the write log kept, a new mount replays it), not with the plain failure
/// of a `StopEnds` exit.
#[test]
fn stop731_a_destroy_on_the_thread_that_ran_a_job_gives_up_busy() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    fs.set_unmount_limit(STOP731_BOUND);
    let data = seeded(7351, CHUNK);
    let (_ino, fh) = create_logged(&fs, "job-thread");
    {
        let _scope = crate::fuse_callbacks::request_scope(&fs);
        write_logged(&fs, fh, 0, &data);
    }
    let slot = busy_store(&m, &fs, 735);
    let script = free_at_give_up(&m, &fs, &slot, 4 * REL03_STALL);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let (busy_record, failure) = (fs.final_failure_is_busy(), fs.final_failure());
    free_slot(&slot);
    drop(fs);
    let (report, busy) = started.stop_with_busy();
    let lease = lease_of_the_branch(&m);
    let (content, replayed) = read_back_replayed(&m, "job-thread");
    eprintln!(
        "stop731 destroy on the job thread: committed={committed} took={took:?} busy={busy_record} failure={failure:?}; report={report:?}; lease={lease:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(!committed, "no final commit on a store with no progress");
    assert!(busy_record, "the final commit on the thread that ran a job must end with the busy give-up, not a plain failure (a StopEnds scope left on the thread): {failure:?}");
    assert!(busy, "the stop must give the busy kind: {report:?}");
    assert!(took <= STOP731_BOUND + STOP731_BOUND + STEP, "the give-up came at {took:?}, not at the unmount limit {STOP731_BOUND:?}");
    assert!(lease.is_some(), "a give-up that leaves the write log must keep the lease of the branch");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount replays the log and reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(!replayed.is_empty(), "the next mount must replay the write log that the give-up left");
}

// ── Phase 73.1, Plan 04: the background threads whose data the final commit covers ──

/// The clock track of the flusher thread (`flusher::spawn_flusher`).
const STOP731_FLUSHER: &str = "slicefs-flusher";

/// A script that frees the helpers of `slot` one step after now: one second
/// into the first try of a final commit that starts now (the bound is
/// `STOP731_BOUND`, two seconds). See the earlier-dirty-data test of Plan
/// 73.1-03: a free at the first retry does not come when the first try made
/// no progress.
fn stop731_free_in_the_first_try(m: &SlowMount, slot: &HelperSlot) -> Script {
    let slot = Arc::clone(slot);
    script_on(&m.manual, vec![(m.manual.now() + STEP, Box::new(move || free_slot(&slot)) as Box<dyn FnOnce() + Send>)])
}

/// Rule 1 / D-02 / D-07 of Phase 73.1 (the tracer of Plan 73.1-04): a step of
/// the flusher thread that waits for an upload slot when the stop flag is set
/// ends at its next wait turn, with no move of the clock. The step is
/// `FlushStep::Stopped`: it counts no error and no busy step, it starts no
/// back-off, and the file keeps its dirty data. `stop_flusher` then returns
/// with no move of the clock (it joins the flusher thread). The destroy of
/// the mount (unmount limit `STOP731_BOUND`) runs its final commit; the
/// helpers free the slots one second into its first try, so the final commit
/// is made and a new mount reads the file. Before the plan the step waited
/// for its stall limit on the clock, so `stop_flusher` waited too.
#[test]
fn stop731_a_flusher_step_in_a_slot_wait_ends_at_the_stop_and_the_final_commit_stores_it() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    // A quiet file is a candidate at once (idle 0, no hot window); the pass
    // interval is long, so only the kick below starts a pass.
    fs.test_set_dirty_idle(0);
    fs.test_set_hot_window(0);
    fs.test_set_flush_pass(3_600_000);
    // An out-of-order write: its bytes wait in RAM (the dirty cost of a
    // stream is its pending writes), so the flusher step makes the file an
    // overlay and stores its extent (a put).
    let data = seeded(7361, CHUNK);
    let (ino, fh) = create_logged(&fs, "flushed");
    write_logged(&fs, fh, CHUNK as u64, &data);
    let expect = [vec![0u8; CHUNK], data.clone()].concat();
    let slot = busy_store(&m, &fs, 736);
    let before = fs.test_flusher_stats();
    // The resume kicks a pass with no move of the clock.
    fs.test_pause_flusher(false);
    let stepped = || fs.test_flusher_stats().steps > before.steps;
    // In a step: a pass began, no step is counted yet, and the clock wait of
    // the thread is not its pass wait (the pass interval is 3600 s).
    let in_step = || fs.test_flusher_stats().passes > before.passes && !stepped() && clock_wait_left(&m, STOP731_FLUSHER).is_some_and(|l| l < Duration::from_secs(3600));
    rt::until_with("the flusher step waits for a slot on the clock", || m.manual.describe(), || in_step() || stepped());
    assert!(in_step(), "the flusher step ended with no wait for a slot: the test did not run the case ({:?})", fs.test_flusher_stats());
    let left = clock_wait_left(&m, STOP731_FLUSHER);
    let t0 = m.manual.now();
    // The first stop signal of the process, while the step waits. The clock
    // does not move from here to the destroy.
    fs.stop_flag().stop_process();
    rt::until_with("the flusher step ends at the stop with no move of the clock", || m.manual.describe(), stepped);
    let stats = fs.test_flusher_stats();
    let backed_off = fs.flush_targets().iter().find(|t| t.ino() == ino).map(|t| t.backed_off(0));
    let cell = {
        let _op = fs.gate_shared();
        fs.test_cell_of(ino)
    };
    let stopper = {
        let fs = Arc::clone(&fs);
        std::thread::spawn(move || fs.stop_flusher())
    };
    rt::until("stop_flusher returns with no move of the clock", || stopper.is_finished());
    stopper.join().expect("the stop_flusher thread");
    let moved = m.manual.now() - t0;
    fs.set_unmount_limit(STOP731_BOUND);
    let free = stop731_free_in_the_first_try(&m, &slot);
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    m.manual.advance_until(STEP, 4 * REL03_STALL, || free.ended());
    free.join();
    let failure = fs.final_failure();
    free_slot(&slot);
    drop(fs);
    let _ = started.stop();
    let (content, replayed) = read_back_replayed(&m, "flushed");
    eprintln!(
        "stop731 flusher step at the stop: slot wait left {left:?}; stats before {before:?}; after {stats:?}; backed off {backed_off:?}; cell {cell:?}; clock moved {moved:?}; committed={committed} failure={failure:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == expect), Err(e) => e.clone() }
    );
    assert_eq!((stats.errors, stats.busy), (before.errors, before.busy), "a stopped flusher step counts no error and no busy step (errors, busy)");
    assert_eq!(stats.published, before.published, "a stopped flusher step publishes nothing");
    assert_eq!(backed_off, Some(false), "a stopped flusher step starts no back-off, and the cell stays a flush target");
    assert_eq!(cell, Some(crate::filesystem::CellView { write_handles: 1, dirty: true }), "the file keeps its dirty data after the stopped step");
    assert_eq!(moved, Duration::ZERO, "the step and stop_flusher ended after a move of the clock");
    assert!(committed, "the final commit must be made once the store makes progress: {failure:?}");
    assert!(content.as_ref().is_ok_and(|c| *c == expect), "a new mount reads the file: {:?}", content.as_ref().map(Vec::len));
}

/// The reason text of the stop error of a commit (`commit_timer`: "the
/// commit was not made: <reason>", `ErrorKind::Interrupted`).
const STOP731_STOP_WHY: &str = "a stop signal came while the store was busy";

/// True when `e` is the stop error of a commit: an I/O error of kind
/// `Interrupted` with the stop reason, not `Corrupted` and not busy.
fn stop731_is_stop_error(e: &slicefs_traits::metadata::MetaError) -> bool {
    matches!(e, slicefs_traits::metadata::MetaError::Io(io) if io.kind() == std::io::ErrorKind::Interrupted && io.to_string().contains(STOP731_STOP_WHY))
}

/// A shared hold of the commit gate of `fs` on a new thread ends with no move
/// of the clock: the exclusive gate is free.
fn stop731_gate_is_free(fs: &Arc<SliceFsFilesystem>) {
    let taker = {
        let fs = Arc::clone(fs);
        std::thread::spawn(move || drop(fs.gate_shared()))
    };
    rt::until("a shared hold of the gate ends with no move of the clock", || taker.is_finished());
    taker.join().expect("the gate taker");
}

/// Rule 1 / Pitfall 8 of Phase 73.1: a commit in the stop rule
/// (`storage_engine::StopEnds`) whose pre-gate sync waits for an upload slot
/// (W7) ends at the stop with the existing stop error of a commit
/// (`Interrupted`, "a stop signal came while the store was busy"), not with a
/// `Corrupted` error and not busy. The test thread is in the scope (as the
/// timer thread is after the plan). The stopped commit frees the gate and
/// keeps the edits for the final commit, which stores them. Before the plan
/// the stopped sync fell through to the exclusive gate and the cut, whose
/// stopped put gave `Corrupted`. The commit ends at its pre-gate sync: it
/// does not ask for the exclusive gate (`Pause::CommitGateWait`), so it does
/// not go on to the cut (mutant M88 of plan 73.1-07).
#[test]
fn stop731_a_commit_stopped_in_a_slot_wait_gives_the_stop_error() {
    const COMMIT: &str = "the stop731 commit";
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let data = seeded(7362, CHUNK);
    let (ino, fh) = create_logged(&fs, "stopped-commit");
    write_logged(&fs, fh, 0, &data);
    let slot = busy_store(&m, &fs, 737);
    let at_gate = Arc::new(AtomicBool::new(false));
    fs.test_set_pause_hook(Some({
        let at_gate = Arc::clone(&at_gate);
        Arc::new(move |p: crate::filesystem::Pause| {
            if p == crate::filesystem::Pause::CommitGateWait && std::thread::current().name() == Some(COMMIT) {
                at_gate.store(true, Ordering::SeqCst);
            }
        })
    }));
    let committer = {
        let (fs, clock) = (Arc::clone(&fs), fs.clock());
        std::thread::Builder::new()
            .name(COMMIT.to_string())
            .spawn(move || {
                let _track = clock.track(COMMIT);
                let _stop_ends = storage_engine::StopEnds::enter();
                let r = crate::commit_timer::timed_commit(&fs, &fs.commit_gate()).map(|t| t.is_some());
                (r, clock.now())
            })
            .unwrap()
    };
    let waits = || m.manual.describe().contains(&format!("{COMMIT} until"));
    rt::until_with("the commit waits for a slot on the clock", || m.manual.describe(), || waits() || committer.is_finished());
    assert!(waits(), "the commit ended with no wait for a slot: the test did not run the case");
    let t0 = m.manual.now();
    fs.stop_flag().stop_process();
    rt::until_with("the commit ends at the stop with no move of the clock", || m.manual.describe(), || committer.is_finished());
    let (r, at) = committer.join().expect("the commit thread");
    fs.test_set_pause_hook(None);
    let asked_for_the_gate = at_gate.load(Ordering::SeqCst);
    stop731_gate_is_free(&fs);
    let uncommitted = fs.meta().has_uncommitted_changes();
    let cell = {
        let _op = fs.gate_shared();
        fs.test_cell_of(ino)
    };
    free_slot(&slot);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.try_read_back_to("stopped-commit", Arc::new(|_: &str| {}));
    eprintln!("stop731 commit at the stop: {r:?} at +{:?}; asked for the gate={asked_for_the_gate}; uncommitted={uncommitted}; cell {cell:?}; committed={committed}", at - t0);
    let Err(e) = &r else { panic!("the commit in a slot wait at the stop gave {r:?}") };
    assert!(stop731_is_stop_error(e), "a commit that the stop ends must give the stop error (Interrupted, the stop reason), not {e:?}");
    assert!(!asked_for_the_gate, "a commit whose pre-gate sync the stop ended must end there, not ask for the exclusive gate and go on to the cut");
    assert_eq!(at, t0, "the commit ended after a move of the clock");
    assert!(uncommitted, "the stopped commit keeps the edits for the final commit");
    assert_eq!(cell, Some(crate::filesystem::CellView { write_handles: 1, dirty: true }), "the open file keeps its dirty data");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount reads the file: {:?}", content.as_ref().map(Vec::len));
}

/// The end of a Plan 73.1-04 test after a background wait ended at the stop:
/// the unmount limit `STOP731_BOUND`, then the destroy of the mount on the
/// busy store (the helpers of `slot` are freed at the give-up, so the next
/// mount can work). `after_destroy` runs after the destroy and before the
/// stop of the mount (the test ends its own threads there). The destroy must
/// give up busy within the bound, not at the stall limit; the write log and
/// the lease stay, and a new mount replays the log and reads `data` in the
/// file `name`. `label` names the case in the messages.
fn stop731_busy_destroy_within_the_bound(label: &str, m: &SlowMount, started: crate::mount::Started, slot: &HelperSlot, name: &str, data: &[u8], after_destroy: impl FnOnce()) {
    let fs = Arc::clone(&started.fs);
    fs.test_set_pause_hook(None);
    fs.set_unmount_limit(STOP731_BOUND);
    let script = free_at_give_up(m, &fs, slot, 4 * REL03_STALL);
    let t1 = m.manual.now();
    let committed = destroy_on(m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t1;
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let (busy_record, failure) = (fs.final_failure_is_busy(), fs.final_failure());
    free_slot(slot);
    after_destroy();
    drop(fs);
    let (report, busy) = started.stop_with_busy();
    let lease = lease_of_the_branch(m);
    let (content, replayed) = read_back_replayed(m, name);
    eprintln!(
        "stop731 busy destroy ({label}): committed={committed} took={took:?} busy={busy_record} failure={failure:?}; report busy={busy}; lease={}; next mount: {} replayed={}",
        lease.is_some(),
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), c[..] == data[..]), Err(e) => e.clone() },
        replayed.len()
    );
    assert!(!committed, "{label}: no final commit on a store with no progress");
    assert!(busy_record && busy, "{label}: the destroy gives up busy: {failure:?} {report:?}");
    assert!(took <= STOP731_BOUND + STOP731_BOUND + STEP, "{label}: the unmount ended at {took:?}, not within the unmount limit {STOP731_BOUND:?}");
    assert!(lease.is_some(), "{label}: a give-up that leaves the write log keeps the lease");
    assert!(content.as_ref().is_ok_and(|c| c[..] == data[..]), "{label}: a new mount replays the log and reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(!replayed.is_empty(), "{label}: the next mount replays the write log");
}

/// Where the timer commit of [`stop731_timer_at_the_stop`] waits for a slot.
#[derive(Clone, Copy, Debug)]
enum Stop731TimerWait {
    /// The pre-gate sync (W7): the store is busy before the commit.
    Sync,
    /// The cut under the exclusive gate (W6): the store is made busy at the
    /// gate wait of the commit (`Pause::CommitGateWait`).
    Cut,
}

/// One case of `stop731_a_timer_commit_in_a_slot_wait_ends_at_the_stop`: a
/// commit timer (`spawn_commit_timer`, interval 30 s, on the clock of the
/// mount) starts a commit that waits for a slot at `wait`. The first stop
/// signal of the process comes. With no move of the clock the timer pass ends
/// (the timer is back in its interval wait) and the exclusive gate is free.
/// Then the destroy (unmount limit `STOP731_BOUND`) on the busy store gives up
/// busy within the bound, not at the stall limit; the write log stays and a
/// new mount replays it and reads the file.
fn stop731_timer_at_the_stop(wait: Stop731TimerWait, seed: u64) {
    const TIMER: &str = "slicefs-commit";
    const INTERVAL: Duration = Duration::from_secs(crate::commit_timer::DEFAULT_COMMIT_INTERVAL_SECS);
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let data = seeded(seed, CHUNK);
    let (_ino, fh) = create_logged(&fs, "timer");
    write_logged(&fs, fh, 0, &data);
    let (seen, slot) = match wait {
        Stop731TimerWait::Sync => (None, busy_store(&m, &fs, seed)),
        Stop731TimerWait::Cut => {
            let (seen, slot) = busy_at(&m, &fs, Some(crate::filesystem::Pause::CommitGateWait));
            (Some(seen), slot)
        }
    };
    let shutdown = crate::stop::StopSignal::with_clock(fs.clock());
    let timer = crate::commit_timer::spawn_commit_timer(Arc::downgrade(&fs), fs.commit_gate(), INTERVAL, Arc::clone(&shutdown));
    let start = m.manual.now();
    // In the commit: the interval has passed, and the clock wait of the timer
    // thread is a slot wait by the stall rule (at most the slot stall left),
    // not its next interval wait and not the short hand-back wait of the put
    // of `fill_open_pack` that the pause hook of the `Cut` case runs on the
    // timer thread (`RIG_HAND_BACK`).
    let in_wait = || m.manual.now() >= start + INTERVAL && clock_wait_left(&m, TIMER).is_some_and(|l| l > RIG_HAND_BACK && l <= REL03_STALL);
    m.manual.advance_until(STEP, INTERVAL + REL03_STALL, in_wait);
    assert!(in_wait(), "{wait:?}: the timer commit did not wait for a slot: the test did not run the case ({})", m.manual.describe());
    if let Some(seen) = &seen {
        assert_eq!((seen.gate_waits(), seen.made()), (1, 0), "{wait:?}: the timer commit waits in its cut (gate waits, made cuts)");
    }
    let t0 = m.manual.now();
    fs.stop_flag().stop_process();
    // The pass ended: the timer is in its next interval wait (the clock did
    // not move, so it has the whole interval left).
    rt::until_with(
        &format!("{wait:?}: the timer pass ends at the stop with no move of the clock"),
        || m.manual.describe(),
        || clock_wait_left(&m, TIMER) == Some(INTERVAL),
    );
    stop731_gate_is_free(&fs);
    let uncommitted = fs.meta().has_uncommitted_changes();
    let moved = m.manual.now() - t0;
    eprintln!("stop731 timer at the stop ({wait:?}): uncommitted={uncommitted}; clock moved {moved:?}");
    assert!(uncommitted, "{wait:?}: the stopped timer commit keeps the edits");
    assert_eq!(moved, Duration::ZERO, "{wait:?}: the timer pass ended after a move of the clock");
    drop(fs);
    stop731_busy_destroy_within_the_bound(&format!("timer, {wait:?}"), &m, started, &slot, "timer", &data, || {
        shutdown.stop();
        rt::until("the timer thread ends at the stop of its signal", || timer.is_finished());
        timer.join().expect("the timer thread");
    });
}

/// Rule 1 / Pitfall 4 of Phase 73.1: a commit of the timer thread that waits
/// for an upload slot ends at the stop with no move of the clock, in the
/// pre-gate sync (W7) and in the cut under the exclusive gate (W6). The gate
/// is free after it, the edits stay, and the unmount ends within the unmount
/// limit (see [`stop731_timer_at_the_stop`]). Before the plan the timer
/// commit waited for its stall limit (and in the cut it held the exclusive
/// gate, so the final commit waited behind it).
#[test]
fn stop731_a_timer_commit_in_a_slot_wait_ends_at_the_stop() {
    stop731_timer_at_the_stop(Stop731TimerWait::Cut, 7364);
    stop731_timer_at_the_stop(Stop731TimerWait::Sync, 7363);
}

/// Rule 1 / Pitfall 5 of Phase 73.1 (research A): a `root commit` whose
/// pre-gate sync waits for an upload slot (W7) ends at the stop with no move
/// of the clock: `ctl::commit` runs `commit_retrying` in the stop rule
/// (`storage_engine::StopEnds`). The reply is the stop error of a commit. So
/// `stop_ctl`, which `shutdown` runs before the final commit and which waits
/// for the request in flight, does not wait for the stall limit. The destroy
/// (unmount limit `STOP731_BOUND`) then gives up busy within the bound, and a
/// new mount replays the write log. Before the plan the sync waited by the
/// stall rule after the stop.
#[test]
fn stop731_a_root_commit_in_a_slot_wait_ends_at_the_stop() {
    const ROOT_COMMIT: &str = "the stop731 root commit";
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let data = seeded(7365, CHUNK);
    let (_ino, fh) = create_logged(&fs, "root-commit");
    write_logged(&fs, fh, 0, &data);
    let slot = busy_store(&m, &fs, 7365);
    let seen = commit_hook(&fs, None, Box::new(|_| {}));
    let committer = {
        let (fs, clock, app, store) = (Arc::clone(&fs), fs.clock(), m.app.clone(), m.store.clone());
        std::thread::Builder::new()
            .name(ROOT_COMMIT.to_string())
            .spawn(move || {
                let _track = clock.track(ROOT_COMMIT);
                let op = crate::ctl::Op::Commit { sel: None, message: None, snapshot: false, name: None };
                let reply = crate::ctl::handle(&app, &fs, &store, op).0.map_err(|e| e.to_string());
                (reply, clock.now())
            })
            .unwrap()
    };
    // The pre-gate sync waits by the stall rule (no hand-back: more than the
    // short hand-back of the rig left).
    let waits = || clock_wait_left(&m, ROOT_COMMIT).is_some_and(|l| l > RIG_HAND_BACK);
    rt::until_with("the root commit waits for a slot on the clock", || m.manual.describe(), || waits() || committer.is_finished());
    assert!(waits(), "the root commit ended with no wait for a slot: the test did not run the case");
    let t0 = m.manual.now();
    // The own stop of the mount (the destroy sets it first).
    fs.stop_flag().stop_own();
    rt::until_with("the root commit ends at the stop with no move of the clock", || m.manual.describe(), || committer.is_finished());
    let (reply, at) = committer.join().expect("the root commit thread");
    let ctl = fs.ctl_state();
    let stopper = {
        let fs = Arc::clone(&fs);
        std::thread::spawn(move || fs.stop_ctl())
    };
    rt::until("stop_ctl returns with no move of the clock", || stopper.is_finished());
    stopper.join().expect("the stop_ctl thread");
    let (gate_waits, moved) = (seen.gate_waits(), m.manual.now() - t0);
    eprintln!("stop731 root commit at the stop: {reply:?} at +{:?}; gate waits {gate_waits}; ctl state before stop_ctl {ctl:?}; clock moved {moved:?}", at - t0);
    let Err(e) = &reply else { panic!("the root commit in a slot wait at the stop gave {reply:?}") };
    assert!(e.contains(STOP731_STOP_WHY), "the reply of a root commit that the stop ends must give the stop reason: {e}");
    assert!(!e.contains("Corrupted") && !e.contains("corrupt"), "the reply must not say corrupted: {e}");
    assert_eq!(at, t0, "the root commit ended after a move of the clock");
    assert_eq!(gate_waits, 0, "the root commit ended in its pre-gate sync, before the gate");
    assert_eq!(moved, Duration::ZERO, "stop_ctl waited on the clock");
    drop(fs);
    stop731_busy_destroy_within_the_bound("root commit", &m, started, &slot, "root-commit", &data, || {});
}

/// The cut of an fsync in local checkpoint mode (`fuse_callbacks::file_fence`,
/// handed over by Plan 73.1-03): when a checkpoint is due, the `done` step of
/// an fsync runs `commit_cut` with the head lock and the exclusive gate, in
/// the job scope, so in the stop rule (D-06). The real path needs the
/// checkpoint mode of a mount (`SLICEFS_CHECKPOINT_FSYNC=1` at the start, a
/// journal on the disk of at least 8 MiB); the rig keeps its journal in RAM,
/// whose `checkpoint_due` is always false. So the test runs the same steps as
/// that branch on a named thread: `request_scope`, `hold_head`,
/// `gate_exclusive`, `commit_cut`. On a full store the cut waits for a slot
/// under the exclusive gate; at the first stop signal of the process it ends
/// with an error (the fence replies EIO) with no move of the clock, the gate
/// is free, the open file keeps its dirty data and the edits stay. The
/// destroy (unmount limit `STOP731_BOUND`, the helpers free the slots one
/// second into its first try) makes the final commit, and a new mount reads
/// the file.
#[test]
fn stop731_the_fence_cut_of_an_fsync_in_a_slot_wait_ends_at_the_stop_and_keeps_the_edits() {
    const FENCE: &str = "the stop731 fence cut";
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let data = seeded(7366, CHUNK);
    let (ino, fh) = create_logged(&fs, "fenced");
    write_logged(&fs, fh, 0, &data);
    let slot = busy_store(&m, &fs, 7366);
    let fence = {
        let (fs, clock) = (Arc::clone(&fs), fs.clock());
        std::thread::Builder::new()
            .name(FENCE.to_string())
            .spawn(move || {
                let _track = clock.track(FENCE);
                let _scope = crate::fuse_callbacks::request_scope(&fs);
                let r = crate::pool::uninterruptible(|| {
                    let _head = fs.hold_head();
                    let _all = fs.gate_exclusive();
                    fs.commit_cut().map(|_| ()).map_err(|e| e.to_string())
                });
                (r, clock.now())
            })
            .unwrap()
    };
    let waits = || clock_wait_left(&m, FENCE).is_some_and(|l| l > RIG_HAND_BACK);
    rt::until_with("the fence cut waits for a slot on the clock", || m.manual.describe(), || waits() || fence.is_finished());
    assert!(waits(), "the fence cut ended with no wait for a slot: the test did not run the case");
    let t0 = m.manual.now();
    fs.stop_flag().stop_process();
    rt::until_with("the fence cut ends at the stop with no move of the clock", || m.manual.describe(), || fence.is_finished());
    let (r, at) = fence.join().expect("the fence thread");
    stop731_gate_is_free(&fs);
    let uncommitted = fs.meta().has_uncommitted_changes();
    let cell = {
        let _op = fs.gate_shared();
        fs.test_cell_of(ino)
    };
    fs.set_unmount_limit(STOP731_BOUND);
    let free = stop731_free_in_the_first_try(&m, &slot);
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    m.manual.advance_until(STEP, 4 * REL03_STALL, || free.ended());
    free.join();
    let failure = fs.final_failure();
    free_slot(&slot);
    drop(fs);
    let _ = started.stop();
    let (content, replayed) = read_back_replayed(&m, "fenced");
    eprintln!(
        "stop731 fence cut at the stop: {r:?} at +{:?}; uncommitted={uncommitted}; cell {cell:?}; committed={committed} failure={failure:?}; next mount: {} replayed={replayed:?}",
        at - t0,
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(r.is_err(), "the fence cut in a slot wait at the stop must fail (the fsync replies EIO): {r:?}");
    assert_eq!(at, t0, "the fence cut ended after a move of the clock");
    assert!(uncommitted, "the stopped fence cut keeps the edits for the final commit");
    assert_eq!(cell, Some(crate::filesystem::CellView { write_handles: 1, dirty: true }), "the open file keeps its dirty data");
    assert!(committed, "the final commit must be made once the store makes progress: {failure:?}");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount reads the file: {:?}", content.as_ref().map(Vec::len));
}

/// Rule 1 / Pitfall 8 of Phase 73.1, the finish of a commit: a commit in the
/// stop rule whose cut is made and whose finish (the metadata nodes and the
/// syncs, with the gate released) waits for an upload slot ends at the stop
/// with the stop error of a commit, not `Corrupted`. The store is made busy
/// at `Pause::CommitGateReleased` (after the cut). The dropped
/// `PreparedCommit` gives the edits back, so the edits stay; the unmount
/// commits and a new mount reads the file.
#[test]
fn stop731_a_commit_stopped_in_its_finish_gives_the_stop_error_and_keeps_the_edits() {
    const COMMIT: &str = "the stop731 finish";
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    let data = seeded(7367, CHUNK);
    let (ino, fh) = create_logged(&fs, "stopped-finish");
    write_logged(&fs, fh, 0, &data);
    let (seen, slot) = busy_at(&m, &fs, Some(crate::filesystem::Pause::CommitGateReleased));
    let committer = {
        let (fs, clock) = (Arc::clone(&fs), fs.clock());
        std::thread::Builder::new()
            .name(COMMIT.to_string())
            .spawn(move || {
                let _track = clock.track(COMMIT);
                let _stop_ends = storage_engine::StopEnds::enter();
                let r = crate::commit_timer::timed_commit(&fs, &fs.commit_gate()).map(|t| t.is_some());
                (r, clock.now())
            })
            .unwrap()
    };
    // The finish waits by the stall rule: more than the short hand-back of
    // the `fill_open_pack` put in the hook left.
    // The clock moves through that hand-back (in steps of `LOOK`) and stops
    // when the finish waits.
    let waits = || seen.made() == 1 && clock_wait_left(&m, COMMIT).is_some_and(|l| l > RIG_HAND_BACK);
    m.manual.advance_until(LOOK, REL03_STALL, || waits() || committer.is_finished());
    assert!(waits(), "the finish ended with no wait for a slot: the test did not run the case (made cuts {})", seen.made());
    let t0 = m.manual.now();
    fs.stop_flag().stop_process();
    rt::until_with("the finish ends at the stop with no move of the clock", || m.manual.describe(), || committer.is_finished());
    let (r, at) = committer.join().expect("the commit thread");
    fs.test_set_pause_hook(None);
    stop731_gate_is_free(&fs);
    let uncommitted = fs.meta().has_uncommitted_changes();
    free_slot(&slot);
    let released = fs.test_release(ino, fh);
    drop(fs);
    let committed = m.unmount(started);
    let content = m.try_read_back_to("stopped-finish", Arc::new(|_: &str| {}));
    eprintln!("stop731 finish at the stop: {r:?} at +{:?}; uncommitted={uncommitted}; released={released:?}; committed={committed}; next mount: {:?}", at - t0, content.as_ref().map(|c| (c.len(), *c == data)));
    let Err(e) = &r else { panic!("the commit whose finish waits at the stop gave {r:?}") };
    assert!(stop731_is_stop_error(e), "a finish that the stop ends must give the stop error (Interrupted, the stop reason), not {e:?}");
    assert_eq!(at, t0, "the finish ended after a move of the clock");
    assert!(uncommitted, "the dropped PreparedCommit gives the edits back for the final commit");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount reads the file: {:?}", content.as_ref().map(Vec::len));
}

// ── Phase 73.1 D-10 (rule 2): the give-up of the final commit for each WAL strategy ──

/// The rig of the per-op tracer
/// (`stop731_the_final_commit_with_no_progress_gives_up_at_the_unmount_limit_and_keeps_the_write_log`)
/// with the WAL strategy `wal`: a file written, fsynced (the buffered log of
/// flush-on-fsync and periodic goes to the journal and is synced: the result
/// does not depend on the timer of periodic, which runs on real time) and
/// released; the engine stall at the stall limit (`rel03_mount(None)`), the
/// unmount limit `STOP731_BOUND` and a store with no progress (free from the
/// give-up on). The destroy (the own stop flag first) gives up at the bound.
/// It checks each assertion of the tracer: no commit, a busy record that
/// names the bound, the replay and `LEASE_STAYS`, took in [bound, bound +
/// bound + STEP], one hand-back exit at least, a busy end result (link 1 of
/// exit 75), the lease kept, and a new mount that replays and reads the file.
fn stop731_busy_give_up_with_wal(wal: &str, seed: u64) {
    let m = rel03_mount(None);
    let args = crate::mount::StartArgs { wal_strategy: Some(wal.into()), ..crate::mount::StartArgs::default() };
    let started = m.start_args(&args);
    let fs = Arc::clone(&started.fs);
    fs.set_unmount_limit(STOP731_BOUND);
    let data = seeded(seed, CHUNK);
    let (ino, fh) = create_logged(&fs, "bounded");
    write_logged(&fs, fh, 0, &data);
    assert!(matches!(crate::handlers::handle_fsync(&fs, ino, fh), EmptyResult::Ok), "the fsync of bounded ({wal})");
    assert!(matches!(crate::handlers::handle_release(&fs, ino, fh), EmptyResult::Ok), "the release of bounded ({wal})");
    let head = fs.meta().head_commit();
    let slot = busy_store(&m, &fs, seed);
    let (slot_waits, yields) = (fs.busy_counters().snapshot().slot_wait, fs.content().slot_yields());
    let script = free_at_give_up(&m, &fs, &slot, 4 * REL03_STALL);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let (waits, yielded) = (fs.busy_counters().snapshot().slot_wait - slot_waits, fs.content().slot_yields() - yields);
    let (busy_record, failure) = (fs.final_failure_is_busy(), fs.final_failure());
    let moved = fs.meta().head_commit() != head;
    free_slot(&slot);
    drop(fs);
    let (report, busy) = started.stop_with_busy();
    let end = crate::mount::end_result(&report, busy);
    let lease = lease_of_the_branch(&m);
    let (content, replayed) = read_back_replayed(&m, "bounded");
    eprintln!(
        "stop731 bounded give-up ({wal}): committed={committed} took={took:?} slot_waits={waits} yields={yielded} busy={busy_record} head_moved={moved} failure={failure:?}; report={report:?}; end={end:?}; lease={lease:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    assert!(!committed && waits >= 1, "{wal}: the final commit must fail on a store with no progress ({waits} slot waits)");
    assert!(busy_record, "{wal}: the record of the final failure must be busy after a give-up on a busy store: {failure:?}");
    let text = failure.expect("a busy give-up keeps a failure text");
    let reason = format!("made no progress for {} (no pack upload ended)", crate::filesystem::limit_words(STOP731_BOUND));
    assert!(text.contains(&reason), "{wal}: the text names the unmount limit that applied ({reason}): {text}");
    assert!(text.contains("the next mount replays a write log that the mount left"), "{wal}: {text}");
    assert!(text.contains(crate::filesystem::LEASE_STAYS), "{wal}: {text}");
    assert!(took >= STOP731_BOUND && took <= STOP731_BOUND + STOP731_BOUND + STEP, "{wal}: after the stop the final commit must end at the unmount limit {STOP731_BOUND:?}, not at {took:?} (stall limit {REL03_STALL:?})");
    assert!(yielded >= 1, "{wal}: the final commit must end its slot wait with the hand-back exit ({yielded} hand-backs)");
    assert!(!moved, "{wal}: no final commit after a give-up: the head moved");
    assert!(busy, "{wal}: the stop must give the busy kind: {report:?}");
    let e = end.expect_err("a busy give-up ends the mount with an error");
    assert!(crate::is_busy_error(&*e), "{wal}: the end result of a busy give-up has no busy type (exit 75 needs it): {e:?}");
    assert!(lease.is_some(), "{wal}: a give-up that leaves the write log must keep the lease of the branch");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "{wal}: a new mount replays the log and reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(!replayed.is_empty(), "{wal}: the next mount must replay the write log that the give-up left");
}

/// D-10 rule 2 of Phase 73.1 for `--wal-strategy flush-on-fsync`: a mount
/// stopped while all upload slots are full ends its unmount at about
/// `mount.unmount_limit`, keeps the write log and the lease, and ends busy
/// (exit 75); a new mount replays and reads the file.
#[test]
fn stop731_flush_on_fsync_a_final_commit_with_no_progress_gives_up_at_the_unmount_limit_and_keeps_the_write_log() {
    stop731_busy_give_up_with_wal("flush-on-fsync", 7501);
}

/// D-10 rule 2 of Phase 73.1 for `--wal-strategy periodic` (the first
/// destroy test of periodic): the same as flush-on-fsync. The log is synced
/// by the fsync before the stop; the destroy syncs it too (D-28).
#[test]
fn stop731_periodic_a_final_commit_with_no_progress_gives_up_at_the_unmount_limit_and_keeps_the_write_log() {
    stop731_busy_give_up_with_wal("periodic", 7502);
}

/// The unmount limit of the no-wal test: 1 s, so (N + 2) bounds with N = 1
/// plus one more hand-back turn and one step stay below `REL03_STALL`.
const STOP731_NO_WAL_BOUND: Duration = Duration::from_secs(1);

/// D-10 / D-09 of Phase 73.1 for `--wal-strategy no-wal`: `kept.bin` is
/// written and released (stored), `open.bin` is still open at the unmount
/// (N = 1: its bytes cannot be stored on the full store). The destroy (the
/// own stop flag first) with the unmount limit 1 s: the finalize of
/// `open.bin` hands back at the bound, the retry gives up at the bound, and
/// the no-wal branch (`OwnStall`) commits what is stored, each wait with its
/// own bound (the store is free from the give-up on, so the commit is made).
/// The whole final commit ends within (N + 2) x bound plus one more hand-back
/// turn and one step, below the stall limit. It is not busy (exit 1): no
/// write log can give the bytes back. The text names the file that was not
/// stored; a new mount reads `kept.bin`.
#[test]
fn stop731_no_wal_a_final_commit_with_no_progress_ends_within_its_bounds_and_is_not_busy() {
    let m = rel03_mount(None);
    let args = crate::mount::StartArgs { wal_strategy: Some("no-wal".into()), ..crate::mount::StartArgs::default() };
    let started = m.start_args(&args);
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    fs.set_unmount_limit(STOP731_NO_WAL_BOUND);
    let kept = seeded(7503, CHUNK);
    released_file(&fs, "kept.bin", &kept);
    let (open_ino, fh) = create_logged(&fs, "open.bin");
    write_logged(&fs, fh, 0, &seeded(7504, CHUNK));
    let slot = busy_store(&m, &fs, 7505);
    let slot_waits = fs.busy_counters().snapshot().slot_wait;
    let script = free_at_give_up(&m, &fs, &slot, 4 * REL03_STALL);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let waits = fs.busy_counters().snapshot().slot_wait - slot_waits;
    let (busy_record, failure) = (fs.final_failure_is_busy(), fs.final_failure());
    free_slot(&slot);
    drop(fs);
    let (report, busy) = started.stop_with_busy();
    let end = crate::mount::end_result(&report, busy);
    let kept_back = m.try_read_back("kept.bin");
    eprintln!(
        "stop731 bounded no-wal: committed={committed} took={took:?} slot_waits={waits} busy_record={busy_record} busy={busy} failure={failure:?}; report={report:?}; end={end:?}; next mount: kept.bin: {}",
        match &kept_back { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == kept), Err(e) => e.clone() }
    );
    let n = 1u32;
    let upper = STOP731_NO_WAL_BOUND * (n + 2) + STOP731_NO_WAL_BOUND + STEP;
    assert!(waits >= 1, "no wait of the final commit met the full store: the test did not run the case ({waits} slot waits)");
    assert!(took <= upper && upper < REL03_STALL, "no-wal: the final commit must end within (N + 2) x {STOP731_NO_WAL_BOUND:?} plus one hand-back turn and one step ({upper:?}), below the stall limit {REL03_STALL:?}, not at {took:?}");
    assert!(!busy_record && !busy, "no-wal: no write log can give the bytes back, so the end is not busy (exit 1): record busy {busy_record}, stop busy {busy}");
    let e = end.expect_err("a file whose bytes were not stored is an error of the mount");
    assert!(!crate::is_busy_error(&*e), "no-wal: the end result must not be busy (exit 1, not 75): {e:?}");
    let text = failure.expect("the failure text");
    assert!(text.contains(&format!("inode {open_ino}")) && text.contains("no-wal"), "no-wal: the text must name the file that was not stored and the mode: {text}");
    assert!(!text.contains("replay"), "no-wal keeps no write log: no replay: {text}");
    assert!(kept_back.as_ref().is_ok_and(|c| *c == kept), "no-wal: the final commit keeps the stored file: {}", match &kept_back { Ok(c) => format!("{} bytes, not equal", c.len()), Err(e) => e.clone() });
}

/// D-01 / D-09 of Phase 73.1 for `--wal-strategy no-wal`, with a store that
/// stays full after the give-up (it is free only at 3 x the stall limit).
/// The retry of the final commit gives up at the bound, and then the no-wal
/// branch of the give-up (`final_gave_up`) commits what is stored on the
/// full store. That commit is in the same `HandBack` scope of the final unit,
/// so its wait hands back at the bound too: the whole final commit ends
/// within (N + 2) x bound plus one hand-back turn and one step, below the
/// stall limit, and not at the free of the store (mutant M90 of plan
/// 73.1-07). No write log can give the bytes back, so the end is not busy.
#[test]
fn stop731_no_wal_a_give_up_commit_on_a_store_that_stays_full_ends_at_the_bound() {
    let m = rel03_mount(None);
    let args = crate::mount::StartArgs { wal_strategy: Some("no-wal".into()), ..crate::mount::StartArgs::default() };
    let started = m.start_args(&args);
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    fs.set_unmount_limit(STOP731_NO_WAL_BOUND);
    released_file(&fs, "kept.bin", &seeded(7511, CHUNK));
    let (open_ino, fh) = create_logged(&fs, "open.bin");
    write_logged(&fs, fh, 0, &seeded(7512, CHUNK));
    let slot = busy_store(&m, &fs, 7513);
    let give_ups = fs.busy_counters().snapshot().busy_limit;
    // No count moves the free: the store is free only at 3 x the stall limit.
    let script = free_at_count(&m, &fs, &slot, 3 * REL03_STALL, |_| 0);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 4 * REL03_STALL, || script.ended());
    script.join();
    let gave_up = fs.busy_counters().snapshot().busy_limit - give_ups;
    let (busy_record, failure) = (fs.final_failure_is_busy(), fs.final_failure());
    free_slot(&slot);
    drop(fs);
    let (report, busy) = started.stop_with_busy();
    let end = crate::mount::end_result(&report, busy);
    eprintln!("stop731 no-wal on a full store: committed={committed} took={took:?} gave_up={gave_up} busy_record={busy_record} busy={busy} failure={failure:?}; end={end:?}");
    let n = 1u32;
    let upper = STOP731_NO_WAL_BOUND * (n + 2) + STOP731_NO_WAL_BOUND + STEP;
    assert!(gave_up >= 1, "the retry of the final commit did not give up: the test did not run the case");
    assert!(!committed, "the store stays full past the bound: the commit of the give-up hands back, so no final commit is made");
    assert!(took <= upper && upper < REL03_STALL, "no-wal on a full store: the final commit must end within (N + 2) x {STOP731_NO_WAL_BOUND:?} plus one hand-back turn and one step ({upper:?}), below the stall limit {REL03_STALL:?}, not at {took:?}");
    assert!(!busy_record && !busy, "no-wal: the end is not busy (exit 1): record busy {busy_record}, stop busy {busy}");
    let text = failure.expect("the failure text");
    assert!(text.contains(&format!("inode {open_ino}")) && text.contains("no-wal"), "no-wal: the text must name the file that was not stored and the mode: {text}");
    // Plan 73.1-09: the end is not busy, so the text does not say "busy; try
    // the call again". It says why the final commit was not made.
    assert!(
        text.contains("the final commit failed too (no pack upload ended for 1 s), so all changes since the last commit are lost"),
        "no-wal: the text must say that no pack upload ended for the bound and that the changes are lost: {text}"
    );
    assert!(!text.contains("try the call again"), "no-wal: the end is not busy: {text}");
}

// ── Phase 73.1 rule 2: a store close at the unmount ends at the bound (W7) ──

/// [`busy_close_at_commit_made`] that also keeps the hand-back count of the
/// main writer after the hook's own put (so a hand-back of that put does not
/// count for the close).
fn stop731_busy_close_at_commit_made(m: &SlowMount, fs: &Arc<SliceFsFilesystem>) -> (HelperSlot, Arc<Mutex<Option<u64>>>) {
    use crate::filesystem::Pause;
    let slot: HelperSlot = Arc::new(Mutex::new(None));
    let armed_yields: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
    let (h, y, slow, weak) = (Arc::clone(&slot), Arc::clone(&armed_yields), Arc::clone(&m.slow), Arc::downgrade(fs));
    let armed = AtomicBool::new(false);
    fs.test_set_pause_hook(Some(Arc::new(move |p| {
        if p != Pause::FinalCommitMade || armed.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(fs) = weak.upgrade() else { return };
        let helpers = Helpers::spawn_on(&slow, &fs, 4 << 10, Some(RIG_HAND_BACK));
        {
            let _hand_back = storage_engine::HandBack::enter(Some(Duration::ZERO));
            let _ = fs.content().put(&seeded(9402, 4 << 10));
        }
        *y.lock().unwrap() = Some(fs.content().slot_yields());
        *h.lock().unwrap() = Some(helpers);
    })));
    (slot, armed_yields)
}

/// Rule 2 of Phase 73.1 for the store waits of the unmount (W7 on the final
/// path): the final commit is made, then the close of the chunk store (its
/// `Writer::flush`) meets full upload slots with no progress. After the stop
/// the flush hands back when no upload ends for the unmount limit (the
/// `flush_turn` hand-back of plan 73.1-01, on the final thread in the
/// `HandBack` scope of plan 73.1-02). The uploads of the final commit are
/// progress in the first try, so the retry runs the close once more (one more
/// hand-back turn) and then gives up at the bound: the destroy ends within
/// bound + bound + STEP, not at the 7 s stall. The
/// final commit is made, so `final_commit_ok` stays true and the record has
/// no failure (a close that did not end loses nothing). A new mount reads the
/// file with nothing to replay.
#[test]
fn stop731_a_busy_close_at_the_unmount_ends_at_the_unmount_limit() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.set_unmount_limit(STOP731_BOUND);
    let data = seeded(7511, CHUNK);
    released_file(&fs, "closed-bounded", &data);
    let head = fs.meta().head_commit();
    let (slot, armed_yields) = stop731_busy_close_at_commit_made(&m, &fs);
    let t0 = m.manual.now();
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    fs.test_set_pause_hook(None);
    let yields = armed_yields.lock().unwrap().map(|a| fs.content().slot_yields().saturating_sub(a));
    let (ok, busy, failure) = (fs.final_commit_ok(), fs.final_failure_is_busy(), fs.final_failure());
    let moved = fs.meta().head_commit() != head;
    free_slot(&slot);
    drop(fs);
    let report = started.stop();
    let (content, replayed) = read_back_replayed(&m, "closed-bounded");
    eprintln!(
        "stop731 busy close at the unmount: committed={committed} took={took:?} yields={yields:?} ok={ok} busy={busy} head_moved={moved} failure={failure:?}; report={report:?}; next mount: {} replayed={replayed:?}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == data), Err(e) => e.clone() }
    );
    let yields = yields.expect("the close hook did not run: the test did not run the case");
    assert!(committed && ok, "the final commit is made: a close that gives up after it must keep final_commit_ok");
    assert!(moved, "the head must move to the final commit");
    assert!(took <= STOP731_BOUND + STOP731_BOUND + STEP, "after the stop the close must end at the unmount limit {STOP731_BOUND:?}, not at {took:?} (engine stall {REL03_STALL:?})");
    assert!(yields >= 1, "the flush of the close must end with the hand-back exit on the final thread ({yields} hand-backs)");
    assert!(!busy && failure.is_none(), "a close that did not end after the final commit is not a final failure: {failure:?}");
    assert!(!report.final_commit_failed, "{report:?}");
    assert!(content.as_ref().is_ok_and(|c| *c == data), "a new mount reads the file: {:?}", content.as_ref().map(Vec::len));
    assert!(replayed.is_empty(), "nothing to replay after the final commit: {replayed:?}");
}

// ── Phase 73.1 D-01: the commit path of the bounded final commit with progress ──

/// What the commit-path test sees at the first busy retry: the time from the
/// start of the destroy, the slot waits, the hand-backs of the main writer,
/// the cell of the file and whether the head moved (`None`: no busy retry).
type Stop731AtRetry = Option<(Duration, u64, u64, Option<crate::filesystem::CellView>, bool)>;

/// D-01 of Phase 73.1 on the commit path, with progress under the bound: the
/// store gets busy after the finalize of the last open file stored its step,
/// so the first busy put of the final unit is a put of the metadata commit.
/// A stored file of four chunks is opened again with one 4 KiB patch and no
/// release (a live overlay cell at the destroy, one rebase step). A rebase
/// hook on the final thread (armed after `shutdown` started) runs after the
/// new root of that step is finished: it syncs the store (an upload ends:
/// progress within the first try), then helpers hold both upload slots and
/// the open pack is at its object count. So the commit's put waits for a
/// slot and hands back at the bound (the first busy retry comes at the bound,
/// far below the 7 s engine stall); the cell is clean at that retry (the
/// busy step was the commit, not the finalize). The retry saw progress, so it
/// pauses; the store is free at its first retry, and the next try commits.
/// No failure text, the lease is given back, a new mount reads the file
/// equal to the model with nothing to replay.
#[test]
fn stop731_the_final_commit_meets_full_slots_retries_at_the_unmount_limit_and_commits() {
    let m = rel03_mount(None);
    let started = m.start();
    let fs = Arc::clone(&started.fs);
    fs.test_pause_flusher(true);
    fs.set_unmount_limit(STOP731_BOUND);
    let mut model = seeded(7521, 4 * CHUNK);
    released_file(&fs, "commit-path.bin", &model);
    let (ino, _) = fs.test_lookup(1, "commit-path.bin").expect("the stored file");
    let crate::handlers::OpenResult::Ok(fh, true) = crate::handlers::handle_open(&fs, ino, libc::O_RDWR) else { panic!("open commit-path.bin for write") };
    let patch = seeded(7522, 4 << 10);
    write_logged(&fs, fh, 64 << 10, &patch);
    model[64 << 10..(64 << 10) + patch.len()].copy_from_slice(&patch);
    let slot: HelperSlot = Arc::new(Mutex::new(None));
    // The slot waits and the hand-backs of the main writer after the hook's
    // own fill of the open pack.
    let armed_counts: Arc<Mutex<Option<(u64, u64)>>> = Arc::new(Mutex::new(None));
    {
        let (h, counts, slow, weak) = (Arc::clone(&slot), Arc::clone(&armed_counts), Arc::clone(&m.slow), Arc::downgrade(&fs));
        fs.test_set_rebase_hook(Some(Arc::new(move || {
            let Some(fs) = weak.upgrade() else { return };
            if !fs.is_shut_down() || counts.lock().unwrap().is_some() {
                return;
            }
            fs.content().sync().expect("the sync of the store before it is busy");
            let helpers = Helpers::spawn_on(&slow, &fs, 4 << 10, Some(RIG_HAND_BACK));
            fill_open_pack(&fs, 7523);
            *counts.lock().unwrap() = Some((fs.busy_counters().snapshot().slot_wait, fs.content().slot_yields()));
            *h.lock().unwrap() = Some(helpers);
        })));
    }
    let (retries, head) = (fs.store_busy_retries(), fs.meta().head_commit());
    let t0 = m.manual.now();
    // At the first busy retry (before the next try): the time, the slot
    // waits, the hand-backs of the main writer, the cell of the file and
    // whether the head moved (a made commit).
    let at_retry: Arc<Mutex<Stop731AtRetry>> = Arc::new(Mutex::new(None));
    let script = {
        let (at, manual, f) = (Arc::clone(&at_retry), Arc::clone(&m.manual), Arc::clone(&fs));
        free_at_first_retry(
            &m,
            &fs,
            &slot,
            Box::new(move || {
                *at.lock().unwrap() = (f.store_busy_retries() != retries).then(|| (manual.now() - t0, f.busy_counters().snapshot().slot_wait, f.content().slot_yields(), f.test_cell_of(ino), f.meta().head_commit() != head));
            }),
        )
    };
    let committed = destroy_on(&m, &fs, 4 * REL03_STALL);
    let took = m.manual.now() - t0;
    m.manual.advance_until(STEP, 2 * FIRST_RETRY_BOUND, || script.ended());
    script.join();
    fs.test_set_rebase_hook(None);
    let tries = fs.store_busy_retries() - retries;
    let (armed, retried) = (*armed_counts.lock().unwrap(), *at_retry.lock().unwrap());
    let failure = fs.final_failure();
    free_slot(&slot);
    drop(fs);
    let _ = started.stop();
    let lease = lease_of_the_branch(&m);
    let (content, replayed) = read_back_replayed(&m, "commit-path.bin");
    eprintln!(
        "stop731 commit path with progress: committed={committed} took={took:?} busy_tries={tries} armed={armed:?} at_retry={retried:?} failure={failure:?} lease={lease:?} replayed={replayed:?}; next mount: {}",
        match &content { Ok(c) => format!("{} bytes, equal={}", c.len(), *c == model), Err(e) => e.clone() }
    );
    let (waits0, yields0) = armed.expect("the busy hook did not run: the test did not run the case");
    let (first_retry, waits, yields, cell, moved) = retried.expect("no busy retry: the commit's put did not hand back at the bound (the script frees the store at FIRST_RETRY_BOUND, and the commit then ends with no retry)");
    assert!(waits > waits0, "no slot wait of the final commit ended busy after the store got busy: the test did not run the case");
    assert!(cell.is_none_or(|c| !c.dirty), "the cell is still dirty at the first busy retry: the busy step was the finalize, not the commit ({cell:?})");
    assert!(!moved, "the head moved before the first busy retry: the busy step was the close, not the commit");
    assert!(yields > yields0, "the commit's put must end at the hand-back exit ({} hand-backs)", yields - yields0);
    assert!(first_retry >= STOP731_BOUND && first_retry <= STOP731_BOUND + STEP, "the busy commit must end at the hand-back exit at the bound {STOP731_BOUND:?} (engine stall {REL03_STALL:?}), not at {first_retry:?}");
    assert!(tries >= 1 && committed, "after the stop the final commit must be tried again while the store makes progress, also under the unmount limit ({tries} busy tries, took {took:?}): {failure:?}");
    assert!(took < REL03_STALL, "the final commit took {took:?}");
    assert_eq!(failure, None, "a final unit that succeeds has no failure text");
    assert_eq!(lease, None, "a final commit that is made gives the lease back");
    assert!(content.as_ref().is_ok_and(|c| *c == model), "a new mount reads the file equal to the model: {:?}", content.as_ref().map(Vec::len));
    assert!(replayed.is_empty(), "the final commit covers the write log: the next mount must replay nothing: {replayed:?}");
}
