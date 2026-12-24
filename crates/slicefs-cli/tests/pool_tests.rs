//! Tests of the request worker pool (Phase 21): the parallel run, the
//! queue bounds in slots and in bytes, the drain and its time limit, and
//! the counters. No fuser type and no file system: only `pool` and std.
//! Every wait has a deadline; a parked job ends after 10 s at most.

pub mod common;

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use slicefs_cli::pool::{Job, Pool, QUEUE_BYTES};
use storage_engine::{Clock, ManualClock};

/// A job parks on this until `open` (or for 10 s at most).
#[derive(Clone, Default)]
struct Release(Arc<(Mutex<bool>, Condvar)>);

impl Release {
    fn open(&self) {
        *self.0 .0.lock().unwrap() = true;
        self.0 .1.notify_all();
    }

    fn wait(&self) {
        let g = self.0 .0.lock().unwrap();
        let _ = self.0 .1.wait_timeout_while(g, Duration::from_secs(10), |open| !*open).unwrap();
    }
}

/// Submit a job that signals its start and then parks until `rel` opens.
/// Return the receiver of the start signal.
fn park(pool: &Pool, rel: &Release) -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    let rel = rel.clone();
    pool.submit(
        0,
        Box::new(move || {
            let _ = tx.send(());
            rel.wait();
        }),
    );
    rx
}

/// Wait for the start signal of a parked job (5 s at most).
fn started(rx: &Receiver<()>) {
    rx.recv_timeout(Duration::from_secs(5)).expect("the parked job started");
}

/// The count of the jobs that ran; each job tells a waiter.
#[derive(Default)]
struct Ran {
    n: Mutex<usize>,
    more: Condvar,
}

impl Ran {
    fn load(&self) -> usize {
        *self.n.lock().unwrap()
    }
}

/// A job that adds 1 to `ran`.
fn count(ran: &Arc<Ran>) -> Job {
    let ran = Arc::clone(ran);
    Box::new(move || {
        *ran.n.lock().unwrap() += 1;
        ran.more.notify_all();
    })
}

/// Wait until `ran` is `n` (2 s at most); return the last value.
fn wait_count(ran: &Ran, n: usize) -> usize {
    let g = ran.n.lock().unwrap();
    *ran.more.wait_timeout_while(g, Duration::from_secs(2), |got| *got < n).unwrap().0
}

/// Wait (an event poll of real time, 5 s at most) until one submit of
/// `pool` waits for room in the queue.
fn waits_to_submit(pool: &Pool) {
    let t = Instant::now();
    while pool.test_submits_waiting() != 1 {
        assert!(t.elapsed() < Duration::from_secs(5), "no submit waits for room in the queue");
        std::thread::yield_now();
    }
}

const LARGE: usize = 1 << 30;

#[test]
fn jobs_run_in_parallel() {
    let pool = Pool::new(4).unwrap();
    let both = Arc::new((Mutex::new(0usize), Condvar::new()));
    let (tx, rx) = mpsc::channel();
    for _ in 0..4 {
        let both = Arc::clone(&both);
        let tx = tx.clone();
        pool.submit(
            0,
            Box::new(move || {
                let (m, cv) = &*both;
                let mut n = m.lock().unwrap();
                *n += 1;
                cv.notify_all();
                let (n, _) = cv.wait_timeout_while(n, Duration::from_secs(5), |n| *n < 4).unwrap();
                let _ = tx.send(*n);
            }),
        );
    }
    for _ in 0..4 {
        let seen = rx.recv_timeout(Duration::from_secs(6)).expect("a job ended");
        assert_eq!(seen, 4, "each job saw all 4 jobs started at the same time");
    }
    pool.drain_and_join(Duration::from_secs(5)).expect("drain");
}

#[test]
fn jobs_run_on_named_workers() {
    let pool = Pool::new(2).unwrap();
    let (tx, rx) = mpsc::channel();
    pool.submit(
        0,
        Box::new(move || {
            let _ = tx.send(std::thread::current().name().unwrap_or("").to_owned());
        }),
    );
    let name = rx.recv_timeout(Duration::from_secs(2)).expect("the job ran");
    assert!(name.starts_with("slicefs-worker-"), "thread name {name:?}");
    pool.drain_and_join(Duration::from_secs(5)).expect("drain");
}

#[test]
fn submit_blocks_at_the_slot_bound() {
    let pool = Pool::with_limits(1, 2, LARGE, Duration::from_secs(10)).unwrap();
    let rel = Release::default();
    let ran = Arc::new(Ran::default());
    started(&park(&pool, &rel));
    pool.submit(0, count(&ran));
    pool.submit(0, count(&ran));
    std::thread::scope(|s| {
        let (tx, rx) = mpsc::channel();
        let pool = &pool;
        let job = count(&ran);
        s.spawn(move || {
            pool.submit(0, job);
            let _ = tx.send(());
        });
        // The submit waits for a free slot (the event of its wait), so it
        // has not returned.
        waits_to_submit(pool);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty), "a submit to a queue with no free slot blocks");
        rel.open();
        rx.recv_timeout(Duration::from_secs(2)).expect("the submit returns after the release");
    });
    assert_eq!(wait_count(&ran, 3), 3, "the queued jobs ran");
    let st = pool.drain_and_join(Duration::from_secs(5)).expect("drain");
    assert_eq!(st.jobs, 4, "all 4 jobs ran");
}

#[test]
fn submit_blocks_at_the_byte_bound() {
    let pool = Pool::with_limits(1, 16, 1000, Duration::from_secs(10)).unwrap();
    let rel = Release::default();
    let ran = Arc::new(Ran::default());
    started(&park(&pool, &rel));
    pool.submit(600, count(&ran));
    std::thread::scope(|s| {
        let (tx, rx) = mpsc::channel();
        let pool = &pool;
        let job = count(&ran);
        s.spawn(move || {
            pool.submit(600, job);
            let _ = tx.send(());
        });
        // The submit waits for room for its bytes (the event of its wait),
        // so it has not returned.
        waits_to_submit(pool);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty), "a submit over the byte bound blocks");
        rel.open();
        rx.recv_timeout(Duration::from_secs(2)).expect("the submit returns after the release");
    });
    assert_eq!(wait_count(&ran, 2), 2, "both jobs ran");
    let st = pool.drain_and_join(Duration::from_secs(5)).expect("drain");
    assert_eq!(st.max_weight, 600);
}

/// A job heavier than the byte bound goes into an empty queue at once. The
/// pool is on a `ManualClock` that nobody moves: a wait for space waits on
/// that clock and never ends, so the watchdog fails the test. A submit that
/// returns did not wait.
#[test]
fn an_oversize_job_passes_when_the_queue_is_empty() {
    let _dog = common::watchdog("an_oversize_job_passes_when_the_queue_is_empty", Duration::from_secs(60));
    let manual = ManualClock::new();
    let pool = Pool::with_clock(1, manual.clone()).unwrap();
    let ran = Arc::new(Ran::default());
    let weight = QUEUE_BYTES + 1;
    pool.submit(weight, count(&ran));
    assert_eq!(manual.now(), Duration::ZERO, "the clock did not move");
    assert_eq!(wait_count(&ran, 1), 1, "the oversize job ran");
    let st = pool.drain_and_join(Duration::from_secs(5)).expect("drain");
    assert_eq!(st.max_weight, weight, "the job over the byte bound is the heaviest job");
}

/// The drain starts while a job is parked and 4 jobs wait in the queue (the
/// 4 slots of a pool with one worker); it runs them all. The pool is on a
/// `ManualClock`: the drain waits in slices of it, so the clock shows when
/// the drain is in its wait. The clock does not move.
#[test]
fn drain_runs_every_queued_job() {
    let _dog = common::watchdog("drain_runs_every_queued_job", Duration::from_secs(60));
    let manual = ManualClock::new();
    let pool = Pool::with_clock(1, manual.clone()).unwrap();
    let rel = Release::default();
    let ran = Arc::new(Ran::default());
    started(&park(&pool, &rel));
    for _ in 0..4 {
        pool.submit(0, count(&ran));
    }
    let r = std::thread::scope(|s| {
        let h = s.spawn(move || pool.drain_and_join(Duration::from_secs(5)));
        // The drain waits (a slice of the clock) with the queue closed.
        let t = Instant::now();
        while manual.next_deadline().is_none() {
            assert!(t.elapsed() < Duration::from_secs(5), "the drain did not start its wait");
            std::thread::yield_now();
        }
        rel.open();
        h.join().unwrap()
    });
    let st = r.expect("the drain ends in its limit");
    assert_eq!(st.jobs, 5, "the drain returned after all 5 jobs");
    assert_eq!(ran.load(), 4, "every queued job ran");
}

/// The drain of a pool whose worker stays parked ends at its limit with
/// `Err(1)`. The pool is on a `ManualClock`; the drain runs in `drive`, so
/// the clock moves only while the drain waits. A drain that does not end at
/// its limit reaches the limit of the drive (the limit and a few steps).
#[test]
fn drain_limit_reports_a_stuck_worker() {
    let _dog = common::watchdog("drain_limit_reports_a_stuck_worker", Duration::from_secs(60));
    let manual = ManualClock::new();
    let pool = Pool::with_clock(1, manual.clone()).unwrap();
    let rel = Release::default();
    started(&park(&pool, &rel));
    let limit = Duration::from_millis(200);
    let step = Duration::from_millis(10);
    let begin = manual.now();
    let r = manual.drive(step, limit + step * 4, || pool.drain_and_join(limit));
    let used = manual.now() - begin;
    rel.open();
    assert!(matches!(r, Err(1)), "one worker is still busy: {r:?}");
    assert!(used >= limit, "the drain gave up after {used:?} of the clock, before its limit {limit:?}");
}

#[test]
fn stats_count_the_queue_and_the_jobs_per_worker() {
    let pool = Pool::with_limits(2, 8, LARGE, Duration::from_secs(10)).unwrap();
    let rel = Release::default();
    let ran = Arc::new(Ran::default());
    let a = park(&pool, &rel);
    let b = park(&pool, &rel);
    started(&a);
    started(&b);
    for _ in 0..3 {
        pool.submit(0, count(&ran));
    }
    let now = pool.stats();
    assert_eq!(now.queue_now, 3, "3 jobs wait: {now:?}");
    assert!(now.queue_max >= 3, "the largest depth: {now:?}");
    rel.open();
    let st = pool.drain_and_join(Duration::from_secs(5)).expect("drain");
    assert_eq!(st.queue_now, 0, "{st:?}");
    assert_eq!(st.jobs, 5, "{st:?}");
    assert_eq!(st.jobs_per_worker.len(), 2, "{st:?}");
    assert_eq!(st.jobs_per_worker.iter().sum::<u64>(), st.jobs, "{st:?}");
    let line = st.to_string();
    assert!(line.starts_with("pool: workers=2 jobs=5 "), "{line}");
    assert!(line.contains("queue_max=") && line.contains("jobs_per_worker="), "{line}");
}

#[cfg(debug_assertions)]
#[test]
fn a_submit_with_a_lock_held_panics() {
    use chunk_store::sync::{rank, Rank};
    let pool = Pool::new(1).unwrap();
    let marker = rank::enter(Rank::Short);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pool.submit(0, Box::new(|| {}))));
    drop(marker);
    assert!(r.is_err(), "a submit with a ranked lock held panics");
    pool.drain_and_join(Duration::from_secs(5)).expect("drain");
}
