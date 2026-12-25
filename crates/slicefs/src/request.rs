//! One total time for each request job (Phase 44, CORR-03).
//!
//! A request job runs inside one [`RequestScope`] that holds one deadline,
//! [`REQUEST_MAX`] after the job starts. The waits of the request read it:
//! the wait for a step in flight (`CellGuard::wait_step`), the retries after
//! a busy store (`handlers::busy_retrying`, `handle_write_retrying`) and the
//! wait for the commit gate (`SliceFsFilesystem::gate_shared_bounded`). At
//! the deadline each of them ends the request with EIO. Because the clock
//! starts once and does not restart for a second wait, the sum of the waits
//! of one request has a known upper bound, and the 200 s limits of the
//! request pool (`pool::SUBMIT_WAIT`, `pool::DRAIN_WAIT`) stay above it.
//!
//! Code that runs with no scope (the test harness, the flusher, the commit
//! timer) has no deadline here and behaves as before.
//!
//! The deadline is a time on the clock of the mount (Phase 45, VT-01:
//! `SliceFsFilesystem::clock`), and it carries that clock ([`Deadline`]). A
//! deadline that a request thread reads and another thread enters (the retry
//! thread of a parked request) is so read on the same clock. With a clock
//! that a test moves, the deadline passes when the test moves the clock, and
//! the pauses of a request wait on that clock ([`pause`]).

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use chunk_store::sync::{SyncWait, WaitEnd};
use storage_engine::{Clock, Stall, StopFlag};

use crate::content::Content;

/// The most time one request job runs, counted from its start. It is the
/// same as the 120 s limit of one step wait.
pub const REQUEST_MAX: Duration = Duration::from_secs(120);

/// The deadline of a request: a time on a clock, with that clock. All reads
/// of the time for a deadline are on its own clock.
#[derive(Clone)]
pub struct Deadline {
    clock: Arc<dyn Clock>,
    at: Duration,
}

impl Deadline {
    /// The deadline `limit` from now on `clock` (`None`: too far for the
    /// clock, no limit).
    pub fn after(clock: Arc<dyn Clock>, limit: Duration) -> Option<Deadline> {
        let at = clock.now().checked_add(limit)?;
        Some(Deadline { clock, at })
    }

    /// The deadline at the time `at` of `clock` (a test builds a deadline that
    /// has passed with `at` zero).
    pub fn at(clock: Arc<dyn Clock>, at: Duration) -> Deadline {
        Deadline { clock, at }
    }

    /// The clock of the deadline.
    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// The time of the deadline on its clock.
    pub fn time(&self) -> Duration {
        self.at
    }

    /// The time that is left to the deadline, zero after it.
    pub fn remaining(&self) -> Duration {
        self.at.saturating_sub(self.clock.now())
    }

    /// True when the deadline has passed.
    pub fn passed(&self) -> bool {
        self.remaining().is_zero()
    }

    /// True when `self` and `other` are on one clock.
    fn same_clock(&self, other: &Deadline) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(&self.clock), Arc::as_ptr(&other.clock))
    }

    /// The earlier of two deadlines. On one clock it compares the times; on
    /// two clocks (not in a mount: a mount has one clock) the time left.
    fn earlier(self, other: Deadline) -> Deadline {
        let first = if self.same_clock(&other) { self.at <= other.at } else { self.remaining() <= other.remaining() };
        if first { self } else { other }
    }
}

impl PartialEq for Deadline {
    /// The same time on the same clock.
    fn eq(&self, other: &Deadline) -> bool {
        self.same_clock(other) && self.at == other.at
    }
}

impl std::fmt::Debug for Deadline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deadline").field("at", &self.at).finish_non_exhaustive()
    }
}

thread_local! {
    /// The deadline of the request job that runs on this thread, if any.
    static DEADLINE: RefCell<Option<Deadline>> = const { RefCell::new(None) };
}

/// True when `deadline` has passed (`None`: never). For code that holds a
/// deadline that it took earlier (`deadline()`).
pub fn passed(deadline: Option<&Deadline>) -> bool {
    deadline.is_some_and(Deadline::passed)
}

/// The deadline of this thread's request, if it runs in a scope. Read it
/// before a request moves work to another thread.
pub fn deadline() -> Option<Deadline> {
    DEADLINE.with(|c| c.borrow().clone())
}

/// The time left to the deadline of this thread's request: `None` with no
/// scope (no limit, and no read of a clock), zero when the deadline has
/// passed.
pub fn remaining() -> Option<Duration> {
    DEADLINE.with(|c| c.borrow().as_ref().map(Deadline::remaining))
}

/// True when this thread runs a request whose deadline has passed.
pub fn expired() -> bool {
    remaining().is_some_and(|left| left.is_zero())
}

/// `limit`, cut to the time left to the deadline (no cut with no scope).
pub fn clamp(limit: Duration) -> Duration {
    remaining().map_or(limit, |left| left.min(limit))
}

/// The one sleep of the backoff of a request, on `clock` (the clock of the
/// mount, or of the deadline). Under `--cfg loom` it yields.
pub fn pause(clock: &dyn Clock, d: Duration) {
    #[cfg(not(loom))]
    clock.sleep(d);
    #[cfg(loom)]
    {
        let _ = (clock, d);
        loom::thread::yield_now();
    }
}

/// Run `f` with no deadline on this thread, then restore it. For a request
/// that must finish its work whatever the time (`release`, `releasedir`: the
/// kernel does not make the process wait for them, and a skipped one leaks a
/// handle). The waits in `f` are as for code with no scope.
pub fn without_deadline<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Deadline>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let outer = self.0.take();
            DEADLINE.with(|c| *c.borrow_mut() = outer);
        }
    }
    let _restore = Restore(DEADLINE.with(|c| c.borrow_mut().take()));
    f()
}

/// The deadline of the request job on this thread, while the guard lives.
/// Scopes nest: the drop of the guard restores the outer deadline.
#[must_use = "the deadline ends when the scope is dropped"]
pub struct RequestScope {
    outer: Option<Deadline>,
}

impl RequestScope {
    /// Enter a scope with a deadline `limit` from now on `clock` (the clock
    /// of the mount). An outer deadline that is earlier stays.
    pub fn enter(clock: Arc<dyn Clock>, limit: Duration) -> RequestScope {
        RequestScope::enter_until(Deadline::after(clock, limit))
    }

    /// Enter a scope with `deadline` (`None`: no new limit; an outer
    /// deadline stays). An outer deadline that is earlier stays.
    pub fn enter_until(deadline: Option<Deadline>) -> RequestScope {
        let outer = DEADLINE.with(|c| c.borrow().clone());
        let new = match (outer.clone(), deadline) {
            (Some(o), Some(d)) => Some(o.earlier(d)),
            (o, d) => o.or(d),
        };
        DEADLINE.with(|c| *c.borrow_mut() = new);
        RequestScope { outer }
    }
}

impl Drop for RequestScope {
    fn drop(&mut self) {
        let outer = self.outer.take();
        DEADLINE.with(|c| *c.borrow_mut() = outer);
    }
}

/// What [`Patience::check`] says.
#[allow(dead_code, reason = "wait_step uses it from Task 3 of Plan 69-02")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Keep waiting.
    Wait,
    /// The key of the wait did not change for the whole stall limit.
    Stalled,
    /// The deadline of the request has passed.
    Deadline,
    /// The stop flag of the store is set.
    Stopped,
}

/// One rule for the waits of a request (Phase 69): a wait goes on while the
/// store makes progress, and ends when its key did not change for the stall
/// limit (`mount.stall_limit`). The key is the progress count of the store
/// and a part of the wait itself (for the wait for a step: the identity and
/// the count of the step token), compared as a tuple. Any change of the key
/// starts the time again and ticks the watchdog of the request pool.
///
/// The stop flag of the store wins over the time: when it is set, the wait
/// ends at once. The deadline of the request wins a tie with the stall
/// limit.
#[allow(dead_code, reason = "wait_step uses it from Task 3 of Plan 69-02")]
pub(crate) struct Patience {
    content: Content,
    clock: Arc<dyn Clock>,
    stop: StopFlag,
    /// The no-progress rule over `epoch`.
    stall: Stall,
    deadline: Option<Deadline>,
    /// The part of the key that the last check saw (`None` before the first
    /// check: the first part is the start, not a change).
    part: Option<(usize, u64)>,
    /// The progress count of the store that the last check saw.
    count: u64,
    /// +1 at each change of the key that a check saw.
    epoch: u64,
}

#[allow(dead_code, reason = "wait_step uses it from Task 3 of Plan 69-02; the readers are for Plans 69-03..69-05")]
impl Patience {
    /// A wait that starts now on the clock of `content`, with the stall
    /// limit `limit` and the deadline of the request, if any. Start it
    /// before the first attempt of the wait.
    pub(crate) fn start(content: &Content, limit: Duration, deadline: Option<Deadline>) -> Patience {
        let clock = content.clock();
        let stall = Stall::new(0, clock.now(), limit);
        Patience { content: Arc::clone(content), clock, stop: content.stop_flag(), stall, deadline, part: None, count: content.progress(), epoch: 0 }
    }

    /// True when `(part, count)` is not the key of the last check. Each
    /// element is compared; a sum would hide a change (a new step token at
    /// 0 while the store count went up by the old token count).
    fn differs(&self, part: (usize, u64), count: u64) -> bool {
        count != self.count || self.part.is_some_and(|seen| seen != part)
    }

    /// One turn of the wait, with the part of the key of the wait
    /// ([`NO_PART`] for a wait with none). In this order: `Stopped` when the
    /// stop flag is set; a change of the key starts the time again; then
    /// `Deadline` when the deadline has passed, `Stalled` when the key did not
    /// change for the stall limit, else `Wait`.
    pub(crate) fn check(&mut self, part: (usize, u64)) -> Verdict {
        if self.stop.is_set() {
            return Verdict::Stopped;
        }
        let count = self.content.progress();
        if self.differs(part, count) {
            self.epoch += 1;
            crate::pool::tick();
        }
        (self.part, self.count) = (Some(part), count);
        let stalled = self.stall.observe(self.epoch, self.clock.now());
        if self.deadline.as_ref().is_some_and(Deadline::passed) {
            Verdict::Deadline
        } else if stalled {
            Verdict::Stalled
        } else {
            Verdict::Wait
        }
    }

    /// True when the key with `part` differs from the key of the last check:
    /// for the cancel check of a blocking wait (it reads only atomics).
    pub(crate) fn changed(&self, part: (usize, u64)) -> bool {
        self.differs(part, self.content.progress())
    }

    /// The time to the end of the wait if the key does not change: the
    /// earlier of the stall and the deadline.
    pub(crate) fn left(&self) -> Duration {
        let stall = self.stall.left(self.clock.now());
        self.deadline.as_ref().map_or(stall, |d| stall.min(d.remaining()))
    }

    /// True when the stop flag of the store is set.
    pub(crate) fn stopped(&self) -> bool {
        self.stop.is_set()
    }

    /// The deadline of the wait, if any.
    pub(crate) fn deadline(&self) -> Option<Deadline> {
        self.deadline.clone()
    }

    /// The clock of the wait: the clock of the store.
    pub(crate) fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }
}

/// The part of the key of a wait that has no progress of its own (only the
/// progress of the store counts).
#[allow(dead_code, reason = "wait_step uses it from Task 3 of Plan 69-02")]
pub(crate) const NO_PART: (usize, u64) = (0, 0);

/// A pause of `d` on `clock` that `cancel` can end early; true when it was
/// cancelled. For a wait loop that must see a stop at once: `clock.sleep`
/// on a manual clock ends only when a test moves the clock. `nap` is a
/// `SyncWait` that is never done: make one for each wait
/// (`SyncWait::default()`), not one for each pause. `cancel` runs with the
/// lock of `nap` held: it reads only atomics. Under `--cfg loom` it yields.
#[allow(dead_code, reason = "Plans 69-03..69-05 use it")]
pub(crate) fn pause_watch(nap: &SyncWait, clock: &dyn Clock, d: Duration, cancel: &dyn Fn() -> bool) -> bool {
    #[cfg(not(loom))]
    {
        nap.wait_on_until(clock, d, cancel) == WaitEnd::Cancelled
    }
    #[cfg(loom)]
    {
        let _ = (nap, clock, d);
        loom::thread::yield_now();
        cancel()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc;
    use storage_engine::{ManualClock, SystemClock};
    use tempfile::TempDir;

    /// How long a test waits in real time for another thread.
    const BOUND: Duration = Duration::from_secs(60);

    /// The system clock, for the tests that need real time to pass nothing.
    fn sys() -> Arc<dyn Clock> {
        Arc::new(SystemClock::default())
    }

    #[test]
    fn no_scope_has_no_limit() {
        assert_eq!(deadline(), None);
        assert_eq!(remaining(), None);
        assert!(!expired());
        assert_eq!(clamp(Duration::from_secs(7)), Duration::from_secs(7));
    }

    #[test]
    fn a_scope_gives_a_deadline_and_the_drop_removes_it() {
        {
            let _s = RequestScope::enter(sys(), Duration::from_secs(3600));
            assert!(deadline().is_some());
            assert!(!expired());
            assert!(clamp(Duration::from_secs(7200)) <= Duration::from_secs(3600));
            assert_eq!(clamp(Duration::from_secs(1)), Duration::from_secs(1));
        }
        assert_eq!(deadline(), None);
    }

    #[test]
    fn nested_scopes_restore_the_outer_deadline() {
        let outer = RequestScope::enter(sys(), Duration::from_secs(3600));
        let d = deadline();
        {
            // A later inner limit does not move the deadline out.
            let _inner = RequestScope::enter(sys(), Duration::from_secs(7200));
            assert_eq!(deadline(), d);
        }
        {
            // An earlier inner limit does.
            let _inner = RequestScope::enter(sys(), Duration::ZERO);
            assert!(expired());
            assert_ne!(deadline(), d);
        }
        assert_eq!(deadline(), d);
        drop(outer);
        assert_eq!(deadline(), None);
    }

    #[test]
    fn a_deadline_counts_down_to_zero_on_its_clock() {
        let clock = ManualClock::new();
        let d = Deadline::after(clock.clone(), Duration::from_secs(10)).unwrap();
        assert_eq!(d.time(), Duration::from_secs(10));
        assert_eq!(d.remaining(), Duration::from_secs(10));
        assert!(!passed(Some(&d)));
        clock.advance(Duration::from_secs(4));
        assert_eq!(d.remaining(), Duration::from_secs(6));
        clock.advance(Duration::from_secs(6));
        assert_eq!(d.remaining(), Duration::ZERO);
        assert!(passed(Some(&d)));
        clock.advance(Duration::from_secs(5));
        assert_eq!(d.remaining(), Duration::ZERO);
        assert!(!passed(None), "no deadline never passes");
        assert!(Deadline::after(clock, Duration::MAX).is_none(), "too far for the clock: no limit");
    }

    #[test]
    fn a_passed_deadline_clamps_every_wait_to_zero() {
        let _s = RequestScope::enter(sys(), Duration::ZERO);
        assert!(expired());
        assert_eq!(clamp(Duration::from_secs(15)), Duration::ZERO);
    }

    #[test]
    fn without_deadline_clears_it_and_restores_it() {
        let _s = RequestScope::enter(sys(), Duration::from_secs(3600));
        let d = deadline();
        assert!(d.is_some());
        without_deadline(|| assert_eq!(deadline(), None));
        assert_eq!(deadline(), d);
    }

    #[test]
    fn enter_until_none_keeps_the_outer_deadline() {
        let _outer = RequestScope::enter(sys(), Duration::from_secs(3600));
        let d = deadline();
        let _inner = RequestScope::enter_until(None);
        assert_eq!(deadline(), d);
    }

    /// A scope on a manual clock: not expired before the clock has moved by
    /// the limit, expired with nothing left after it.
    #[test]
    fn a_scope_on_a_manual_clock_expires_when_the_clock_passes_its_limit() {
        let clock = ManualClock::new();
        let _s = RequestScope::enter(clock.clone(), Duration::from_secs(10));
        assert!(!expired());
        assert_eq!(remaining(), Some(Duration::from_secs(10)));
        clock.advance(Duration::from_secs(9));
        assert!(!expired());
        assert_eq!(remaining(), Some(Duration::from_secs(1)));
        clock.advance(Duration::from_secs(1));
        assert!(expired());
        assert_eq!(remaining(), Some(Duration::ZERO));
        assert_eq!(clamp(Duration::from_secs(5)), Duration::ZERO);
    }

    /// Nested scopes on a manual clock keep the earlier deadline, and the
    /// drop of the inner scope gives the outer one back.
    #[test]
    fn nested_scopes_on_a_manual_clock_keep_the_earlier_deadline() {
        let clock = ManualClock::new();
        let _outer = RequestScope::enter(clock.clone(), Duration::from_secs(10));
        {
            let _inner = RequestScope::enter(clock.clone(), Duration::from_secs(20));
            assert_eq!(remaining(), Some(Duration::from_secs(10)), "a later inner limit does not move the deadline out");
        }
        {
            let _inner = RequestScope::enter(clock.clone(), Duration::from_secs(4));
            assert_eq!(remaining(), Some(Duration::from_secs(4)), "an earlier inner limit does");
            clock.advance(Duration::from_secs(4));
            assert!(expired());
        }
        assert_eq!(remaining(), Some(Duration::from_secs(6)), "the outer deadline is back");
    }

    /// A deadline that a request thread reads and another thread enters (the
    /// retry thread of a parked request) is the same time on the same clock:
    /// it expires on the other thread when the clock of the request passes it.
    #[test]
    fn a_deadline_entered_on_another_thread_has_the_same_clock_and_time() {
        let clock = ManualClock::new();
        let _s = RequestScope::enter(clock.clone(), Duration::from_secs(10));
        let d = deadline();
        assert!(d.is_some());
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        std::thread::scope(|sc| {
            let d = d.clone();
            let h = sc.spawn(move || {
                let _s = RequestScope::enter_until(d.clone());
                assert_eq!(deadline(), d, "the other thread has the same deadline");
                assert_eq!(remaining(), Some(Duration::from_secs(10)));
                ready_tx.send(()).unwrap();
                go_rx.recv_timeout(BOUND).expect("the test moves the clock");
                assert!(expired(), "the deadline passed on the clock of the request");
            });
            ready_rx.recv_timeout(BOUND).expect("the other thread entered the deadline");
            clock.advance(Duration::from_secs(10));
            go_tx.send(()).unwrap();
            h.join().unwrap();
        });
        assert!(expired());
    }
    // ── Patience and the cancellable pause (Plan 69-02) ──────────────────────

    /// The stall limit of the `Patience` tests.
    const LIMIT: Duration = Duration::from_secs(60);
    const NS: Duration = Duration::from_nanos(1);

    /// A content store on a manual clock, with a handle on the progress count
    /// of its engine store (+1 is "one pack upload ended").
    struct Store {
        manual: Arc<ManualClock>,
        content: Content,
        progress: Arc<AtomicU64>,
        _dir: TempDir,
    }

    fn store() -> Store {
        let dir = tempfile::tempdir().unwrap();
        let manual = ManualClock::new();
        let mut engine = chunk_store::engine::dir_store(dir.path()).unwrap();
        engine.clock = manual.clone();
        let progress = Arc::clone(&engine.progress);
        let content = Arc::new(chunk_store::ChunkStore::new(engine, metadata::refs::options()).unwrap());
        Store { manual, content, progress, _dir: dir }
    }

    impl Store {
        fn bump(&self, n: u64) {
            self.progress.fetch_add(n, Ordering::Release);
        }
    }

    #[test]
    fn patience_stalls_at_exactly_the_limit_and_not_before() {
        let st = store();
        let mut p = Patience::start(&st.content, LIMIT, None);
        st.manual.advance(LIMIT - NS);
        assert_eq!(p.check(NO_PART), Verdict::Wait, "no stall before the limit");
        st.manual.advance(NS);
        assert_eq!(p.check(NO_PART), Verdict::Stalled, "the stall at exactly the limit");
    }

    /// Any change of the key starts the time again: the store count that
    /// goes up, a part count that goes down, a part identity that goes down.
    /// After each change the wait lasts a whole limit again.
    #[test]
    fn patience_restarts_on_any_change_also_a_smaller_count() {
        let st = store();
        let mut p = Patience::start(&st.content, LIMIT, None);
        assert_eq!(p.check((2, 5)), Verdict::Wait);
        let turn = |p: &mut Patience, part: (usize, u64), what: &str| {
            st.manual.advance(LIMIT - NS);
            assert_eq!(p.check(part), Verdict::Wait, "{what}: the check at the change");
            st.manual.advance(LIMIT - NS);
            assert_eq!(p.check(part), Verdict::Wait, "{what}: the time started again at the change");
        };
        st.bump(1);
        turn(&mut p, (2, 5), "the store count goes up");
        turn(&mut p, (2, 3), "the part count goes down (a new step token at a lower count)");
        turn(&mut p, (1, 3), "the part identity goes down (another step token)");
        st.manual.advance(NS);
        assert_eq!(p.check((1, 3)), Verdict::Stalled, "no change for the whole limit");
    }

    /// The key is compared as a tuple: the part `(A, 5)` with the store
    /// count `c`, then `(B, 0)` with `c + 5`. The sum of the counts is the
    /// same; the tuple is not, so the time starts again.
    #[test]
    fn patience_key_is_a_tuple_not_a_sum() {
        const A: usize = 7;
        const B: usize = 9;
        let st = store();
        let mut p = Patience::start(&st.content, LIMIT, None);
        assert_eq!(p.check((A, 5)), Verdict::Wait);
        st.manual.advance(LIMIT - NS);
        st.bump(5);
        assert_eq!(p.check((B, 0)), Verdict::Wait, "the check at the change");
        st.manual.advance(LIMIT - NS);
        assert_eq!(p.check((B, 0)), Verdict::Wait, "the time started again at (B, 0) with c + 5");
        st.manual.advance(NS);
        assert_eq!(p.check((B, 0)), Verdict::Stalled);
    }

    /// The stop flag comes first: `Stopped` also when the deadline and the
    /// stall limit have both passed, and the check moves no clock.
    #[test]
    fn patience_reads_the_stop_flag_first() {
        let st = store();
        let limit = Duration::from_secs(1);
        let mut p = Patience::start(&st.content, limit, Deadline::after(st.manual.clone(), limit));
        st.manual.advance(2 * limit);
        st.content.stop_flag().stop_own();
        let t = st.manual.now();
        assert_eq!(p.check(NO_PART), Verdict::Stopped);
        assert_eq!(st.manual.now(), t, "no clock advance");
        assert_eq!(p.check((1, 1)), Verdict::Stopped, "also with a change of the key");
    }

    /// A deadline and a stall limit of 60 s from the same instant: at 60 s the
    /// verdict is `Deadline` (the 67-04 rule: the deadline wins a tie).
    #[test]
    fn patience_deadline_wins_a_tie_with_the_stall() {
        let st = store();
        let mut p = Patience::start(&st.content, LIMIT, Deadline::after(st.manual.clone(), LIMIT));
        st.manual.advance(LIMIT - NS);
        assert_eq!(p.check(NO_PART), Verdict::Wait);
        st.manual.advance(NS);
        assert_eq!(p.check(NO_PART), Verdict::Deadline);
    }

    /// `left` is the earlier of the stall time left and the deadline.
    #[test]
    fn patience_left_is_the_earlier_of_stall_and_deadline() {
        let st = store();
        let near = Patience::start(&st.content, LIMIT, Deadline::after(st.manual.clone(), Duration::from_secs(10)));
        let far = Patience::start(&st.content, LIMIT, Deadline::after(st.manual.clone(), Duration::from_secs(100)));
        let none = Patience::start(&st.content, LIMIT, None);
        assert_eq!(near.left(), Duration::from_secs(10), "the deadline is earlier");
        assert_eq!(far.left(), LIMIT, "the stall is earlier");
        assert_eq!(none.left(), LIMIT, "no deadline");
        st.manual.advance(Duration::from_secs(4));
        assert_eq!(near.left(), Duration::from_secs(6));
        assert_eq!(far.left(), Duration::from_secs(56));
    }

    /// Each change of the key that a check sees ticks the pool watchdog
    /// once; a check with no change does not. Off a pool a check does not
    /// tick and does not fail.
    #[test]
    fn patience_ticks_the_pool_once_per_progress_change() {
        let st = store();
        let record = Arc::new(crate::pool::Progress::default());
        crate::pool::with_current_progress(&record, || {
            let mut p = Patience::start(&st.content, LIMIT, None);
            assert_eq!(p.check(NO_PART), Verdict::Wait);
            assert_eq!(record.read().0, 0, "no change: no tick");
            st.bump(1);
            p.check(NO_PART);
            p.check((1, 0));
            st.bump(2);
            p.check((1, 0));
            assert_eq!(record.read().0, 3, "three changes: three ticks");
            p.check((1, 0));
            p.check((1, 0));
            assert_eq!(record.read().0, 3, "checks with no change: no more ticks");
        });
        let mut p = Patience::start(&st.content, LIMIT, None);
        st.bump(1);
        assert_eq!(p.check(NO_PART), Verdict::Wait, "off a pool: no tick and no failure");
    }

    /// A `pause_watch` that nothing cancels ends at the same virtual time as
    /// a `sleep` of the clock of the same length.
    #[test]
    fn pause_watch_ends_at_the_same_virtual_time_as_a_clock_sleep() {
        let d = Duration::from_millis(250);
        let (step, bound) = (Duration::from_millis(1), Duration::from_secs(1));
        let a = ManualClock::new();
        let nap = SyncWait::default();
        let cancelled = a.drive(step, bound, || pause_watch(&nap, a.as_ref(), d, &|| false));
        let b = ManualClock::new();
        b.drive(step, bound, || b.sleep(d));
        assert!(!cancelled, "nothing cancelled the pause");
        assert_eq!(a.now(), b.now(), "the pause and the sleep end at the same time");
        assert_eq!(a.now(), d);
    }

    /// A thread in `pause_watch` ends at its cancel, with no clock advance.
    #[test]
    fn pause_watch_ends_on_cancel_with_no_clock_advance() {
        let d = Duration::from_secs(10);
        let manual = ManualClock::new();
        let (nap, flag) = (SyncWait::default(), AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (got, at) = std::thread::scope(|s| {
            let (nap, flag, manual) = (&nap, &flag, &manual);
            s.spawn(move || tx.send(pause_watch(nap, manual.as_ref(), d, &|| flag.load(Ordering::SeqCst))).unwrap());
            let start = std::time::Instant::now();
            // real time: event poll: the pause waits on the manual clock
            while manual.next_deadline() != Some(d) {
                assert!(start.elapsed() < BOUND, "the pause does not wait on the manual clock");
                std::thread::yield_now();
            }
            flag.store(true, Ordering::SeqCst);
            let got = rx.recv_timeout(BOUND);
            let at = manual.now();
            if got.is_err() {
                // The pause did not end: end it on the clock, so the scope ends.
                manual.advance(d);
            }
            (got, at)
        });
        assert_eq!(got, Ok(true), "the pause ends at its cancel");
        assert_eq!(at, Duration::ZERO, "no clock advance");
    }
}
