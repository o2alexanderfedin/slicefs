//! Lock wait and hold rows for ROADMAP Phase 19 criteria 1 and 2 (D-11).
//!
//! A writer's rebase step on file F is parked in its I/O phase (Phase B, no
//! cell lock): the rebase hook is the injected writer I/O. While it is
//! parked, readers of F (criterion 1) or requests on another file Y
//! (criterion 2) run through the request handlers. The writer is parked until
//! every one of them has ended: a lock held across the park would make them
//! wait for the writer, so they could not end, and the `parked_still` check
//! fails.
//!
//! Virtual time (VT-03): the file system is on a `ManualClock`. The lock-stats
//! recorder reads the clock that each lock gets from the store, so here it
//! reads the manual clock. Nothing moves the clock while the requests run.
//! When they have ended, and while the writer is still parked, the test moves
//! the clock by `PARK`. The rows are window rows: reset at the park and read
//! after the writer has ended. So the rows must show:
//! - a wait of exactly 0 at every site, and a read time of exactly 0;
//! - a hold of exactly 0 at every site: a lock that the writer holds across
//!   the park (ranked or not, in every build) has a hold of `PARK` or more;
//! - samples at the checked sites.
//!
//! In a debug build the test also checks the rank stack of the writer at the
//! park (`rank::held()`): no shim lock and no commit gate.
//!
//! A separate test binary: the lock recorder is process-global. The tests
//! take one static mutex, so their counts do not mix.
#![cfg(feature = "lock-stats")]

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::lock_stats::{self, SiteStats};
use chunk_store::sync::{rank, Rank};
use metadata::wal::WalConfig;
use slicefs_cli::filesystem::{RebaseHook, SliceFsFilesystem};
use slicefs_cli::handlers::{self as h, CreateResult, DataResult, EmptyResult, OpenResult, WriteResult};
use storage_engine::{Clock, ManualClock};
use tempfile::TempDir;

const S_IFREG: u32 = 0o100_000;
const ROOT: u64 = 1;
const KIB: usize = 1 << 10;
/// The virtual time that the test moves the clock while the writer is
/// parked, after the requests have ended.
const PARK: Duration = Duration::from_secs(1);
/// No unbounded wait: the hook goes on by itself after this real time.
const WAIT: Duration = Duration::from_secs(5);

static ALONE: Mutex<()> = Mutex::new(());

fn seeded(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn create(fs: &SliceFsFilesystem, name: &str) -> (u64, u64) {
    match h::handle_create(fs, ROOT, name, S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        CreateResult::Error(e) => panic!("create {name} errno {e}"),
    }
}

fn write(fs: &SliceFsFilesystem, fh: u64, off: usize, data: &[u8]) {
    match h::handle_write(fs, fh, off as u64, data) {
        WriteResult::Ok(n) => assert_eq!(n as usize, data.len(), "short write"),
        WriteResult::Error(e) => panic!("write errno {e}"),
    }
}

fn read(fs: &SliceFsFilesystem, ino: u64, off: usize, n: usize) -> Vec<u8> {
    match h::handle_read(fs, ino, off as u64, n as u32) {
        DataResult::Ok(d) => d,
        DataResult::Error(e) => panic!("read errno {e}"),
    }
}

fn release(fs: &SliceFsFilesystem, ino: u64, fh: u64) {
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok), "release");
}

/// A store with a per-operation write log on a `ManualClock`. File `f`: 1
/// MiB, closed, then open read-write in overlay mode with a dirty limit of 64
/// KiB, so a 128 KiB write runs a rebase step. Returns the store dir, the
/// clock, the fs, the inode and the handle.
fn overlay_file() -> (TempDir, Arc<ManualClock>, SliceFsFilesystem, u64, u64) {
    let dir = TempDir::new().unwrap();
    let manual = ManualClock::new();
    let app = common::manual_app(Arc::clone(&manual), storage_engine::Tuning::default());
    let fs = common::new_fs_on(&app, dir.path(), WalConfig::PerOp);
    assert!(std::ptr::addr_eq(Arc::as_ptr(&fs.clock()), Arc::as_ptr(&manual)), "the file system is not on the manual clock");
    let (ino, fh) = create(&fs, "f");
    write(&fs, fh, 0, &seeded(1, 1 << 20));
    release(&fs, ino, fh);
    fs.test_set_dirty_limit(64 * KIB);
    let fh = match h::handle_open(&fs, ino, libc::O_RDWR) {
        OpenResult::Ok(fh, _) => fh,
        OpenResult::Error(e) => panic!("open errno {e}"),
    };
    write(&fs, fh, 512 * KIB, &seeded(2, 4 * KIB));
    (dir, manual, fs, ino, fh)
}

/// The ranked locks that the writer thread held at the park; `None` until
/// the hook parks.
type HeldAtPark = Arc<Mutex<Option<Vec<(Rank, u64)>>>>;

/// A rebase hook and its handles: see [`held_hook_at`].
type Hook = (RebaseHook, Receiver<()>, Sender<()>, Arc<AtomicBool>, HeldAtPark);

/// A rebase hook that parks its first call (see [`held_hook_at`]). Later
/// calls (more rebase steps of the write or of the finalize, which also run
/// with the cell unlocked) do not park.
fn held_hook() -> Hook {
    held_hook_at(1)
}

fn print_rows(test: &str, snap: &[SiteStats]) {
    println!("rows {test}");
    for s in snap {
        println!(
            "lock site={} n={} wait_max_us={:.1} hold_max_us={:.1}",
            s.label,
            s.count,
            s.wait_max_ns as f64 / 1000.0,
            s.hold_max_ns as f64 / 1000.0
        );
    }
}

fn site<'a>(snap: &'a [SiteStats], label: &str) -> &'a SiteStats {
    snap.iter().find(|s| s.label == label).unwrap_or_else(|| panic!("no site {label}"))
}

/// The clock moves only by `PARK` while the writer is parked: each wait
/// and each hold of the window rows is exactly 0. A lock held across the
/// park has a hold of `PARK` or more.
fn assert_zero_rows(snap: &[SiteStats]) {
    for s in snap {
        assert_eq!(s.wait_max_ns, 0, "lock site {} waited {} ns of the clock", s.label, s.wait_max_ns);
        assert_eq!(s.hold_max_ns, 0, "lock site {} was held {} ns of the clock (a hold across the park is {PARK:?} or more)", s.label, s.hold_max_ns);
    }
}

/// Move the clock by `PARK` while the writer is parked (the requests have
/// ended), then let the writer go on.
fn pass_the_park(manual: &ManualClock, go: &std::sync::mpsc::Sender<()>) {
    let before = manual.now();
    manual.advance(PARK);
    assert_eq!(manual.now() - before, PARK, "the clock moved by PARK");
    go.send(()).ok();
}

/// The writer thread held no ranked lock at the park (Phase 19 criteria 1
/// and 2: no shim lock and no commit gate across the parked writer I/O).
/// Only a debug build has the rank stack; the zero rows check every build.
fn assert_no_rank_held(held: &HeldAtPark) {
    let held = held.lock().unwrap().clone().expect("the hook parked the writer");
    println!("rank_held_at_park={held:?}");
    assert!(held.is_empty(), "the parked writer thread held the ranked locks {held:?}");
}

/// Criterion 1: two readers of F read 50 times each while the writer's
/// rebase I/O on F is parked; no read waits for it.
#[test]
fn readers_do_not_wait_for_writer_io_rows() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, manual, fs, ino, fh) = overlay_file();
    let base = seeded(1, 1 << 20);
    let big = seeded(3, 128 * KIB);
    let (hook, parked, go, out, held) = held_hook();
    fs.test_set_rebase_hook(Some(hook));
    let (slowest, snap) = std::thread::scope(|s| {
        let w = s.spawn(|| write(&fs, fh, 256 * KIB, &big));
        parked.recv_timeout(WAIT).expect("the rebase reached its I/O phase");
        lock_stats::reset();
        let readers: Vec<_> = (0..2)
            .map(|_| {
                s.spawn(|| {
                    let mut slowest = Duration::ZERO;
                    for i in 0..50 {
                        // Even reads: the range of the parked write (overlay).
                        // Odd reads: stored content (through `readers`).
                        let (off, want) = if i % 2 == 0 { (256 * KIB, &big[..4 * KIB]) } else { (768 * KIB, &base[768 * KIB..772 * KIB]) };
                        let t0 = manual.now();
                        let got = read(&fs, ino, off, 4 * KIB);
                        slowest = slowest.max(manual.now() - t0);
                        assert!(got == want, "read at {off}: the whole write or the stored bytes");
                    }
                    slowest
                })
            })
            .collect();
        let slowest = readers.into_iter().map(|r| r.join()).collect::<Vec<_>>();
        let parked_still = !out.load(Ordering::SeqCst);
        pass_the_park(&manual, &go);
        w.join().expect("writer panicked");
        assert!(parked_still, "the reads did not end while the writer's I/O was parked");
        (slowest.into_iter().map(|r| r.expect("reader panicked")).max().unwrap(), lock_stats::snapshot())
    });
    fs.test_set_rebase_hook(None);
    print_rows("readers_do_not_wait_for_writer_io", &snap);
    println!("slowest_read_ns={}", slowest.as_nanos());
    assert_eq!(slowest, Duration::ZERO, "a read took {slowest:?} of the clock while the writer's I/O was parked");
    for label in ["file_cell", "readers"] {
        assert!(site(&snap, label).count > 0, "no samples for lock site {label}");
    }
    assert_zero_rows(&snap);
    assert_no_rank_held(&held);
    release(&fs, ino, fh);
}

/// Criterion 2: while the rebase I/O of file X is parked, one thread writes,
/// reads and fsyncs file Y 20 times; no lock site waits for X.
#[test]
fn other_files_do_not_wait_rows() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, manual, fs, x, fx) = overlay_file();
    let (y, fy) = create(&fs, "y");
    let big = seeded(4, 128 * KIB);
    let (hook, parked, go, out, held) = held_hook();
    fs.test_set_rebase_hook(Some(hook));
    let (slowest, snap) = std::thread::scope(|s| {
        let w = s.spawn(|| write(&fs, fx, 256 * KIB, &big));
        parked.recv_timeout(WAIT).expect("the rebase of X reached its I/O phase");
        lock_stats::reset();
        let other = s.spawn(|| {
            let mut slowest = Duration::ZERO;
            for i in 0..20 {
                let piece = seeded(100 + i as u64, 4 * KIB);
                let t0 = manual.now();
                write(&fs, fy, i * 4 * KIB, &piece);
                let got = read(&fs, y, i * 4 * KIB, 4 * KIB);
                assert!(matches!(h::handle_fsync(&fs, y, fy), EmptyResult::Ok), "fsync of Y");
                slowest = slowest.max(manual.now() - t0);
                assert!(got == piece, "Y reads back its write");
            }
            slowest
        });
        let slowest = other.join();
        let parked_still = !out.load(Ordering::SeqCst);
        pass_the_park(&manual, &go);
        w.join().expect("writer of X panicked");
        assert!(parked_still, "the requests on Y did not end while the I/O of X was parked");
        (slowest.expect("the thread on Y panicked"), lock_stats::snapshot())
    });
    fs.test_set_rebase_hook(None);
    print_rows("other_files_do_not_wait", &snap);
    println!("slowest_y_round_ns={}", slowest.as_nanos());
    assert_eq!(slowest, Duration::ZERO, "a round on Y took {slowest:?} of the clock while the I/O of X was parked");
    // `wal_pending`: the queue of the records appended to the write log, which
    // the requests on Y append to; no code takes `wal_queue` since the old
    // write log went (41-17).
    for label in ["file_cell", "wal_pending", "inode_live"] {
        assert!(site(&snap, label).count > 0, "no samples for lock site {label}");
    }
    assert_zero_rows(&snap);
    assert_no_rank_held(&held);
    release(&fs, x, fx);
    release(&fs, y, fy);
}

/// A rebase hook that parks its call number `n` (from 1) until `go` (at
/// most `WAIT`), tells `parked` when it gets there, and sets `out` when it
/// goes on. Before it tells `parked`, it stores the ranked locks of the
/// writer thread (`rank::held()`) in the last handle. Other calls do not
/// park.
fn held_hook_at(n: usize) -> Hook {
    let (parked_tx, parked_rx) = channel();
    let (go_tx, go_rx) = channel::<()>();
    let out = Arc::new(AtomicBool::new(false));
    let held: HeldAtPark = Arc::new(Mutex::new(None));
    let (calls, go_rx, out2, held2) = (std::sync::atomic::AtomicUsize::new(0), Mutex::new(go_rx), out.clone(), held.clone());
    let hook: RebaseHook = Arc::new(move || {
        if calls.fetch_add(1, Ordering::SeqCst) + 1 == n {
            *held2.lock().unwrap() = Some(rank::held());
            parked_tx.send(()).ok();
            // real time: watchdog: the hook goes on by itself after WAIT, so a test that fails does not hang
            let _ = go_rx.lock().unwrap().recv_timeout(WAIT);
            out2.store(true, Ordering::SeqCst);
        }
    });
    (hook, parked_rx, go_tx, out, held)
}

/// Two readers of `ino` read 50 times each, in turn at the `(offset,
/// bytes)` places of `want`; returns the slowest read on `clock`.
fn two_readers(fs: &SliceFsFilesystem, clock: &dyn Clock, ino: u64, want: &[(usize, Vec<u8>)]) -> Duration {
    std::thread::scope(|s| {
        let readers: Vec<_> = (0..2)
            .map(|_| {
                s.spawn(|| {
                    let mut slowest = Duration::ZERO;
                    for i in 0..50 {
                        let (off, bytes) = &want[i % want.len()];
                        let t0 = clock.now();
                        let got = read(fs, ino, *off, bytes.len());
                        slowest = slowest.max(clock.now() - t0);
                        assert!(got == *bytes, "read at {off}");
                    }
                    slowest
                })
            })
            .collect();
        readers.into_iter().map(|r| r.join().expect("reader panicked")).max().unwrap()
    })
}

/// The rows of a forced-drop test: the reads took no clock time, the zero
/// rows, samples at the reader sites, and the retry ran.
fn assert_drop_rows(test: &str, snap: &[SiteStats], slowest: Duration, steps: u64) {
    print_rows(test, snap);
    println!("slowest_read_ns={} rebase_steps={steps}", slowest.as_nanos());
    assert!(steps >= 2, "the dropped step and its retry: {steps}");
    assert_eq!(slowest, Duration::ZERO, "a read took {slowest:?} of the clock while the retry was parked");
    for label in ["file_cell", "readers"] {
        assert!(site(snap, label).count > 0, "no samples for lock site {label}");
    }
    assert_zero_rows(snap);
}

/// Criterion 1 in the forced-drop mode: the first rebase step of a write
/// is dropped (`test_drop_steps(1)`), and its unlocked retry is parked until
/// two readers of F have ended; they do not wait for it.
#[test]
fn readers_do_not_wait_when_steps_drop_rows() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, manual, fs, ino, fh) = overlay_file();
    let base = seeded(1, 1 << 20);
    let big = seeded(5, 128 * KIB);
    let want = [(256 * KIB, big[..4 * KIB].to_vec()), (768 * KIB, base[768 * KIB..772 * KIB].to_vec())];
    let (hook, parked, go, out, held) = held_hook_at(2);
    fs.test_set_rebase_hook(Some(hook));
    fs.test_drop_steps(1);
    let before = fs.test_rebase_count();
    let (slowest, snap) = std::thread::scope(|s| {
        let w = s.spawn(|| write(&fs, fh, 256 * KIB, &big));
        // real time: watchdog: the bound of the wait for the park; the test fails on it after the writer is let go
        let reached = parked.recv_timeout(WAIT);
        lock_stats::reset();
        let slowest = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| two_readers(&fs, &*manual, ino, &want)));
        let parked_still = !out.load(Ordering::SeqCst);
        pass_the_park(&manual, &go);
        w.join().expect("writer panicked");
        reached.expect("the retry after the dropped step reached its I/O phase");
        let slowest = slowest.unwrap_or_else(|e| std::panic::resume_unwind(e));
        assert!(parked_still, "the reads did not end while the retry was parked");
        (slowest, lock_stats::snapshot())
    });
    fs.test_set_rebase_hook(None);
    assert_drop_rows("readers_do_not_wait_when_steps_drop", &snap, slowest, fs.test_rebase_count() - before);
    assert_no_rank_held(&held);
    release(&fs, ino, fh);
}

/// The same with the parked retry in the finalize of the last release.
#[test]
fn release_with_drops_does_not_block_readers_rows() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, manual, fs, ino, fh) = overlay_file();
    let base = seeded(1, 1 << 20);
    let patch = seeded(2, 4 * KIB);
    let want = [(512 * KIB, patch), (768 * KIB, base[768 * KIB..772 * KIB].to_vec())];
    let (hook, parked, go, out, held) = held_hook_at(2);
    fs.test_set_rebase_hook(Some(hook));
    fs.test_drop_steps(1);
    let before = fs.test_rebase_count();
    let (slowest, snap) = std::thread::scope(|s| {
        let rel = s.spawn(|| release(&fs, ino, fh));
        // real time: watchdog: the bound of the wait for the park; the test fails on it after the writer is let go
        let reached = parked.recv_timeout(WAIT);
        lock_stats::reset();
        let slowest = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| two_readers(&fs, &*manual, ino, &want)));
        let parked_still = !out.load(Ordering::SeqCst);
        pass_the_park(&manual, &go);
        rel.join().expect("release panicked");
        reached.expect("the retry of the release reached its I/O phase");
        let slowest = slowest.unwrap_or_else(|e| std::panic::resume_unwind(e));
        assert!(parked_still, "the reads did not end while the retry was parked");
        (slowest, lock_stats::snapshot())
    });
    fs.test_set_rebase_hook(None);
    assert_drop_rows("release_with_drops_does_not_block_readers", &snap, slowest, fs.test_rebase_count() - before);
    assert_no_rank_held(&held);
    assert_eq!(fs.test_dirty_cost(ino), 0, "the release retired the cell");
    assert!(read(&fs, ino, 0, 1 << 20) == {
        let mut m = base.clone();
        m[512 * KIB..516 * KIB].copy_from_slice(&seeded(2, 4 * KIB));
        m
    }, "content after release");
}
