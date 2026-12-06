//! A round of the collector that its caller stops (`collect_until`). A mount
//! stops its collector thread at the unmount, and a round can wait a long time
//! (the grace, a writer that does not renew), so the stop must not wait for the
//! end of the round.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use storage::mem_shared::MemShared;
use storage_engine::conformance::{TestRefs, blob};
use storage_engine::{CollectOptions, Error, Store, Writer, collect, collect_until};

/// A store in memory with a tag `t` that was deleted: its pack is garbage.
fn garbage() -> Store {
    let m = Arc::new(MemShared::new());
    let mut s = Store::new(m.clone(), m, std::env::temp_dir());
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

/// A flag that is set while the round waits for its grace ends the round within
/// a few polls, and the store is whole: the next round frees the pack.
#[test]
fn a_stop_ends_a_round_that_waits_for_its_grace() {
    let s = garbage();
    let stop = Arc::new(AtomicBool::new(false));
    let late = Arc::clone(&stop);
    let setter = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        late.store(true, Ordering::SeqCst);
    });
    let begin = Instant::now();
    let o = CollectOptions { grace: Duration::from_secs(120), ..CollectOptions::default() };
    let e = collect_until(&s, &TestRefs, &o, &stop).unwrap_err();
    setter.join().unwrap();
    assert!(matches!(e, Error::Stopped), "{e}");
    assert!(begin.elapsed() < Duration::from_secs(30), "the stop did not wait for the grace of 120 s: {:?}", begin.elapsed());
    let done = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    assert_eq!(done.packs, 1, "the next round frees the pack: {done:?}");
}
