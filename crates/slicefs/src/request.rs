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
    /// The store made no progress for the whole stall limit.
    Stalled,
    /// The deadline of the request has passed.
    Deadline,
    /// The stop flag of the store is set.
    Stopped,
}

/// One rule for the waits of a request (Phase 69): a wait goes on while the
/// store makes progress, and ends when the store made no progress for the
/// stall limit (`mount.stall_limit`). A change of the progress count of the
/// store starts the time again. The stop flag of the store wins over the
/// time: when it is set, the wait ends at once.
#[allow(dead_code, reason = "wait_step uses it from Task 3 of Plan 69-02")]
pub(crate) struct Patience {
    content: Content,
    clock: Arc<dyn Clock>,
    stop: StopFlag,
    stall: Stall,
}

#[allow(dead_code, reason = "wait_step uses it from Task 3 of Plan 69-02")]
impl Patience {
    /// A wait that starts now on the clock of `content`, with the stall
    /// limit `limit` and the deadline of the request, if any (read from
    /// Task 2 of Plan 69-02 on). Start it before the first attempt of the
    /// wait.
    pub(crate) fn start(content: &Content, limit: Duration, _deadline: Option<Deadline>) -> Patience {
        let clock = content.clock();
        let stall = Stall::new(content.progress(), clock.now(), limit);
        Patience { content: Arc::clone(content), clock, stop: content.stop_flag(), stall }
    }

    /// One turn of the wait: `Stopped` when the stop flag is set, `Stalled`
    /// when the store made no progress for the stall limit, else `Wait`.
    pub(crate) fn check(&mut self) -> Verdict {
        if self.stop.is_set() {
            return Verdict::Stopped;
        }
        if self.stall.observe(self.content.progress(), self.clock.now()) { Verdict::Stalled } else { Verdict::Wait }
    }

    /// The time to the stall, if the store makes no progress from now.
    pub(crate) fn left(&self) -> Duration {
        self.stall.left(self.clock.now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use storage_engine::{ManualClock, SystemClock};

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
}
