//! A clock that only a test moves.
//!
//! [`ManualClock::now`] is the virtual time. It starts at zero and goes up
//! only when a test calls [`ManualClock::advance`]. A thread that calls
//! [`ManualClock::sleep`] blocks until a test has moved the clock to its
//! deadline. No call moves the clock by itself: a test that does not advance
//! the clock does not see time pass.
//!
//! # What `advance` waits for
//!
//! `advance` does not return when the clock has moved. It moves the clock in
//! steps, one step to each deadline on its way, and after each step it waits
//! (in real time) until each thread that this step woke has come back to a
//! wait:
//!
//! - a sleeper has left [`ManualClock::sleep`];
//! - a periodic loop that has a track (see [`Clock::track`]) waits again for a
//!   later deadline, or runs its pass inside a clock wait (a collector round
//!   that waits for its grace);
//! - a thread that waits on a condvar in slices (see
//!   [`SliceScope`](crate::SliceScope)) has read a time at or after its
//!   deadline, or has left the wait (the scope ended).
//!
//! Only a scope gives slices, so the clock knows when each slice wait ends,
//! and it never uses real time to find if a thread waits. A thread that the
//! OS runs late still holds the clock at its deadline.
//!
//! A tracked loop that waits on a condvar of its own can give the clock a
//! wake ([`LoopTrack::on_due`]). After each step, `advance` calls the wake of
//! each loop whose deadline has passed, so the loop does not wait until its
//! slice ends. On a slow timer (a macOS CI runner) one slice can last 25 ms
//! and more, and a round of the crash suite makes about 1000 steps (#490).
//!
//! So a big advance renews each lease on its way, and a test that reads the
//! result of a loop after `advance` does not need an event wait.
//!
//! # Hang guard
//!
//! A real-time cap ends every wait that nobody ends. A sleep that no test
//! advances panics after `sleep_cap`; an `advance` whose woken threads do not
//! come back panics after `settle_cap`. Both messages name the thread. The
//! clock never moves by itself.
//!
//! It uses std locks and no feature gate, so a program that embeds SliceFS
//! can use it in its own tests.

use crate::store::{Clock, InScope, LoopTrack, TICK};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// How long a [`ManualClock::sleep`] may wait in real time for a test to move
/// the clock to its deadline, by default.
pub const SLEEP_CAP: Duration = Duration::from_secs(60);

/// How long [`ManualClock::advance`] may wait in real time for the threads that
/// it woke to come back to a wait, by default.
pub const SETTLE_CAP: Duration = Duration::from_secs(60);

/// A thread that is in [`ManualClock::sleep`].
struct Sleeper {
    name: String,
    deadline: Duration,
}

/// A thread that waits on a condvar in slices of this clock (see
/// [`SliceScope`](crate::SliceScope)). The next slice of the thread replaces
/// it; the end of the scope, or the next pass of the loop of the thread,
/// removes it. Real time does not end it.
struct SliceWait {
    name: String,
    deadline: Duration,
}

/// What a tracked loop does now.
#[derive(Clone, Copy)]
enum Phase {
    /// It runs its pass. It is settled only in a clock wait.
    Running,
    /// It waits until the deadline (`None`: for an event that is not time).
    Waiting(Option<Duration>),
}

struct LoopRec {
    /// The track that owns the record (see [`ManualLoop`]).
    serial: u64,
    name: String,
    phase: Phase,
    /// The wake of the loop ([`LoopTrack::on_due`]), if it gave one.
    wake: Option<Wake>,
}

/// A way to end the wait of a loop (see [`LoopTrack::on_due`]).
type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    now: Duration,
    sleepers: HashMap<ThreadId, Sleeper>,
    slices: HashMap<ThreadId, SliceWait>,
    /// The record of the innermost live track of each thread.
    loops: HashMap<ThreadId, LoopRec>,
    /// The records of the outer live tracks of each thread, oldest first:
    /// an inner track hides them until it ends.
    hidden: HashMap<ThreadId, Vec<LoopRec>>,
    /// The serial of the next track.
    serial: u64,
    /// For each thread, the virtual time that its last `now()` returned.
    seen: HashMap<ThreadId, Duration>,
    /// Set when a `drive` fails: each wait of the clock panics with it, so
    /// the closure of `drive` does not wait on.
    failed: Option<String>,
    /// The stops of `advance` so far (see [`ManualClock::stops`]).
    stops: u64,
}

impl State {
    /// What is not settled at `now`; empty when `advance` may go on.
    fn unsettled(&self) -> Vec<String> {
        let now = self.now;
        let mut out = Vec::new();
        for s in self.sleepers.values().filter(|s| s.deadline <= now) {
            out.push(format!("{} has not left its sleep (deadline {:?})", s.name, s.deadline));
        }
        for (id, l) in &self.loops {
            match l.phase {
                Phase::Waiting(None) => {}
                Phase::Waiting(Some(dl)) if dl > now => {}
                Phase::Waiting(Some(dl)) => {
                    out.push(format!("loop {} still waits for {dl:?}, which has passed", l.name));
                }
                Phase::Running => {
                    let in_sleep = self.sleepers.get(id).is_some_and(|s| s.deadline > now);
                    let in_slice = self.slices.get(id).is_some_and(|w| w.deadline > now);
                    if !in_sleep && !in_slice {
                        out.push(format!("loop {} has not finished its pass", l.name));
                    }
                }
            }
        }
        for (id, w) in &self.slices {
            if w.deadline <= now && self.seen.get(id).is_none_or(|t| *t < w.deadline) {
                out.push(format!("{} has not seen that its deadline {:?} passed", w.name, w.deadline));
            }
        }
        out.sort();
        out
    }

    /// The wakes of the loops that wait for a deadline at or before `now`.
    fn due_wakes(&self) -> Vec<Wake> {
        let due = |l: &&LoopRec| matches!(l.phase, Phase::Waiting(Some(dl)) if dl <= self.now);
        self.loops.values().filter(due).filter_map(|l| l.wake.clone()).collect()
    }

    /// The time of the next stop of `advance`: the least deadline in
    /// `(now, target]`, else `target`.
    fn next_stop(&self, target: Duration) -> Duration {
        self.deadlines().filter(|dl| *dl > self.now && *dl <= target).min().unwrap_or(target)
    }

    /// Each deadline that a thread waits for now.
    fn deadlines(&self) -> impl Iterator<Item = Duration> + '_ {
        let loops = self.loops.values().filter_map(|l| match l.phase {
            Phase::Waiting(Some(dl)) => Some(dl),
            _ => None,
        });
        self.sleepers
            .values()
            .map(|s| s.deadline)
            .chain(self.slices.values().map(|w| w.deadline))
            .chain(loops)
    }
}

fn thread_name() -> String {
    let t = std::thread::current();
    t.name().map_or_else(|| format!("{:?}", t.id()), str::to_string)
}

fn panic_text(err: &(dyn std::any::Any + Send)) -> String {
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "a panic with no text".to_string())
}

/// A clock that a test moves. See the module doc.
pub struct ManualClock {
    me: Weak<ManualClock>,
    state: Mutex<State>,
    /// Wakes the sleepers, after the clock moved.
    due: Condvar,
    /// Wakes the thread in [`ManualClock::advance`], after a thread changed
    /// what it waits for.
    changed: Condvar,
    /// One `advance` at a time.
    driver: Mutex<()>,
    sleep_cap: Duration,
    settle_cap: Duration,
}

impl ManualClock {
    /// A clock at time zero, with the default real-time caps.
    pub fn new() -> Arc<Self> {
        Self::with_caps(SLEEP_CAP, SETTLE_CAP)
    }

    /// A clock at time zero. A sleep that nobody ends panics after
    /// `sleep_cap` of real time; an `advance` whose woken threads do not
    /// come back panics after `settle_cap` of real time.
    pub fn with_caps(sleep_cap: Duration, settle_cap: Duration) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            state: Mutex::new(State::default()),
            due: Condvar::new(),
            changed: Condvar::new(),
            driver: Mutex::new(()),
            sleep_cap,
            settle_cap,
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Panic with the failure of a `drive`, if there is one. The lock is not
    /// held while it panics.
    fn check<'a>(&'a self, st: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        match st.failed.clone() {
            None => st,
            Some(msg) => {
                drop(st);
                panic!("{msg}")
            }
        }
    }

    /// The number of threads that are in `sleep` now.
    pub fn sleepers(&self) -> usize {
        self.lock().sleepers.len()
    }

    /// What the clock waits for now, in one line, for the message of a hang
    /// guard of a test: the time, what is not settled (as in the panic of
    /// `advance` at the settle cap), each tracked loop and what it does, and
    /// each sleep and slice wait. It reads the state only: it records no
    /// time for the calling thread.
    pub fn describe(&self) -> String {
        let st = self.lock();
        let mut loops: Vec<String> = st
            .loops
            .values()
            .map(|l| match l.phase {
                Phase::Running => format!("{} runs its pass", l.name),
                Phase::Waiting(None) => format!("{} waits for an event", l.name),
                Phase::Waiting(Some(dl)) => format!("{} waits for {dl:?}", l.name),
            })
            .collect();
        loops.sort();
        let mut sleeps: Vec<String> = st.sleepers.values().map(|s| format!("{} until {:?}", s.name, s.deadline)).collect();
        sleeps.sort();
        let mut slices: Vec<String> = st.slices.values().map(|w| format!("{} until {:?}", w.name, w.deadline)).collect();
        slices.sort();
        format!(
            "clock at {:?}; not settled: [{}]; loops: [{}]; sleeps: [{}]; slice waits: [{}]",
            st.now,
            st.unsettled().join("; "),
            loops.join("; "),
            sleeps.join("; "),
            slices.join("; ")
        )
    }

    /// The number of stops of `advance` since the clock was made. Each step
    /// of `advance` to the next deadline on its way, or to its target, is one
    /// stop, with one settle. A test of a wait reads it: the real time of a
    /// test on this clock grows with the stops, so a wait must cost a stop
    /// for each event that it waits for, not one for each short pause (#839).
    pub fn stops(&self) -> u64 {
        self.lock().stops
    }

    /// The least deadline after `now` that a thread waits for (in `sleep`, in a
    /// wait of slices, or as a tracked loop), if there is one.
    pub fn next_deadline(&self) -> Option<Duration> {
        let st = self.lock();
        st.deadlines().filter(|dl| *dl > st.now).min()
    }

    /// Move the clock by `d`. It waits (in real time, at most the settle cap)
    /// until the threads that it knows are settled; then it stops at the next
    /// deadline on its way, wakes the sleepers that are due, and waits again
    /// (see the module doc). It panics at the settle cap, and names each
    /// thread that did not come back.
    pub fn advance(&self, d: Duration) {
        let _driver = self.driver.lock().unwrap_or_else(PoisonError::into_inner);
        // Before the first step: a loop that was just started has not yet
        // reached its first wait, and its deadline is from the clock as it is.
        let mut st = self.settle(self.lock());
        let target = st.now.saturating_add(d);
        while st.now < target {
            st.now = st.next_stop(target);
            st.stops += 1;
            self.due.notify_all();
            // A loop that waits on a condvar of its own does not see the
            // clock move until its slice ends: wake it now. With no lock of
            // the clock held, as the loop takes its own lock first.
            let wakes = st.due_wakes();
            if !wakes.is_empty() {
                drop(st);
                wakes.iter().for_each(|w| w());
                st = self.lock();
            }
            st = self.settle(st);
        }
    }

    /// Wait (real time, bounded) until `State::unsettled` is empty.
    fn settle<'a>(&'a self, mut st: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        let start = Instant::now();
        loop {
            let open = st.unsettled();
            if open.is_empty() {
                return st;
            }
            let left = self.settle_cap.saturating_sub(start.elapsed());
            if left.is_zero() {
                let now = st.now;
                drop(st);
                panic!(
                    "ManualClock::advance: after {:?} of real time, at {now:?}: {}",
                    self.settle_cap,
                    open.join("; ")
                );
            }
            // A thread that reads the clock (`now`) does not notify: poll,
            // and do not wait for a notify only.
            st = self.changed.wait_timeout(st, left.min(TICK)).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// `advance(step)` until `total` has passed (for waits that the clock
    /// cannot see). The last step is cut so that the sum is `total`.
    pub fn run_for(&self, total: Duration, step: Duration) {
        assert!(!step.is_zero() || total.is_zero(), "ManualClock::run_for: the step is zero");
        let mut left = total;
        while !left.is_zero() {
            let s = step.min(left);
            self.advance(s);
            left -= s;
        }
    }

    /// Run `f` on the calling thread, while a pump thread calls
    /// `advance(step)` until `f` returns. While `f` runs, the calling thread is
    /// a tracked loop in the running state, so the pump moves on only when `f`
    /// blocks again in a clock wait (a sleep, or a condvar wait in slices of
    /// this clock) or returns. It is for a test whose own thread blocks in
    /// code that waits on the clock. `f` must block only in clock waits; for a
    /// condition that another thread makes true, use [`ManualClock::advance_until`].
    ///
    /// It panics when `limit` of virtual time passes before `f` returns: the
    /// next clock wait of `f` panics with the message, or, if `f` does not
    /// wait on the clock any more, `drive` panics after `f` returns.
    pub fn drive<T>(&self, step: Duration, limit: Duration, f: impl FnOnce() -> T) -> T {
        assert!(!step.is_zero(), "ManualClock::drive: the step is zero");
        let done = AtomicBool::new(false);
        let start = self.lock().now;
        let caller = self.start_loop("the closure of drive");
        let (out, failure) = std::thread::scope(|scope| {
            let pump = scope.spawn(|| self.pump(step, limit, start, &done));
            let out = {
                let _end = DriveEnd { clock: self, done: &done, caller };
                f()
            };
            (out, pump.join().unwrap_or_else(|_| Some("the pump of drive panicked".to_string())))
        });
        if let Some(msg) = failure {
            panic!("{msg}");
        }
        out
    }

    /// The pump of `drive`: it returns the failure, if there is one.
    fn pump(&self, step: Duration, limit: Duration, start: Duration, done: &AtomicBool) -> Option<String> {
        let run = catch_unwind(AssertUnwindSafe(|| loop {
            // Let the closure block or return before the clock moves.
            drop(self.settle(self.lock()));
            if done.load(Ordering::SeqCst) {
                return None;
            }
            let now = self.lock().now;
            if now.saturating_sub(start) >= limit {
                return Some(format!(
                    "ManualClock::drive: the closure still waits after the limit of {limit:?} of virtual time (now {now:?})"
                ));
            }
            self.advance(step);
        }));
        let failure = run.unwrap_or_else(|e| Some(panic_text(e.as_ref())));
        if let Some(msg) = &failure {
            self.lock().failed = Some(msg.clone());
            self.due.notify_all();
        }
        failure
    }

    /// `advance(step)` on the calling thread until `cond()` is true; it
    /// returns the virtual time used. `cond` is checked before the first step
    /// and after each step (and its settle). It panics when `limit` of virtual
    /// time has passed and `cond` is still false. It is for a result of
    /// another thread: a loop whose pass can itself sleep on the clock counts
    /// as settled while it sleeps inside its pass, so one `advance` can return
    /// before the pass has ended; the condition is the end of the pass.
    pub fn advance_until(&self, step: Duration, limit: Duration, mut cond: impl FnMut() -> bool) -> Duration {
        assert!(!step.is_zero(), "ManualClock::advance_until: the step is zero");
        let start = self.lock().now;
        loop {
            let used = self.lock().now.saturating_sub(start);
            if cond() {
                return used;
            }
            if used >= limit {
                panic!("ManualClock::advance_until: the condition is still false after {used:?} of virtual time (limit {limit:?})");
            }
            self.advance(step.min(limit - used));
        }
    }

    /// Track the calling thread as a loop in the running state. A thread
    /// that has a track already (the closure of `drive` that waits in a
    /// tracked wait) gets an inner track: the end of the inner track gives
    /// the outer record back, as it was when the inner track started.
    fn start_loop(&self, name: &str) -> ManualLoop {
        let clock = self.me.upgrade().expect("a ManualClock is always in an Arc");
        let id = std::thread::current().id();
        let mut st = self.lock();
        st.serial += 1;
        let serial = st.serial;
        let rec = LoopRec { serial, name: format!("{name} (thread {})", thread_name()), phase: Phase::Running, wake: None };
        if let Some(outer) = st.loops.insert(id, rec) {
            st.hidden.entry(id).or_default().push(outer);
        }
        drop(st);
        self.changed.notify_all();
        ManualLoop { clock, id, serial, ended: AtomicBool::new(false) }
    }
}

/// The end of a `drive`: it stops the pump and ends the track of the caller,
/// also when the closure panics.
struct DriveEnd<'a> {
    clock: &'a ManualClock,
    done: &'a AtomicBool,
    caller: ManualLoop,
}

impl Drop for DriveEnd<'_> {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        // The pump may wait for the caller to settle: end its track first.
        self.caller.end();
        self.clock.lock().failed = None;
    }
}

/// The track of one thread: see [`Clock::track`]. Tracks of one thread
/// nest: the record of the innermost live track is the record of the
/// thread, and the end of a track gives the thread the record of the next
/// outer live track. A track that ends while an inner one lives (an end out
/// of order) only removes its own hidden record. A change of a hidden track
/// (from another thread) goes to its own record.
struct ManualLoop {
    clock: Arc<ManualClock>,
    id: ThreadId,
    /// The serial of the record of this track.
    serial: u64,
    /// The track has ended (`end` runs once: `drive` ends the track of its
    /// caller before the drop).
    ended: AtomicBool,
}

impl ManualLoop {
    fn end(&self) {
        if self.ended.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut st = self.clock.lock();
        if st.loops.get(&self.id).is_some_and(|l| l.serial == self.serial) {
            st.loops.remove(&self.id);
            if let Some(outer) = st.hidden.get_mut(&self.id).and_then(Vec::pop) {
                st.loops.insert(self.id, outer);
            }
            st.slices.remove(&self.id);
        } else if let Some(hidden) = st.hidden.get_mut(&self.id) {
            hidden.retain(|l| l.serial != self.serial);
        }
        if st.hidden.get(&self.id).is_some_and(Vec::is_empty) {
            st.hidden.remove(&self.id);
        }
        drop(st);
        self.clock.changed.notify_all();
    }

    /// The record of this track, live or hidden.
    fn rec<'a>(&self, st: &'a mut State) -> Option<&'a mut LoopRec> {
        let serial = self.serial;
        match st.loops.get_mut(&self.id) {
            Some(l) if l.serial == serial => Some(l),
            _ => st.hidden.get_mut(&self.id)?.iter_mut().find(|l| l.serial == serial),
        }
    }

    fn set(&self, phase: Phase) {
        let mut st = self.clock.lock();
        if let Some(l) = self.rec(&mut st) {
            l.phase = phase;
        }
        if matches!(phase, Phase::Running) {
            // The thread left its wait: a record of it is not a wait now.
            st.slices.remove(&self.id);
        }
        drop(st);
        self.clock.changed.notify_all();
    }
}

impl LoopTrack for ManualLoop {
    fn waits(&self, deadline: Option<Duration>) {
        self.set(Phase::Waiting(deadline));
    }

    fn runs(&self) {
        self.set(Phase::Running);
    }

    fn on_due(&self, wake: Wake) {
        if let Some(l) = self.rec(&mut self.clock.lock()) {
            l.wake = Some(wake);
        }
    }
}

impl Drop for ManualLoop {
    fn drop(&mut self) {
        self.end();
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        let mut st = self.check(self.lock());
        let now = st.now;
        st.seen.insert(std::thread::current().id(), now);
        now
    }

    /// Block until a test has moved the clock to `now + d`. It panics when no
    /// test does so within the sleep cap of real time; the message names the
    /// thread and the deadline.
    fn sleep(&self, d: Duration) {
        let me = std::thread::current();
        let mut st = self.check(self.lock());
        let now = st.now;
        let deadline = now.saturating_add(d);
        st.seen.insert(me.id(), now);
        if now >= deadline {
            return;
        }
        let name = thread_name();
        st.sleepers.insert(me.id(), Sleeper { name: name.clone(), deadline });
        self.changed.notify_all();
        let start = Instant::now();
        loop {
            if st.failed.is_some() || st.now >= deadline {
                break;
            }
            let left = self.sleep_cap.saturating_sub(start.elapsed());
            if left.is_zero() {
                let now = st.now;
                st.sleepers.remove(&me.id());
                drop(st);
                self.changed.notify_all();
                panic!(
                    "ManualClock::sleep: thread {name} waited {:?} of real time for the clock to reach {deadline:?} (now {now:?}); no test advanced it",
                    self.sleep_cap
                );
            }
            st = self.due.wait_timeout(st, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        st.sleepers.remove(&me.id());
        let now = st.now;
        st.seen.insert(me.id(), now);
        drop(st);
        self.changed.notify_all();
        let st = self.lock();
        drop(self.check(st));
    }

    /// At most one [`TICK`]. It also records that the calling thread waits for
    /// `left` after the time that its last `now()` read.
    fn slice(&self, left: Duration, _: InScope) -> Duration {
        let id = std::thread::current().id();
        let mut st = self.check(self.lock());
        let base = st.seen.get(&id).copied().unwrap_or(st.now);
        let w = SliceWait { name: thread_name(), deadline: base.saturating_add(left) };
        st.slices.insert(id, w);
        drop(st);
        self.changed.notify_all();
        left.min(TICK)
    }

    /// The slice record of the calling thread ends: the thread does not wait
    /// now. Also at the end of an inner scope: the outer wait reads the clock
    /// and makes a new record before it waits again.
    fn wait_ends(&self, _: InScope) {
        let removed = self.lock().slices.remove(&std::thread::current().id());
        if removed.is_some() {
            self.changed.notify_all();
        }
    }

    fn track(&self, name: &str) -> Option<Box<dyn LoopTrack>> {
        Some(Box::new(self.start_loop(name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// The real time that a test waits for an event that must happen.
    const LIMIT: Duration = Duration::from_secs(10);

    fn sleeper(clock: &Arc<ManualClock>, d: Duration, tx: mpsc::Sender<Duration>) {
        // The thread is in `sleep` when the count of sleepers has grown. Count
        // before the spawn: the thread can be in `sleep` before this thread
        // runs again.
        let want = clock.sleepers() + 1;
        let c = Arc::clone(clock);
        std::thread::spawn(move || {
            c.sleep(d);
            tx.send(c.now()).unwrap();
        });
        let start = Instant::now();
        while clock.sleepers() < want {
            assert!(start.elapsed() < LIMIT, "the sleeper did not start");
            std::thread::yield_now();
        }
    }

    #[test]
    fn now_starts_at_zero_and_moves_by_advance() {
        let c = ManualClock::new();
        assert_eq!(c.now(), Duration::ZERO);
        c.advance(Duration::from_millis(250));
        assert_eq!(c.now(), Duration::from_millis(250));
        c.advance(Duration::from_millis(750));
        assert_eq!(c.now(), Duration::from_secs(1));
    }

    #[test]
    fn a_sleeper_wakes_at_its_deadline_and_not_before() {
        let c = ManualClock::new();
        let (tx, rx) = mpsc::channel();
        sleeper(&c, Duration::from_secs(1), tx);
        c.advance(Duration::from_millis(999));
        assert!(rx.try_recv().is_err(), "woke 1 ms early");
        assert_eq!(c.sleepers(), 1);
        c.advance(Duration::from_millis(1));
        let at = rx.recv_timeout(LIMIT).expect("the sleeper did not wake");
        assert_eq!(at, Duration::from_secs(1));
        assert_eq!(c.sleepers(), 0);
    }

    /// `stops` counts one stop for each deadline on the way of an `advance`
    /// and one for its target; an advance of zero makes no stop.
    #[test]
    fn stops_counts_each_deadline_on_the_way_and_the_target() {
        let c = ManualClock::new();
        c.advance(Duration::ZERO);
        assert_eq!(c.stops(), 0, "an advance of zero makes no stop");
        c.advance(Duration::from_secs(1));
        assert_eq!(c.stops(), 1, "no deadline: one stop at the target");
        let (tx, rx) = mpsc::channel();
        sleeper(&c, Duration::from_secs(3), tx.clone());
        sleeper(&c, Duration::from_secs(1), tx);
        c.advance(Duration::from_secs(5));
        rx.recv_timeout(LIMIT).expect("the first sleeper did not wake");
        rx.recv_timeout(LIMIT).expect("the second sleeper did not wake");
        assert_eq!(c.stops(), 4, "stops at 2 s and 4 s (the two deadlines) and at 6 s (the target)");
    }

    #[test]
    fn sleepers_wake_in_the_order_of_their_deadlines() {
        let c = ManualClock::new();
        let (tx, rx) = mpsc::channel();
        sleeper(&c, Duration::from_secs(2), tx.clone());
        sleeper(&c, Duration::from_secs(1), tx);
        assert_eq!(c.next_deadline(), Some(Duration::from_secs(1)));
        c.advance(Duration::from_secs(1));
        assert_eq!(rx.recv_timeout(LIMIT).unwrap(), Duration::from_secs(1));
        assert!(rx.try_recv().is_err(), "the later sleeper woke with the earlier");
        c.advance(Duration::from_secs(1));
        assert_eq!(rx.recv_timeout(LIMIT).unwrap(), Duration::from_secs(2));
    }

    #[test]
    fn one_big_advance_wakes_all_sleepers_each_at_its_own_time() {
        let c = ManualClock::new();
        let (tx, rx) = mpsc::channel();
        sleeper(&c, Duration::from_secs(3), tx.clone());
        sleeper(&c, Duration::from_secs(1), tx);
        c.advance(Duration::from_secs(5));
        rx.recv_timeout(LIMIT).expect("the first sleeper did not wake");
        rx.recv_timeout(LIMIT).expect("the second sleeper did not wake");
        assert_eq!(c.now(), Duration::from_secs(5));
        assert_eq!(c.sleepers(), 0);
    }

    #[test]
    fn a_slice_is_at_most_one_tick() {
        let c = ManualClock::new();
        let scope = crate::SliceScope::new(c.as_ref());
        assert_eq!(scope.slice(Duration::from_millis(10)), TICK);
        assert_eq!(scope.slice(Duration::from_millis(1)), Duration::from_millis(1));
    }

    #[test]
    fn a_slice_wait_shows_its_deadline_after_the_time_that_the_thread_read() {
        let c = ManualClock::new();
        c.advance(Duration::from_millis(100));
        assert_eq!(c.next_deadline(), None);
        let at = c.now();
        let scope = crate::SliceScope::new(c.as_ref());
        scope.slice(Duration::from_millis(300));
        assert_eq!(c.next_deadline(), Some(at + Duration::from_millis(300)));
        // The thread that waits is this thread: move the time with no settle.
        c.lock().now = at + Duration::from_millis(300);
        assert_eq!(c.next_deadline(), None, "a deadline that has passed is not next");
        drop(scope);
    }

    /// #429, #431: a thread that the OS runs late holds the clock at the
    /// deadline of its slice wait until it reads the deadline or its scope
    /// ends. Nothing ends the record by real time, so this test has no real
    /// wait: the thread "is late" for as long as it does not read the clock.
    #[test]
    fn a_slice_wait_holds_the_clock_while_its_thread_is_late() {
        let c = ManualClock::new();
        let scope = crate::SliceScope::new(c.as_ref());
        let now = c.now();
        let deadline = now + Duration::from_secs(1);
        scope.slice(deadline - now);
        assert_eq!(c.next_deadline(), Some(deadline), "a late thread still waits");
        let mut st = c.lock();
        assert_eq!(st.next_stop(Duration::from_secs(2)), deadline, "advance stops at the deadline");
        st.now = deadline;
        assert_eq!(st.unsettled().len(), 1, "advance waits until the thread has read its deadline");
        drop(st);
        assert_eq!(c.now(), deadline);
        assert!(c.lock().unsettled().is_empty(), "the thread read its deadline");
        drop(scope);
    }

    /// A wait that ends by its condition, before its deadline, does not hold
    /// the clock. Also the end of an inner scope ends the wait: the outer
    /// wait makes a new record before it waits again.
    #[test]
    fn the_end_of_a_slice_scope_ends_its_wait() {
        let c = ManualClock::new();
        let deadline = c.now() + Duration::from_secs(1);
        let outer = crate::SliceScope::new(c.as_ref());
        for scope in [crate::SliceScope::new(c.as_ref()), outer] {
            scope.slice(Duration::from_secs(1));
            assert_eq!(c.next_deadline(), Some(deadline));
            drop(scope);
            assert_eq!(c.next_deadline(), None, "the wait ended: no deadline stays");
        }
        c.lock().now = deadline;
        assert!(c.lock().unsettled().is_empty(), "the wait ended: nothing holds the clock");
    }

    /// A loop that waits on a condvar of its own gets its wake when the
    /// clock passes its deadline (#490). The loop waits with no slice and no
    /// timeout of its own, so only the wake ends the wait: without it the
    /// advance would panic at the settle cap.
    #[test]
    fn an_advance_wakes_a_loop_whose_deadline_passed() {
        let c = ManualClock::new();
        let pair = Arc::new((Mutex::new(false), Condvar::new()));
        let (tx, rx) = mpsc::channel();
        let (c2, pair2) = (Arc::clone(&c), Arc::clone(&pair));
        let h = std::thread::spawn(move || {
            let track = c2.track("waker").unwrap();
            let wake_pair = Arc::clone(&pair2);
            track.on_due(Arc::new(move || {
                let (m, cv) = &*wake_pair;
                *m.lock().unwrap() = true;
                cv.notify_all();
            }));
            let deadline = c2.now() + Duration::from_secs(1);
            let (m, cv) = &*pair2;
            let mut woken = m.lock().unwrap();
            track.waits(Some(deadline));
            tx.send(()).unwrap();
            while !*woken {
                woken = cv.wait(woken).unwrap();
            }
            track.runs();
            c2.now()
        });
        rx.recv_timeout(LIMIT).expect("the loop did not start its wait");
        c.advance(Duration::from_secs(1));
        assert_eq!(h.join().unwrap(), Duration::from_secs(1));
    }

    /// A second track on a thread (a tracked wait inside the closure of
    /// `drive`) is an inner track: while it lives its deadline is the one of
    /// the thread, and its end gives the outer record back. The end of the
    /// outer track then removes the thread. Before, the end of the inner
    /// track removed the outer record too, and the clock no longer waited
    /// for the outer loop.
    #[test]
    fn an_inner_track_gives_the_outer_record_back() {
        let c = ManualClock::new();
        let outer = c.track("outer").unwrap();
        outer.waits(Some(Duration::from_secs(10)));
        assert_eq!(c.next_deadline(), Some(Duration::from_secs(10)));
        let inner = c.track("inner").unwrap();
        inner.waits(Some(Duration::from_secs(5)));
        assert_eq!(c.next_deadline(), Some(Duration::from_secs(5)), "the inner track is the record of the thread");
        drop(inner);
        assert_eq!(c.next_deadline(), Some(Duration::from_secs(10)), "the outer record is back");
        drop(outer);
        assert_eq!(c.next_deadline(), None, "the end of the outer track removes the thread");
    }

    /// Two tracks of one thread that end out of order: the outer ends first
    /// and only removes its hidden record; the end of the inner track then
    /// leaves no record (no loop that the clock waits for forever).
    #[test]
    fn tracks_that_end_out_of_order_leave_no_record() {
        let c = ManualClock::new();
        let outer = c.track("outer").unwrap();
        outer.waits(Some(Duration::from_secs(10)));
        let inner = c.track("inner").unwrap();
        inner.waits(Some(Duration::from_secs(5)));
        drop(outer);
        assert_eq!(c.next_deadline(), Some(Duration::from_secs(5)), "the inner track is still the record of the thread");
        drop(inner);
        assert_eq!(c.next_deadline(), None, "no record is left");
        c.advance(Duration::from_secs(20));
        assert_eq!(c.now(), Duration::from_secs(20), "the clock does not wait for a removed loop");
    }

    /// A change of a hidden outer track (from another thread, as a kick of
    /// the flusher) goes to its own record, not to the inner one.
    #[test]
    fn a_change_of_a_hidden_track_goes_to_its_own_record() {
        let c = ManualClock::new();
        let outer = c.track("outer").unwrap();
        outer.waits(Some(Duration::from_secs(10)));
        let inner = c.track("inner").unwrap();
        inner.waits(Some(Duration::from_secs(5)));
        outer.waits(Some(Duration::from_secs(30)));
        assert_eq!(c.next_deadline(), Some(Duration::from_secs(5)), "the inner record did not change");
        drop(inner);
        assert_eq!(c.next_deadline(), Some(Duration::from_secs(30)), "the outer record has its change");
    }

    /// `describe` names the time, what holds the clock, each loop with what
    /// it does, and each sleep and slice wait; it does not record a time for
    /// the calling thread (a hang guard reads it from its own thread).
    #[test]
    fn describe_names_what_holds_the_clock() {
        let c = ManualClock::new();
        assert_eq!(c.describe(), "clock at 0ns; not settled: []; loops: []; sleeps: []; slice waits: []");
        assert!(c.lock().seen.is_empty(), "describe records no time for its thread");
        let pass = c.track("the pass").unwrap();
        let line = c.describe();
        assert!(line.contains("not settled: [loop the pass (thread ") && line.contains("has not finished its pass]"), "{line}");
        assert!(line.contains("runs its pass"), "{line}");
        pass.waits(Some(Duration::from_secs(2)));
        let line = c.describe();
        assert!(line.contains("not settled: []") && line.contains("waits for 2s"), "{line}");
        drop(pass);
        let scope = crate::SliceScope::new(c.as_ref());
        scope.slice(Duration::from_secs(1));
        let line = c.describe();
        assert!(line.contains("slice waits: [") && line.contains("until 1s]"), "{line}");
        drop(scope);
        let (tx, rx) = mpsc::channel();
        sleeper(&c, Duration::from_secs(3), tx);
        let line = c.describe();
        assert!(line.contains("sleeps: [") && line.contains("until 3s]"), "{line}");
        c.advance(Duration::from_secs(3));
        rx.recv_timeout(LIMIT).expect("the sleeper did not wake");
    }

    #[test]
    fn a_sleep_that_nobody_advances_panics_and_names_the_thread() {
        let c = ManualClock::with_caps(Duration::from_millis(50), SETTLE_CAP);
        let c2 = Arc::clone(&c);
        let h = std::thread::Builder::new()
            .name("lonely".into())
            .spawn(move || c2.sleep(Duration::from_secs(1)))
            .unwrap();
        let err = h.join().expect_err("the sleep must panic");
        let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(msg.contains("lonely") && msg.contains("1s"), "message: {msg}");
        assert_eq!(c.sleepers(), 0);
    }
}
