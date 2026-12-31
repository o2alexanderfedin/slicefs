//! The request worker pool of a mount (Phase 21).
//!
//! The FUSE reader thread gives each request job to a pool of worker
//! threads (`slicefs-worker-<k>`). The queue is bounded in slots and in
//! payload bytes, so the memory that waits in the queue stays bounded: when
//! it is full, `submit` blocks the reader, and the kernel holds the next
//! requests. With one worker there is no pool: the request runs on the
//! reader thread.
//!
//! This module has no fuser type. The queue lock is a std mutex with no
//! rank: it is held only to move a job in or out, never while a job runs.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicU64 as StdU64, AtomicUsize as StdUsize};
use std::sync::Arc;
use std::time::Duration;

use chunk_store::sync::raw::atomic::{AtomicU64, AtomicUsize, Ordering};
use chunk_store::sync::raw::thread::JoinHandle;
use chunk_store::sync::raw::{Condvar, Mutex, MutexGuard, PoisonError};
use storage_engine::{Clock, SliceScope, SystemClock};

/// The most workers by default on Linux (owner answer, 2026-11-23).
/// CAP_MIB was measured with 4 writers, and each busy worker adds memory.
/// An explicit `--workers` value may be higher.
pub const DEFAULT_WORKERS_MAX: usize = 8;

/// The most workers by default on macOS (FSKit). On a 32-CPU Mac, 4 clients
/// on 256 MiB files (2026-12-15): against 1 worker, writes 1.16x at 2, 1.36x
/// at 4 and 1.40x at 8 workers; reads 1.19x to 1.23x from 2 workers on; the
/// peak memory did not grow. 8 workers add 3 % over 4, so the cap is 4.
pub const DEFAULT_WORKERS_MAX_MACOS: usize = 4;

/// The longest time that `submit` waits for space in the queue with no
/// progress of the workers; then the daemon aborts. A slot frees only when a
/// job ends, so a full queue with no progress for this long means that the
/// workers are stuck.
///
/// Progress is any of these (see [`Progress`]): a job ends; a store put or
/// read on a worker; a wait of a request that saw the store progress or the
/// waited step move (`request::Patience`); a `flush_wal` in flight
/// (`uninterruptible`). A slow daemon that still moves does not abort. This value is not
/// raised: one job with no progress ends by itself. Its request deadline
/// slides only while the store makes progress, and each such progress ticks
/// this watchdog. The two bounds, with the default `stall_limit` of 60 s:
/// - a write, flush, fsync or release job: `stall_limit` + one engine slot
///   wait that ends at the hand-back of 10 s (`retry::SLOT_YIELD`) + the
///   0.2 s throttle wait = 70.2 s. A release job ends at its hand-back: then
///   it parks the rest of its work and replies (D-07);
/// - a job with no park that puts (a truncate): `stall_limit` + one engine
///   slot wait that ends at the stall limit (`Tuning::slot_stall`, 60 s) +
///   0.2 s = 120.2 s (on the system clock up to 1 s more: each slice of the
///   slot wait lasts at most 1 s).
///
/// Its store work and its `flush_wal` come in addition, and they count as
/// progress. `check_stall_limit` keeps this value above 3 x `stall_limit`.
/// A program can set `Tuning::slot_stall` itself; `check_slot_stall` refuses
/// a mount whose value is 0 or above `STALL_LIMIT_MAX` (66 s), so the second
/// bound stays below this value.
pub const SUBMIT_WAIT: Duration = Duration::from_secs(200);

/// The longest time that the drain at unmount waits for the workers with no
/// progress; then the daemon aborts. The same progress and the same sum as
/// `SUBMIT_WAIT`.
pub const DRAIN_WAIT: Duration = Duration::from_secs(200);

/// The most `--workers` that the CLI accepts: a value that no system can
/// run. The real worker count has no other limit (owner decision). A larger
/// value is refused before anything starts (issue #174, IN-05).
pub const WORKERS_LIMIT: usize = 65_536;

/// The most payload bytes in the queue. One job that is larger is
/// admitted when the queue is empty.
pub const QUEUE_BYTES: usize = 8 << 20;

/// A waiter wakes at least this often.
const WAIT_SLICE: Duration = Duration::from_secs(1);

/// `submit` prints one warning when it waits this long.
const SUBMIT_WARN: Duration = Duration::from_secs(10);

/// One request job. It sends its own reply.
pub type Job = Box<dyn FnOnce() + Send + 'static>;

/// What shows that the workers of one mount are alive. `submit` and the
/// drain abort only when none of it moves for `SUBMIT_WAIT` / `DRAIN_WAIT`.
/// One mount has one record (`Pool::progress`).
///
/// The counts are std atomics also under `--cfg loom`: they only feed the
/// no-progress decision, which the models do not cover (they have no real
/// time), and a modeled atomic here would add switch points to every model
/// of the pool.
pub struct Progress {
    /// Ticks: a job ended, a wait of a request saw the store progress or the
    /// waited step move (`request::Patience`), a `flush_wal` ended.
    ticks: StdU64,
    /// Store puts and reads on the threads that run jobs
    /// (`chunk_store::with_progress`).
    store_ticks: Arc<StdU64>,
    /// Calls of work with no time limit of its own that are in flight now
    /// (`uninterruptible`, `flush_wal`): while it is above 0 there is progress.
    uninterruptible: StdUsize,
}

impl Default for Progress {
    fn default() -> Self {
        Progress { ticks: StdU64::new(0), store_ticks: Arc::new(StdU64::new(0)), uninterruptible: StdUsize::new(0) }
    }
}

impl Progress {
    /// The three values for `Watch::check`.
    pub(crate) fn read(&self) -> (u64, u64, usize) {
        (
            self.ticks.load(Ordering::Relaxed),
            self.store_ticks.load(Ordering::Relaxed),
            self.uninterruptible.load(Ordering::Relaxed),
        )
    }
}

/// What `Watch::check` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Keep waiting.
    Wait,
    /// No progress for the whole limit: stop waiting (the caller aborts).
    Abort,
}

/// The decision of a wait with no progress: `since` is the last time that
/// the counts moved. The times are on one clock (the clock of the pool or of
/// the park). A pure type: the tests give it times of their own.
pub(crate) struct Watch {
    seen: (u64, u64),
    since: Duration,
}

impl Watch {
    /// A watch that starts at `now` with these counts.
    pub(crate) fn new(ticks: u64, store_ticks: u64, now: Duration) -> Watch {
        Watch { seen: (ticks, store_ticks), since: now }
    }

    /// A watch that starts now with the counts of `p`. The counts and the
    /// time are one snapshot (`storage_engine::progress_at`, #853): a change
    /// between the read of the counts and the read of the clock is a change
    /// before the start, not a change after it. It returns the start time.
    pub(crate) fn start(clock: &dyn Clock, p: &Progress) -> (Watch, Duration) {
        let ((t, st, _), now) = storage_engine::progress_at(|| p.read(), clock);
        (Watch::new(t, st, now), now)
    }

    /// A change of a count, or work in flight (`uninterruptible > 0`), is
    /// progress: it moves `since` to `now`. `Abort` only when `limit` has
    /// passed since `since`.
    pub(crate) fn check(&mut self, ticks: u64, store_ticks: u64, uninterruptible: usize, now: Duration, limit: Duration) -> Verdict {
        if (ticks, store_ticks) != self.seen || uninterruptible > 0 {
            self.seen = (ticks, store_ticks);
            self.since = now;
        }
        if now.saturating_sub(self.since) >= limit { Verdict::Abort } else { Verdict::Wait }
    }

    /// The time to the abort, if nothing moves from `now`.
    pub(crate) fn left(&self, now: Duration, limit: Duration) -> Duration {
        limit.saturating_sub(now.saturating_sub(self.since))
    }

    /// `check` with the counts of `p` and the time of `clock` (the clock that
    /// the watch started on). It returns the time that it read. The counts
    /// and the time are one snapshot (`storage_engine::progress_at`, #853):
    /// a tick between the read of the counts and the read of the clock is in
    /// the counts, so a check at the limit does not abort on old counts.
    pub(crate) fn check_now(&mut self, clock: &dyn Clock, p: &Progress, limit: Duration) -> (Verdict, Duration) {
        let ((t, st, u), now) = storage_engine::progress_at(|| p.read(), clock);
        (self.check(t, st, u, now, limit), now)
    }
}

#[cfg(not(loom))]
thread_local! {
    /// The progress record of the pool whose job runs on this thread.
    static CURRENT: std::cell::RefCell<Option<Arc<Progress>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` as a job of the pool with the record `p`: store puts and reads
/// on this thread count in it (`chunk_store::with_progress`), and `tick` and
/// `uninterruptible` find it. The outer record comes back when `f` returns,
/// also on a panic. Under `--cfg loom` it runs `f` only: loom threads can
/// share one OS thread, so a thread-local is not a per-thread value there.
pub fn with_current_progress<R>(p: &Arc<Progress>, f: impl FnOnce() -> R) -> R {
    #[cfg(loom)]
    {
        let _ = p;
        f()
    }
    #[cfg(not(loom))]
    {
        struct Restore(Option<Arc<Progress>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let old = self.0.take();
                CURRENT.with(|c| *c.borrow_mut() = old);
            }
        }
        let _restore = Restore(CURRENT.with(|c| c.borrow_mut().replace(Arc::clone(p))));
        chunk_store::with_progress(&p.store_ticks, f)
    }
}

/// The record of the job that runs on this thread, if any.
fn current() -> Option<Arc<Progress>> {
    #[cfg(loom)]
    {
        None
    }
    #[cfg(not(loom))]
    {
        CURRENT.with(|c| c.borrow().clone())
    }
}

/// Count one tick of progress for the job on this thread (nothing, if this
/// thread runs no job of a pool).
pub fn tick() {
    if let Some(p) = current() {
        p.ticks.fetch_add(1, Ordering::Relaxed);
    }
}

/// Run `f`, a call with no time limit of its own (`flush_wal`), as progress:
/// while it runs, the watch of the pool does not count the time. It ticks when
/// it ends, also on a panic. A thread that runs no job of a pool: just `f`.
pub fn uninterruptible<R>(f: impl FnOnce() -> R) -> R {
    struct End(Option<Arc<Progress>>);
    impl Drop for End {
        fn drop(&mut self) {
            if let Some(p) = self.0.take() {
                p.ticks.fetch_add(1, Ordering::Relaxed);
                p.uninterruptible.fetch_sub(1, Ordering::Relaxed);
            }
        }
    }
    let cur = current();
    if let Some(p) = &cur {
        p.uninterruptible.fetch_add(1, Ordering::Relaxed);
    }
    let _end = End(cur);
    f()
}

/// The name prefixes of request threads: the fuser reader (`fuser-<i>`,
/// which also runs the requests with one worker), the pool workers, and the
/// retry thread of the park of busy-store requests (`retry::RetryPark`).
pub(crate) const REQUEST_THREADS: [&str; 3] = ["fuser-", "slicefs-worker-", "slicefs-retry-"];

/// Install the process-wide panic hook that aborts on a request thread
/// (POOL-03). Call it once before the mount; a second call does nothing.
///
/// The hook first calls the hook that was set before (the message and the
/// backtrace go to stderr). Then, when the panic is on a request thread, it
/// prints one line and calls `std::process::abort()`. The hook runs at the
/// panic point, before the unwind: the locks of the half-done request stay
/// held (no other request can use the half-done state), no reply is sent,
/// and fuser cannot drop its file system holder, whose drop calls
/// `destroy()` and would commit the half-done state. The next mount
/// replays the write log, which has only the records of finished requests.
///
/// Why not `catch_unwind` around each job: a catch runs after the unwind.
/// The unwind releases the locks (they have no poison), so other workers
/// can serve requests on the half-done state, and the drop of the reply
/// sends EIO for the half-done request.
///
/// Other threads (the flusher, the GC, the commit timer, test threads) keep
/// the default behavior: their panic does not abort (Phase 20: a flusher
/// panic wakes the throttled writers). An abort on a flusher panic is a
/// deferred item.
pub fn install_abort_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            prev(info);
            let t = std::thread::current();
            let name = t.name().unwrap_or("");
            if REQUEST_THREADS.iter().any(|p| name.starts_with(p)) {
                eprintln!("request thread {name} panicked: abort; the write log replays at the next mount");
                std::process::abort();
            }
        }));
    });
}

/// The default worker count for `cpus` CPUs: half, at least 1 and at most
/// `max`.
pub fn workers_for_cpus(cpus: usize, max: usize) -> usize {
    (cpus / 2).clamp(1, max)
}

/// The cap of the default worker count on this platform:
/// `DEFAULT_WORKERS_MAX_MACOS` on macOS, else `DEFAULT_WORKERS_MAX`.
pub fn default_workers_max() -> usize {
    if cfg!(target_os = "macos") {
        DEFAULT_WORKERS_MAX_MACOS
    } else {
        DEFAULT_WORKERS_MAX
    }
}

/// The worker count when `--workers` is not given: `workers_for_cpus` of the
/// available parallelism (1 if it is not known) with the platform cap.
pub fn default_workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| workers_for_cpus(n.get(), default_workers_max()))
}

struct Queued {
    job: Job,
    weight: usize,
    /// The time of the submit on the pool clock.
    submitted: Duration,
}

struct Queue {
    jobs: VecDeque<Queued>,
    bytes: usize,
    closed: bool,
    exited: usize,
}

struct Shared {
    q: Mutex<Queue>,
    not_empty: Condvar,
    not_full: Condvar,
    done: Condvar,
    slots: usize,
    max_bytes: usize,
    queue_now: AtomicUsize,
    queue_max: AtomicUsize,
    /// Submits that wait now for room in the queue.
    submits_waiting: AtomicUsize,
    jobs: AtomicU64,
    jobs_per_worker: Vec<AtomicU64>,
    max_weight: AtomicUsize,
    max_queue_wait_ms: AtomicU64,
    progress: Arc<Progress>,
    /// The clock of the mount: the no-progress watch, the waits and the
    /// queue wait metric read it.
    clock: Arc<dyn Clock>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.q.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The counters of a pool. They are cheap to read at any time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolStats {
    /// The number of worker threads.
    pub workers: usize,
    /// The jobs that ended.
    pub jobs: u64,
    /// The jobs in the queue now (not started).
    pub queue_now: usize,
    /// The most jobs that were in the queue at one time.
    pub queue_max: usize,
    /// The jobs that each worker ran, in worker order.
    pub jobs_per_worker: Vec<u64>,
    /// The largest payload weight of one job, in bytes.
    pub max_weight: usize,
    /// The longest time from a submit to the start of its job, in ms.
    pub max_queue_wait_ms: u64,
}

impl fmt::Display for PoolStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let per: Vec<String> = self.jobs_per_worker.iter().map(u64::to_string).collect();
        write!(
            f,
            "pool: workers={} jobs={} max_weight={} max_queue_wait_ms={} queue_max={} jobs_per_worker={}",
            self.workers,
            self.jobs,
            self.max_weight,
            self.max_queue_wait_ms,
            self.queue_max,
            per.join(",")
        )
    }
}

/// Counts a submit in its wait for room (`Shared::submits_waiting`) until
/// it is dropped (every exit of the wait).
struct SubmitWaiting<'a>(&'a AtomicUsize);

impl<'a> SubmitWaiting<'a> {
    fn enter(n: &'a AtomicUsize) -> Self {
        n.fetch_add(1, Ordering::Relaxed);
        SubmitWaiting(n)
    }
}

impl Drop for SubmitWaiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A pool of request worker threads with a bounded queue.
pub struct Pool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
    submit_wait: Duration,
}

impl Pool {
    /// A pool of `n` workers with max(2 x n, 4) slots, `QUEUE_BYTES` and
    /// `SUBMIT_WAIT`. A count whose slots do not fit in a `usize` is an error
    /// (no thread starts).
    pub fn new(n: usize) -> std::io::Result<Pool> {
        Pool::with_clock(n, Arc::new(SystemClock::default()))
    }

    /// `new` on `clock`, the clock of the mount (`SliceFsFilesystem::clock`):
    /// the no-progress watch of `submit` and of the drain, their waits and the
    /// queue wait metric read it. The limits are the same.
    pub fn with_clock(n: usize, clock: Arc<dyn Clock>) -> std::io::Result<Pool> {
        let Some(slots) = n.checked_mul(2) else {
            return Err(std::io::Error::other(format!("cannot start {n} request workers: the queue size does not fit in a number")));
        };
        Pool::build(n, slots.max(4), QUEUE_BYTES, SUBMIT_WAIT, clock)
    }

    /// The progress record of this pool. A thread that runs request work for
    /// the same mount (the retry thread, `retry::RetryPark`) runs it inside
    /// `with_current_progress` with this record, so the mount has one record.
    pub fn progress(&self) -> Arc<Progress> {
        Arc::clone(&self.shared.progress)
    }

    /// A pool of `n` workers (at least 1) with the given queue limits, on the
    /// system clock.
    pub fn with_limits(n: usize, slots: usize, bytes: usize, submit_wait: Duration) -> std::io::Result<Pool> {
        Pool::build(n, slots, bytes, submit_wait, Arc::new(SystemClock::default()))
    }

    /// `with_limits` on `clock`.
    fn build(n: usize, slots: usize, bytes: usize, submit_wait: Duration, clock: Arc<dyn Clock>) -> std::io::Result<Pool> {
        assert!(n >= 1 && slots >= 1, "a pool needs at least one worker and one slot");
        let shared = Arc::new(Shared {
            q: Mutex::new(Queue { jobs: VecDeque::new(), bytes: 0, closed: false, exited: 0 }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
            done: Condvar::new(),
            slots,
            max_bytes: bytes,
            queue_now: AtomicUsize::new(0),
            queue_max: AtomicUsize::new(0),
            submits_waiting: AtomicUsize::new(0),
            jobs: AtomicU64::new(0),
            jobs_per_worker: (0..n).map(|_| AtomicU64::new(0)).collect(),
            max_weight: AtomicUsize::new(0),
            max_queue_wait_ms: AtomicU64::new(0),
            progress: Arc::new(Progress::default()),
            clock,
        });
        // A spawn error drops `pool`: its Drop stops the workers that started.
        let mut pool = Pool { shared, workers: Vec::with_capacity(n), submit_wait };
        for k in 0..n {
            let shared = Arc::clone(&pool.shared);
            let h = chunk_store::sync::raw::thread::Builder::new()
                .name(format!("slicefs-worker-{k}"))
                .spawn(move || worker_loop(&shared, k))?;
            pool.workers.push(h);
        }
        Ok(pool)
    }

    /// Put `job` in the queue. `weight` is the payload bytes that the job
    /// owns (0 for most requests). Block while the queue has no free slot
    /// or the bytes would go above the bound; an empty queue always admits
    /// the job. The caller must hold no ranked lock. After `submit_wait`
    /// with no space and no progress of the workers (`Progress`), the daemon
    /// aborts (the write log replays at the next mount); a valid request
    /// never gets an error from here.
    pub fn submit(&self, weight: usize, job: Job) {
        debug_assert!(
            chunk_store::sync::rank::held().is_empty(),
            "pool submit with a lock held: {:?}",
            chunk_store::sync::rank::held()
        );
        let s = &*self.shared;
        let (mut watch, start) = Watch::start(&*s.clock, &s.progress);
        let mut last_warn = start;
        let mut q = s.lock();
        let scope = SliceScope::new(&*s.clock);
        // A test sees this submit in the wait (`test_submits_waiting`).
        let mut waiting = None;
        while !(q.jobs.is_empty() || (q.jobs.len() < s.slots && q.bytes.saturating_add(weight) <= s.max_bytes)) {
            waiting.get_or_insert_with(|| SubmitWaiting::enter(&s.submits_waiting));
            let (verdict, now) = watch.check_now(&*s.clock, &s.progress, self.submit_wait);
            if verdict == Verdict::Abort {
                eprintln!(
                    "[pool] the request queue stayed full for {} s with no progress: abort; the write log replays at the next mount",
                    self.submit_wait.as_secs()
                );
                std::process::abort();
            }
            if now.saturating_sub(last_warn) >= SUBMIT_WARN && now.saturating_sub(start) >= SUBMIT_WARN {
                eprintln!("[pool] WARNING: the request queue is full for {} s", now.saturating_sub(start).as_secs());
                last_warn = now;
            }
            q = s.not_full.wait_timeout(q, scope.slice(watch.left(now, self.submit_wait)).min(WAIT_SLICE)).unwrap_or_else(PoisonError::into_inner).0;
        }
        drop(scope);
        drop(waiting);
        q.jobs.push_back(Queued { job, weight, submitted: start });
        q.bytes += weight;
        let n = q.jobs.len();
        s.queue_now.store(n, Ordering::Relaxed);
        s.queue_max.fetch_max(n, Ordering::Relaxed);
        drop(q);
        s.not_empty.notify_one();
    }

    /// Test hook: the submits that wait now for room in the queue.
    pub fn test_submits_waiting(&self) -> usize {
        self.shared.submits_waiting.load(Ordering::Relaxed)
    }

    /// The counters now.
    pub fn stats(&self) -> PoolStats {
        let s = &*self.shared;
        PoolStats {
            workers: s.jobs_per_worker.len(),
            jobs: s.jobs.load(Ordering::Relaxed),
            queue_now: s.queue_now.load(Ordering::Relaxed),
            queue_max: s.queue_max.load(Ordering::Relaxed),
            jobs_per_worker: s.jobs_per_worker.iter().map(|c| c.load(Ordering::Relaxed)).collect(),
            max_weight: s.max_weight.load(Ordering::Relaxed),
            max_queue_wait_ms: s.max_queue_wait_ms.load(Ordering::Relaxed),
        }
    }

    /// Close the queue and wait until every worker has exited, or until
    /// `limit` has passed with no progress of the workers (`Progress`).
    /// Return the workers still busy at the limit.
    fn close_and_wait(&self, limit: Duration) -> Result<(), usize> {
        let s = &*self.shared;
        let n = self.workers.len();
        let (mut watch, _) = Watch::start(&*s.clock, &s.progress);
        let mut q = s.lock();
        q.closed = true;
        s.not_empty.notify_all();
        let scope = SliceScope::new(&*s.clock);
        while q.exited < n {
            let (verdict, now) = watch.check_now(&*s.clock, &s.progress, limit);
            if verdict == Verdict::Abort {
                return Err(n - q.exited);
            }
            q = s.done.wait_timeout(q, scope.slice(watch.left(now, limit)).min(WAIT_SLICE)).unwrap_or_else(PoisonError::into_inner).0;
        }
        drop(scope);
        Ok(())
    }

    /// Close the queue, let the workers run every queued job (no job is
    /// dropped), and join them. Each wait is at most `limit` in total; at
    /// the limit, return `Err` with the number of workers that are still
    /// busy (they are left to run; the caller aborts).
    pub fn drain_and_join(mut self, limit: Duration) -> Result<PoolStats, usize> {
        if let Err(busy) = self.close_and_wait(limit) {
            // Detach the workers, so the drop of `self` does not wait again.
            self.workers.clear();
            return Err(busy);
        }
        for h in std::mem::take(&mut self.workers) {
            // Each worker is at its end, so this returns at once.
            let _ = h.join();
        }
        Ok(self.stats())
    }
}

impl Drop for Pool {
    /// A pool that was not drained (the mount failed before the session
    /// took the file system): close the queue and join the workers, with
    /// the limit `DRAIN_WAIT`. At the limit, print one line and leave them.
    fn drop(&mut self) {
        if self.workers.is_empty() {
            return;
        }
        match self.close_and_wait(DRAIN_WAIT) {
            Ok(()) => {
                for h in std::mem::take(&mut self.workers) {
                    let _ = h.join();
                }
            }
            Err(busy) => {
                eprintln!("[pool] {busy} worker(s) still busy {} s after the pool was dropped", DRAIN_WAIT.as_secs());
                self.workers.clear();
            }
        }
    }
}

/// Counts the exit of a worker, also when its job panics.
struct Exit<'a>(&'a Shared);

impl Drop for Exit<'_> {
    fn drop(&mut self) {
        let mut q = self.0.lock();
        q.exited += 1;
        drop(q);
        self.0.done.notify_all();
    }
}

/// One worker: run jobs until the queue is closed and empty.
fn worker_loop(s: &Shared, k: usize) {
    // As on the flusher: a cell or stripe lock taken outside the commit
    // gate panics (debug builds; a no-op in a release build).
    chunk_store::sync::rank::require_gate(true);
    let _exit = Exit(s);
    loop {
        let item = {
            let mut q = s.lock();
            loop {
                if let Some(it) = q.jobs.pop_front() {
                    q.bytes -= it.weight;
                    s.queue_now.store(q.jobs.len(), Ordering::Relaxed);
                    break Some(it);
                }
                if q.closed {
                    break None;
                }
                // Ends when a job comes or at the close (unmount).
                q = s.not_empty.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let Some(it) = item else { return };
        s.not_full.notify_all();
        let wait_ms = u64::try_from(s.clock.now().saturating_sub(it.submitted).as_millis()).unwrap_or(u64::MAX);
        s.max_queue_wait_ms.fetch_max(wait_ms, Ordering::Relaxed);
        s.max_weight.fetch_max(it.weight, Ordering::Relaxed);
        with_current_progress(&s.progress, it.job);
        s.progress.ticks.fetch_add(1, Ordering::Relaxed);
        s.jobs_per_worker[k].fetch_add(1, Ordering::Relaxed);
        s.jobs.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_ticks_keep_the_pool_alive() {
        let (base, limit) = (Duration::from_secs(1000), Duration::from_secs(100));
        let mut w = Watch::new(0, 0, base);
        // The ticks change every 90 s: 3 x the limit passes with no abort.
        for i in 1..=3u64 {
            let now = base + Duration::from_secs(90 * i);
            assert_eq!(w.check(i, 0, 0, now, limit), Verdict::Wait, "tick {i}");
        }
        // The store count alone is progress too.
        let now = base + Duration::from_secs(90 * 4);
        assert_eq!(w.check(3, 7, 0, now, limit), Verdict::Wait);
    }

    #[test]
    fn watch_no_progress_for_the_limit_aborts() {
        let (base, limit) = (Duration::from_secs(1000), Duration::from_secs(100));
        let mut w = Watch::new(5, 6, base);
        assert_eq!(w.check(5, 6, 0, base + Duration::from_secs(99), limit), Verdict::Wait);
        assert_eq!(w.check(5, 6, 0, base + Duration::from_secs(100), limit), Verdict::Abort);
        assert_eq!(w.check(5, 6, 0, base + Duration::from_secs(500), limit), Verdict::Abort);
    }

    #[test]
    fn watch_a_flush_wal_in_flight_is_progress() {
        let (base, limit) = (Duration::from_secs(1000), Duration::from_secs(100));
        let mut w = Watch::new(0, 0, base);
        for i in 1..=4u64 {
            assert_eq!(w.check(0, 0, 1, base + Duration::from_secs(50 * i), limit), Verdict::Wait, "step {i}");
        }
        // When it ends, the limit counts from the last time that it was seen.
        assert_eq!(w.check(1, 0, 0, base + Duration::from_secs(250), limit), Verdict::Wait);
        assert_eq!(w.check(1, 0, 0, base + Duration::from_secs(349), limit), Verdict::Wait);
        assert_eq!(w.check(1, 0, 0, base + Duration::from_secs(350), limit), Verdict::Abort);
    }

    /// A clock at a time that the test sets. When armed, it adds one tick to
    /// the progress of the pool inside its next `now()`, before it gives the
    /// time: a job that ends between the read of the counts and the read of
    /// the clock.
    struct TickInNow {
        at: std::sync::Mutex<Duration>,
        p: Arc<Progress>,
        armed: std::sync::atomic::AtomicBool,
    }

    impl Clock for TickInNow {
        fn now(&self) -> Duration {
            if self.armed.swap(false, Ordering::SeqCst) {
                self.p.ticks.fetch_add(1, Ordering::SeqCst);
            }
            *self.at.lock().unwrap()
        }
        fn sleep(&self, _: Duration) {}
    }

    /// #853: the watch of `submit`, of the drain and of the retry park reads
    /// the counts and the clock as one snapshot. A tick between the two reads
    /// came before the time that the watch reads: the check at the limit
    /// gives `Wait`, not a false `Abort` (the daemon aborts on it). And a tick
    /// in the start is not a tick after the start: with no later tick the
    /// watch aborts at exactly the limit, not one check later.
    #[test]
    fn watch_sees_a_tick_between_its_reads_of_the_counts_and_the_clock() {
        let limit = Duration::from_secs(100);
        let p = Arc::new(Progress::default());
        let clock = TickInNow { at: std::sync::Mutex::new(Duration::from_secs(1000)), p: Arc::clone(&p), armed: false.into() };
        let (mut w, start) = Watch::start(&clock, &p);
        *clock.at.lock().unwrap() = start + limit;
        clock.armed.store(true, Ordering::SeqCst);
        assert_eq!(w.check_now(&clock, &p, limit).0, Verdict::Wait, "a tick before the time of the check is progress");

        clock.armed.store(true, Ordering::SeqCst);
        let (mut w, start) = Watch::start(&clock, &p);
        assert!(!clock.armed.load(Ordering::SeqCst), "the start read the clock");
        *clock.at.lock().unwrap() = start + limit;
        assert_eq!(w.check_now(&clock, &p, limit).0, Verdict::Abort, "a tick in the start is not a tick after the start");
    }

    #[test]
    fn uninterruptible_counts_while_it_runs_and_ticks_after() {
        let p = Arc::new(Progress::default());
        with_current_progress(&p, || {
            let r = uninterruptible(|| {
                assert_eq!(p.read().2, 1, "in flight");
                7
            });
            assert_eq!(r, 7);
            assert_eq!(p.read().2, 0, "ended");
            assert_eq!(p.read().0, 1, "one tick at the end");
            tick();
            assert_eq!(p.read().0, 2);
        });
        // No job on this thread: nothing counts.
        tick();
        assert_eq!(uninterruptible(|| 1), 1);
        assert_eq!(p.read(), (2, 0, 0));
    }

    #[test]
    fn a_job_end_is_progress_of_the_pool() {
        let pool = Pool::with_limits(1, 1, 1 << 20, Duration::from_secs(60)).unwrap();
        let p = pool.progress();
        let (tx, rx) = std::sync::mpsc::channel();
        pool.submit(0, Box::new(move || {
            tx.send(()).unwrap();
        }));
        rx.recv_timeout(Duration::from_secs(30)).unwrap();
        let st = pool.drain_and_join(Duration::from_secs(30)).expect("drain");
        assert_eq!(st.jobs, 1);
        let (ticks, store, running) = p.read();
        assert_eq!((ticks, store, running), (1, 0, 0), "one job end");
    }

    #[test]
    fn pool_new_with_a_count_that_overflows_is_an_error() {
        let e = Pool::new(usize::MAX / 2 + 1).err().expect("an overflowing count is refused");
        assert!(e.to_string().contains("request workers"), "{e}");
    }

    #[test]
    fn workers_for_cpus_halves_and_clamps() {
        for (cpus, n) in [(1, 1), (2, 1), (3, 1), (4, 2), (16, 8), (32, 8)] {
            assert_eq!(workers_for_cpus(cpus, DEFAULT_WORKERS_MAX), n, "{cpus} CPUs");
        }
        for (cpus, n) in [(1, 1), (3, 1), (4, 2), (8, 4), (32, 4)] {
            assert_eq!(workers_for_cpus(cpus, DEFAULT_WORKERS_MAX_MACOS), n, "{cpus} CPUs, macOS cap");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn default_workers_is_capped_at_four_on_macos() {
        assert_eq!(default_workers_max(), DEFAULT_WORKERS_MAX_MACOS);
        let n = default_workers();
        assert!((1..=DEFAULT_WORKERS_MAX_MACOS).contains(&n), "default {n}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn default_workers_is_in_range() {
        assert_eq!(default_workers_max(), DEFAULT_WORKERS_MAX);
        let n = default_workers();
        assert!((1..=DEFAULT_WORKERS_MAX).contains(&n), "default {n}");
    }
}

/// loom models of the real pool (Phase 21.2, TSAFE-02). Run only with
/// `--cfg loom` (`scripts/safety/model.sh`). loom waits never time out, so a
/// lost wakeup that the 1 s `WAIT_SLICE` hides in production is a deadlock
/// report here. loom cannot see real time: the submit and drain limits are
/// long, and their abort paths are not modeled.
#[cfg(all(test, loom))]
mod loom_tests {
    use super::*;
    use chunk_store::sync::raw::atomic::AtomicUsize;

    const LONG: Duration = Duration::from_secs(3600);

    /// 2 workers, 2 slots, 2 jobs, then the drain. Threads: the model main
    /// thread (submitter and closer) + 2 workers = 3. Bound: the
    /// `LOOM_MAX_PREEMPTIONS` of model.sh (default 3). Every job runs once,
    /// the drain returns `Ok`, and the queue is empty at the end.
    #[test]
    fn loom_pool_two_workers_two_jobs_drain() {
        loom::model(|| {
            let pool = Pool::with_limits(2, 2, 1 << 20, LONG).unwrap();
            let n = Arc::new(AtomicUsize::new(0));
            for _ in 0..2 {
                let n = Arc::clone(&n);
                pool.submit(0, Box::new(move || {
                    n.fetch_add(1, Ordering::SeqCst);
                }));
            }
            let st = pool.drain_and_join(LONG).expect("drain");
            assert_eq!(st.jobs, 2);
            assert_eq!(n.load(Ordering::SeqCst), 2);
            assert_eq!(st.queue_now, 0);
        });
    }

    /// 1 worker, 1 slot, 3 jobs: in some orders the submitter blocks on
    /// `not_full` (the full-queue wait of `submit`). Threads: main + 1 worker
    /// = 2. Bound: none (every order).
    #[test]
    fn loom_pool_one_worker_full_queue_all_orders() {
        let mut b = loom::model::Builder::new();
        b.preemption_bound = None;
        b.check(|| {
            let pool = Pool::with_limits(1, 1, 1 << 20, LONG).unwrap();
            let n = Arc::new(AtomicUsize::new(0));
            for _ in 0..3 {
                let n = Arc::clone(&n);
                pool.submit(0, Box::new(move || {
                    n.fetch_add(1, Ordering::SeqCst);
                }));
            }
            let st = pool.drain_and_join(LONG).expect("drain");
            assert_eq!(st.jobs, 3);
            assert_eq!(n.load(Ordering::SeqCst), 3);
            assert_eq!(st.queue_now, 0);
        });
    }

    /// 2 workers, 1 job, then the pool is dropped with no drain (the `Drop`
    /// path: `close_and_wait` and the joins). Threads: main + 2 workers = 3.
    /// Bound: the `LOOM_MAX_PREEMPTIONS` of model.sh (every order does not
    /// finish in 60 s). The job runs once, and the drop returns, so no worker
    /// is left blocked.
    #[test]
    fn loom_pool_drop_without_drain_runs_the_job() {
        loom::model(|| {
            let n = Arc::new(AtomicUsize::new(0));
            let pool = Pool::with_limits(2, 2, 1 << 20, LONG).unwrap();
            let m = Arc::clone(&n);
            pool.submit(0, Box::new(move || {
                m.fetch_add(1, Ordering::SeqCst);
            }));
            drop(pool);
            assert_eq!(n.load(Ordering::SeqCst), 1);
        });
    }
}

// Kani proof (TSAFE-04). Run with scripts/safety/kani.sh.
#[cfg(kani)]
mod proofs {
    use super::*;

    // Bound: none (any usize CPU count, any cap of at least 1).
    #[kani::proof]
    fn workers_for_cpus_in_range() {
        let max: usize = kani::any();
        kani::assume(max >= 1);
        let n = workers_for_cpus(kani::any(), max);
        assert!((1..=max).contains(&n));
    }
}
