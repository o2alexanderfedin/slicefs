//! Calls that wait while they are held. The end of a hold after 10 s is a
//! unit test in `src/hold.rs`.

use lab_facade::*;
use lab_world::FaultWorld;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

fn world() -> Arc<dyn World> {
    let spec = WorldSpec {
        model: CrashModel::AckDurable,
        payload_on_disk: false,
        seed: 1,
    };
    FaultWorld::new(spec, None, None)
}

/// Waits until `n` callers are parked, 5 s at most.
fn wait_parked(w: &dyn World, space: Space, op: &'static str, n: usize) {
    let until = Instant::now() + Duration::from_secs(5);
    while w.faults().unwrap().parked(space, op) != n {
        assert!(Instant::now() < until, "not {n} callers at {op}");
        thread::yield_now();
    }
}

#[test]
fn a_held_call_parks_and_goes_on_at_the_release() {
    let w = world();
    let f = w.faults().unwrap();
    f.hold(Space::Blob, "put", true).unwrap();
    let done = AtomicBool::new(false);
    thread::scope(|t| {
        for k in ["a", "b"] {
            let (w, done) = (&w, &done);
            t.spawn(move || {
                let b = w.blobs().unwrap();
                b.put(k, b"1", PutCond::Always).unwrap();
                done.store(true, Ordering::SeqCst);
            });
        }
        wait_parked(&*w, Space::Blob, "put", 2);
        // Other calls go on, and the parked ones did nothing.
        assert!(w.blobs().unwrap().head("a").unwrap().is_none());
        w.refs().unwrap().cas("r", None, b"1").unwrap();
        assert!(!done.load(Ordering::SeqCst));
        assert_eq!(f.steps(), 1);
        f.hold(Space::Blob, "put", false).unwrap();
    });
    assert!(done.load(Ordering::SeqCst));
    assert_eq!(f.parked(Space::Blob, "put"), 0);
    assert_eq!(f.names(Space::Blob), ["a", "b"]);
}

#[test]
fn clear_ends_the_holds() {
    let w = world();
    let f = w.faults().unwrap();
    f.hold(Space::Log, "sync", true).unwrap();
    f.hold(Space::Local, "len", true).unwrap();
    thread::scope(|t| {
        t.spawn(|| w.log().unwrap().sync().unwrap());
        t.spawn(|| w.local().unwrap().len("a").unwrap_err());
        wait_parked(&*w, Space::Log, "sync", 1);
        wait_parked(&*w, Space::Local, "len", 1);
        f.clear();
    });
    w.log().unwrap().sync().unwrap();
}

#[test]
fn a_call_that_was_parked_over_a_crash_does_nothing() {
    let w = world();
    let f = w.faults().unwrap();
    f.hold(Space::Blob, "put", true).unwrap();
    thread::scope(|t| {
        let call = t.spawn(|| {
            let b = w.blobs().unwrap();
            b.put("a", b"1", PutCond::Always).unwrap_err().kind
        });
        wait_parked(&*w, Space::Blob, "put", 1);
        w.crash();
        f.hold(Space::Blob, "put", false).unwrap();
        assert_eq!(call.join().unwrap(), ErrorKind::Crashed);
    });
    assert!(f.names(Space::Blob).is_empty());
}

#[test]
fn only_a_known_call_can_be_held() {
    let w = world();
    let f = w.faults().unwrap();
    for (space, op) in [
        (Space::Blob, "puts"),
        (Space::Kv, "store"),
        (Space::Device, "poll"),
    ] {
        let e = f.hold(space, op, true).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Unsupported);
        assert_eq!(f.parked(space, op), 0);
    }
}
