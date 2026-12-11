//! Each clock passes one shared test set (the L of SOLID). The set has two
//! parts, because a manual clock is driven from outside:
//!
//! - `contract_all` holds for each clock: time does not go back, and a wait
//!   slice is at most the time that is left and is never zero while time is
//!   left (so a condvar wait that uses slices cannot spin or stall).
//! - `contract_self_driving` holds for a clock that moves by itself or by its
//!   own `sleep`: `sleep(d)` moves `now` by at least `d`. The system clock and
//!   the virtual clock keep it. A manual clock does not: a thread that
//!   sleeps on it blocks until a test advances it, so no single thread can
//!   meet the rule. It has its own test, where another thread advances it.

use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use storage_engine::conformance::VirtualClock;
use storage_engine::{Clock, ManualClock, SliceScope, SystemClock};

fn contract_all(clock: &dyn Clock) {
    let mut last = clock.now();
    for _ in 0..100 {
        let now = clock.now();
        assert!(now >= last, "time went back: {now:?} after {last:?}");
        last = now;
    }
    for left in [Duration::from_nanos(1), Duration::from_millis(1), Duration::from_millis(10), Duration::from_secs(3600)] {
        let s = SliceScope::new(clock).slice(left);
        assert!(s <= left, "slice({left:?}) is {s:?}, more than the time that is left");
        assert!(!s.is_zero(), "slice({left:?}) is zero: a wait would spin");
    }
}

fn contract_self_driving(clock: &dyn Clock) {
    for d in [Duration::ZERO, Duration::from_millis(1), Duration::from_millis(5)] {
        let before = clock.now();
        clock.sleep(d);
        let after = clock.now();
        assert!(after >= before + d, "sleep({d:?}) moved now from {before:?} to {after:?}");
    }
}

#[test]
fn the_system_clock_keeps_the_contract() {
    let clock = SystemClock::default();
    contract_all(&clock);
    contract_self_driving(&clock);
}

#[test]
fn the_virtual_clock_keeps_the_contract() {
    let clock = VirtualClock::default();
    contract_all(&clock);
    contract_self_driving(&clock);
}

#[test]
fn the_manual_clock_keeps_the_common_contract() {
    contract_all(ManualClock::new().as_ref());
}

#[test]
fn the_manual_clock_wakes_a_sleeper_on_advance() {
    // Short caps: a mistake fails this test in a few seconds.
    let clock = ManualClock::with_caps(Duration::from_secs(5), Duration::from_secs(5));
    let (tx, rx) = mpsc::channel();
    let c = Arc::clone(&clock);
    let h = std::thread::spawn(move || {
        let before = c.now();
        c.sleep(Duration::from_millis(5));
        tx.send(c.now() - before).unwrap();
    });
    let start = Instant::now();
    while clock.sleepers() == 0 {
        assert!(start.elapsed() < Duration::from_secs(5), "the sleeper did not start");
        std::thread::yield_now();
    }
    assert!(rx.try_recv().is_err(), "the sleeper woke before the clock moved");
    clock.advance(Duration::from_millis(5));
    let slept = rx.recv_timeout(Duration::from_secs(5)).expect("the sleeper did not wake");
    assert!(slept >= Duration::from_millis(5), "sleep(5 ms) moved now by {slept:?}");
    h.join().unwrap();
}

/// A new public API: `App::clock()` and `ChunkStore::clock()` are what an
/// embedder and the mount threads read, and they are the clock that
/// `AppBuilder::clock` set.
#[test]
fn the_app_clock_is_the_clock_of_its_stores() -> Result<(), Box<dyn std::error::Error>> {
    use slicefs::{App, Config, Location, OpenMode, StoreOpener};

    let dir = tempfile::tempdir()?;
    let manual = ManualClock::new();
    let given: Arc<dyn Clock> = manual.clone();
    let app = App::builder(Config::builder().branch("lib").local_dir(dir.path().join("local")).build()?)
        .clock(Arc::clone(&given))
        .build()?;
    assert!(Arc::ptr_eq(&app.clock(), &given), "App::clock is the clock that the builder got");

    let at = Location::Dir(dir.path().join("store"));
    let store = app.open_store(&at, &OpenMode::bare())?;
    assert!(Arc::ptr_eq(&store.clock, &given), "the store of the App has the clock of the App");

    let front = chunk_store::ChunkStore::new(store, chunk_store::Options::default())?;
    assert!(Arc::ptr_eq(&front.clock(), &given), "the front has the clock of its engine store");
    Ok(())
}
