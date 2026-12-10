//! `TokioClock` on paused tokio time. The sleeper is a std thread, not a tokio
//! worker, and the test moves the clock of the runtime with `advance`.

use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use storage_engine::Clock;
use storage_s3::TokioClock;

fn paused() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap()
}

/// The longest real time that a step of a test can take.
const REAL_LIMIT: Duration = Duration::from_secs(10);

#[test]
fn paused_tokio_time_drives_the_adapter() {
    let rt = paused();
    let clock = Arc::new(TokioClock::new(rt.handle().clone()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let sleeper = std::thread::spawn({
        let clock = clock.clone();
        move || {
            ready_tx.send(clock.now()).unwrap();
            clock.sleep(Duration::from_secs(10));
            done_tx.send(clock.now()).unwrap();
        }
    });
    let t0 = ready_rx.recv_timeout(REAL_LIMIT).unwrap();
    // The sleep task exists: no `advance` can come before its deadline is set.
    let end = Instant::now() + REAL_LIMIT;
    while rt.handle().metrics().num_alive_tasks() != 1 {
        assert!(Instant::now() < end, "the sleep task did not start");
        // real time: event poll: the std thread of the sleeper spawns its task
        std::thread::yield_now();
    }
    rt.block_on(async { tokio::time::advance(Duration::from_secs(9)).await });
    for _ in 0..10 {
        rt.block_on(tokio::task::yield_now());
    }
    assert!(done_rx.try_recv().is_err(), "the sleep ended 1 s too early");
    rt.block_on(async { tokio::time::advance(Duration::from_secs(1)).await });
    let end = Instant::now() + REAL_LIMIT;
    let t1 = loop {
        rt.block_on(tokio::task::yield_now());
        // real time: event poll: the sleeper thread wakes and sends its time
        match done_rx.recv_timeout(Duration::from_millis(10)) {
            Ok(t1) => break t1,
            Err(_) => assert!(Instant::now() < end, "the sleep did not end"),
        }
    };
    sleeper.join().unwrap();
    assert_eq!(t1 - t0, Duration::from_secs(10));
}

#[test]
#[should_panic(expected = "not a tokio worker")]
fn the_adapter_refuses_a_tokio_worker() {
    let rt = paused();
    let clock = TokioClock::new(rt.handle().clone());
    rt.block_on(async { clock.sleep(Duration::from_millis(1)) });
}
