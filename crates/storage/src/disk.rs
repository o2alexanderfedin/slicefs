//! Admission for the private phase of local pack writes. Callers already
//! own the data and a thread. Never queue another copy or a dependent task.
use std::sync::{Condvar, Mutex};

#[derive(Default)]
struct State {
    next: u64,
    serving: u64,
    active: usize,
    bytes: usize,
    peak: usize,
    peak_bytes: usize,
    waits: u64,
}

pub(super) struct Stages {
    depth: usize,
    budget: usize,
    state: Mutex<State>,
    changed: Condvar,
}

pub(super) struct Permit<'a> {
    owner: &'a Stages,
    bytes: usize,
}

impl Stages {
    pub(super) fn configured() -> Self {
        let setting = |key: &str, fallback: usize| {
            std::env::var(key).ok().and_then(|s| s.parse::<usize>().ok())
                .filter(|&n| n > 0).unwrap_or(fallback)
        };
        let requested = setting("SLICEFS_DISK_WRITERS", 1).min(8);
        let depth = if requested > 1 {
            requested.min(std::thread::available_parallelism().map_or(1, usize::from))
        } else {
            1
        };
        let mib = setting("SLICEFS_DISK_MIB", 64).min(512);
        Self::new(depth, mib << 20)
    }

    pub(super) fn new(depth: usize, budget: usize) -> Self {
        Self { depth: depth.max(1), budget, state: Mutex::default(), changed: Condvar::new() }
    }

    fn fits(&self, s: &State, bytes: usize) -> bool {
        // One valid pack must always make progress, including when the
        // configured budget is smaller than the store's largest object.
        s.active == 0 || (s.active < self.depth && s.bytes <= self.budget
            && bytes <= self.budget - s.bytes)
    }

    pub(super) fn enter(&self, bytes: usize) -> Permit<'_> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = s.next;
        s.next = s.next.wrapping_add(1);
        if ticket != s.serving || !self.fits(&s, bytes) {
            s.waits += 1;
        }
        // FIFO prevents a steady stream of tiny packs starving a large one.
        while ticket != s.serving || !self.fits(&s, bytes) {
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        s.serving = s.serving.wrapping_add(1);
        s.active += 1;
        s.bytes += bytes;
        s.peak = s.peak.max(s.active);
        s.peak_bytes = s.peak_bytes.max(s.bytes);
        drop(s);
        if self.depth > 1 {
            self.changed.notify_all();
        }
        Permit { owner: self, bytes }
    }

    pub(super) fn stats(&self) -> (usize, usize, u64) {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (s.peak, s.peak_bytes, s.waits)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut s = self.owner.state.lock().unwrap_or_else(|e| e.into_inner());
        s.bytes -= self.bytes;
        s.active -= 1;
        drop(s);
        self.owner.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_bounds_count_and_bytes_and_drains_on_unwind() {
        let a = Stages::new(2, 64);
        let first = a.enter(48);
        assert!(!a.fits(&a.state.lock().unwrap(), 17));
        let second = a.enter(16);
        assert!(!a.fits(&a.state.lock().unwrap(), 0));
        drop((first, second));
        assert_eq!(a.stats(), (2, 64, 0));
        let result = std::panic::catch_unwind(|| {
            let _alone = a.enter(128);
            assert!(!a.fits(&a.state.lock().unwrap(), 1));
            panic!("failed stage");
        });
        assert!(result.is_err());
        assert_eq!(a.state.lock().unwrap().active, 0);
        let _last = a.enter(64);
        assert_eq!(a.stats(), (2, 128, 0));
    }
}
