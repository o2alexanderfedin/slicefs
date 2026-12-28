//! One no-progress rule for every wait of the store (STALL-01).
//!
//! A wait is "stalled" when a progress count has not changed for `limit`.
//! This is the rule of `pool::Watch` in `slicefs`, which is not changed. The
//! type is pure: it has no lock, it does not read a clock and it does not
//! sleep. The caller gives it the count and the time, from the injected
//! [`crate::Clock`]. A wait loop calls [`Stall::check`] before each sleep.
//!
//! [`StopFlag`] is the second part: a stop ends a wait at once, with no
//! advance of the clock (STALL-04).
//!
//! [`HandBack`] is the third part: the time after which a put that waits for
//! a free upload slot gives the busy result to a caller that has a park. It
//! is a scope of the calling thread: it holds no lock and reads no clock.

use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The most looks of [`progress_at`] while the count moves at each look.
const SNAPSHOT_LOOKS: usize = 16;

/// The progress key of a wait (`progress`: a count, or a tuple of counts) and
/// the time of `clock` as one snapshot: the key did not change while the time
/// was read (it is read before and after the time, and again while it
/// moved). A wait that reads the key and then the clock in two plain reads
/// can pair an old key with a later time: a test clock, or a slow thread, can
/// move between the two reads. The wait then misses a change that came
/// before that time. At its deadline it gives a false stall; else it sees the
/// change only at its next turn, and its stall ends one turn later than the
/// limit (#853). A key that moves at each of `SNAPSHOT_LOOKS` looks is
/// progress: then the newest key goes with the time, which can only start
/// the time of a stall again.
pub fn progress_at<K: PartialEq>(progress: impl Fn() -> K, clock: &dyn crate::Clock) -> (K, Duration) {
    let mut before = progress();
    let mut now = clock.now();
    for _ in 0..SNAPSHOT_LOOKS {
        let after = progress();
        if after == before {
            return (before, now);
        }
        before = after;
        now = clock.now();
    }
    (progress(), now)
}

/// The state of one wait. `seen` is the last count; `since` is the time at
/// which the count last changed.
#[derive(Clone, Copy, Debug)]
pub struct Stall {
    seen: u64,
    since: Duration,
    limit: Duration,
}

/// What [`Stall::check`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StallVerdict {
    /// Keep waiting.
    Wait,
    /// The count did not change for the whole limit: stop waiting.
    Stalled,
    /// The stop flag is set: stop waiting now.
    Stopped,
}

impl Stall {
    /// A wait that starts at `now` with the count `progress`.
    pub fn new(progress: u64, now: Duration, limit: Duration) -> Stall {
        Stall { seen: progress, since: now, limit }
    }

    /// True when the count did not change for `limit`. A change of the count
    /// (any change, not only an increase) starts the time again at `now`.
    pub fn observe(&mut self, progress: u64, now: Duration) -> bool {
        if progress != self.seen {
            self.seen = progress;
            self.since = now;
        }
        now.saturating_sub(self.since) >= self.limit
    }

    /// The time to the stall, if the count does not change from `now`.
    pub fn left(&self, now: Duration) -> Duration {
        self.limit.saturating_sub(now.saturating_sub(self.since))
    }

    /// The one call of a wait. The stop flag wins over the time: when it is
    /// set, the answer is `Stopped` and the count is not read.
    pub fn check(&mut self, progress: u64, now: Duration, stop: &StopFlag) -> StallVerdict {
        if stop.is_set() {
            return StallVerdict::Stopped;
        }
        if self.observe(progress, now) { StallVerdict::Stalled } else { StallVerdict::Wait }
    }
}

/// The stop flag of a store: two levels behind one handle.
///
/// - The process part is set at the first stop signal. It is shared by every
///   store that one `App` opens.
/// - The own part is set when one mount ends. It is shared only by the clones
///   of one handle. A stop of one mount must not end the waits of another
///   mount of the same store process.
///
/// Set it on the signal-stop thread, never in the C signal handler. There is
/// no global: the composition root gives the process part.
#[derive(Clone, Debug, Default)]
pub struct StopFlag {
    process: Arc<AtomicBool>,
    own: Arc<AtomicBool>,
}

impl StopFlag {
    /// True when the process part or the own part is set.
    pub fn is_set(&self) -> bool {
        self.process.load(Ordering::Acquire) || self.own.load(Ordering::Acquire)
    }

    /// The first stop signal: every store that shares the process part stops.
    pub fn stop_process(&self) {
        self.process.store(true, Ordering::Release);
    }

    /// The end of one mount: only the handles that share this own part stop.
    pub fn stop_own(&self) {
        self.own.store(true, Ordering::Release);
    }

    /// A handle with the same process part and a new own part.
    pub fn for_store(&self) -> StopFlag {
        StopFlag { process: Arc::clone(&self.process), own: Arc::new(AtomicBool::new(false)) }
    }
}

thread_local! {
    /// The hand-back of the calling thread (see [`HandBack`]).
    static HAND_BACK: Cell<Option<Duration>> = const { Cell::new(None) };
}

/// The hand-back of a put that waits for a free upload slot: after this
/// time, counted from the first wait turn of the put, the put gives the busy
/// result, and the caller parks the request.
///
/// - Only a caller that has a park sets it: a write, a flush or an fsync of
///   a mount, through `retry_or_park` of `slicefs`.
/// - A thread with no scope has no hand-back. It waits by the rule of the
///   engine.
/// - The value comes from the caller (DI). It is not a setting of the store.
///
/// The scope is RAII: its drop gives back the value before it, also at a
/// panic. Scopes nest. A scope stays on its thread.
#[doc(hidden)]
#[must_use = "the drop of the scope ends the hand-back"]
pub struct HandBack {
    /// The value of the thread before this scope.
    before: Option<Duration>,
    /// The value is a value of the thread: the scope stays on its thread.
    _thread: PhantomData<*const ()>,
}

impl HandBack {
    /// Start a scope with the hand-back `d` on the calling thread (`None`:
    /// no hand-back in the scope).
    pub fn enter(d: Option<Duration>) -> HandBack {
        HandBack { before: HAND_BACK.with(|c| c.replace(d)), _thread: PhantomData }
    }

    /// The hand-back of the calling thread now.
    pub fn current() -> Option<Duration> {
        HAND_BACK.with(Cell::get)
    }
}

impl Drop for HandBack {
    fn drop(&mut self) {
        HAND_BACK.with(|c| c.set(self.before));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clock, ManualClock};

    const LIMIT: Duration = Duration::from_secs(60);
    const NS: Duration = Duration::from_nanos(1);

    /// A clock that moves `step` and adds 1 to `count` at each of its first
    /// `bumps` reads: the count changes between a read of the count and the
    /// read of the time.
    struct Moving {
        clock: Arc<ManualClock>,
        count: Arc<std::sync::atomic::AtomicU64>,
        bumps: std::sync::atomic::AtomicU64,
    }

    impl Clock for Moving {
        fn now(&self) -> Duration {
            if self.bumps.load(Ordering::SeqCst) > 0 {
                self.bumps.fetch_sub(1, Ordering::SeqCst);
                self.count.fetch_add(1, Ordering::SeqCst);
            }
            self.clock.now()
        }
        fn sleep(&self, d: Duration) {
            self.clock.sleep(d);
        }
    }

    /// #853: `progress_at` gives a count that did not change while the time
    /// was read. A change between the first read of the count and the read
    /// of the clock is in the count that it gives. A count that moves at
    /// each look ends the looks after `SNAPSHOT_LOOKS` with the newest count.
    #[test]
    fn progress_at_gives_the_count_at_the_time_that_it_read() {
        let count = Arc::new(std::sync::atomic::AtomicU64::new(7));
        let clock = Moving { clock: ManualClock::new(), count: Arc::clone(&count), bumps: std::sync::atomic::AtomicU64::new(1) };
        let read = || count.load(Ordering::SeqCst);
        assert_eq!(progress_at(read, &clock).0, 8, "the change between the reads is in the count");
        assert_eq!(progress_at(read, &clock).0, 8, "no change: the same count");
        clock.bumps.store(u64::MAX, Ordering::SeqCst);
        let (got, _) = progress_at(read, &clock);
        assert_eq!(got, count.load(Ordering::SeqCst), "a count that moves at each look: the newest count");
        assert_eq!(got, 8 + SNAPSHOT_LOOKS as u64 + 1, "the looks end after SNAPSHOT_LOOKS");
    }

    #[test]
    fn no_progress_is_seen_at_exactly_the_limit_and_not_before() {
        let clock = ManualClock::new();
        let mut stall = Stall::new(7, clock.now(), LIMIT);
        clock.advance(LIMIT - NS);
        assert!(!stall.observe(7, clock.now()));
        clock.advance(NS);
        assert!(stall.observe(7, clock.now()));
        assert_eq!(stall.left(clock.now()), Duration::ZERO);
    }

    #[test]
    fn a_change_of_the_count_starts_the_time_again() {
        let clock = ManualClock::new();
        let mut stall = Stall::new(7, clock.now(), LIMIT);
        clock.advance(LIMIT);
        assert!(!stall.observe(8, clock.now()));
        assert_eq!(stall.left(clock.now()), LIMIT);
        clock.advance(LIMIT - NS);
        assert!(!stall.observe(8, clock.now()));
        clock.advance(NS);
        assert!(stall.observe(8, clock.now()));
        // A smaller count is also a change: the rule is `!=`, as in `pool::Watch`.
        assert!(!stall.observe(5, clock.now()));
        assert_eq!(stall.left(clock.now()), LIMIT);
    }

    #[test]
    fn left_is_the_time_to_the_limit() {
        let clock = ManualClock::new();
        let stall = Stall::new(1, clock.now(), LIMIT);
        clock.advance(Duration::from_secs(20));
        assert_eq!(stall.left(clock.now()), Duration::from_secs(40));
        clock.advance(Duration::from_secs(100));
        assert_eq!(stall.left(clock.now()), Duration::ZERO);
    }

    /// A small wait loop: `check` before each sleep.
    fn wait_on(clock: &ManualClock, stall: &mut Stall, stop: &StopFlag) -> StallVerdict {
        loop {
            match stall.check(0, clock.now(), stop) {
                StallVerdict::Wait => clock.sleep(stall.left(clock.now())),
                other => return other,
            }
        }
    }

    #[test]
    fn the_stop_flag_ends_a_wait_at_once_with_no_clock_advance() {
        let clock = ManualClock::new();
        let mut stall = Stall::new(0, clock.now(), LIMIT);
        let process = StopFlag::default();
        process.stop_process();
        assert_eq!(stall.check(0, clock.now(), &process), StallVerdict::Stopped);
        let own = StopFlag::default();
        own.stop_own();
        assert_eq!(stall.check(0, clock.now(), &own), StallVerdict::Stopped);
        // The flag wins over the time.
        clock.advance(LIMIT * 2);
        assert_eq!(stall.check(0, clock.now(), &process), StallVerdict::Stopped);
        // The loop returns with no sleep.
        let mut stall = Stall::new(0, clock.now(), LIMIT);
        let before = clock.now();
        assert_eq!(wait_on(&clock, &mut stall, &process), StallVerdict::Stopped);
        assert_eq!(clock.now(), before);
        assert_eq!(clock.next_deadline(), None);
        // With no flag and no progress the loop ends at the limit.
        let start = clock.now();
        let mut stall = Stall::new(0, start, LIMIT);
        let none = StopFlag::default();
        let verdict = clock.drive(Duration::from_secs(1), Duration::from_secs(120), || wait_on(&clock, &mut stall, &none));
        assert_eq!(verdict, StallVerdict::Stalled);
        assert_eq!(clock.now() - start, LIMIT);
    }

    #[test]
    fn a_stop_of_one_store_leaves_the_others_and_the_process_stop_reaches_all() {
        let p = StopFlag::default();
        let (a, b) = (p.for_store(), p.for_store());
        a.stop_own();
        assert!(a.is_set());
        assert!(!b.is_set());
        assert!(!p.is_set());
        assert!(a.clone().is_set());
        p.stop_process();
        assert!(b.is_set());
        assert!(!StopFlag::default().is_set());
    }

    const FIVE: Duration = Duration::from_secs(5);

    #[test]
    fn hand_back_is_none_with_no_scope() {
        // A new thread: no scope of another test can reach it.
        let got = std::thread::spawn(HandBack::current).join().unwrap();
        assert_eq!(got, None);
        assert_eq!(HandBack::current(), None);
    }

    #[test]
    fn hand_back_scopes_nest_and_restore_the_value_before_them() {
        {
            let _outer = HandBack::enter(Some(FIVE));
            assert_eq!(HandBack::current(), Some(FIVE));
            {
                let _none = HandBack::enter(None);
                assert_eq!(HandBack::current(), None);
                {
                    let _inner = HandBack::enter(Some(Duration::from_secs(1)));
                    assert_eq!(HandBack::current(), Some(Duration::from_secs(1)));
                }
                assert_eq!(HandBack::current(), None);
            }
            assert_eq!(HandBack::current(), Some(FIVE));
        }
        assert_eq!(HandBack::current(), None);
    }

    #[test]
    fn hand_back_restores_its_value_at_a_panic() {
        let _outer = HandBack::enter(Some(FIVE));
        let r = std::panic::catch_unwind(|| {
            let _inner = HandBack::enter(Some(Duration::from_secs(1)));
            panic!("a panic inside the scope");
        });
        assert!(r.is_err());
        assert_eq!(HandBack::current(), Some(FIVE));
    }

    #[test]
    fn hand_back_is_per_thread() {
        let _scope = HandBack::enter(Some(FIVE));
        let other = std::thread::spawn(HandBack::current).join().unwrap();
        assert_eq!(other, None, "a scope of one thread is seen on another");
        assert_eq!(HandBack::current(), Some(FIVE));
    }
}
