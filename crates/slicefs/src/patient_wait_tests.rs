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

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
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
use crate::retry::{retry_or_park, RetryPark, PAUSE_MAX, PAUSE_MIN};

/// The no-progress limit of every wait: the default `mount.stall_limit`.
const LIMIT: Duration = crate::config::STALL_LIMIT_DEFAULT;
/// The time between two progress events of a round test.
const ROUND: Duration = Duration::from_secs(59);
/// The rounds of progress of a round test (5 x 59 s = 295 s, past 120 s).
const ROUNDS: u32 = 5;
/// The step of each drive and advance. It divides 59 s and 60 s.
const STEP: Duration = Duration::from_secs(1);
/// 64 KiB.
const CHUNK: usize = 64 << 10;

/// The real-time bounds of the event waits. A test that fails at one of
/// them fails; it does not hang. (The `cfg(test)` is for
/// `scripts/time-inventory.sh`: it reads a test region from that line.)
#[cfg(test)]
mod rt {
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    /// The bound of a wait for an event that comes at once in a passing run.
    pub(super) const EVENT: Duration = Duration::from_secs(10);
    /// The bound of a hold in a hook: longer than any test of this file.
    const HOLD: Duration = Duration::from_secs(120);

    /// `f`, and the real time that it took (printed by a test).
    pub(super) fn timed<T>(f: impl FnOnce() -> T) -> (T, Duration) {
        let start = Instant::now();
        let out = f();
        (out, start.elapsed())
    }

    /// The next message of `rx`, or an error after `EVENT`. The caller
    /// asserts on the result.
    pub(super) fn within<T>(rx: &Receiver<T>) -> Result<T, RecvTimeoutError> {
        // real time: watchdog: the bound of an event wait; the caller asserts on the result
        rx.recv_timeout(EVENT)
    }

    /// Block until `go` has a message (or its sender is gone). After `HOLD`
    /// it goes on by itself.
    pub(super) fn hold(go: &Receiver<()>) {
        // real time: watchdog: the hook goes on by itself after HOLD, so a test that fails does not hang
        let _ = go.recv_timeout(HOLD);
    }
}

/// Bytes from a seed (xorshift), so two writes differ.
fn seeded(seed: u64, n: usize) -> Vec<u8> {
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

/// A file system on a directory store on a manual clock, with a handle on
/// the progress count of the store.
struct Rig {
    fs: Arc<SliceFsFilesystem>,
    progress: Arc<AtomicU64>,
    manual: Arc<ManualClock>,
    _dir: TempDir,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let manual = ManualClock::new();
    let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
    store.clock = manual.clone();
    let progress = Arc::clone(&store.progress);
    let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
    let fs = Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None));
    Rig { fs, progress, manual, _dir: dir }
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
    fn counters(&self) -> BusySnapshot {
        self.fs.busy_counters().snapshot()
    }
}

/// The events of a test on the clock: a thread that is a tracked loop of the
/// clock sleeps to each time (absolute virtual time) and runs its event. The
/// clock does not pass an event time before the event ran. It returns when
/// the thread has its track.
fn script(rig: &Rig, events: Vec<(Duration, Box<dyn FnOnce() + Send>)>) -> JoinHandle<()> {
    let clock = rig.fs.clock();
    let (ready_tx, ready) = channel();
    let h = std::thread::Builder::new()
        .name("the script of the test".to_string())
        .spawn(move || {
            let _track = clock.track("the script of the test");
            ready_tx.send(()).ok();
            for (at, event) in events {
                let now = clock.now();
                if at > now {
                    clock.sleep(at - now);
                }
                event();
            }
        })
        .unwrap();
    rt::within(&ready).expect("the script has its track on the clock");
    h
}

/// A bump of the progress count at each round: 59 s, 118 s, ... 295 s.
fn rounds(rig: &Rig) -> Vec<(Duration, Box<dyn FnOnce() + Send>)> {
    (1..=ROUNDS).map(|n| (ROUND * n, rig.bumper())).collect()
}

/// The time of the last round.
fn last_round() -> Duration {
    ROUND * ROUNDS
}

/// Move the clock until `h` has ended (a script after its last event).
fn finish(rig: &Rig, h: JoinHandle<()>) {
    rig.manual.advance_until(STEP, ROUND * (ROUNDS + 1), || h.is_finished());
    h.join().expect("the script ended with no panic");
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
struct Held {
    ino: u64,
    other: u64,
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
    fn start(rig: &Rig) -> Held {
        let fs = &rig.fs;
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
        Held { ino, other, first, holder, result, release: Some(Release { go, tracked }) }
    }

    /// The release, for a script.
    fn take_release(&mut self) -> Release {
        self.release.take().expect("one release")
    }

    /// Release the hold now (if no script did) and move the clock until the
    /// holder write ended; its result.
    fn join(&mut self, rig: &Rig) -> Result<u32, i32> {
        if let Some(r) = self.release.take() {
            r.run();
        }
        let mut got = None;
        rig.manual.advance_until(STEP, 2 * LIMIT, || {
            got = got.take().or_else(|| self.result.try_recv().ok());
            got.is_some()
        });
        rig.fs.test_set_push_hook(None);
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
#[ignore = "red until 69-02: WAIT-01"]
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
#[ignore = "red until 69-02: WAIT-01"]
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
#[ignore = "red until 69-02: WAIT-01"]
fn w01_a_step_waiter_waits_through_five_rounds_of_store_progress() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let before = rig.counters();
    let script = script(&rig, rounds(&rig));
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

/// The `done` of a parked request: it sends the result and the time of the
/// clock when it ran.
fn reply<R: Send + 'static>(rig: &Rig) -> (Box<dyn FnOnce(R) + Send>, Receiver<(R, Duration)>) {
    let (tx, rx) = channel();
    let clock = rig.fs.clock();
    (Box::new(move |r| tx.send((r, clock.now())).unwrap_or(())), rx)
}

/// Move the clock until `rx` has a message; the message.
fn await_reply<T>(rig: &Rig, rx: &Receiver<T>, limit: Duration) -> T {
    let mut got = None;
    rig.manual.advance_until(STEP, limit, || {
        got = got.take().or_else(|| rx.try_recv().ok());
        got.is_some()
    });
    got.unwrap()
}

/// A park on the clock of `rig` with a byte bound of `max_bytes`.
fn small_park(rig: &Rig, max_bytes: usize) -> RetryPark {
    let fs = &rig.fs;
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
        let (end, running) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (e, r, clock) = (Arc::clone(&end), Arc::clone(&running), rig.fs.clock());
        let (done, reply) = reply(rig);
        retry_or_park(&rig.fs, park, "write", 1, 1024, busy_empty, move || {
            Box::new(move || {
                r.store(true, Ordering::SeqCst);
                while !e.load(Ordering::SeqCst) {
                    clock.sleep(STEP);
                }
                EmptyResult::Ok
            })
        }, done);
        // The first retry is due `PAUSE_MIN` after the park.
        rig.manual.advance_until(PAUSE_MIN, LIMIT, || running.load(Ordering::SeqCst));
        Filler { end, reply }
    }

    /// End the attempt in flight; its result.
    fn finish(self, rig: &Rig) -> EmptyResult {
        self.end.store(true, Ordering::SeqCst);
        await_reply(rig, &self.reply, LIMIT).0
    }
}

/// Close the park and run its items to their end, with the clock moved.
fn drain(rig: &Rig, park: &RetryPark) {
    let r = rig.manual.drive(STEP, 2 * LIMIT, || park.close_and_drain(2 * LIMIT));
    assert_eq!(r, Ok(()), "the park drained");
}

// ── WAIT-02: the request deadline, the gate, the park ───────────────────────

/// WAIT-02, criterion 2: `w01_a_step_waiter_waits_through_five_rounds_of_store_progress`
/// inside a request scope of `LIMIT` (the request length of Planning
/// decision 2). The deadline slides while the store makes progress; at the
/// end the deadline and the stall limit are at the same time, and the
/// deadline wins: one `request_deadline`, no `step_wait`. On the base: EIO
/// at 15 s.
#[test]
#[ignore = "red until 69-03: WAIT-02 request deadline"]
fn w02_a_step_waiter_in_a_request_waits_through_five_rounds() {
    let rig = rig();
    let mut held = Held::start(&rig);
    let before = rig.counters();
    let script = script(&rig, rounds(&rig));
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

/// WAIT-02, criterion 2: a request waits for the commit gate, which another
/// thread holds exclusive. While the store makes progress (5 rounds of
/// 59 s) the wait goes on; it ends with EIO `LIMIT` after the last progress
/// and counts one `gate_deadline`. On the base: EIO at the fixed request
/// deadline (60 s from the start). It prints the real time of the wait
/// (research assumption A8: the 1-10 ms poll of the gate wait).
#[test]
#[ignore = "red until 69-03: WAIT-02 gate"]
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
    let script = script(&rig, rounds(&rig));
    let fs = Arc::clone(&rig.fs);
    let (r, wall) = rt::timed(|| {
        rig.manual.drive(STEP, last_round() + 2 * LIMIT, || {
            let _scope = RequestScope::enter(fs.clock(), LIMIT);
            fs.gate_shared_bounded().map(|_| ())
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

/// WAIT-02, criterion 2: the park is full (a filler of 1024 bytes in a park
/// of 1024 bytes), so a parked request of 512 bytes waits for space, in a
/// request scope. While the store makes progress the wait goes on; it gives
/// up `LIMIT` after the last progress and counts one `parked_queue_space`.
/// On the base: give-up at the request deadline, 60 s from the start.
#[test]
#[ignore = "red until 69-05: WAIT-02 park space"]
fn w02_a_write_that_waits_for_park_space_waits_through_five_rounds() {
    let rig = rig();
    let park = small_park(&rig, 1024);
    let filler = Filler::start(&rig, &park);
    let before = rig.counters();
    let script = script(&rig, rounds(&rig));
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

/// WAIT-02, criterion 2: a parked request (no scope) whose store stays busy
/// while it makes progress (5 rounds of 59 s). It gives up `LIMIT` after the
/// last progress and counts one `busy_limit`. On the base: EIO 60 s after
/// the first attempt.
#[test]
#[ignore = "red until 69-05: WAIT-02 parked item"]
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
#[ignore = "red until 69-04: WAIT-03"]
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
#[ignore = "red until 69-04: WAIT-03 pool tick"]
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
