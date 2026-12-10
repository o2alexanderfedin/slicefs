//! A wait in slices of the clock (see `storage_engine::SliceScope`) on a thread
//! with no track reads the clock at its deadline before a `ManualClock` goes
//! on, also when the OS runs the thread late (#429, #431). Each test makes one
//! advance that goes past the deadline, and a spy clock keeps each time that
//! the waiting thread read.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use slicefs::stop::StopSignal;
use slicefs::{Clock, InScope, LoopTrack, ManualClock};

/// The real time that a test waits for an event that must happen.
const LIMIT: Duration = Duration::from_secs(10);

/// A clock for a test: it passes each call to a `ManualClock`, and keeps each
/// time that each thread read.
struct Spy {
    clock: Arc<ManualClock>,
    reads: Mutex<HashMap<ThreadId, Vec<Duration>>>,
    sliced: Mutex<HashSet<ThreadId>>,
}

impl Spy {
    fn new(clock: Arc<ManualClock>) -> Arc<Spy> {
        Arc::new(Spy { clock, reads: Mutex::default(), sliced: Mutex::default() })
    }

    /// The first time at or after `t` that `id` read, if there is one.
    fn first_read_from(&self, id: ThreadId, t: Duration) -> Option<Duration> {
        self.reads.lock().unwrap().get(&id)?.iter().copied().find(|r| *r >= t)
    }

    /// Wait (real time, bounded) until `id` waits in slices.
    fn until_sliced(&self, id: ThreadId) {
        let start = Instant::now();
        while !self.sliced.lock().unwrap().contains(&id) {
            assert!(start.elapsed() < LIMIT, "the thread does not wait in slices");
            std::thread::yield_now();
        }
    }
}

impl Clock for Spy {
    fn now(&self) -> Duration {
        let t = self.clock.now();
        self.reads.lock().unwrap().entry(std::thread::current().id()).or_default().push(t);
        t
    }

    fn sleep(&self, d: Duration) {
        self.clock.sleep(d);
    }

    fn slice_in(&self, left: Duration, s: InScope) -> Duration {
        let got = self.clock.slice_in(left, s);
        // Mark only after the clock has the record of the wait: a test that
        // sees the mark moves the clock at once.
        self.sliced.lock().unwrap().insert(std::thread::current().id());
        got
    }

    fn wait_starts(&self, s: InScope) {
        self.clock.wait_starts(s);
    }

    fn wait_ends(&self, s: InScope) {
        self.clock.wait_ends(s);
    }

    fn track(&self, name: &str) -> Option<Box<dyn LoopTrack>> {
        self.clock.track(name)
    }
}

#[test]
fn a_stop_signal_wait_with_no_track_reads_its_deadline_before_the_clock_goes_on() {
    let manual = ManualClock::new();
    let spy = Spy::new(manual.clone());
    let s = StopSignal::with_clock(spy.clone());
    let period = Duration::from_secs(1);
    let deadline = manual.now() + period;
    let s2 = Arc::clone(&s);
    let h = std::thread::spawn(move || s2.wait(period));
    let id = h.thread().id();
    spy.until_sliced(id);
    manual.advance(period * 2);
    assert!(!h.join().unwrap(), "no stop: the wait ends at its time");
    assert_eq!(spy.first_read_from(id, deadline), Some(deadline), "the clock went on before the wait read its deadline");
}
