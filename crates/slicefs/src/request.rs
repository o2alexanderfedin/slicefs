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
//! Every read of the time for this deadline is in `now`. A virtual clock
//! (Phase 45) changes that one place.

use std::cell::Cell;
use std::time::{Duration, Instant};

/// The most time one request job runs, counted from its start. It is the
/// same as the 120 s limit of one step wait.
pub const REQUEST_MAX: Duration = Duration::from_secs(120);

thread_local! {
    /// The deadline of the request job that runs on this thread, if any.
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The one read of the time of this module.
fn now() -> Instant {
    Instant::now()
}

/// The time that is left from `now` to `deadline`: `None` for no deadline,
/// zero after it. A pure function, so tests give instants of their own.
fn remaining_at(deadline: Option<Instant>, now: Instant) -> Option<Duration> {
    deadline.map(|d| d.saturating_duration_since(now))
}

/// True when `deadline` is a time that has passed (`None`: never). For code
/// that holds a deadline that it took earlier (`deadline()`).
pub fn passed(deadline: Option<Instant>) -> bool {
    remaining_at(deadline, now()).is_some_and(|left| left.is_zero())
}

/// The deadline of this thread's request, if it runs in a scope. Read it
/// before a request moves work to another thread.
pub fn deadline() -> Option<Instant> {
    DEADLINE.with(Cell::get)
}

/// The time left to the deadline of this thread's request: `None` with no
/// scope (no limit), zero when the deadline has passed.
pub fn remaining() -> Option<Duration> {
    remaining_at(deadline(), now())
}

/// True when this thread runs a request whose deadline has passed.
pub fn expired() -> bool {
    passed(deadline())
}

/// `limit`, cut to the time left to the deadline (no cut with no scope).
pub fn clamp(limit: Duration) -> Duration {
    remaining().map_or(limit, |left| left.min(limit))
}

/// The one sleep of the backoff of a request. Under `--cfg loom` it yields.
pub fn pause(d: Duration) {
    #[cfg(not(loom))]
    std::thread::sleep(d);
    #[cfg(loom)]
    {
        let _ = d;
        loom::thread::yield_now();
    }
}

/// Run `f` with no deadline on this thread, then restore it. For a request
/// that must finish its work whatever the time (`release`, `releasedir`: the
/// kernel does not make the process wait for them, and a skipped one leaks a
/// handle). The waits in `f` are as for code with no scope.
pub fn without_deadline<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            DEADLINE.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(DEADLINE.with(|c| c.replace(None)));
    f()
}

/// The deadline of the request job on this thread, while the guard lives.
/// Scopes nest: the drop of the guard restores the outer deadline.
#[must_use = "the deadline ends when the scope is dropped"]
pub struct RequestScope {
    outer: Option<Instant>,
}

impl RequestScope {
    /// Enter a scope with a deadline `limit` from now. An outer deadline
    /// that is earlier stays.
    pub fn enter(limit: Duration) -> RequestScope {
        let own = now().checked_add(limit);
        RequestScope::enter_until(own)
    }

    /// Enter a scope with `deadline` (`None`: no new limit; an outer
    /// deadline stays). An outer deadline that is earlier stays.
    pub fn enter_until(deadline: Option<Instant>) -> RequestScope {
        let outer = DEADLINE.with(Cell::get);
        let new = match (outer, deadline) {
            (Some(o), Some(d)) => Some(o.min(d)),
            (o, d) => o.or(d),
        };
        DEADLINE.with(|c| c.set(new));
        RequestScope { outer }
    }
}

impl Drop for RequestScope {
    fn drop(&mut self) {
        DEADLINE.with(|c| c.set(self.outer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let _s = RequestScope::enter(Duration::from_secs(3600));
            assert!(deadline().is_some());
            assert!(!expired());
            assert!(clamp(Duration::from_secs(7200)) <= Duration::from_secs(3600));
            assert_eq!(clamp(Duration::from_secs(1)), Duration::from_secs(1));
        }
        assert_eq!(deadline(), None);
    }

    #[test]
    fn nested_scopes_restore_the_outer_deadline() {
        let outer = RequestScope::enter(Duration::from_secs(3600));
        let d = deadline();
        {
            // A later inner limit does not move the deadline out.
            let _inner = RequestScope::enter(Duration::from_secs(7200));
            assert_eq!(deadline(), d);
        }
        {
            // An earlier inner limit does.
            let _inner = RequestScope::enter(Duration::ZERO);
            assert!(expired());
            assert_ne!(deadline(), d);
        }
        assert_eq!(deadline(), d);
        drop(outer);
        assert_eq!(deadline(), None);
    }

    #[test]
    fn remaining_at_counts_down_to_zero() {
        let base = Instant::now();
        let d = base + Duration::from_secs(10);
        assert_eq!(remaining_at(None, base), None);
        assert_eq!(remaining_at(Some(d), base), Some(Duration::from_secs(10)));
        assert_eq!(remaining_at(Some(d), base + Duration::from_secs(4)), Some(Duration::from_secs(6)));
        assert_eq!(remaining_at(Some(d), d), Some(Duration::ZERO));
        assert_eq!(remaining_at(Some(d), d + Duration::from_secs(5)), Some(Duration::ZERO));
    }

    #[test]
    fn a_passed_deadline_clamps_every_wait_to_zero() {
        let _s = RequestScope::enter(Duration::ZERO);
        assert!(expired());
        assert_eq!(clamp(Duration::from_secs(15)), Duration::ZERO);
    }

    #[test]
    fn without_deadline_clears_it_and_restores_it() {
        let _s = RequestScope::enter(Duration::from_secs(3600));
        let d = deadline();
        assert!(d.is_some());
        without_deadline(|| assert_eq!(deadline(), None));
        assert_eq!(deadline(), d);
    }

    #[test]
    fn enter_until_none_keeps_the_outer_deadline() {
        let _outer = RequestScope::enter(Duration::from_secs(3600));
        let d = deadline();
        let _inner = RequestScope::enter_until(None);
        assert_eq!(deadline(), d);
    }
}
