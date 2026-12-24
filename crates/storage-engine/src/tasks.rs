//! Optional process-wide helper threads. The submitting thread always owns
//! ordering, publication and fallback. Helpers never submit dependent work.
use std::collections::VecDeque;
use std::sync::{Condvar, LazyLock, Mutex, mpsc};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

const MIB: usize = 1 << 20;

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name).map_or(default, |v| v.parse().unwrap_or(0))
}

static LIMIT: LazyLock<usize> = LazyLock::new(memory_limit);

fn memory_limit() -> usize {
    #[allow(unused_mut, reason = "only Linux reduces the budget using the cgroup limits")]
    let mut mib = setting("SLICEFS_IO_MIB", 0).min(4096);
    if mib == 0 {
        return 0;
    }
    #[cfg(target_os = "linux")]
    for path in ["/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory.high"] {
        if let Some(bytes) = std::fs::read_to_string(path).ok().and_then(|s| s.trim().parse::<usize>().ok()) {
            mib = mib.min(bytes / 8 / MIB);
        }
    }
    mib.saturating_mul(MIB)
}

/// Zero (the default) leaves all existing paths in place.
pub fn enabled() -> bool {
    *LIMIT != 0
}

// Limit new helper GETs after throttling or transient failures. In-flight
// requests keep their reservations. The foreground request is independent.
struct ReadDepth {
    target: usize,
    clean: usize,
}

impl ReadDepth {
    fn observe(&mut self, congested: bool, cap: usize) {
        if congested {
            self.target = (self.target / 2).max(1);
            self.clean = 0;
        } else {
            self.clean += 1;
            if self.clean >= 16 {
                self.target = (self.target + 1).min(cap);
                self.clean = 0;
            }
        }
    }
}

static DEPTH: Mutex<ReadDepth> = Mutex::new(ReadDepth { target: 2, clean: 0 });

pub(crate) fn read_feedback(congested: bool) {
    DEPTH.lock().unwrap().observe(congested, READ.max);
}

static USED: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static MISSES: AtomicUsize = AtomicUsize::new(0);
static HANDOFFS: AtomicUsize = AtomicUsize::new(0);
static UPLOADS: AtomicUsize = AtomicUsize::new(0);
static WINDOW_GETS: AtomicUsize = AtomicUsize::new(0);
static WINDOW_HITS: AtomicUsize = AtomicUsize::new(0);

/// Counts one S3 pack GET that a read window made wider than the demand.
pub fn note_window_get() {
    WINDOW_GETS.fetch_add(1, Relaxed);
}

/// Counts one read that a window tail served with no GET.
pub fn note_window_hit() {
    WINDOW_HITS.fetch_add(1, Relaxed);
}

/// Additional modeled payload bytes. Keep this with the last live result.
pub struct Charge {
    bytes: usize,
    upload: bool,
}

fn claim(used: &AtomicUsize, limit: usize, n: usize) -> bool {
    used.try_update(Relaxed, Relaxed, |v| v.checked_add(n).filter(|&next| next <= limit)).is_ok()
}

/// Never block a demand request waiting for optional memory.
pub fn reserve(bytes: usize) -> Option<Charge> {
    if !enabled() || !claim(&USED, *LIMIT, bytes) {
        MISSES.fetch_add(1, Relaxed);
        return None;
    }
    PEAK.fetch_max(USED.load(Relaxed), Relaxed);
    Some(Charge { bytes, upload: false })
}

pub(crate) fn upload(bytes: usize) -> Option<Charge> {
    let mut charge = reserve(bytes)?;
    if !claim(&UPLOADS, 1, 1) {
        return None;
    }
    HANDOFFS.fetch_add(1, Relaxed);
    charge.upload = true;
    Some(charge)
}

impl Drop for Charge {
    fn drop(&mut self) {
        USED.fetch_sub(self.bytes, Relaxed);
        if self.upload {
            UPLOADS.fetch_sub(1, Relaxed);
        }
    }
}

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queue {
    pending: VecDeque<Job>,
    live: usize,
    active: usize,
    started: usize,
}

#[derive(Default)]
pub(crate) struct Pool {
    state: Mutex<Queue>,
    ready: Condvar,
    // Process-wide retirement is independent of any one mount or its lifetime.
    clock: crate::SystemClock,
    max: usize,
}

pub(crate) static CPU: LazyLock<Pool> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    Pool::new(cores.saturating_sub(1).min(setting("SLICEFS_IO_CPU", 8)).min(32))
});
pub(crate) static READ: LazyLock<Pool> = LazyLock::new(|| Pool::new(setting("SLICEFS_IO_READERS", 4).min(32)));

/// The receiver drains a submitted task even on an early error in the caller.
/// The charge travels with the result, including time waiting in the channel.
pub(crate) struct Ticket<T>(Option<mpsc::Receiver<(T, Charge)>>);

impl<T> Ticket<T> {
    pub(crate) fn take(mut self) -> (T, Charge) {
        self.0.take().unwrap().recv().expect("SliceFS helper panicked")
    }
}

impl<T> Drop for Ticket<T> {
    fn drop(&mut self) {
        if let Some(rx) = self.0.take() {
            let _ = rx.recv();
        }
    }
}

impl Pool {
    fn new(max: usize) -> Self {
        Self { max, ..Self::default() }
    }

    pub(crate) fn submit<T: Send + 'static>(&'static self, bytes: usize, run: impl FnOnce() -> T + Send + 'static) -> Option<Ticket<T>> {
        if self.max == 0 {
            return None;
        }
        let charge = reserve(bytes)?;
        let (tx, rx) = mpsc::sync_channel(1);
        let mut q = self.state.lock().unwrap();
        // Never queue work behind a full set of blocked callers.
        let cap = if std::ptr::eq(self, &*READ) {
            self.max.min(DEPTH.lock().unwrap().target)
        } else {
            self.max
        };
        if q.active + q.pending.len() >= cap {
            return None;
        }
        if q.active + q.pending.len() >= q.live {
            std::thread::Builder::new().name("slicefs-io-helper".into()).spawn(move || self.serve()).ok()?;
            q.live += 1;
        }
        q.pending.push_back(Box::new(move || {
            let _ = tx.send((run(), charge));
        }));
        q.started += 1;
        self.ready.notify_one();
        Some(Ticket(Some(rx)))
    }

    fn serve(&self) {
        let mut q = self.state.lock().unwrap();
        loop {
            while q.pending.is_empty() {
                let scope = crate::SliceScope::new(&self.clock);
                let (guard, timeout) = self.ready.wait_timeout(q, scope.slice(Duration::from_secs(60))).unwrap();
                q = guard;
                if timeout.timed_out() && q.pending.is_empty() {
                    q.live -= 1;
                    return;
                }
            }
            let job = q.pending.pop_front().unwrap();
            q.active += 1;
            drop(q);
            // Disconnecting the channel propagates a panic to the coordinator.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            q = self.state.lock().unwrap();
            q.active -= 1;
        }
    }
}

fn io_limit() -> usize {
    DEPTH.lock().unwrap().target.min(READ.max)
}

/// Snapshot for diagnostics. The cap covers additional payload, not RSS.
pub fn stats() -> String {
    let cpu = CPU.state.lock().unwrap();
    let io = READ.state.lock().unwrap();
    format!("io_limit={} io_used={} io_peak={} io_denied={} cpu_live={} cpu_tasks={} read_live={} read_tasks={} ordinary_uploads={} handoffs={} read_target={} window_gets={} window_hits={}",
        *LIMIT, USED.load(Relaxed), PEAK.load(Relaxed), MISSES.load(Relaxed),
        cpu.live, cpu.started, io.live, io.started, UPLOADS.load(Relaxed), HANDOFFS.load(Relaxed), io_limit(),
        WINDOW_GETS.load(Relaxed), WINDOW_HITS.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_cut_depth_and_recovery_needs_clean_runs() {
        let mut d = ReadDepth { target: 8, clean: 15 };
        d.observe(true, 8);
        assert_eq!(d.target, 4);
        for _ in 0..15 { d.observe(false, 8); }
        assert_eq!(d.target, 4);
        d.observe(false, 8);
        assert_eq!(d.target, 5);
        for _ in 0..10 { d.observe(true, 8); }
        assert_eq!(d.target, 1);
    }

    #[test]
    fn weighted_admission_rejects_overflow_and_oversize() {
        let used = AtomicUsize::new(0);
        assert!(claim(&used, 64, 48));
        assert!(!claim(&used, 64, 17));
        assert!(!claim(&used, usize::MAX, usize::MAX));
        assert!(claim(&used, 64, 16));
        assert_eq!(used.load(Relaxed), 64);
    }
}
