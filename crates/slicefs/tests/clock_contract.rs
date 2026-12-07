//! Each clock passes one shared test set (the L of SOLID): time does not go
//! back, and `sleep(d)` moves `now` by at least `d`.

use std::time::Duration;

use storage_engine::conformance::VirtualClock;
use storage_engine::{Clock, SystemClock};

fn contract(clock: &dyn Clock) {
    let mut last = clock.now();
    for _ in 0..100 {
        let now = clock.now();
        assert!(now >= last, "time went back: {now:?} after {last:?}");
        last = now;
    }
    for d in [Duration::ZERO, Duration::from_millis(1), Duration::from_millis(5)] {
        let before = clock.now();
        clock.sleep(d);
        let after = clock.now();
        assert!(after >= before + d, "sleep({d:?}) moved now from {before:?} to {after:?}");
    }
}

#[test]
fn the_system_clock_keeps_the_contract() {
    contract(&SystemClock::default());
}

#[test]
fn the_virtual_clock_keeps_the_contract() {
    contract(&VirtualClock::default());
}
