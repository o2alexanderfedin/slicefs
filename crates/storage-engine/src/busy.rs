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
///   for `Tuning::slot_stall`) or the hand-back of a caller with a park
///   (see `HandBack`).
/// - `step_wait`: a wait for the step of another request saw no progress
///   of the store or of the step for `stall_limit`.
/// - `step_tries`: `STEP_TRIES` steps in a row were dropped (the hard-cap
///   site does not fail the write).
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
#[derive(Debug, Default)]
pub struct BusyCounters {
    pub slot_wait: AtomicU64,
    pub step_wait: AtomicU64,
    pub step_tries: AtomicU64,
    pub request_deadline: AtomicU64,
    pub gate_deadline: AtomicU64,
    pub parked_queue_space: AtomicU64,
    pub busy_limit: AtomicU64,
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
        }
    }
}
