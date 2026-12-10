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
use slicefs_cli::handlers::{self as h, CreateResult, EmptyResult};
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
