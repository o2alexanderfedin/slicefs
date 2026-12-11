//! The threads that `mount::start` makes run on the clock of the mount
//! (Phase 45, VT-01). The mount runs in this process with no FUSE
//! (`mount::start`), on a directory store, with an `App` whose clock is a
//! `ManualClock`: only the test moves the time, so a wait of the mount is
//! virtual time and not real time.
//!
//! Every wait in this file has a limit of real time (the watchdog, and the
//! caps of the manual clock).

mod common;

use std::sync::mpsc;
use std::time::Duration;

use slicefs::{Config, ManualClock};
use slicefs_cli::handlers::{self as h, CreateResult, EmptyResult, WriteResult};
use slicefs_cli::mount::{start, StartArgs};
use slicefs_cli::seed;
use tempfile::TempDir;

/// No test of this file runs longer than this in real time.
const LIMIT: Duration = Duration::from_secs(120);

/// No unbounded wait: abort the process if the test does not end.
fn watchdog() -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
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
    seed::run_seed(&common::app(None), &store, &src, None).unwrap();

    let manual = ManualClock::new();
    let app = common::builder(Config::default()).clock(manual.clone()).build().unwrap();
    let args = StartArgs { commit_interval_secs: 5, ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    let fs = &started.fs;

    // A change that the commit timer must commit.
    let (ino, fh) = match h::handle_create(fs, 1, "new.txt", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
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
    seed::run_seed(&common::app(None), &store, &src, None).unwrap();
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

    let (ino, fh) = match h::handle_create(fs, 1, "idle.txt", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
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
