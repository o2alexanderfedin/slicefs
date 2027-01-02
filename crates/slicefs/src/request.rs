//! One deadline for each request job (Phase 44, CORR-03; sliding since
//! Phase 69).
//!
//! A request job runs inside one [`RequestScope`] that holds one deadline,
//! `stall_limit` (`mount.stall_limit`, default 60 s) after the job starts.
//! The waits of the request read it: the wait for a step in flight
//! (`CellGuard::wait_step`), the retries after a busy store
//! (`handlers::busy_retrying`, `handle_write_retrying`) and the wait for the
//! commit gate (`SliceFsFilesystem::gate_shared_bounded`). The deadline
//! slides: each change of the store progress (or of the waited step) that a
//! wait of the request sees ([`Patience::check`]) moves it to `stall_limit`
//! after that time ([`Deadline::extend`]). The deadline keeps the progress
//! count that the request saw last, so progress that came while no wait ran
//! (before the first wait, or between two waits) moves it when the next
//! wait starts ([`Patience::start`]). So a request ends with EIO at its
//! deadline only after `stall_limit` with no progress. The bound of the
//! request pool (`pool::SUBMIT_WAIT`, `pool::DRAIN_WAIT`) holds because each
//! wait of a job ends at most `stall_limit` after the last progress it saw,
//! and each progress that a wait sees ticks the pool watchdog.
//!
//! Code that runs with no scope (the test harness, the flusher, the commit
//! timer, replay) has no deadline here, and nor has a request that runs
//! under [`without_deadline`] (`release`, `releasedir`). A step wait, a busy
//! retry or a wait for the commit gate in such code still ends after
//! `stall_limit` with no store progress, and counts `step_wait`,
//! `busy_limit` or `gate_deadline`.
//!
//! The deadline is a time on the clock of the mount (Phase 45, VT-01:
//! `SliceFsFilesystem::clock`), and it carries that clock ([`Deadline`]). A
//! deadline that a request thread reads and another thread enters (the retry
//! thread of a parked request) is so read on the same clock, and the two
//! share one time. With a clock that a test moves, the deadline passes when
//! the test moves the clock, and the pauses of a request wait on that clock
//! ([`pause_watch`], which a stop ends early).

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chunk_store::sync::{SyncWait, WaitEnd};
use storage_engine::{Clock, Stall, StopFlag};

use crate::content::Content;

/// The deadline of a request: a time on a clock, with that clock. All reads
/// of the time for a deadline are on its own clock.
///
/// The deadline slides (Phase 69): [`Deadline::extend`] moves it to `now +
/// limit` when a wait of the request sees progress of the store. The time
/// is shared: every clone (the request thread, a park item, the retry
/// thread) sees one time, and an `extend` on any clone moves it for all.
/// `extend` acts on the deadline of the current scope only. A nested scope
/// that keeps an earlier outer deadline (`RequestScope::enter_until`) holds
/// that outer deadline itself, so an `extend` in it moves the outer one; a
/// later inner deadline that was dropped is not extended. Production has no
/// nested scope (the pool job of `MountedFs::run` and `write_job` are two
/// separate paths); only tests nest.
///
/// The deadline also keeps the progress count of the store that the request
/// saw last ([`Deadline::seeing`], review CR-01): at its start, then at each
/// change that a wait saw. A wait that starts compares the count now with
/// it ([`Patience::start`]), so progress that came while no wait of the
/// request ran (before its first wait, or between two waits) moves the
/// deadline too.
#[derive(Clone)]
pub struct Deadline {
    clock: Arc<dyn Clock>,
    /// The time of the deadline on `clock`, in nanoseconds. It only goes up.
    at: Arc<AtomicU64>,
    /// The length that `extend` gives: zero for a deadline at a fixed time.
    limit: Duration,
    /// The progress count of the store that the request saw last, plus 1;
    /// 0: not known (a deadline made with no count). The count of the store
    /// only goes up, so this only goes up (`fetch_max`), and a clone on
    /// another thread that writes an older count cannot move it back.
    seen: Arc<AtomicU64>,
}

/// `d` in nanoseconds, `None` when it does not fit in a `u64` (more than
/// 584 years).
fn nanos(d: Duration) -> Option<u64> {
    u64::try_from(d.as_nanos()).ok()
}

impl Deadline {
    /// The deadline `limit` from now on `clock` (`None`: too far for the
    /// clock, no limit). Each `extend` moves it to `limit` after that time.
    pub fn after(clock: Arc<dyn Clock>, limit: Duration) -> Option<Deadline> {
        let at = nanos(clock.now().checked_add(limit)?)?;
        Some(Deadline { clock, at: Arc::new(AtomicU64::new(at)), limit, seen: Arc::new(AtomicU64::new(0)) })
    }

    /// The deadline at the time `at` of `clock`, with no length: an `extend`
    /// does not move it (a test builds a deadline that has passed with `at`
    /// zero, and it stays passed).
    pub fn at(clock: Arc<dyn Clock>, at: Duration) -> Deadline {
        Deadline { clock, at: Arc::new(AtomicU64::new(nanos(at).unwrap_or(u64::MAX))), limit: Duration::ZERO, seen: Arc::new(AtomicU64::new(0)) }
    }

    /// The deadline with `count` as the progress count of the store that the
    /// request saw at its start (`fuse_callbacks::request_scope`). With no
    /// count, the first wait of the request takes the count at its start as
    /// the base, and progress before that wait does not move the deadline.
    pub fn seeing(self, count: u64) -> Deadline {
        self.seen.fetch_max(count.saturating_add(1), Ordering::AcqRel);
        self
    }

    /// Record `count` as the progress count that the request saw last. True
    /// when the deadline knew an earlier count that is lower: the store made
    /// progress that no wait of the request saw. With no known count it only
    /// records `count` (false).
    fn saw(&self, count: u64) -> bool {
        let new = count.saturating_add(1);
        let old = self.seen.fetch_max(new, Ordering::AcqRel);
        old != 0 && old < new
    }

    /// The clock of the deadline.
    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// The time of the deadline on its clock.
    pub fn time(&self) -> Duration {
        Duration::from_nanos(self.at.load(Ordering::Acquire))
    }

    /// Move the deadline to `limit` after `now` (a time on its clock): a
    /// wait of the request saw progress at `now`. It never moves back, and
    /// every clone sees the new time. A deadline with no length
    /// ([`Deadline::at`]) does not move.
    pub fn extend(&self, now: Duration) {
        if self.limit.is_zero() {
            return;
        }
        let to = now.checked_add(self.limit).and_then(nanos).unwrap_or(u64::MAX);
        self.at.fetch_max(to, Ordering::AcqRel);
    }

    /// The time that is left to the deadline, zero after it.
    pub fn remaining(&self) -> Duration {
        self.time().saturating_sub(self.clock.now())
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
        let first = if self.same_clock(&other) { self.time() <= other.time() } else { self.remaining() <= other.remaining() };
        if first { self } else { other }
    }
}

impl PartialEq for Deadline {
    /// The same time on the same clock.
    fn eq(&self, other: &Deadline) -> bool {
        self.same_clock(other) && self.time() == other.time()
    }
}

impl std::fmt::Debug for Deadline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deadline").field("at", &self.time()).field("limit", &self.limit).finish_non_exhaustive()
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
/// ends at once (not for a wait from [`Patience::start_retry`] with `heed_stop` false). The deadline of the request wins a tie with the stall
/// limit.
pub(crate) struct Patience {
    content: Content,
    clock: Arc<dyn Clock>,
    stop: StopFlag,
    /// False for a wait that does not read `stop` ([`Self::start_retry`]
    /// with `heed_stop` false).
    heed_stop: bool,
    /// The no-progress rule over `epoch`.
    stall: Stall,
    /// The stall limit of `stall`.
    limit: Duration,
    deadline: Option<Deadline>,
    /// The part of the key that the last check saw (`None` before the first
    /// check: the first part is the start, not a change).
    part: Option<(usize, u64)>,
    /// The progress count of the store that the last check saw.
    count: u64,
    /// The activity count of the store (`ChunkStore::activity`, plan 71-18)
    /// in the same snapshot as `count`: a pack write that returned is
    /// progress before its end is counted (the gap of #851), and it is the
    /// key of a give-up.
    activity: u64,
    /// +1 at each change of the key that a check saw.
    epoch: u64,
}

impl Patience {
    /// A wait that starts now on the clock of `content`, with the stall
    /// limit `limit` and the deadline of the request, if any. Start it
    /// before the first attempt of the wait.
    ///
    /// Progress of the store since the count that the deadline saw last
    /// (review CR-01: progress that came while no wait of the request ran,
    /// before its first wait or between two waits) extends the deadline now
    /// and ticks the watchdog of the request pool, as a change that a check
    /// sees does.
    pub(crate) fn start(content: &Content, limit: Duration, deadline: Option<Deadline>) -> Patience {
        Patience::begin(content, limit, deadline, true, false)
    }

    /// The wait of a blocking busy retry ([`crate::handlers::retry_busy`]):
    /// [`Self::start`] that also starts in the state of an earlier give-up
    /// (plan 71-18). With `heed_stop` false the wait does not read the stop
    /// flag of the store: `check` and `stopped` never see a stop. That is
    /// for a retry that must end only at its limit `limit` (the final commit
    /// of an unmount after `destroy` set the own stop flag, D-17: the stall
    /// limit, or after a stop the unmount limit when it is below the stall
    /// limit, D-05 of Phase 73.1). It has the same
    /// start as `start`: one snapshot of the count and the clock (#853). When a wait on the store gave up at its stall limit and no
    /// upload of the store ended since then
    /// (`ChunkStore::in_give_up`), the stall of this wait is over at once:
    /// its first check after the first attempt gives `Stalled`, unless the
    /// count changed. The other waits of a request keep their own stall.
    pub(crate) fn start_retry(content: &Content, limit: Duration, deadline: Option<Deadline>, heed_stop: bool) -> Patience {
        Patience::begin(content, limit, deadline, heed_stop, true)
    }

    /// The body of [`Self::start`] and [`Self::start_retry`] (`in_give_up`: the wait starts in the state of
    /// an earlier give-up when the store is in it).
    fn begin(content: &Content, limit: Duration, deadline: Option<Deadline>, heed_stop: bool, in_give_up: bool) -> Patience {
        let clock = content.clock();
        // The count and the start of the stall as one snapshot (#853): a
        // change between the two reads is in the count, so the first check
        // does not take it for a change after the start.
        let ((count, activity), now) = storage_engine::progress_at(|| (content.progress(), content.activity()), &*clock);
        if let Some(d) = &deadline
            && d.saw(count)
        {
            d.extend(d.clock().now());
            crate::pool::tick();
        }
        // The mark is read after the count, and the count again after it: a
        // give-up pairs only with a count that did not change (plan 71-18).
        let given_up = in_give_up && content.in_give_up_at(activity);
        let stall = if given_up { Stall::given_up(0, now, limit) } else { Stall::new(0, now, limit) };
        Patience { content: Arc::clone(content), clock, stop: content.stop_flag(), heed_stop, stall, limit, deadline, part: None, count, activity, epoch: 0 }
    }

    /// True when `(part, count, activity)` is not the key of the last check. Each
    /// element is compared; a sum would hide a change (a new step token at
    /// 0 while the store count went up by the old token count).
    fn differs(&self, part: (usize, u64), count: u64, activity: u64) -> bool {
        count != self.count || activity != self.activity || self.part.is_some_and(|seen| seen != part)
    }

    /// One turn of the wait, with the part of the key of the wait
    /// ([`NO_PART`] for a wait with none). In this order: `Stopped` when the
    /// stop flag is set; a change of the key starts the time again and
    /// extends the deadline of the request ([`Deadline::extend`]: progress
    /// of the store or of the waited step gives the whole request a new
    /// stall limit); then `Deadline` when the deadline has passed, `Stalled`
    /// when the key did not change for the stall limit, else `Wait`.
    pub(crate) fn check(&mut self, part: (usize, u64)) -> Verdict {
        self.check_with(|| part)
    }

    /// [`Self::check`] with a part that the turn reads itself (the step token
    /// of a step wait). The key (the part and the store count) and the clock
    /// are read as one snapshot (`storage_engine::progress_at`, #853): a
    /// change of the key that came before the time of the check is seen in
    /// this check, also when a test moves the clock between the two reads.
    pub(crate) fn check_with(&mut self, part: impl Fn() -> (usize, u64)) -> Verdict {
        if self.stopped() {
            return Verdict::Stopped;
        }
        let ((part, count, activity), now) = storage_engine::progress_at(|| (part(), self.content.progress(), self.content.activity()), &*self.clock);
        if self.differs(part, count, activity) {
            self.epoch += 1;
            crate::pool::tick();
            // The progress gives the whole request a new stall limit. Before
            // the read of the deadline below: a change that this check sees
            // at the time of the deadline keeps the request alive. The time
            // is read on the clock of the deadline (review IN-04: in a mount
            // it is the clock of the store, but a scope can be on another).
            if let Some(d) = &self.deadline {
                d.saw(count);
                d.extend(d.clock().now());
            }
        }
        (self.part, self.count, self.activity) = (Some(part), count, activity);
        let stalled = self.stall.observe(self.epoch, now);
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
        self.differs(part, self.content.progress(), self.content.activity())
    }

    /// The time to the end of the wait if the key does not change: the
    /// earlier of the stall and the deadline.
    pub(crate) fn left(&self) -> Duration {
        let stall = self.stall.left(self.clock.now());
        self.deadline.as_ref().map_or(stall, |d| stall.min(d.remaining()))
    }

    /// Start the no-progress time again from now: for a wait that does not
    /// end at the stall (a parked release, D-06), after it counted a stall
    /// period. The limit and the deadline stay. The progress count of the
    /// store and the clock are read as one snapshot
    /// (`storage_engine::progress_at`, #853), as in `start`: a change that
    /// comes before the time of the restart is in the count, so the next
    /// check does not take it for a change after the restart.
    pub(crate) fn restart(&mut self) {
        let ((count, activity), now) = storage_engine::progress_at(|| (self.content.progress(), self.content.activity()), &*self.clock);
        (self.count, self.activity) = (count, activity);
        // A new period: the stall starts at `now`, whatever the last change.
        self.epoch += 1;
        self.stall.observe(self.epoch, now);
    }

    /// Records a give-up of this wait in the store (plan 71-18): the
    /// activity count that its last check saw (the progress count of that
    /// check did not change for the stall limit). For a
    /// busy retry whose tries met a busy store (so uploads were in flight
    /// and did not end): a later wait for an upload of the store that starts
    /// with this count ends at once. Not for the other waits of a request:
    /// their stall can come on a store with no upload in flight.
    pub(crate) fn note_give_up(&self) {
        self.content.note_give_up(self.activity);
    }

    /// The stall limit of the wait.
    pub(crate) fn limit(&self) -> Duration {
        self.limit
    }

    /// True when the stop flag of the store is set (never for a wait that
    /// does not read it, [`Self::start_retry`] with `heed_stop` false).
    pub(crate) fn stopped(&self) -> bool {
        self.heed_stop && self.stop.is_set()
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
pub(crate) const NO_PART: (usize, u64) = (0, 0);

/// A pause of `d` on `clock` that `cancel` can end early; true when it was
/// cancelled. For a wait loop that must see a stop at once: `clock.sleep`
/// on a manual clock ends only when a test moves the clock. `nap` is a
/// `SyncWait` that is never done: make one for each wait
/// (`SyncWait::default()`), not one for each pause. `cancel` runs with the
/// lock of `nap` held: it reads only atomics. Under `--cfg loom` it yields.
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

    /// True when this thread runs a request whose deadline has passed.
    fn expired() -> bool {
        remaining().is_some_and(|left| left.is_zero())
    }

    #[test]
    fn no_scope_has_no_limit() {
        assert_eq!(deadline(), None);
        assert_eq!(remaining(), None);
        assert!(!expired());
    }

    #[test]
    fn a_scope_gives_a_deadline_and_the_drop_removes_it() {
        {
            let _s = RequestScope::enter(sys(), Duration::from_secs(3600));
            assert!(deadline().is_some());
            assert!(!expired());
            let left = remaining().unwrap();
            assert!(left <= Duration::from_secs(3600));
            assert!(left >= Duration::from_secs(1));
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
    fn a_passed_deadline_leaves_no_time() {
        let _s = RequestScope::enter(sys(), Duration::ZERO);
        assert!(expired());
        assert_eq!(remaining(), Some(Duration::ZERO));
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
    // ── The sliding deadline (Plan 69-03) ────────────────────────────────────

    /// A clone of a deadline shares its time: an `extend` on the clone (the
    /// retry thread, a park item) moves the deadline of the request too.
    #[test]
    fn a_deadline_extend_is_seen_by_every_clone() {
        let clock = ManualClock::new();
        let d = Deadline::after(clock.clone(), Duration::from_secs(60)).unwrap();
        let c = d.clone();
        clock.advance(Duration::from_secs(30));
        c.extend(clock.now());
        assert_eq!(d.time(), Duration::from_secs(90), "the original sees the extend of its clone");
        assert_eq!(c.time(), Duration::from_secs(90));
        assert_eq!(d, c, "one time on one clock");
    }

    /// `extend` with an earlier `now` keeps the later time.
    #[test]
    fn a_deadline_never_moves_back() {
        let clock = ManualClock::new();
        let d = Deadline::after(clock.clone(), Duration::from_secs(60)).unwrap();
        clock.advance(Duration::from_secs(30));
        d.extend(clock.now());
        assert_eq!(d.time(), Duration::from_secs(90));
        d.extend(Duration::from_secs(10));
        assert_eq!(d.time(), Duration::from_secs(90), "an earlier now does not move the deadline back");
        d.extend(Duration::ZERO);
        assert_eq!(d.time(), Duration::from_secs(90));
    }

    /// A deadline at a time (a test deadline that has passed) has no
    /// length: it stays passed after an `extend`, and its time does not move
    /// (review IN-03).
    #[test]
    fn a_passed_test_deadline_stays_passed_after_extend() {
        let clock = ManualClock::new();
        clock.advance(Duration::from_secs(5));
        let d = Deadline::at(clock.clone(), Duration::ZERO);
        assert!(d.passed());
        d.extend(clock.now());
        assert!(d.passed(), "a deadline with no length stays passed");
        assert_eq!(d.remaining(), Duration::ZERO);
        assert_eq!(d.time(), Duration::ZERO, "an extend does not move a deadline with no length");
    }

    /// A change of the store progress that a check sees gives the deadline a
    /// whole limit again from that time; a check with no change does not
    /// move it.
    #[test]
    fn patience_extends_the_deadline_on_progress() {
        let st = store();
        let d = Deadline::after(st.manual.clone(), LIMIT).unwrap();
        let mut p = Patience::start(&st.content, LIMIT, Some(d.clone()));
        st.manual.advance(Duration::from_secs(30));
        assert_eq!(p.check(NO_PART), Verdict::Wait);
        assert_eq!(d.remaining(), Duration::from_secs(30), "no change: the deadline does not move");
        st.bump(1);
        assert_eq!(p.check(NO_PART), Verdict::Wait);
        assert_eq!(d.remaining(), LIMIT, "a change: a whole limit from now");
        st.manual.advance(Duration::from_secs(10));
        assert_eq!(p.check(NO_PART), Verdict::Wait);
        assert_eq!(d.remaining(), Duration::from_secs(50), "no change: the deadline does not move");
    }

    /// A change that a check sees when the deadline is due at that same
    /// time moves the deadline first: the wait goes on.
    #[test]
    fn patience_extends_the_deadline_before_it_reads_it() {
        let st = store();
        let d = Deadline::after(st.manual.clone(), LIMIT).unwrap();
        let mut p = Patience::start(&st.content, LIMIT, Some(d.clone()));
        st.manual.advance(Duration::from_secs(50));
        st.bump(1);
        st.manual.advance(Duration::from_secs(10));
        assert_eq!(p.check(NO_PART), Verdict::Wait, "the change came before the deadline");
        assert_eq!(d.remaining(), LIMIT);
    }

    /// Review IN-04: a deadline on another clock than the store is
    /// extended with the time of its own clock.
    #[test]
    fn patience_extends_the_deadline_on_the_clock_of_the_deadline() {
        let st = store();
        let other = ManualClock::new();
        other.advance(Duration::from_secs(1000));
        let d = Deadline::after(other.clone(), LIMIT).unwrap();
        let mut p = Patience::start(&st.content, LIMIT, Some(d.clone()));
        other.advance(Duration::from_secs(30));
        st.manual.advance(Duration::from_secs(30));
        st.bump(1);
        assert_eq!(p.check(NO_PART), Verdict::Wait);
        assert_eq!(d.time(), Duration::from_secs(1090), "a whole limit from the time of the clock of the deadline");
    }

    // ── Progress between two waits (review CR-01) ───────────────────────────

    /// Progress of the store between two waits of a request (no wait ran):
    /// the second wait sees it at its start, the deadline gets a whole limit
    /// from that time, and the pool watchdog ticks once.
    #[test]
    fn a_wait_that_starts_after_unseen_progress_extends_the_deadline() {
        let st = store();
        let d = Deadline::after(st.manual.clone(), LIMIT).unwrap().seeing(st.content.progress());
        let record = Arc::new(crate::pool::Progress::default());
        crate::pool::with_current_progress(&record, || {
            let mut first = Patience::start(&st.content, LIMIT, Some(d.clone()));
            st.manual.advance(Duration::from_secs(10));
            assert_eq!(first.check(NO_PART), Verdict::Wait);
            drop(first);
            st.manual.advance(Duration::from_secs(20));
            st.bump(1);
            st.manual.advance(Duration::from_secs(20));
            assert_eq!(d.remaining(), Duration::from_secs(10), "no wait ran: the deadline did not move yet");
            let _second = Patience::start(&st.content, LIMIT, Some(d.clone()));
            assert_eq!(d.remaining(), LIMIT, "the second wait saw the progress at its start");
            assert_eq!(record.read().0, 1, "the progress that the start saw ticks the pool once");
        });
    }

    /// Progress that the first wait saw (and extended for) is not seen again
    /// by the second wait: with no new progress the deadline does not move
    /// at its start.
    #[test]
    fn progress_seen_by_one_wait_does_not_extend_again_at_the_next_wait() {
        let st = store();
        let d = Deadline::after(st.manual.clone(), LIMIT).unwrap().seeing(st.content.progress());
        let mut first = Patience::start(&st.content, LIMIT, Some(d.clone()));
        st.manual.advance(Duration::from_secs(10));
        st.bump(1);
        assert_eq!(first.check(NO_PART), Verdict::Wait);
        assert_eq!(d.time(), Duration::from_secs(70), "the first wait saw the progress at 10 s");
        drop(first);
        st.manual.advance(Duration::from_secs(30));
        let _second = Patience::start(&st.content, LIMIT, Some(d.clone()));
        assert_eq!(d.time(), Duration::from_secs(70), "no new progress: the second start does not move the deadline");
    }

    /// The count that the request saw at its start is the base: progress
    /// before the first wait moves the deadline at the start of that wait.
    /// A deadline with no count takes the count at the first wait as the
    /// base and does not move.
    #[test]
    fn the_first_wait_compares_with_the_count_at_the_request_start() {
        let st = store();
        let known = Deadline::after(st.manual.clone(), LIMIT).unwrap().seeing(st.content.progress());
        let unknown = Deadline::after(st.manual.clone(), LIMIT).unwrap();
        st.manual.advance(Duration::from_secs(40));
        st.bump(1);
        st.manual.advance(Duration::from_secs(10));
        let _a = Patience::start(&st.content, LIMIT, Some(known.clone()));
        let _b = Patience::start(&st.content, LIMIT, Some(unknown.clone()));
        assert_eq!(known.time(), Duration::from_secs(110), "the progress before the first wait moves a deadline with a base");
        assert_eq!(unknown.time(), LIMIT, "a deadline with no base takes the count now as its base, and does not move");
        st.bump(1);
        let _c = Patience::start(&st.content, LIMIT, Some(unknown.clone()));
        assert_eq!(unknown.time(), Duration::from_secs(110), "after that it sees progress as a deadline with a base does");
    }

    /// A clone on another thread that records an older count cannot move
    /// the count back: the next start does not see that progress again.
    #[test]
    fn the_seen_count_never_moves_back() {
        let st = store();
        let d = Deadline::after(st.manual.clone(), LIMIT).unwrap().seeing(5);
        assert!(!d.clone().saw(3), "an older count is no progress");
        assert!(!d.saw(5), "the same count is no progress");
        assert!(d.saw(6), "a higher count is progress");
        assert!(!d.saw(5), "the count did not move back to 5");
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

    /// A store clock that passes each call to a `ManualClock` and, when
    /// armed, adds 1 to a counter inside the next `now()`, before it reads the
    /// time: a change that comes between the read of the key of a wait and
    /// its read of the clock.
    struct BumpClock {
        clock: Arc<ManualClock>,
        armed: std::sync::Mutex<Option<Arc<AtomicU64>>>,
    }

    impl Clock for BumpClock {
        fn now(&self) -> Duration {
            if let Some(c) = self.armed.lock().unwrap().take() {
                c.fetch_add(1, Ordering::AcqRel);
            }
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
        fn track(&self, name: &str) -> Option<Box<dyn storage_engine::LoopTrack>> {
            self.clock.track(name)
        }
    }

    /// #853: a check reads its key (the store count and the part) and the
    /// clock as one snapshot. In the check at the stall limit, a change of
    /// the key comes between the two reads (the clock of the test adds 1
    /// inside `now()`): the change came before the time that the check
    /// reads, so the check must see it and give `Wait`, not a false
    /// `Stalled`. The same for the part of a step wait (`check_with`). The
    /// busy retry, the gate wait, the retry park and the step wait all use
    /// this check.
    #[test]
    fn patience_sees_a_change_between_its_reads_of_the_key_and_the_clock() {
        let dir = tempfile::tempdir().unwrap();
        let manual = ManualClock::new();
        let bump = Arc::new(BumpClock { clock: manual.clone(), armed: std::sync::Mutex::new(None) });
        let mut engine = chunk_store::engine::dir_store(dir.path()).unwrap();
        engine.clock = bump.clone();
        let progress = Arc::clone(&engine.progress);
        let content: Content = Arc::new(chunk_store::ChunkStore::new(engine, metadata::refs::options()).unwrap());
        let mut p = Patience::start(&content, LIMIT, None);
        manual.advance(LIMIT);
        *bump.armed.lock().unwrap() = Some(Arc::clone(&progress));
        assert_eq!(p.check(NO_PART), Verdict::Wait, "the store count moved before the time that the check read");
        // The part of a step wait: its first check starts the time.
        let token = Arc::new(AtomicU64::new(5));
        let part = || (1, token.load(Ordering::Acquire));
        assert_eq!(p.check_with(part), Verdict::Wait);
        manual.advance(LIMIT);
        *bump.armed.lock().unwrap() = Some(Arc::clone(&token));
        assert_eq!(p.check_with(part), Verdict::Wait, "the part moved before the time that the check read");
        // The start: a change between its read of the count and its read of
        // the clock is a change before the start, not after it. With no later
        // change the wait stalls at exactly the limit, not one limit later.
        *bump.armed.lock().unwrap() = Some(Arc::clone(&progress));
        let mut p = Patience::start(&content, LIMIT, None);
        manual.advance(LIMIT);
        assert_eq!(p.check(NO_PART), Verdict::Stalled, "a change in the start is not a change after the start");
    }

    /// #853, M45: `restart` reads the store count and the clock as one
    /// snapshot. The wait saw one change before (its epoch is not 0) and
    /// then stalled. In the restart the clock of the test adds 1 to the
    /// store count inside `now()`: that change came before the time of the
    /// restart, so with no later change the next check gives `Stalled` at
    /// exactly the restart time + the limit, not one limit later.
    #[test]
    fn patience_restart_reads_the_count_and_the_clock_as_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let manual = ManualClock::new();
        let bump = Arc::new(BumpClock { clock: manual.clone(), armed: std::sync::Mutex::new(None) });
        let mut engine = chunk_store::engine::dir_store(dir.path()).unwrap();
        engine.clock = bump.clone();
        let progress = Arc::clone(&engine.progress);
        let content: Content = Arc::new(chunk_store::ChunkStore::new(engine, metadata::refs::options()).unwrap());
        let mut p = Patience::start(&content, LIMIT, None);
        progress.fetch_add(1, Ordering::AcqRel);
        assert_eq!(p.check(NO_PART), Verdict::Wait, "the rig: one change before the stall");
        manual.advance(LIMIT);
        assert_eq!(p.check(NO_PART), Verdict::Stalled, "the rig: the stall");
        *bump.armed.lock().unwrap() = Some(Arc::clone(&progress));
        p.restart();
        manual.advance(LIMIT - NS);
        assert_eq!(p.check(NO_PART), Verdict::Wait, "no stall before the restart time + the limit");
        manual.advance(NS);
        assert_eq!(p.check(NO_PART), Verdict::Stalled, "a change in the restart is not a change after the restart: the stall is at exactly the restart time + the limit");
    }

    /// #853, M46: the `Patience` that does not read the stop flag (the retry
    /// of a commit, Plan 71-08) reads the store count and the clock at its
    /// start as one snapshot, as `start` does. The stop flag of the store is
    /// set, and the clock of the test adds 1 to the store count inside the
    /// `now()` of the start. That change came before the start, so with no
    /// later change the check at the limit gives `Stalled`: not `Wait` (a
    /// change after the start, from two plain reads), and not `Stopped` (the
    /// stop flag is not read).
    #[test]
    fn patience_start_heedless_reads_the_count_and_the_clock_as_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let manual = ManualClock::new();
        let bump = Arc::new(BumpClock { clock: manual.clone(), armed: std::sync::Mutex::new(None) });
        let mut engine = chunk_store::engine::dir_store(dir.path()).unwrap();
        engine.clock = bump.clone();
        let progress = Arc::clone(&engine.progress);
        let content: Content = Arc::new(chunk_store::ChunkStore::new(engine, metadata::refs::options()).unwrap());
        content.stop_flag().stop_own();
        *bump.armed.lock().unwrap() = Some(Arc::clone(&progress));
        let mut p = Patience::start_retry(&content, LIMIT, None, false);
        assert!(!p.stopped(), "the wait does not read the stop flag");
        manual.advance(LIMIT - NS);
        assert_eq!(p.check(NO_PART), Verdict::Wait, "no stall before the limit");
        manual.advance(NS);
        assert_eq!(p.check(NO_PART), Verdict::Stalled, "a change in the start is not a change after the start, and the stop flag is not read");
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
