//! The stop signal of a mount thread that waits between its passes (the
//! online GC, the commit timer, the FUSE-T unmount watcher): a flag and a
//! condvar, so a stop wakes the thread at once and does not wait for the
//! end of its tick. The wait reads the clock of the signal (the system clock
//! unless a test gives a [`storage_engine::Clock`] that it moves). It uses std
//! locks: it is in no loom model.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::ThreadId;
use std::time::Duration;
use storage_engine::{Clock, LoopTrack, SliceScope, SystemClock};

/// A stop flag with a wake. [`StopSignal::stop`] sets the flag and wakes
/// every [`StopSignal::wait`].
pub struct StopSignal {
    flag: AtomicBool,
    lock: Mutex<()>,
    wake: Condvar,
    clock: Arc<dyn Clock>,
    /// True once a loop has a track: a signal on the system clock never has
    /// one, so its `wait` reads this flag and no more.
    tracked: AtomicBool,
    /// The track of each loop thread that waits on this signal.
    tracks: Mutex<HashMap<ThreadId, Arc<dyn LoopTrack>>>,
}

/// The track of a loop thread, from [`StopSignal::track`]. Dropping it ends
/// the track: at a stop, at an early return, and at a panic.
pub struct LoopGuard<'a> {
    signal: &'a StopSignal,
    id: ThreadId,
}

impl Drop for LoopGuard<'_> {
    fn drop(&mut self) {
        let track = self.signal.tracks.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.id);
        drop(track);
    }
}

impl std::fmt::Debug for StopSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StopSignal").field("stopped", &self.is_stopped()).finish_non_exhaustive()
    }
}

impl StopSignal {
    /// A new signal, not stopped, that waits on the system clock.
    pub fn new() -> Arc<Self> {
        Self::with_clock(Arc::new(SystemClock::default()))
    }

    /// A new signal, not stopped, that waits on `clock`.
    pub fn with_clock(clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            flag: AtomicBool::new(false),
            lock: Mutex::new(()),
            wake: Condvar::new(),
            clock,
            tracked: AtomicBool::new(false),
            tracks: Mutex::new(HashMap::new()),
        })
    }

    /// The clock of this signal.
    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// Track the calling thread as a periodic loop on the clock of this signal
    /// (see [`Clock::track`]): [`StopSignal::wait`] tells the clock when the
    /// loop waits and when it runs its pass. A clock that a test moves waits,
    /// before it moves on, until the loop has done its pass. A clock that
    /// does not track makes this a no-op. Keep the guard for the life of the
    /// loop.
    pub fn track(&self, name: &str) -> LoopGuard<'_> {
        let id = std::thread::current().id();
        if let Some(t) = self.clock.track(name) {
            self.tracks.lock().unwrap_or_else(PoisonError::into_inner).insert(id, Arc::from(t));
            self.tracked.store(true, Ordering::Release);
        }
        LoopGuard { signal: self, id }
    }

    /// Spawn the loop thread `name` that waits on this signal. The thread
    /// takes its track (see [`StopSignal::track`], with the name `name`)
    /// before this returns, and keeps it while `body` runs: a test that moves
    /// the clock at once after the start does not run ahead of the loop. A
    /// thread that ends before its track does not block the return.
    pub fn spawn_loop<T: Send + 'static>(
        self: &Arc<Self>,
        name: &str,
        body: impl FnOnce(&StopSignal) -> T + Send + 'static,
    ) -> std::io::Result<std::thread::JoinHandle<T>> {
        let (signal, track_name) = (Arc::clone(self), name.to_owned());
        let (ready, tracked) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::Builder::new().name(name.into()).spawn(move || {
            let _track = signal.track(&track_name);
            let _ = ready.send(());
            body(&signal)
        })?;
        // An error: the thread ended (a panic) before its track.
        let _ = tracked.recv();
        Ok(handle)
    }

    /// The track of the calling thread, if it has one.
    fn my_track(&self) -> Option<Arc<dyn LoopTrack>> {
        if !self.tracked.load(Ordering::Acquire) {
            return None;
        }
        let id = std::thread::current().id();
        self.tracks.lock().unwrap_or_else(PoisonError::into_inner).get(&id).cloned()
    }

    /// Set the flag and wake the waiters.
    pub fn stop(&self) {
        // Under the lock, so a waiter between its flag check and its wait
        // cannot miss the wake.
        let _g = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.flag.store(true, Ordering::SeqCst);
        self.wake.notify_all();
    }

    /// True after [`StopSignal::stop`].
    pub fn is_stopped(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// The flag, for code that checks a plain `AtomicBool` (the GC passes).
    pub fn flag(&self) -> &AtomicBool {
        &self.flag
    }

    /// Wait for `d` of the clock of this signal or until the stop, whichever
    /// comes first. True when stopped. A `d` too large for the clock waits for
    /// the stop only. On the system clock this is one timed wait. On a clock
    /// that a test moves, the wait reads the clock again after each slice of
    /// real time (see [`SliceScope`]), so a test that moves the clock wakes it.
    pub fn wait(&self, d: Duration) -> bool {
        let track = self.my_track();
        let stopped = self.wait_on(d, track.as_deref());
        if let Some(t) = &track {
            t.runs();
        }
        stopped
    }

    fn wait_on(&self, d: Duration, track: Option<&dyn LoopTrack>) -> bool {
        // The whole wait, also for a thread with no track (see `SliceScope`).
        let scope = SliceScope::new(&*self.clock);
        let deadline = self.clock.now().checked_add(d);
        let mut g = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if self.is_stopped() {
                return true;
            }
            g = match deadline {
                Some(deadline) => {
                    let left = deadline.saturating_sub(self.clock.now());
                    if left.is_zero() {
                        return false;
                    }
                    if let Some(t) = track {
                        t.waits(Some(deadline));
                    }
                    self.wake.wait_timeout(g, scope.slice(left)).unwrap_or_else(PoisonError::into_inner).0
                }
                None => {
                    if let Some(t) = track {
                        t.waits(None);
                    }
                    self.wake.wait(g).unwrap_or_else(PoisonError::into_inner)
                }
            };
        }
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Instant;
    use storage_engine::ManualClock;

    /// The real time that a test waits for an event that must happen.
    const LIMIT: Duration = Duration::from_secs(5);

    /// Wait (real time, bounded) until a thread waits on `clock` for `want`.
    fn until_waiting_for(clock: &ManualClock, want: Duration) {
        let start = Instant::now();
        while clock.next_deadline() != Some(want) {
            assert!(
                start.elapsed() < LIMIT,
                "no thread waits on the clock for {want:?}; next deadline: {:?}",
                clock.next_deadline()
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_loop_on_a_manual_clock_passes_once_per_period() {
        let period = Duration::from_millis(200);
        let manual = ManualClock::new();
        let s = StopSignal::with_clock(manual.clone());
        let (tx, rx) = mpsc::channel::<u32>();
        let s2 = Arc::clone(&s);
        let h = std::thread::spawn(move || {
            let mut passes = 0;
            while !s2.wait(period) {
                passes += 1;
                tx.send(passes).unwrap();
            }
        });
        for i in 1..=15u32 {
            until_waiting_for(&manual, period * i);
            manual.advance(period);
            assert_eq!(rx.recv_timeout(LIMIT), Ok(i), "the loop did not pass once after advance {i}");
        }
        s.stop();
        // The sender is dropped when the loop ends: no value, and no timeout.
        // real time: watchdog: the bound of the wait for the end of the loop (the sender drops)
        assert_eq!(rx.recv_timeout(LIMIT), Err(mpsc::RecvTimeoutError::Disconnected));
        h.join().unwrap();
    }

    #[test]
    fn a_tracked_loop_has_run_its_pass_when_advance_returns() {
        let period = Duration::from_millis(200);
        let manual = ManualClock::new();
        let s = StopSignal::with_clock(manual.clone());
        let passes = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (s2, p2) = (Arc::clone(&s), Arc::clone(&passes));
        let h = std::thread::spawn(move || {
            let _track = s2.track("pass-counter");
            ready_tx.send(()).unwrap();
            while !s2.wait(period) {
                p2.fetch_add(1, Ordering::SeqCst);
            }
        });
        ready_rx.recv_timeout(LIMIT).unwrap();
        for i in 1..=5u32 {
            manual.advance(period);
            assert_eq!(passes.load(Ordering::SeqCst), i, "no event wait: the pass is done at the return");
        }
        manual.advance(period * 10);
        assert_eq!(passes.load(Ordering::SeqCst), 15);
        s.stop();
        h.join().unwrap();
    }

    #[test]
    fn a_loop_that_returns_early_ends_its_track() {
        let period = Duration::from_millis(200);
        // A short settle cap: a track that stays makes the later advance panic.
        let manual = ManualClock::with_caps(Duration::from_secs(30), Duration::from_millis(300));
        let s = StopSignal::with_clock(manual.clone());
        let passes = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (s2, p2) = (Arc::clone(&s), Arc::clone(&passes));
        let h = std::thread::spawn(move || {
            let _track = s2.track("early");
            ready_tx.send(()).unwrap();
            if !s2.wait(period) {
                p2.fetch_add(1, Ordering::SeqCst);
            }
            // Returns here, not by a stop.
        });
        ready_rx.recv_timeout(LIMIT).unwrap();
        manual.advance(period);
        assert_eq!(passes.load(Ordering::SeqCst), 1);
        h.join().unwrap();
        manual.advance(period * 5);
        assert_eq!(manual.now(), period * 6);
    }

    /// On a manual clock a wait ends at its time with no real wait, and a
    /// stop wakes a waiter at once with no move of the clock.
    #[test]
    fn a_wait_ends_at_the_stop_or_at_its_time() {
        let manual = ManualClock::new();
        let s = StopSignal::with_clock(manual.clone());
        assert!(!s.wait(Duration::ZERO), "no stop: a wait of zero ends at once");
        let stopped = manual.drive(Duration::from_millis(10), Duration::from_secs(1), || s.wait(Duration::from_millis(20)));
        assert!(!stopped, "no stop: the wait times out");
        let at = Duration::from_millis(20);
        assert_eq!(manual.now(), at, "the wait ended at its time on the clock");
        let s2 = Arc::clone(&s);
        let (tx, rx) = mpsc::channel();
        let h = std::thread::spawn(move || {
            let _ = tx.send(s2.wait(Duration::from_secs(30)));
        });
        // The waiter is in its wait before the stop.
        until_waiting_for(&manual, at + Duration::from_secs(30));
        s.stop();
        // Nobody moves the clock: only the stop can end the wait.
        // real time: watchdog: the real-time bound of a stop that does not end the wait
        let woke = rx.recv_timeout(LIMIT).expect("the stop ends the wait with no move of the clock");
        assert!(woke, "the stop woke the wait");
        h.join().unwrap();
        assert_eq!(manual.now(), at, "the stop used no time of the clock");
        assert!(s.wait(Duration::from_secs(30)), "a wait after the stop returns at once");
    }
}
