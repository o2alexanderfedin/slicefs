//! The threads that `mount::start` makes run on the clock of the mount
//! (Phase 45, VT-01). The mount runs in this process with no FUSE
//! (`mount::start`), on a directory store, with an `App` whose clock is a
//! `ManualClock`: only the test moves the time, so a wait of the mount is
//! virtual time and not real time.
//!
//! Every wait in this file has a limit of real time (the watchdog, and the
//! caps of the manual clock).

pub mod common;

use std::sync::mpsc;
use std::time::Duration;

use slicefs::{Config, ManualClock};
use slicefs_cli::handlers::{self as h, CreateResult, EmptyResult, WriteResult};
use slicefs_cli::mount::{start, StartArgs};
use slicefs_cli::test_flow;
use tempfile::TempDir;

/// No test of this file runs longer than this in real time.
const LIMIT: Duration = Duration::from_secs(120);

/// No unbounded wait: abort the process if the test does not end.
fn watchdog() -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        // real time: watchdog: the real-time bound of a test that hangs
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(LIMIT) {
            eprintln!("mount_clock_tests watchdog: no finish after {} s", LIMIT.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// The commit timer of a mount waits on the mount clock: with an interval of
/// 5 s, a change is not committed when the clock has moved by 4 s, and it is
/// committed when the clock moves past 5 s, with no real wait of 5 s.
#[test]
fn a_commit_timer_commits_on_the_manual_clock() {
    let _dog = watchdog();
    let dir = TempDir::new().unwrap();
    // The store, seeded on the system clock (a seed has no wait of its own).
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"committed by the seed").unwrap();
    let store = dir.path().join("store");
    test_flow::create_seed_clone(&common::app(None), &store, &src, "base", None).unwrap();

    let manual = ManualClock::new();
    let app = common::builder(Config::default()).clock(manual.clone()).build().unwrap();
    let args = StartArgs { commit_interval_secs: 5, ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    let fs = &started.fs;

    // A change that the commit timer must commit.
    let (ino, fh) = match h::handle_create(fs, 1, "new.txt", 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        CreateResult::Error(e) => panic!("create: errno {e}"),
    };
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok));
    assert!(fs.meta().has_uncommitted_changes(), "the create is not committed yet");

    manual.advance(Duration::from_secs(4));
    assert!(fs.meta().has_uncommitted_changes(), "the timer committed before its interval of the mount clock");
    // A commit can wait on the clock (a store retry): wait for the result, not for one advance.
    let used = manual.advance_until(Duration::from_millis(100), Duration::from_secs(10), || !fs.meta().has_uncommitted_changes());
    eprintln!("the commit timer committed {used:?} of the clock after the first 4 s");
    started.stop();
}

/// A mount with no commit timer on a new store, on `manual`.
fn mount_on(dir: &TempDir, manual: &std::sync::Arc<ManualClock>) -> slicefs_cli::mount::Started {
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let store = dir.path().join("store");
    test_flow::create_seed_clone(&common::app(None), &store, &src, "base", None).unwrap();
    let app = common::builder(Config::default()).clock(manual.clone()).build().unwrap();
    start(&app, &store, &StartArgs::default(), None).unwrap()
}

/// The flusher of a mount reads the mount clock (VT-01): a small file with
/// no more writes is not saved while the clock is below the idle time, and
/// it is saved when the clock passes the idle time, with no real wait of
/// the idle time. The mount has no commit timer: only the flusher can save
/// the file. The second handle stays open (a release would save it).
#[test]
fn an_idle_file_is_saved_on_the_manual_clock() {
    let _dog = watchdog();
    let dir = TempDir::new().unwrap();
    let manual = ManualClock::new();
    let started = mount_on(&dir, &manual);
    let fs = &started.fs;
    let idle = Duration::from_secs(fs.test_dirty_config().idle_secs);

    let (ino, fh) = match h::handle_create(fs, 1, "idle.txt", 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        CreateResult::Error(e) => panic!("create: errno {e}"),
    };
    let data = vec![7u8; 4096];
    assert!(matches!(h::handle_write(fs, fh, 0, &data), WriteResult::Ok(n) if n as usize == data.len()));
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok));
    // A write to a file that has content makes an overlay with dirty data.
    let fh = fs.test_open(ino, libc::O_RDWR).unwrap().0;
    assert!(matches!(h::handle_write(fs, fh, 0, &[9u8; 512]), WriteResult::Ok(512)));
    assert!(!fs.test_is_streaming(fh), "the file is an overlay");
    assert!(fs.test_dirty_cost(ino) > 0, "the write is dirty");

    manual.advance(idle - Duration::from_secs(1));
    assert!(fs.test_dirty_cost(ino) > 0, "the flusher saved the file before its idle time on the mount clock");
    // A pass can wait on the clock in a store call: wait for the result, not for one advance.
    let used = manual.advance_until(Duration::from_millis(100), Duration::from_secs(10), || fs.test_dirty_cost(ino) == 0);
    eprintln!("the flusher saved the idle file {used:?} of the clock after the first {:?}", idle - Duration::from_secs(1));
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok));
    started.stop();
}

/// A throttled writer waits on the mount clock (VT-01): with a throttle
/// limit of 60 s and a paused flusher (no pass frees memory), the writer
/// still waits when the clock has moved by 59 s, and it pays and writes
/// when the clock passes 60 s, with no real wait of 60 s.
#[test]
fn a_throttled_writer_pays_at_the_limit_of_the_manual_clock() {
    let _dog = watchdog();
    let dir = TempDir::new().unwrap();
    let manual = ManualClock::new();
    let started = mount_on(&dir, &manual);
    let fs = &started.fs;
    // A writer waits only while a flusher runs.
    let t = std::time::Instant::now();
    while !fs.test_flusher_running() {
        assert!(t.elapsed() < Duration::from_secs(10), "the flusher of the mount runs");
        std::thread::yield_now();
    }
    let (ino, fh) = match h::handle_create(fs, 1, "throttled.txt", 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        CreateResult::Error(e) => panic!("create: errno {e}"),
    };
    assert!(matches!(h::handle_write(fs, fh, 0, &[7u8; 4096]), WriteResult::Ok(4096)));
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok));
    let fh = fs.test_open(ino, libc::O_RDWR).unwrap().0;
    assert!(matches!(h::handle_write(fs, fh, 0, &[9u8; 512]), WriteResult::Ok(512)));
    assert!(fs.test_dirty_cost(ino) > 0, "the write is dirty");
    // A paused flusher still wakes each pass: a long pass keeps the steps of the advance few.
    fs.test_pause_flusher(true);
    fs.test_set_flush_pass(60_000);
    fs.test_set_throttle_wait(60_000);
    fs.test_set_dirty_budget(1);

    let (tx, rx) = mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(move || {
            let admit = fs.throttle_write();
            let r = {
                let _gate = fs.gate_shared();
                h::handle_write_admitted(fs, fh, 512, &[1u8; 512], 0, admit)
            };
            tx.send((admit, r)).unwrap();
        });
        let t = std::time::Instant::now();
        while fs.test_throttled_now() != 1 {
            assert!(t.elapsed() < Duration::from_secs(10), "the writer waits in the throttle");
            std::thread::yield_now();
        }
        manual.advance(Duration::from_secs(59));
        assert!(rx.try_recv().is_err(), "the writer left the throttle before its limit on the mount clock");
        manual.advance(Duration::from_secs(1));
        let got = rx.recv_timeout(Duration::from_secs(5));
        // Let the writer end on a failure: the stop of the flusher wakes it.
        if got.is_err() {
            started.fs.stop_flusher();
        }
        let (admit, r) = got.expect("the writer returns when the mount clock passes the limit");
        assert!(admit.pay, "the writer pays after the limit");
        assert!(matches!(r, WriteResult::Ok(512)), "the write is in: {r:?}");
    });
    assert_eq!(fs.test_flusher_stats().timeouts, 1, "one throttle wait reached the limit");
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok));
    started.stop();
}
