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
//! a free upload slot gives the busy result to a caller that tries again by
//! itself: a park, or the final commit retry of an unmount after a stop. It
//! is a scope of the calling thread: it holds no lock and reads no clock.

use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, PoisonError};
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
    /// The wait started in the state of an earlier give-up (see
    /// [`Stall::given_up`]): it is stalled until the count changes.
    over: bool,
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
        Stall { seen: progress, since: now, limit, over: false }
    }

    /// A wait that starts at `now` with the count `progress` in the state of
    /// an earlier give-up of the same count (see [`crate::Store::note_give_up`]): the store
    /// made no progress for a whole limit before this wait, and none since.
    /// It is stalled at once. A change of the count ends that state, and
    /// the wait then has the whole `limit` from the change.
    pub fn given_up(progress: u64, now: Duration, limit: Duration) -> Stall {
        Stall { over: true, ..Stall::new(progress, now, limit) }
    }

    /// True when the count did not change for `limit` (or, for a wait of
    /// [`Stall::given_up`], did not change at all). A change of the count
    /// (any change, not only an increase) starts the time again at `now`.
    pub fn observe(&mut self, progress: u64, now: Duration) -> bool {
        if progress != self.seen {
            self.seen = progress;
            self.since = now;
            self.over = false;
        }
        self.over || now.saturating_sub(self.since) >= self.limit
    }

    /// The time to the stall, if the count does not change from `now`.
    pub fn left(&self, now: Duration) -> Duration {
        if self.over {
            return Duration::ZERO;
        }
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

/// The give-up mark of a store (plan 71-18): the progress count at which a
/// wait on the store gave up busy at its stall limit.
///
/// The rule: when a wait gives up because the store made no progress for
/// the whole stall limit, the store is in a "no progress since then" state.
/// A later wait on the same store (the same progress count) that starts in
/// that state ends busy at once: a second stall limit with no progress could
/// only wait. The first change of the count (an upload end) ends the state,
/// and the next wait has the whole stall limit again. A wait that started
/// before the give-up keeps its own stall from its own start.
///
/// The mark holds the count of the give-up, not a flag: a wait is in the
/// state only when its own snapshot of the count is that count. So no code
/// has to clear it at an upload end, and a mark that came late matches
/// nothing. Two give-ups keep the higher count (the count only goes up). The
/// mark also holds the identity of the progress counter (`counter`, the
/// address of its `Arc`): a mark never matches the count of another counter,
/// also when two stores share the mark. A caller reads the count, then the
/// mark, then the count again ([`crate::Store::in_give_up_at`]), so a mark
/// that a give-up noted after an old count was read cannot pair with that
/// old count.
///
/// It lives in the own part of the [`StopFlag`] of the store: the clones of
/// one `Store` share it, as they share `Store::progress`. So `Store` keeps
/// its fields (plan 71-18: a new field would break a program that builds a
/// `Store` with a struct expression).
#[derive(Debug, Default)]
pub(crate) struct GiveUpMark(Mutex<Mark>);

/// The value of a [`GiveUpMark`]: the counter and its count + 1 (0: no
/// give-up yet).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    counter: usize,
    count: u64,
}

impl GiveUpMark {
    /// A wait gave up busy with the count `progress` of the counter
    /// `counter`, which did not change for its whole stall limit.
    pub(crate) fn note(&self, counter: usize, progress: u64) {
        let mut m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = progress.saturating_add(1);
        if m.counter != counter {
            *m = Mark { counter, count };
        } else {
            m.count = m.count.max(count);
        }
    }

    /// True when the mark says: the counter `counter` has had the count
    /// `progress` since a give-up.
    pub(crate) fn holds(&self, counter: usize, progress: u64) -> bool {
        let m = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        m.count != 0 && m.counter == counter && m.count == progress.saturating_add(1)
    }
}

/// The own part of a [`StopFlag`]: the stop of one store, the give-up mark
/// of that store, and the count of the pack writes of the store that
/// returned (see `Store::activity`).
#[derive(Debug, Default)]
struct Own {
    stopped: AtomicBool,
    gave_up: GiveUpMark,
    writes_ended: std::sync::atomic::AtomicU64,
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
    own: Arc<Own>,
}

impl StopFlag {
    /// True when the process part or the own part is set.
    pub fn is_set(&self) -> bool {
        self.process.load(Ordering::Acquire) || self.own.stopped.load(Ordering::Acquire)
    }

    /// The first stop signal: every store that shares the process part stops.
    pub fn stop_process(&self) {
        self.process.store(true, Ordering::Release);
    }

    /// The end of one mount: only the handles that share this own part stop.
    pub fn stop_own(&self) {
        self.own.stopped.store(true, Ordering::Release);
    }

    /// The give-up mark of the store of this handle (plan 71-18), in the
    /// own part.
    pub(crate) fn gave_up(&self) -> &GiveUpMark {
        &self.own.gave_up
    }

    /// A pack write of the store returned (ok or error), before the engine
    /// counts the end of its upload (plan 71-18).
    pub(crate) fn note_write_ended(&self) {
        self.own.writes_ended.fetch_add(1, Ordering::Release);
    }

    /// The pack writes of the store that returned so far.
    pub(crate) fn writes_ended(&self) -> u64 {
        self.own.writes_ended.load(Ordering::Acquire)
    }

    /// A handle with the same process part and a new own part.
    pub fn for_store(&self) -> StopFlag {
        StopFlag { process: Arc::clone(&self.process), own: Arc::default() }
    }
}

thread_local! {
    /// The hand-back of the calling thread (see [`HandBack`]).
    static HAND_BACK: Cell<Option<Duration>> = const { Cell::new(None) };
    /// The own stall of the calling thread (see [`OwnStall`]).
    static OWN_STALL: Cell<bool> = const { Cell::new(false) };
    /// The stop rule of the calling thread (see [`StopEnds`]).
    static STOP_ENDS: Cell<bool> = const { Cell::new(false) };
}

/// A thread scope in which a wait for a free upload slot ends at its next
/// turn when the stop flag of the store is set: the call gives
/// [`crate::Error::Stopped`]. Both waits read it: the wait of a put
/// (`Writer::slot_turn`) and the upload waits of [`crate::Writer::flush`]
/// (`Writer::flush_turn`). Outside such a scope a slot wait does not read
/// the stop flag (D-04 of Phase 70, kept by D-02 of Phase 73.1): it waits
/// for uploads that end by themselves.
///
/// The users in `slicefs`:
///
/// - the locked fallback step of a write (#655), which holds the lock of its
///   file across its store I/O;
/// - the request jobs and the parked attempts of a mount;
/// - the flusher thread;
/// - the commit timer thread;
/// - the `root commit` request;
/// - the recovery of a joined root (the replay of its write log and the
///   commit after it).
///
/// After a stop, each of them ends at once, gives back its lock and keeps
/// its data for the final commit. A stopped recovery fails as a failed
/// recovery does: its data stays in the write log for the next mount. The final commit thread of an unmount
/// never enters this scope. The stop exit counts no `slot_wait` and marks no
/// give-up, so the later waits of the unmount keep their own limit: the
/// stall limit, or on the final commit thread the hand-back of the unmount
/// bound (see [`HandBack`]).
///
/// The scope is RAII: its drop gives back the value before it, also at a
/// panic. Scopes nest. A scope stays on its thread.
#[doc(hidden)]
#[must_use = "the drop of the scope ends the stop rule"]
pub struct StopEnds {
    /// The value of the thread before this scope.
    before: bool,
    /// The value is a value of the thread: the scope stays on its thread.
    _thread: PhantomData<*const ()>,
}

impl StopEnds {
    /// Start a scope of the stop rule on the calling thread.
    pub fn enter() -> StopEnds {
        StopEnds { before: STOP_ENDS.with(|c| c.replace(true)), _thread: PhantomData }
    }

    /// True when the calling thread is in a scope of the stop rule.
    pub fn current() -> bool {
        STOP_ENDS.with(Cell::get)
    }
}

impl Drop for StopEnds {
    fn drop(&mut self) {
        STOP_ENDS.with(|c| c.set(self.before));
    }
}

/// A thread scope in which each wait for an upload has its own stall limit,
/// also when it starts in the state of an earlier give-up of the store (plan
/// 71-18, see `Store::note_give_up`). For a step whose wait can still change
/// the result: the final commit at the unmount of a mount, which is the last
/// chance to keep the changes when no write log can give them back. A store
/// that makes progress within that stall limit then keeps them.
///
/// The scope is RAII: its drop gives back the value before it, also at a
/// panic. Scopes nest. A scope stays on its thread.
#[doc(hidden)]
#[must_use = "the drop of the scope ends the own stall"]
pub struct OwnStall {
    /// The value of the thread before this scope.
    before: bool,
    /// The value is a value of the thread: the scope stays on its thread.
    _thread: PhantomData<*const ()>,
}

impl OwnStall {
    /// Start a scope of own stalls on the calling thread.
    pub fn enter() -> OwnStall {
        OwnStall { before: OWN_STALL.with(|c| c.replace(true)), _thread: PhantomData }
    }

    /// True when the calling thread is in a scope of own stalls.
    pub fn current() -> bool {
        OWN_STALL.with(Cell::get)
    }
}

impl Drop for OwnStall {
    fn drop(&mut self) {
        OWN_STALL.with(|c| c.set(self.before));
    }
}

/// The hand-back of a wait for a free upload slot: after this time, counted
/// from the first wait turn of the call, the call gives the busy result, and
/// the caller tries again by itself.
///
/// - A caller that tries again by itself sets it: a park (a write, a flush
///   or an fsync of a mount, through `retry_or_park` of `slicefs`, with the
///   hand-back `SLOT_YIELD`), or the final commit retry of an unmount (after
///   a stop, the bound min(stall limit, `mount.unmount_limit`)).
/// - A put reads it at each wait turn. [`crate::Writer::flush`] reads it
///   only when the stop flag of the store is set.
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

    /// The scope of the stop rule (plan 72-10): off with no scope and on
    /// another thread; nested scopes give back the value before them, also
    /// at a panic.
    #[test]
    fn stop_ends_scopes_nest_are_per_thread_and_restore_at_a_panic() {
        assert!(!std::thread::spawn(StopEnds::current).join().unwrap(), "a new thread has no scope");
        {
            let _outer = StopEnds::enter();
            assert!(StopEnds::current());
            assert!(!std::thread::spawn(StopEnds::current).join().unwrap(), "a scope of one thread is seen on another");
            {
                let _inner = StopEnds::enter();
                assert!(StopEnds::current());
            }
            assert!(StopEnds::current(), "the drop of the inner scope ended the outer one");
            let r = std::panic::catch_unwind(|| {
                let _inner = StopEnds::enter();
                panic!("a panic inside the scope");
            });
            assert!(r.is_err());
            assert!(StopEnds::current(), "a panic ended the outer scope");
        }
        assert!(!StopEnds::current(), "the scope stays after its drop");
    }
}
