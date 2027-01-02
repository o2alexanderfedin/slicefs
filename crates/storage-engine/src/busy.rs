//! The busy-source counters of one `App`.

use std::sync::atomic::{AtomicU64, Ordering};

/// How often each source of a busy or deadline error gave its error.
///
/// The one attribution rule: each field counts the outcomes of its source (an
/// outcome, not a request; a request that retries can count more than once).
/// Each exit counts exactly one field. The counters are in memory only. They
/// are process-wide for one `App`: all stores that the `App` opens, also the
/// collector store.
///
/// - `slot_wait`: an engine put waited for a free upload slot and gave
///   `Busy`, at one of two exits: the stall (no upload of the store ended
///   for `Tuning::slot_stall`) or the hand-back of a caller that tries
///   again by itself: a park, or the final commit of an unmount (see
///   `HandBack`).
/// - `step_wait`: a wait for the step of another request saw no progress
///   of the store or of the step for `stall_limit`.
/// - `step_tries`: counted only with `write.step_fallback = off`: `STEP_TRIES`
///   (16) dropped steps in a row at one of the four sites (the in-order and
///   cap steps of a write, the drain of lined-up pending writes, the size
///   change). The hard-cap site after the apply does not fail the write. With
///   the fallback on, no site gives up, so this counter stays at 0.
/// - `request_deadline`: a wait or a busy retry ended because the request
///   deadline passed.
/// - `gate_deadline`: the commit-gate wait of a request ended at its deadline.
/// - `parked_queue_space`: a wait for space in the retry park ended after
///   `stall_limit` with no store progress, or at the request deadline (a
///   closed park and a stop count nothing).
/// - `busy_limit`: a busy retry or a parked request ended after
///   `stall_limit` with no store progress while the request deadline had
///   not passed.
///
/// When one condition tests both the deadline and the limit, the deadline
/// wins. A shutdown exit counts nothing.
///
/// The last two fields are not busy sources. They count the steps of the
/// pessimistic step fallback (#655), and an exit of a call does not count
/// them:
///
/// - `steps_dropped`: an unlocked write step was dropped (the state it checked
///   changed while its I/O ran), at each of the four sites that count drops in
///   a row, in both modes (`off` and the fallback). A step of the rules that
///   have no count of drops (the over-limit step and the budget step after the
///   apply) counts nothing.
/// - `step_fallbacks`: a locked fallback step ran, after the policy asked for
///   it (one per locked step, also for a read-only step such as the content
///   check).
#[derive(Debug, Default)]
pub struct BusyCounters {
    pub slot_wait: AtomicU64,
    pub step_wait: AtomicU64,
    pub step_tries: AtomicU64,
    pub request_deadline: AtomicU64,
    pub gate_deadline: AtomicU64,
    pub parked_queue_space: AtomicU64,
    pub busy_limit: AtomicU64,
    pub steps_dropped: AtomicU64,
    pub step_fallbacks: AtomicU64,
}

/// The values of [`BusyCounters`] at one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BusySnapshot {
    pub slot_wait: u64,
    pub step_wait: u64,
    pub step_tries: u64,
    pub request_deadline: u64,
    pub gate_deadline: u64,
    pub parked_queue_space: u64,
    pub busy_limit: u64,
    pub steps_dropped: u64,
    pub step_fallbacks: u64,
}

impl BusyCounters {
    /// The values now. Each field is read on its own (relaxed).
    pub fn snapshot(&self) -> BusySnapshot {
        BusySnapshot {
            slot_wait: self.slot_wait.load(Ordering::Relaxed),
            step_wait: self.step_wait.load(Ordering::Relaxed),
            step_tries: self.step_tries.load(Ordering::Relaxed),
            request_deadline: self.request_deadline.load(Ordering::Relaxed),
            gate_deadline: self.gate_deadline.load(Ordering::Relaxed),
            parked_queue_space: self.parked_queue_space.load(Ordering::Relaxed),
            busy_limit: self.busy_limit.load(Ordering::Relaxed),
            steps_dropped: self.steps_dropped.load(Ordering::Relaxed),
            step_fallbacks: self.step_fallbacks.load(Ordering::Relaxed),
        }
    }
}
