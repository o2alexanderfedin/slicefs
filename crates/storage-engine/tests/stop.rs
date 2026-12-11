//! A round of the collector that its caller stops (`collect_until`). A mount
//! stops its collector thread at the unmount, and a round can wait a long time
//! (the grace, a writer that does not renew), so the stop must not wait for the
//! end of the round.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage_engine::conformance::{TestRefs, blob};
use storage_engine::{Clock, CollectOptions, Error, ManualClock, Store, SystemClock, Writer, collect, collect_until};

/// A store in memory with a tag `t` that was deleted: its pack is garbage.
fn garbage() -> Store {
    garbage_on(Arc::new(SystemClock::default()))
}

/// [`garbage`] on the clock `clock`.
fn garbage_on(clock: Arc<dyn Clock>) -> Store {
    let m = Arc::new(MemShared::new());
    let mut s = Store::new(m.clone(), m, std::env::temp_dir());
    s.clock = clock;
    s.t.poll = Duration::from_millis(10);
    let w = Writer::open(&s).unwrap();
    let root = w.put(&blob(1)).unwrap();
    w.publish("t", root, 0, b"").unwrap();
    w.close().unwrap();
    s.delete_tag("t").unwrap();
    s
}

/// A flag that is set before the call ends it at once: nothing is taken, so
/// the next collector does not wait for this one.
#[test]
fn a_stop_before_the_round_ends_it_at_once() {
    let s = garbage();
    let stop = AtomicBool::new(true);
    let e = collect_until(&s, &TestRefs, &CollectOptions::default(), &stop).unwrap_err();
    assert!(matches!(e, Error::Stopped), "{e}");
    assert_eq!(e.to_string(), "the call was stopped");
    let done = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    assert_eq!(done.packs, 1, "the garbage is freed by the next round: {done:?}");
}

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`. A test on a [`ManualClock`] that waits on
/// another thread has one, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        // real time: fixed wait (watchdog): the bound of a hung test
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// A flag that is set while the round waits for its grace ends the round within
/// a few polls, and the store is whole: the next round frees the pack. The
/// store is on a `ManualClock`: the flag is set while the round sleeps on it,
/// and the clock moves less than the grace.
#[test]
fn a_stop_ends_a_round_that_waits_for_its_grace() {
    let _dog = watchdog("a_stop_ends_a_round_that_waits_for_its_grace", Duration::from_secs(120));
    let clock = ManualClock::new();
    let s = Arc::new(garbage_on(clock.clone()));
    let stop = Arc::new(AtomicBool::new(false));
    // Set by the round thread right after `collect_until` returns.
    let ended = Arc::new(AtomicBool::new(false));
    let (ready, started) = mpsc::channel();
    let round = {
        let (s, stop, clock, ended) = (Arc::clone(&s), Arc::clone(&stop), clock.clone(), Arc::clone(&ended));
        std::thread::Builder::new()
            .name("collect".into())
            .spawn(move || {
                // The track is there before the test moves the clock: each
                // step waits until the round sleeps again or ends.
                let track = clock.track("collect");
                ready.send(()).unwrap();
                let o = CollectOptions { grace: Duration::from_secs(120), ..CollectOptions::default() };
                let e = collect_until(&s, &TestRefs, &o, &stop);
                // The virtual time at the end of the round. The track is still
                // there, so the clock cannot move between the return and this
                // read; the real-time exit of the thread is not counted.
                let end = clock.now();
                ended.store(true, Ordering::SeqCst);
                drop(track);
                (e, end)
            })
            .unwrap()
    };
    started.recv().unwrap();
    // An advance of zero returns when the round sleeps on the clock (it
    // settles the tracked thread first); then the flag is set.
    clock.advance(Duration::ZERO);
    let before = clock.now();
    stop.store(true, Ordering::SeqCst);
    // Move the clock until the round returns, not until its thread exits.
    clock.advance_until(s.t.poll, Duration::from_secs(60), || ended.load(Ordering::SeqCst));
    let (e, end) = round.join().unwrap();
    let e = e.unwrap_err();
    assert!(matches!(e, Error::Stopped), "{e}");
    let used = end.saturating_sub(before);
    assert!(used < Duration::from_secs(1), "the stop did not wait for the grace of 120 s: {used:?}");
    let done = clock.drive(s.t.poll, Duration::from_secs(60), || collect(&s, &TestRefs, &CollectOptions::default())).unwrap();
    assert_eq!(done.packs, 1, "the next round frees the pack: {done:?}");
}
