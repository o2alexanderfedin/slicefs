//! A clock that only a test moves.
//!
//! [`ManualClock::now`] is the virtual time. It starts at zero and goes up
//! only when a test calls [`ManualClock::advance`]. A thread that calls
//! [`ManualClock::sleep`] blocks until a test has moved the clock to its
//! deadline. No call moves the clock by itself: a test that does not advance
//! the clock does not see time pass.
//!
//! A real-time cap ends every wait that nobody ends: a sleep that no test
//! advances panics after `sleep_cap`, so a mistake fails a test and does not
//! hang CI.
//!
//! It uses std locks and no feature gate, so a program that embeds SliceFS
//! can use it in its own tests.

use crate::store::{Clock, TICK};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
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
/// [`Clock::slice`]). The record is live while its thread calls `slice` again:
/// a thread that left its wait stops calling.
struct SliceWait {
    deadline: Duration,
    /// The real time of the last call of `slice`.
    at: Instant,
}

impl SliceWait {
    fn live(&self) -> bool {
        self.at.elapsed() < TICK * 2
    }
}

#[derive(Default)]
struct State {
    now: Duration,
    sleepers: HashMap<ThreadId, Sleeper>,
    slices: HashMap<ThreadId, SliceWait>,
    /// For each thread, the virtual time that its last `now()` returned.
    seen: HashMap<ThreadId, Duration>,
}

/// A clock that a test moves. See the module doc.
pub struct ManualClock {
    state: Mutex<State>,
    /// Wakes the sleepers, after the clock moved.
    due: Condvar,
    /// Wakes the thread in [`ManualClock::advance`], after a sleeper left.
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
        Arc::new(Self {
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

    /// The number of threads that are in `sleep` now.
    pub fn sleepers(&self) -> usize {
        self.lock().sleepers.len()
    }

    /// The least deadline after `now` of a thread that is in `sleep`, or of a
    /// thread that waits in slices, if there is one.
    pub fn next_deadline(&self) -> Option<Duration> {
        let st = self.lock();
        st.sleepers
            .values()
            .map(|s| s.deadline)
            .chain(st.slices.values().filter(|w| w.live()).map(|w| w.deadline))
            .filter(|dl| *dl > st.now)
            .min()
    }

    /// Move the clock by `d`. It stops at the deadline of each sleeper on its
    /// way, wakes the sleepers that are due, and waits (in real time, at most
    /// the settle cap) until they have left `sleep`, before it goes on. So the
    /// sleepers wake in the order of their deadlines.
    pub fn advance(&self, d: Duration) {
        let _driver = self.driver.lock().unwrap_or_else(PoisonError::into_inner);
        let target = self.lock().now.saturating_add(d);
        loop {
            let mut st = self.lock();
            let next = st
                .sleepers
                .values()
                .map(|s| s.deadline)
                .filter(|dl| *dl > st.now && *dl <= target)
                .min()
                .unwrap_or(target);
            if next > st.now {
                st.now = next;
            }
            self.due.notify_all();
            st = self.settle(st);
            if st.now >= target {
                return;
            }
        }
    }

    /// Stub: moves the clock by `total` in one step.
    pub fn run_for(&self, total: Duration, _step: Duration) {
        self.advance(total);
    }

    /// Stub.
    pub fn drive<T>(&self, _step: Duration, _limit: Duration, _f: impl FnOnce() -> T) -> T {
        unimplemented!("stub")
    }

    /// Stub.
    pub fn advance_until(&self, _step: Duration, _limit: Duration, _cond: impl FnMut() -> bool) -> Duration {
        unimplemented!("stub")
    }

    /// Wait (real time, bounded) until no sleeper is due.
    fn settle<'a>(&'a self, mut st: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        let start = Instant::now();
        loop {
            let now = st.now;
            if st.sleepers.values().all(|s| s.deadline > now) {
                return st;
            }
            let left = self.settle_cap.saturating_sub(start.elapsed());
            if left.is_zero() {
                let who: Vec<String> = st
                    .sleepers
                    .values()
                    .filter(|s| s.deadline <= now)
                    .map(|s| format!("{} (sleeps until {:?})", s.name, s.deadline))
                    .collect();
                drop(st);
                panic!(
                    "ManualClock::advance: after {:?} of real time these threads did not leave their sleep at {:?}: {}",
                    self.settle_cap,
                    now,
                    who.join(", ")
                );
            }
            st = self.changed.wait_timeout(st, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        let mut st = self.lock();
        let now = st.now;
        st.seen.insert(std::thread::current().id(), now);
        now
    }

    /// Block until a test has moved the clock to `now + d`. It panics when no
    /// test does so within the sleep cap of real time; the message names the
    /// thread and the deadline.
    fn sleep(&self, d: Duration) {
        let me = std::thread::current();
        let mut st = self.lock();
        let deadline = st.now.saturating_add(d);
        let now = st.now;
        st.seen.insert(me.id(), now);
        if now >= deadline {
            return;
        }
        let name = me.name().unwrap_or("unnamed thread").to_string();
        st.sleepers.insert(me.id(), Sleeper { name: name.clone(), deadline });
        self.changed.notify_all();
        let start = Instant::now();
        loop {
            if st.now >= deadline {
                break;
            }
            let left = self.sleep_cap.saturating_sub(start.elapsed());
            if left.is_zero() {
                let now = st.now;
                st.sleepers.remove(&me.id());
                self.changed.notify_all();
                drop(st);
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
        self.changed.notify_all();
    }

    /// At most one [`TICK`]. It also records that the calling thread waits for
    /// `left` after the time that its last `now()` read.
    fn slice(&self, left: Duration) -> Duration {
        let id = std::thread::current().id();
        let mut st = self.lock();
        let base = st.seen.get(&id).copied().unwrap_or(st.now);
        st.slices.insert(id, SliceWait { deadline: base.saturating_add(left), at: Instant::now() });
        self.changed.notify_all();
        left.min(TICK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// The real time that a test waits for an event that must happen.
    const LIMIT: Duration = Duration::from_secs(10);

    fn sleeper(clock: &Arc<ManualClock>, d: Duration, tx: mpsc::Sender<Duration>) {
        let c = Arc::clone(clock);
        std::thread::spawn(move || {
            c.sleep(d);
            tx.send(c.now()).unwrap();
        });
        // The thread is in `sleep` when the count of sleepers has grown.
        let want = clock.sleepers() + 1;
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
        assert_eq!(c.slice(Duration::from_millis(10)), TICK);
        assert_eq!(c.slice(Duration::from_millis(1)), Duration::from_millis(1));
    }

    #[test]
    fn a_slice_wait_shows_its_deadline_after_the_time_that_the_thread_read() {
        let c = ManualClock::new();
        c.advance(Duration::from_millis(100));
        assert_eq!(c.next_deadline(), None);
        let at = c.now();
        c.slice(Duration::from_millis(300));
        assert_eq!(c.next_deadline(), Some(at + Duration::from_millis(300)));
        c.advance(Duration::from_millis(300));
        assert_eq!(c.next_deadline(), None, "a deadline that has passed is not next");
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
