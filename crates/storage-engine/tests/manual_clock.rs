//! The contract of `ManualClock`, from its public API only: a test moves the
//! clock, each woken thread comes back to a wait before the clock goes on, and
//! a mistake fails within a real-time cap and does not hang.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use storage_engine::{Clock, LoopTrack, ManualClock, SliceScope};

/// The real time that a test waits for an event that must happen.
const LIMIT: Duration = Duration::from_secs(10);

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`. A test that waits on another thread has one,
/// so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// The stop of a test loop: a flag and a condvar.
#[derive(Default)]
struct Stop {
    flag: Mutex<bool>,
    wake: Condvar,
}

impl Stop {
    fn stop(&self) {
        *self.flag.lock().unwrap() = true;
        self.wake.notify_all();
    }

    /// The wait shape of every condvar wait on a clock: the deadline from
    /// `now`, the condition, the time left, one wait of `slice(left)`. True
    /// when stopped.
    fn wait(&self, clock: &ManualClock, track: &dyn LoopTrack, period: Duration) -> bool {
        let scope = SliceScope::new(clock);
        let deadline = clock.now() + period;
        let mut g = self.flag.lock().unwrap();
        loop {
            if *g {
                track.runs();
                return true;
            }
            let left = deadline.saturating_sub(clock.now());
            if left.is_zero() {
                track.runs();
                return false;
            }
            track.waits(Some(deadline));
            g = self.wake.wait_timeout(g, scope.slice(left)).unwrap().0;
        }
    }
}

/// A periodic loop with a tracked thread: it runs `pass` after each `period`.
/// It sends on `ready` when its track exists, so a test can advance at once.
fn spawn_loop(
    name: &str,
    clock: &Arc<ManualClock>,
    stop: &Arc<Stop>,
    period: Duration,
    mut pass: impl FnMut() + Send + 'static,
) -> JoinHandle<()> {
    let (ready_tx, ready_rx) = mpsc::channel();
    let (clock, stop) = (Arc::clone(clock), Arc::clone(stop));
    let name = name.to_string();
    let h = std::thread::Builder::new()
        .name(name.clone())
        .spawn(move || {
            let track = clock.track(&name).expect("a manual clock tracks");
            ready_tx.send(()).unwrap();
            while !stop.wait(&clock, track.as_ref(), period) {
                pass();
            }
        })
        .unwrap();
    ready_rx.recv_timeout(LIMIT).expect("the loop did not start");
    h
}

fn panic_text(err: Box<dyn std::any::Any + Send>) -> String {
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

#[test]
fn one_advance_runs_each_pass_of_a_loop_before_it_returns() {
    let _dog = watchdog("one_advance_runs_each_pass", Duration::from_secs(60));
    let clock = ManualClock::new();
    let stop = Arc::new(Stop::default());
    let passes = Arc::new(AtomicUsize::new(0));
    let p = Arc::clone(&passes);
    let h = spawn_loop("renew", &clock, &stop, Duration::from_millis(200), move || {
        p.fetch_add(1, Ordering::SeqCst);
    });
    clock.advance(Duration::from_secs(3));
    // No event wait: the settle of `advance` guarantees that all passes ran.
    assert_eq!(passes.load(Ordering::SeqCst), 15, "a 200 ms loop passes 15 times in 3 s");
    assert_eq!(clock.now(), Duration::from_secs(3));
    stop.stop();
    h.join().unwrap();
}

#[test]
fn a_pass_that_sleeps_on_the_clock_does_not_block_advance() {
    let _dog = watchdog("a_pass_that_sleeps", Duration::from_secs(60));
    let clock = ManualClock::new();
    let stop = Arc::new(Stop::default());
    let passes = Arc::new(AtomicUsize::new(0));
    let (p, c) = (Arc::clone(&passes), Arc::clone(&clock));
    // Like a collector round that waits for its grace inside its pass.
    let h = spawn_loop("collector", &clock, &stop, Duration::from_millis(200), move || {
        c.sleep(Duration::from_millis(50));
        p.fetch_add(1, Ordering::SeqCst);
    });
    clock.advance(Duration::from_secs(1));
    // The wait starts after each pass: passes end at 250, 500, 750 and 1000 ms.
    assert_eq!(passes.load(Ordering::SeqCst), 4, "each pass and its sleep ran inside the advance");
    assert_eq!(clock.sleepers(), 0);
    stop.stop();
    h.join().unwrap();
}

#[test]
fn a_loop_that_does_not_come_back_makes_advance_panic_and_names_it() {
    let _dog = watchdog("a_loop_that_does_not_come_back", Duration::from_secs(60));
    let clock = ManualClock::with_caps(Duration::from_secs(30), Duration::from_millis(200));
    let stop = Arc::new(Stop::default());
    let held = Arc::new(Mutex::new(()));
    let guard = held.lock().unwrap();
    let h2 = Arc::clone(&held);
    let h = spawn_loop("stuck-loop", &clock, &stop, Duration::from_millis(100), move || {
        drop(h2.lock().unwrap());
    });
    let c = Arc::clone(&clock);
    let err = catch_unwind(AssertUnwindSafe(|| c.advance(Duration::from_millis(100))))
        .expect_err("advance must panic: the loop is stuck in its pass");
    let msg = panic_text(err);
    assert!(msg.contains("stuck-loop"), "the message names the loop: {msg}");
    drop(guard);
    stop.stop();
    h.join().unwrap();
}

#[test]
fn a_sleep_that_nobody_advances_panics_within_its_cap_and_names_the_thread() {
    let _dog = watchdog("a_sleep_that_nobody_advances", Duration::from_secs(60));
    let clock = ManualClock::with_caps(Duration::from_millis(100), Duration::from_secs(30));
    let c = Arc::clone(&clock);
    let h = std::thread::Builder::new()
        .name("sleeper-nobody-wakes".into())
        .spawn(move || c.sleep(Duration::from_secs(5)))
        .unwrap();
    let msg = panic_text(h.join().expect_err("the sleep must panic"));
    assert!(msg.contains("sleeper-nobody-wakes"), "the message names the thread: {msg}");
}

#[test]
fn drive_runs_a_closure_that_sleeps_on_the_clock() {
    let _dog = watchdog("drive_runs_a_closure", Duration::from_secs(60));
    let clock = ManualClock::new();
    let c = Arc::clone(&clock);
    let got = clock.drive(Duration::from_millis(10), Duration::from_secs(1), move || {
        c.sleep(Duration::from_millis(300));
        c.now()
    });
    assert!(got >= Duration::from_millis(300) && got <= Duration::from_millis(310), "slept to {got:?}");
}

#[test]
fn drive_does_not_run_ahead_of_a_timed_wait_on_a_condvar() {
    let _dog = watchdog("drive_does_not_run_ahead", Duration::from_secs(120));
    for run in 0..50 {
        let clock = ManualClock::new();
        let step = Duration::from_secs(1);
        let c = Arc::clone(&clock);
        let timed_out = clock.drive(step, Duration::from_secs(20 * 60), move || {
            let scope = SliceScope::new(c.as_ref());
            let deadline = c.now() + Duration::from_secs(10 * 60);
            let m = Mutex::new(());
            let cv = Condvar::new();
            loop {
                let left = deadline.saturating_sub(c.now());
                if left.is_zero() {
                    return true;
                }
                let g = m.lock().unwrap();
                let _ = cv.wait_timeout(g, scope.slice(left)).unwrap();
            }
        });
        assert!(timed_out);
        let now = clock.now();
        assert!(
            now >= Duration::from_secs(600) && now <= Duration::from_secs(600) + step,
            "run {run}: the pump ran ahead of the wait: now is {now:?}"
        );
    }
}

#[test]
fn drive_panics_when_the_closure_still_waits_after_the_limit() {
    let _dog = watchdog("drive_panics_when", Duration::from_secs(60));
    let clock = ManualClock::new();
    let c = Arc::clone(&clock);
    let c2 = Arc::clone(&clock);
    let err = catch_unwind(AssertUnwindSafe(|| {
        c.drive(Duration::from_secs(1), Duration::from_secs(10), move || c2.sleep(Duration::from_secs(1000)))
    }))
    .expect_err("drive must panic at its limit");
    let msg = panic_text(err);
    assert!(msg.contains("limit"), "the message says the limit passed: {msg}");
    assert!(clock.now() <= Duration::from_secs(11), "the pump stopped at the limit: {:?}", clock.now());
}

#[test]
fn advance_until_returns_when_another_thread_makes_the_condition_true() {
    let _dog = watchdog("advance_until_returns", Duration::from_secs(60));
    let clock = ManualClock::new();
    let flag = Arc::new(AtomicBool::new(false));
    let (c, f) = (Arc::clone(&clock), Arc::clone(&flag));
    let (ready_tx, ready_rx) = mpsc::channel();
    let h = std::thread::spawn(move || {
        let _track = c.track("worker").unwrap();
        ready_tx.send(()).unwrap();
        c.sleep(Duration::from_millis(300));
        f.store(true, Ordering::SeqCst);
    });
    ready_rx.recv_timeout(LIMIT).unwrap();
    let used = clock.advance_until(Duration::from_millis(10), Duration::from_secs(1), || flag.load(Ordering::SeqCst));
    assert!(used >= Duration::from_millis(300) && used <= Duration::from_millis(320), "used {used:?}");
    h.join().unwrap();
}

#[test]
fn advance_until_panics_at_the_limit_when_the_condition_never_holds() {
    let clock = ManualClock::new();
    let err = catch_unwind(AssertUnwindSafe(|| {
        clock.advance_until(Duration::from_millis(10), Duration::from_millis(100), || false)
    }))
    .expect_err("advance_until must panic at its limit");
    assert!(panic_text(err).contains("100ms"));
    assert_eq!(clock.now(), Duration::from_millis(100));
}

#[test]
fn run_for_moves_the_clock_by_the_total_in_steps() {
    let _dog = watchdog("run_for_moves", Duration::from_secs(60));
    let clock = ManualClock::new();
    let stop = Arc::new(Stop::default());
    let passes = Arc::new(AtomicUsize::new(0));
    let p = Arc::clone(&passes);
    let h = spawn_loop("renew", &clock, &stop, Duration::from_millis(250), move || {
        p.fetch_add(1, Ordering::SeqCst);
    });
    clock.run_for(Duration::from_secs(1), Duration::from_millis(100));
    assert_eq!(clock.now(), Duration::from_secs(1));
    assert_eq!(passes.load(Ordering::SeqCst), 4);
    stop.stop();
    h.join().unwrap();
}

#[test]
fn a_thread_that_waits_in_slices_sees_its_deadline_before_the_clock_goes_on() {
    let _dog = watchdog("a_thread_that_waits_in_slices", Duration::from_secs(60));
    let clock = ManualClock::new();
    let (tx, rx) = mpsc::channel();
    let c = Arc::clone(&clock);
    // Not tracked, like a put that waits for a free slot. The scope tells the
    // clock when the wait ends, so a thread that the OS runs late still
    // holds the clock at its deadline.
    let h = std::thread::spawn(move || {
        let scope = SliceScope::new(c.as_ref());
        let deadline = c.now() + Duration::from_secs(1);
        let m = Mutex::new(());
        let cv = Condvar::new();
        loop {
            // One read of the clock for each turn, as in every wait.
            let now = c.now();
            let left = deadline.saturating_sub(now);
            if left.is_zero() {
                tx.send(now).unwrap();
                return;
            }
            let g = m.lock().unwrap();
            let _ = cv.wait_timeout(g, scope.slice(left)).unwrap();
        }
    });
    let start = Instant::now();
    while clock.next_deadline().is_none() {
        assert!(start.elapsed() < LIMIT, "the thread did not wait");
        std::thread::yield_now();
    }
    clock.advance(Duration::from_secs(2));
    let seen = rx.recv_timeout(LIMIT).unwrap();
    assert_eq!(seen, Duration::from_secs(1), "the clock waited for the thread at its deadline");
    h.join().unwrap();
}

#[test]
fn a_scoped_wait_that_ends_by_its_condition_does_not_hold_the_clock() {
    let _dog = watchdog("a_scoped_wait_that_ends_by_its_condition", Duration::from_secs(60));
    // A short settle cap: a wait record that stays makes the advance panic.
    let clock = ManualClock::with_caps(Duration::from_secs(30), Duration::from_millis(300));
    let pair = Arc::new((Mutex::new(false), Condvar::new()));
    let (c, p) = (Arc::clone(&clock), Arc::clone(&pair));
    let h = std::thread::spawn(move || {
        let scope = SliceScope::new(c.as_ref());
        let deadline = c.now() + Duration::from_secs(1);
        let (m, cv) = &*p;
        let mut g = m.lock().unwrap();
        loop {
            if *g {
                return true;
            }
            let left = deadline.saturating_sub(c.now());
            if left.is_zero() {
                return false;
            }
            g = cv.wait_timeout(g, scope.slice(left)).unwrap().0;
        }
    });
    let start = Instant::now();
    while clock.next_deadline().is_none() {
        assert!(start.elapsed() < LIMIT, "the thread did not wait");
        std::thread::yield_now();
    }
    *pair.0.lock().unwrap() = true;
    pair.1.notify_all();
    assert!(h.join().unwrap(), "the wait ended by its condition");
    assert_eq!(clock.next_deadline(), None, "the wait ended: no deadline stays");
    clock.advance(Duration::from_secs(2));
    assert_eq!(clock.now(), Duration::from_secs(2));
}
