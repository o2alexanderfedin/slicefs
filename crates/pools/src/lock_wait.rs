//! [`LockWait`]: counts how often a mutex was busy and how long the callers
//! waited for it (spike #685). One `try_lock` first: a free lock costs no
//! clock read. Only a busy lock reads the clock twice.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::Instant;

/// The lock counters of one lock site.
#[derive(Default, Debug)]
pub struct LockWait {
    acquired: AtomicU64,
    contended: AtomicU64,
    wait_ns: AtomicU64,
}

/// A copy of the counters of a [`LockWait`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockWaitStats {
    /// All acquisitions.
    pub acquired: u64,
    /// Acquisitions that found the lock busy and waited.
    pub contended: u64,
    /// The sum of the waits, in nanoseconds.
    pub wait_ns: u64,
}

impl fmt::Display for LockWaitStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "acquired={} contended={} wait_us={}", self.acquired, self.contended, self.wait_ns / 1000)
    }
}

impl LockWait {
    pub const fn new() -> LockWait {
        LockWait { acquired: AtomicU64::new(0), contended: AtomicU64::new(0), wait_ns: AtomicU64::new(0) }
    }

    /// Locks `m` and counts the wait. A panic of another holder does not
    /// make the lock unusable.
    pub fn lock<'a, T>(&self, m: &'a Mutex<T>) -> MutexGuard<'a, T> {
        self.acquired.fetch_add(1, Ordering::Relaxed);
        match m.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                self.contended.fetch_add(1, Ordering::Relaxed);
                let t = Instant::now();
                let g = m.lock().unwrap_or_else(|e| e.into_inner());
                self.wait_ns.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                g
            }
        }
    }

    pub fn stats(&self) -> LockWaitStats {
        LockWaitStats {
            acquired: self.acquired.load(Ordering::Relaxed),
            contended: self.contended.load(Ordering::Relaxed),
            wait_ns: self.wait_ns.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_lock_counts_no_wait_and_a_busy_one_counts_one() {
        let w = LockWait::new();
        let m = Mutex::new(0);
        *w.lock(&m) += 1;
        assert_eq!(w.stats(), LockWaitStats { acquired: 1, contended: 0, wait_ns: 0 });
        // A busy lock: hold it, let the other thread find it busy, then free it.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let g = m.lock().unwrap();
            let h = s.spawn(|| {
                tx.send(()).unwrap();
                *w.lock(&m) += 1;
            });
            rx.recv().unwrap();
            // The other thread counts `contended` only after its try_lock
            // failed, so the lock is busy for it; then free the lock.
            let mut spins = 0u64;
            while w.stats().contended < 1 {
                spins += 1;
                assert!(spins < 1 << 32, "the other thread never found the lock busy");
                std::thread::yield_now();
            }
            drop(g);
            h.join().unwrap();
        });
        let s = w.stats();
        assert_eq!((s.acquired, s.contended), (2, 1), "{s}");
        assert_eq!(*m.lock().unwrap(), 2);
    }
}
