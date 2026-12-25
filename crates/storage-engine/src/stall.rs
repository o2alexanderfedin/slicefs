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

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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
