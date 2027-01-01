//! Readers and writers of a file do not wait for the I/O of a rebase step
//! (Phase 19, D-02, ROADMAP criterion 1): the step copies its extents under
//! the cell lock, chunks, hashes and puts with no cell lock held, and
//! publishes only if the overlay did not change meanwhile.
//!
//! Streaming writes (Plan 07) follow the same protocol: the stream is cloned
//! under the cell lock, pushed with no cell lock, and swapped in only if it
//! did not change meanwhile.
//!
//! The parked tests hold no commit gate and run no commit thread while a
//! step is parked (RESEARCH Pitfall 8).

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use metadata::wal::WalConfig;
use slicefs_cli::filesystem::{RebaseHook, SliceFsFilesystem};
use slicefs_cli::handlers::{self as h, CreateResult, EmptyResult, OpenResult, WriteResult};
use slicefs_cli::step_policy::Off;
use slicefs_traits::metadata::MetadataStore;
use storage_engine::{Clock, ManualClock};
use tempfile::TempDir;

const S_IFREG: u32 = 0o100_000;

const KIB: usize = 1 << 10;
const WAIT: Duration = Duration::from_secs(5);

fn fresh_fs() -> (SliceFsFilesystem, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io.clone());
    let fs = SliceFsFilesystem::new(meta, io, None);
    (fs, dir)
}

/// True when `done()` is true within `WAIT` (an event poll of real time):
/// the event that a request waits for another one. False at the limit, so
/// the caller can let the parked request go before it fails.
fn until(done: impl Fn() -> bool) -> bool {
    let t = std::time::Instant::now();
    while !done() {
        if t.elapsed() >= WAIT {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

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

fn put(model: &mut Vec<u8>, off: usize, bytes: &[u8]) {
    if model.len() < off + bytes.len() {
        model.resize(off + bytes.len(), 0);
    }
    model[off..off + bytes.len()].copy_from_slice(bytes);
}

/// A 1 MiB file, closed, then open read-write in overlay mode with a dirty
/// limit of 64 KiB. Returns the inode, the handle and the model.
fn overlay_file(fs: &SliceFsFilesystem) -> (u64, u64, Vec<u8>) {
    let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(1, 1 << 20);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_release(ino, fh).unwrap();
    fs.test_set_dirty_limit(64 * KIB);
    let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let a = seeded(2, 4 * KIB);
    fs.test_write(fh, 512 * KIB as u64, &a).unwrap();
    put(&mut model, 512 * KIB, &a);
    (ino, fh, model)
}

/// A hook that parks each call whose number (from 1) is in `calls` until
/// `go` (at most 10 s per call) and tells `parked` when it gets there.
fn parker_at(calls: &'static [usize]) -> (RebaseHook, Receiver<()>, Sender<()>) {
    let (parked_tx, parked_rx) = channel();
    let (go_tx, go_rx) = channel::<()>();
    let (n, go_rx) = (AtomicUsize::new(0), Mutex::new(go_rx));
    let hook: RebaseHook = Arc::new(move || {
        if calls.contains(&(n.fetch_add(1, Ordering::SeqCst) + 1)) {
            parked_tx.send(()).ok();
            // real time: watchdog: the hook goes on by itself after 10 s, so a test that fails does not hang
            let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
    });
    (hook, parked_rx, go_tx)
}

/// A hook that parks its first call (see `parker_at`). Later calls do not park.
fn parker() -> (RebaseHook, Receiver<()>, Sender<()>) {
    parker_at(&[1])
}

/// A rebase hook that parks its first call (see `parker`).
fn park_first(fs: &SliceFsFilesystem) -> (Receiver<()>, Sender<()>) {
    let (hook, parked, go) = parker();
    fs.test_set_rebase_hook(Some(hook));
    (parked, go)
}

/// A push hook that parks its first call (see `parker`).
fn park_first_push(fs: &SliceFsFilesystem) -> (Receiver<()>, Sender<()>) {
    let (hook, parked, go) = parker();
    fs.test_set_push_hook(Some(hook));
    (parked, go)
}

#[test]
fn reader_does_not_wait_for_rebase_io() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh, mut model) = overlay_file(&fs);
    let (parked, go) = park_first(&fs);
    let big = seeded(3, 128 * KIB);
    put(&mut model, 256 * KIB, &big);
    std::thread::scope(|s| {
        let w = s.spawn(|| fs.test_write(fh, 256 * KIB as u64, &big));
        parked.recv_timeout(WAIT).expect("the rebase reached its I/O phase");
        let (tx, rx) = channel();
        let fs = &fs;
        s.spawn(move || tx.send(fs.test_read(ino, 256 * KIB as u64, 4096)).ok());
        let got = match rx.recv_timeout(WAIT) {
            Ok(r) => r,
            Err(e) => {
                go.send(()).ok();
                panic!("the read waited for the parked rebase: {e:?}");
            }
        };
        assert!(got.unwrap() == model[256 * KIB..260 * KIB], "the read sees the whole write");
        go.send(()).unwrap();
        assert_eq!(w.join().unwrap(), Ok(big.len() as u32));
    });
    fs.test_set_rebase_hook(None);
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content with the handle open");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
}

#[test]
fn writer_does_not_wait_for_rebase_io() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh, mut model) = overlay_file(&fs);
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let (parked, go) = park_first(&fs);
    let big = seeded(4, 128 * KIB);
    let patch = seeded(5, 4 * KIB);
    put(&mut model, 256 * KIB, &big);
    put(&mut model, 768 * KIB, &patch);
    std::thread::scope(|s| {
        let w = s.spawn(|| fs.test_write(fh, 256 * KIB as u64, &big));
        parked.recv_timeout(WAIT).expect("the rebase reached its I/O phase");
        let (tx, rx) = channel();
        let (fs, patch) = (&fs, &patch);
        s.spawn(move || tx.send(fs.test_write(other, 768 * KIB as u64, patch)).ok());
        let got = match rx.recv_timeout(WAIT) {
            Ok(r) => r,
            Err(e) => {
                go.send(()).ok();
                panic!("the write waited for the parked rebase: {e:?}");
            }
        };
        assert_eq!(got, Ok(patch.len() as u32));
        go.send(()).unwrap();
        assert_eq!(w.join().unwrap(), Ok(big.len() as u32));
    });
    fs.test_set_rebase_hook(None);
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "both writes with the handles open");
    fs.test_release(ino, other).unwrap();
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "both writes after release");
}

/// One rebase per cell: a second writer over the limit while a step is in
/// its I/O phase skips its own step and returns at once.
#[test]
fn a_second_writer_skips_its_step_while_one_is_in_flight() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh, mut model) = overlay_file(&fs);
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let (parked, go) = park_first(&fs);
    let big = seeded(6, 128 * KIB);
    let more = seeded(7, 128 * KIB);
    put(&mut model, 0, &big);
    put(&mut model, 640 * KIB, &more);
    std::thread::scope(|s| {
        let w = s.spawn(|| fs.test_write(fh, 0, &big));
        parked.recv_timeout(WAIT).expect("the rebase reached its I/O phase");
        let before = fs.test_rebase_count();
        let (tx, rx) = channel();
        let (fs, more) = (&fs, &more);
        s.spawn(move || tx.send(fs.test_write(other, 640 * KIB as u64, more)).ok());
        let got = match rx.recv_timeout(WAIT) {
            Ok(r) => r,
            Err(e) => {
                go.send(()).ok();
                panic!("the second writer waited: {e:?}");
            }
        };
        assert_eq!(got, Ok(more.len() as u32));
        assert_eq!(fs.test_rebase_count(), before, "the second writer ran no step");
        assert!(fs.test_dirty_cost(ino) > 64 * KIB, "the second writer stays over the limit for now");
        go.send(()).unwrap();
        assert_eq!(w.join().unwrap(), Ok(big.len() as u32));
    });
    fs.test_set_rebase_hook(None);
    fs.test_release(ino, other).unwrap();
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
}

/// A dropped step (the overlay changed in its I/O phase) is tried again
/// with the cell unlocked: a read passes while the retry is parked in its
/// I/O phase, and the retry publishes.
#[test]
fn a_dropped_step_is_retried_unlocked() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh, mut model) = overlay_file(&fs);
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let (hook, parked, go) = parker_at(&[1, 2]);
    fs.test_set_rebase_hook(Some(hook));
    let big = seeded(8, 128 * KIB);
    let patch = seeded(9, 4 * KIB);
    put(&mut model, 256 * KIB, &big);
    // Inside the parked copy: the newer bytes must win over the dropped copy.
    put(&mut model, 300 * KIB, &patch);
    let before = fs.test_rebase_count();
    std::thread::scope(|s| {
        let w = s.spawn(|| fs.test_write(fh, 256 * KIB as u64, &big));
        parked.recv_timeout(WAIT).expect("the rebase reached its I/O phase");
        // A change in the I/O phase: the parked result must be dropped.
        let r = fs.test_write(other, 300 * KIB as u64, &patch);
        go.send(()).unwrap();
        let retry = parked.recv_timeout(WAIT);
        let (tx, rx) = channel();
        let fs = &fs;
        s.spawn(move || tx.send(fs.test_read(ino, 300 * KIB as u64, 4096)).ok());
        let read = rx.recv_timeout(WAIT);
        go.send(()).ok();
        retry.expect("the retry reached its I/O phase");
        assert_eq!(r, Ok(patch.len() as u32));
        assert!(read.expect("the read waited for the retry").unwrap() == patch, "the read sees the newer bytes");
        assert_eq!(w.join().unwrap(), Ok(big.len() as u32));
    });
    assert_eq!(fs.test_rebase_count(), before + 2, "the dropped attempt and the unlocked retry");
    assert!(fs.test_dirty_cost(ino) <= 64 * KIB, "the retry published: cost {}", fs.test_dirty_cost(ino));
    fs.test_set_rebase_hook(None);
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content with the handles open");
    fs.test_release(ino, other).unwrap();
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
}

/// A latch: closed until `open`, then open for good.
#[derive(Default)]
struct Latch {
    open: Mutex<bool>,
    opened: Condvar,
}

impl Latch {
    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }

    /// Wait until the latch is open (at most 10 s).
    fn wait(&self) {
        let g = self.open.lock().unwrap();
        let _ = self.opened.wait_timeout_while(g, Duration::from_secs(10), |open| !*open).unwrap();
    }
}

/// A rebase hook that parks every call until `release` opens (at most
/// 10 s each); `parked` gets a message at each call.
fn park_all(fs: &SliceFsFilesystem) -> (Receiver<()>, Arc<Latch>) {
    let (parked_tx, parked_rx) = channel();
    let release = Arc::new(Latch::default());
    let r = Arc::clone(&release);
    fs.test_set_rebase_hook(Some(Arc::new(move || {
        parked_tx.send(()).ok();
        r.wait();
    })));
    (parked_rx, release)
}

/// The most yields of a hook that widens the window for concurrent writes.
const WIDEN: usize = 64;

/// A rebase hook that widens the window for concurrent writes, with no wait
/// for a time: the I/O phase stays open until `landed` moves (a write of
/// another thread landed in it), or for `WIDEN` yields when no other writer
/// writes.
fn widen(landed: &Arc<AtomicUsize>) -> RebaseHook {
    let landed = Arc::clone(landed);
    Arc::new(move || {
        let seen = landed.load(Ordering::SeqCst);
        for _ in 0..WIDEN {
            if landed.load(Ordering::SeqCst) != seen {
                break;
            }
            std::thread::yield_now();
        }
    })
}

/// The hard cap (#98, T-19-20): while one step is parked in its I/O phase,
/// a second writer applies its writes only while the dirty cost stays under
/// `limit + limit / GROW_DIV + 2 * REBASE_STEP`. The write that would pass it waits for the
/// step in flight with the cell unlocked: a read passes meanwhile.
#[test]
fn a_writer_at_the_hard_cap_waits_without_the_cell() {
    use slicefs_cli::{filesystem::REBASE_STEP, overlay::GROW_DIV};
    // The hard cap: the limit, the spare of a growing extent, two steps.
    let cap = 64 * KIB + 64 * KIB / GROW_DIV + 2 * REBASE_STEP;
    let (fs, _dir) = fresh_fs();
    let (ino, fh, mut model) = overlay_file(&fs);
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let (parked, release) = park_all(&fs);
    let big = seeded(11, 128 * KIB);
    put(&mut model, 256 * KIB, &big);
    let pieces: Vec<Vec<u8>> = (0..20u64).map(|i| seeded(100 + i, 128 * KIB)).collect();
    std::thread::scope(|s| {
        let w = s.spawn(|| fs.test_write(fh, 256 * KIB as u64, &big));
        parked.recv_timeout(WAIT).expect("the rebase reached its I/O phase");
        let (fs, pieces) = (&fs, &pieces);
        let (tx, rx) = channel();
        let b = s.spawn(move || {
            for (i, piece) in pieces.iter().enumerate() {
                let off = (1 << 20) + i * 128 * KIB;
                let r = fs.test_write(other, off as u64, piece);
                tx.send((i, r, fs.test_dirty_cost(ino))).ok();
            }
        });
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // The write at the cap waits for the step in flight (the event
            // of its wait); the writes before it have sent their results.
            assert!(until(|| fs.test_step_waiters() == 1), "a write at the hard cap waits for the step in flight");
            for (i, r, cost) in rx.try_iter() {
                assert_eq!(r, Ok(128 * KIB as u32), "write {i}");
                assert!(cost <= cap, "write {i}: dirty cost {cost} > cap {cap}");
            }
            let cost = fs.test_dirty_cost(ino);
            assert!(cost <= cap, "while the writer waits: dirty cost {cost} > cap {cap}");
            // It waits at the cap: its write (128 KiB, one extent overhead,
            // the spare capacity of an extent of at most `cost`) passes it.
            let most = cost + 128 * KIB + slicefs_cli::overlay::EXTENT_OVERHEAD + cost / GROW_DIV;
            assert!(most > cap, "the waiting write is at the cap: cost {cost}, cap {cap}");
            let (rtx, rrx) = channel();
            s.spawn(move || rtx.send(fs.test_read(ino, 256 * KIB as u64, 4096)).ok());
            let read = rrx.recv_timeout(WAIT).expect("the read waited for the writer at the cap");
            assert!(read.unwrap() == big[..4096], "the read sees the first write");
        }));
        release.open();
        if let Err(e) = r {
            std::panic::resume_unwind(e);
        }
        assert_eq!(w.join().unwrap(), Ok(big.len() as u32));
        b.join().unwrap();
        for (i, r, cost) in rx.try_iter() {
            assert_eq!(r, Ok(128 * KIB as u32), "write {i}");
            assert!(cost <= cap, "write {i}: dirty cost {cost} > cap {cap}");
        }
    });
    fs.test_set_rebase_hook(None);
    for (i, piece) in pieces.iter().enumerate() {
        put(&mut model, (1 << 20) + i * 128 * KIB, piece);
    }
    let size = model.len() as u32;
    assert!(fs.test_read(ino, 0, size).unwrap() == model, "content with the handles open");
    fs.test_release(ino, other).unwrap();
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, size).unwrap() == model, "content after release");
}

/// D-02 "retries later": a write over the limit whose two unlocked steps
/// are both dropped returns with the cost above the limit (but at most the
/// cap); the step of the next write publishes.
#[test]
fn a_dropped_step_below_the_cap_retries_later() {
    use slicefs_cli::{filesystem::REBASE_STEP, overlay::GROW_DIV};
    // The hard cap: the limit, the spare of a growing extent, two steps.
    let cap = 64 * KIB + 64 * KIB / GROW_DIV + 2 * REBASE_STEP;
    let (fs, _dir) = fresh_fs();
    let (ino, fh, mut model) = overlay_file(&fs);
    let big = seeded(12, 128 * KIB);
    put(&mut model, 256 * KIB, &big);
    fs.test_drop_steps(2);
    let before = fs.test_rebase_count();
    assert_eq!(fs.test_write(fh, 256 * KIB as u64, &big), Ok(big.len() as u32));
    let cost = fs.test_dirty_cost(ino);
    assert_eq!(fs.test_rebase_count(), before + 2, "two attempts, both dropped");
    assert!(cost > 64 * KIB && cost <= cap, "cost {cost} after two dropped steps");
    let patch = seeded(13, 4 * KIB);
    put(&mut model, 600 * KIB, &patch);
    assert_eq!(fs.test_write(fh, 600 * KIB as u64, &patch), Ok(patch.len() as u32));
    assert_eq!(fs.test_rebase_count(), before + 3, "the next write's step");
    assert!(fs.test_dirty_cost(ino) <= 64 * KIB, "the next step published: cost {}", fs.test_dirty_cost(ino));
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content with the handle open");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
}

/// A switch that moves many pending writes into an overlay above the hard
/// cap: the switching write frees the excess in steps of at most the final
/// step (a split extent head can add up to `MIN_TAKE`), so no hold copies
/// more, and the write still returns under the cap.
#[test]
fn a_switch_above_the_cap_steps_at_most_the_final_step() {
    use slicefs_cli::filesystem::REBASE_STEP;
    use slicefs_cli::overlay::{GROW_DIV, MIN_TAKE};
    const LIMIT: usize = 256 * KIB;
    // Not below `REBASE_STEP`: the step of a write over the limit frees
    // that much too.
    const FINAL: usize = REBASE_STEP;
    let cap = LIMIT + LIMIT / GROW_DIV + 2 * REBASE_STEP;
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    fs.test_set_dirty_limit(LIMIT);
    fs.test_set_final_step(FINAL);
    let mut model = seeded(97, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    // 4 MiB of pending writes ahead of the stream (in the reorder window).
    for i in 0..64u64 {
        let piece = seeded(200 + i, 64 * KIB);
        let off = 128 * KIB + i as usize * 64 * KIB;
        fs.test_write(fh, off as u64, &piece).unwrap();
        put(&mut model, off, &piece);
    }
    assert!(fs.test_dirty_cost(ino) > cap, "the pending writes are above the cap");
    // A write over a pending one switches the stream to an overlay.
    let patch = seeded(98, 4 * KIB);
    fs.test_write(fh, 130 * KIB as u64, &patch).unwrap();
    put(&mut model, 130 * KIB, &patch);
    assert!(!fs.test_is_streaming(fh), "the write switched to an overlay");
    let max = fs.test_last_write_max_copy() as usize;
    assert!(max > 0, "the switching write stepped");
    assert!(max <= FINAL + MIN_TAKE, "one hold copied {max} bytes, more than the final step {FINAL} + MIN_TAKE");
    assert!(fs.test_dirty_cost(ino) <= cap, "the write returns under the cap: {}", fs.test_dirty_cost(ino));
    assert!(fs.test_read(ino, 0, 8 << 20).unwrap() == model, "content with the handle open");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 8 << 20).unwrap() == model, "content after release");
}

/// RESEARCH Pitfall 1 (#98): 4 threads write one file at a dirty limit of
/// 256 KiB; the steps keep dropping each other's results, but the dirty
/// cost of the file never passes `limit + 2 * REBASE_STEP`.
#[test]
fn dirty_cost_stays_under_the_hard_cap() {
    use slicefs_cli::filesystem::REBASE_STEP;
    const LIMIT: usize = 256 * KIB;
    const BLOCK: usize = 4 * KIB;
    const BLOCKS: usize = (2 << 20) / BLOCK;
    let cap = LIMIT + 2 * REBASE_STEP;
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(10, BLOCKS * BLOCK);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_release(ino, fh).unwrap();
    fs.test_set_dirty_limit(LIMIT);
    // Each I/O phase waits for a concurrent write (see `widen`).
    let landed = Arc::new(AtomicUsize::new(0));
    fs.test_set_rebase_hook(Some(widen(&landed)));
    let handles: Vec<u64> = (0..4).map(|_| fs.test_open(ino, libc::O_RDWR).unwrap().0).collect();
    let last: Vec<Vec<(usize, Vec<u8>)>> = std::thread::scope(|s| {
        let (fs, landed) = (&fs, &landed);
        let runs: Vec<_> = handles.iter().enumerate().map(|(t, &h)| s.spawn(move || {
            // Thread t owns the blocks b with b % 4 == t.
            let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ t as u64;
            let mut done = Vec::new();
            for i in 0..200 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let b = (x as usize % (BLOCKS / 4)) * 4 + t;
                let data = seeded(1000 * t as u64 + i, BLOCK);
                assert_eq!(fs.test_write(h, (b * BLOCK) as u64, &data), Ok(BLOCK as u32));
                landed.fetch_add(1, Ordering::SeqCst);
                let cost = fs.test_dirty_cost(ino);
                assert!(cost <= cap, "thread {t} write {i}: dirty cost {cost} > cap {cap}");
                done.push((b, data));
            }
            done
        })).collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    fs.test_set_rebase_hook(None);
    for (b, data) in last.into_iter().flatten() {
        model[b * BLOCK..(b + 1) * BLOCK].copy_from_slice(&data);
    }
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content with the handles open");
    for h in handles {
        fs.test_release(ino, h).unwrap();
    }
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
}

/// With every third unlocked step forced to drop, 4 writers on one file
/// (thread t owns the blocks b with b % 4 == t) and a reader keep the
/// content right, and the dirty cost stays under the hard cap.
#[test]
fn forced_drops_keep_content_and_the_cap() {
    use slicefs_cli::{filesystem::REBASE_STEP, overlay::GROW_DIV};
    const LIMIT: usize = 256 * KIB;
    const BLOCK: usize = 4 * KIB;
    const BLOCKS: usize = (2 << 20) / BLOCK;
    const PER_THREAD: usize = 2000;
    let cap = LIMIT + LIMIT / GROW_DIV + 2 * REBASE_STEP;
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
    let base = seeded(90, BLOCKS * BLOCK);
    fs.test_write(fh, 0, &base).unwrap();
    fs.test_release(ino, fh).unwrap();
    fs.test_set_dirty_limit(LIMIT);
    // Each I/O phase waits for a concurrent write (see `widen`).
    let landed = Arc::new(AtomicUsize::new(0));
    fs.test_set_rebase_hook(Some(widen(&landed)));
    // The block of write i of thread t; its bytes are `version(t, i)`.
    let plan: Vec<Vec<usize>> = (0..4)
        .map(|t| {
            let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ t as u64;
            (0..PER_THREAD)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x as usize % (BLOCKS / 4)) * 4 + t
                })
                .collect()
        })
        .collect();
    let version = |t: usize, i: usize| seeded(((t as u64) << 32) | i as u64, BLOCK);
    let handles: Vec<u64> = (0..4).map(|_| fs.test_open(ino, libc::O_RDWR).unwrap().0).collect();
    fs.test_drop_every(3);
    let deadline = std::time::Instant::now() + Duration::from_millis(400);
    let stop = AtomicBool::new(false);
    let counts: Vec<usize> = std::thread::scope(|s| {
        let (fs, plan, version, stop, base, landed) = (&fs, &plan, &version, &stop, &base, &landed);
        let writers: Vec<_> = handles.iter().enumerate().map(|(t, &h)| s.spawn(move || {
            let mut n = 0;
            while n < PER_THREAD && std::time::Instant::now() < deadline {
                let b = plan[t][n];
                assert_eq!(fs.test_write(h, (b * BLOCK) as u64, &version(t, n)), Ok(BLOCK as u32), "thread {t} write {n}");
                landed.fetch_add(1, Ordering::SeqCst);
                let cost = fs.test_dirty_cost(ino);
                assert!(cost <= cap, "thread {t} write {n}: dirty cost {cost} > cap {cap}");
                n += 1;
            }
            n
        })).collect();
        let reader = s.spawn(move || {
            let mut x = 0x2545_F491_4F6C_DD1Du64;
            let mut reads = 0;
            while !stop.load(Ordering::SeqCst) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let b = x as usize % BLOCKS;
                let got = fs.test_read(ino, (b * BLOCK) as u64, BLOCK as u32).unwrap();
                let t = b % 4;
                let known = got == base[b * BLOCK..(b + 1) * BLOCK]
                    || (0..PER_THREAD).any(|i| plan[t][i] == b && got == version(t, i));
                assert!(known, "block {b}: the bytes of no single version");
                reads += 1;
            }
            reads
        });
        let counts = writers.into_iter().map(|w| w.join().unwrap()).collect();
        stop.store(true, Ordering::SeqCst);
        assert!(reader.join().unwrap() > 0, "the reader ran");
        counts
    });
    fs.test_drop_every(0);
    fs.test_set_rebase_hook(None);
    let mut model = base.clone();
    for (t, &n) in counts.iter().enumerate() {
        #[allow(clippy::needless_range_loop, reason = "the index is the write number of thread t; it indexes plan[t] and version(t, i)")]
        for i in 0..n {
            let b = plan[t][i];
            model[b * BLOCK..(b + 1) * BLOCK].copy_from_slice(&version(t, i));
        }
    }
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content with the handles open");
    for h in handles {
        fs.test_release(ino, h).unwrap();
    }
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
}

/// CR-01: two threads rewrite their own pieces of one file again and again
/// (the cap does not stop them: an overwrite adds no cost), and a third
/// thread grows the file past the hard cap. The steps of the growing writer
/// at the cap must publish: no write gets EIO, the cost stays under the cap,
/// and the content is right.
#[test]
fn overwriters_do_not_starve_a_writer_at_the_cap() {
    use slicefs_cli::{filesystem::REBASE_STEP, overlay::GROW_DIV};
    const LIMIT: usize = 256 * KIB;
    const PIECE: usize = 64 * KIB;
    const GROW: usize = 48; // 3 MiB, past the cap
    const AT: usize = 1 << 20; // the growing writer starts here
    let cap = LIMIT + LIMIT / GROW_DIV + 2 * REBASE_STEP;
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
    fs.test_write(fh, 0, &seeded(110, 2 * PIECE)).unwrap();
    fs.test_release(ino, fh).unwrap();
    fs.test_set_dirty_limit(LIMIT);
    // Each I/O phase waits for an overwrite (see `widen`).
    let landed = Arc::new(AtomicUsize::new(0));
    fs.test_set_rebase_hook(Some(widen(&landed)));
    let hs: Vec<u64> = (0..3).map(|_| fs.test_open(ino, libc::O_RDWR).unwrap().0).collect();
    let version = |t: usize, i: usize| seeded(((t as u64 + 1) << 32) | i as u64, PIECE);
    let grow = |i: usize| seeded(1000 + i as u64, PIECE);
    let done = AtomicBool::new(false);
    let (grown, counts) = std::thread::scope(|s| {
        let (fs, done, version, landed) = (&fs, &done, &version, &landed);
        let over: Vec<_> = (0..2)
            .map(|t| {
                let h = hs[t];
                s.spawn(move || {
                    let (mut i, t0) = (0, std::time::Instant::now());
                    while !done.load(Ordering::SeqCst) && t0.elapsed() < Duration::from_secs(60) {
                        assert_eq!(fs.test_write(h, (t * PIECE) as u64, &version(t, i)), Ok(PIECE as u32), "overwriter {t} write {i}");
                        landed.fetch_add(1, Ordering::SeqCst);
                        i += 1;
                    }
                    i
                })
            })
            .collect();
        let grown: Vec<_> = (0..GROW).map(|i| fs.test_write(hs[2], (AT + i * PIECE) as u64, &grow(i))).collect();
        done.store(true, Ordering::SeqCst);
        (grown, over.into_iter().map(|w| w.join().unwrap()).collect::<Vec<usize>>())
    });
    fs.test_set_rebase_hook(None);
    for (i, r) in grown.iter().enumerate() {
        assert_eq!(*r, Ok(PIECE as u32), "growing write {i} at the cap");
    }
    let cost = fs.test_dirty_cost(ino);
    assert!(cost <= cap, "dirty cost {cost} > cap {cap}");
    let mut model = vec![0u8; AT + GROW * PIECE];
    for (t, &n) in counts.iter().enumerate() {
        assert!(n > 0, "overwriter {t} ran");
        put(&mut model, t * PIECE, &version(t, n - 1));
    }
    for i in 0..GROW {
        put(&mut model, AT + i * PIECE, &grow(i));
    }
    let size = model.len() as u32;
    assert!(fs.test_read(ino, 0, size).unwrap() == model, "content with the handles open");
    for h in hs {
        fs.test_release(ino, h).unwrap();
    }
    assert!(fs.test_read(ino, 0, size).unwrap() == model, "content after release");
}

/// WR-01: once a write is in the overlay (and logged), a failed rebase step
/// after it does not fail the write. An `O_APPEND` write that returned EIO
/// would be sent again, and its bytes would then be in the file twice.
#[test]
fn a_failed_step_after_the_apply_does_not_fail_the_write() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh, mut model) = overlay_file(&fs);
    let (app, _) = fs.test_open(ino, libc::O_RDWR | libc::O_APPEND).unwrap();
    // Past the dirty limit of 64 KiB: the write runs a rebase step.
    let tail = seeded(120, 128 * KIB);
    let before = fs.test_rebase_count();
    fs.test_fail_steps(1);
    let r = fs.test_write_at(app, 0, &tail);
    fs.test_fail_steps(0);
    assert_eq!(fs.test_rebase_count(), before + 1, "the step ran and failed");
    assert_eq!(r, Ok((tail.len() as u32, 1 << 20)), "the applied append returns success");
    put(&mut model, 1 << 20, &tail);
    assert_eq!(fs.test_getattr(ino).unwrap().size, model.len() as u64, "the bytes are in once");
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content with the handles open");
    fs.test_release(ino, app).unwrap();
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
}

/// `STEP_TRIES` (16) dropped steps in a row, with the policy `off`
/// (`write.step_fallback = off`): a stream write returns EIO and changes
/// nothing; with the hook off the same write goes in. This is the old rule
/// of EVID-01; with the default policy the same write succeeds (see
/// `sixteen_dropped_stream_steps_fall_back_by_default`).
#[test]
fn sixteen_dropped_stream_steps_give_eio() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(Off));
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(95, 16 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let more = seeded(96, 16 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_every(1);
    let r = fs.test_write(fh, 16 * KIB as u64, &more);
    fs.test_drop_every(0);
    assert_eq!(r, Err(libc::EIO));
    // EVID-01: 16 drops in a row count one step_tries, and no other source.
    assert_eq!(
        counters.snapshot(),
        storage_engine::BusySnapshot { step_tries: before.step_tries + 1, steps_dropped: before.steps_dropped + 16, ..before },
        "the write that met 16 dropped steps counts one step_tries and 16 steps_dropped"
    );
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "the failed write changed nothing");
    assert_eq!(fs.test_write(fh, 16 * KIB as u64, &more), Ok(more.len() as u32));
    assert_eq!(counters.snapshot().step_tries, before.step_tries + 1, "a write with the hook off adds 0");
    put(&mut model, 16 * KIB, &more);
    assert!(fs.test_is_streaming(fh), "the write stayed in order");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
}

/// The default policy (`After(3)`): the same write as in
/// `sixteen_dropped_stream_steps_give_eio`, with every step dropped by the
/// hook, succeeds. 3 steps are dropped, then one locked step publishes.
#[test]
fn sixteen_dropped_stream_steps_fall_back_by_default() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(95, 16 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let more = seeded(96, 16 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_every(1);
    let r = fs.test_write(fh, 16 * KIB as u64, &more);
    fs.test_drop_every(0);
    assert_eq!(r, Ok(more.len() as u32), "the write goes in");
    assert_eq!(
        counters.snapshot(),
        storage_engine::BusySnapshot { steps_dropped: before.steps_dropped + 3, step_fallbacks: before.step_fallbacks + 1, ..before },
        "3 dropped steps, one fallback, no step_tries"
    );
    put(&mut model, 16 * KIB, &more);
    assert!(fs.test_is_streaming(fh), "the write stayed in order");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content before the release");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
}

/// A streaming write parked in its push (Phase B, cell unlocked) does not
/// block a read of the prefix that is streamed already.
#[test]
fn reader_does_not_wait_for_streaming_push() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(20, 256 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let (parked, go) = park_first_push(&fs);
    let more = seeded(21, 128 * KIB);
    std::thread::scope(|s| {
        let w = s.spawn(|| fs.test_write(fh, 256 * KIB as u64, &more));
        parked.recv_timeout(WAIT).expect("the push reached its I/O phase");
        let (tx, rx) = channel();
        let fs = &fs;
        s.spawn(move || tx.send(fs.test_read(ino, 64 * KIB as u64, 64 * KIB as u32)).ok());
        let got = match rx.recv_timeout(WAIT) {
            Ok(r) => r,
            Err(e) => {
                go.send(()).ok();
                panic!("the read waited for the parked push: {e:?}");
            }
        };
        assert!(got.unwrap() == model[64 * KIB..128 * KIB], "the read sees the streamed prefix");
        go.send(()).unwrap();
        assert_eq!(w.join().unwrap(), Ok(more.len() as u32));
    });
    fs.test_set_push_hook(None);
    put(&mut model, 256 * KIB, &more);
    assert!(fs.test_is_streaming(fh), "the write stayed in order");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content with the handle open");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
}

/// Two writers on one stream: B writes the block after A's while A is
/// parked in its push. B waits for A's step with the cell released (a read
/// passes meanwhile), then streams in order after it; no step is dropped.
#[test]
fn a_second_stream_write_waits_for_the_push_without_the_cell() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let mut model = seeded(22, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let (a, b) = (seeded(23, 64 * KIB), seeded(24, 64 * KIB));
    let prefix = model.clone();
    put(&mut model, 64 * KIB, &a);
    put(&mut model, 128 * KIB, &b);
    let (parked, go) = park_first_push(&fs);
    std::thread::scope(|s| {
        let w = s.spawn(|| fs.test_write(fh, 64 * KIB as u64, &a));
        parked.recv_timeout(WAIT).expect("the push reached its I/O phase");
        let (fs, b) = (&fs, &b);
        let (tx, rx) = channel();
        s.spawn(move || tx.send(fs.test_write(other, 128 * KIB as u64, b)).ok());
        // B waits for the parked push (the event of its wait), so it has
        // no result yet.
        let waits = until(|| fs.test_step_waiters() == 1);
        let early = rx.try_recv();
        let (rtx, rrx) = channel();
        s.spawn(move || rtx.send(fs.test_read(ino, 0, 64 * KIB as u32)).ok());
        let read = rrx.recv_timeout(WAIT);
        go.send(()).ok();
        assert!(waits, "B waits for the step in flight");
        assert!(early.is_err(), "B waited for the parked push: {early:?}");
        assert!(read.expect("the read did not wait for the push").unwrap() == prefix, "the read sees the prefix");
        assert_eq!(rx.recv_timeout(WAIT).expect("B went on after the push"), Ok(b.len() as u32));
        assert_eq!(w.join().unwrap(), Ok(a.len() as u32));
    });
    fs.test_set_push_hook(None);
    assert!(fs.test_is_streaming(fh), "both writes stayed in order");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "both writes with the handles open");
    fs.test_release(ino, other).unwrap();
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "both writes after release");
}

/// A push whose result a test hook drops is tried again with the cell
/// unlocked: a read passes while the retry is parked in its push.
#[test]
fn a_forced_drop_of_a_push_retries_unlocked() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(28, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let prefix = model.clone();
    let more = seeded(29, 64 * KIB);
    let (hook, parked, go) = parker_at(&[2]);
    fs.test_set_push_hook(Some(hook));
    fs.test_drop_steps(1);
    std::thread::scope(|s| {
        let w = s.spawn(|| fs.test_write(fh, 64 * KIB as u64, &more));
        let reached = parked.recv_timeout(WAIT);
        let (tx, rx) = channel();
        let fs = &fs;
        s.spawn(move || tx.send(fs.test_read(ino, 0, 64 * KIB as u32)).ok());
        let read = rx.recv_timeout(WAIT);
        go.send(()).ok();
        reached.expect("the retry after the dropped push reached its push");
        assert!(read.expect("the read waited for the retry").unwrap() == prefix, "the read sees the prefix");
        assert_eq!(w.join().unwrap(), Ok(more.len() as u32));
    });
    fs.test_set_push_hook(None);
    put(&mut model, 64 * KIB, &more);
    assert!(fs.test_is_streaming(fh), "the write stayed in order");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content with the handle open");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
}

/// A read of a stream with pending out-of-order writes composes them from
/// memory (stream bytes, zeros in the gaps, pending bytes) and runs no
/// stream step; the pending writes stay pending.
#[test]
fn a_read_of_pending_writes_runs_no_stream_step() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(25, 16 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let (x, y) = (seeded(26, 8 * KIB), seeded(27, 8 * KIB));
    fs.test_write(fh, 32 * KIB as u64, &x).unwrap();
    fs.test_write(fh, 48 * KIB as u64, &y).unwrap();
    put(&mut model, 32 * KIB, &x);
    put(&mut model, 48 * KIB, &y);
    let pushes = counter(&fs);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "pending writes and zero gaps");
    assert!(fs.test_read(ino, 12 * KIB as u64, 24 * KIB as u32).unwrap() == model[12 * KIB..36 * KIB], "across a gap");
    assert!(fs.test_read(ino, 36 * KIB as u64, 16 * KIB as u32).unwrap() == model[36 * KIB..52 * KIB], "gap and pending");
    assert!(fs.test_read(ino, 52 * KIB as u64, 64 * KIB as u32).unwrap() == model[52 * KIB..], "to the end of file");
    assert!(fs.test_read(ino, 60 * KIB as u64, 4 * KIB as u32).unwrap().is_empty(), "past the end of file");
    assert_eq!(pushes.load(Ordering::SeqCst), 0, "no stream step in a read");
    fs.test_set_push_hook(None);
    assert!(fs.test_is_streaming(fh));
    assert!(fs.test_dirty_cost(ino) > 0, "the pending writes stay pending");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
}

/// A file system on a store of `app` in a new directory: the store waits on
/// the clock of the `App`.
fn fs_of(app: &slicefs::App) -> (SliceFsFilesystem, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(slicefs_cli::open::store_io(app, dir.path()).unwrap()));
    let fs = SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None);
    (fs, dir)
}

/// WR-05, WAIT-01: a stream writer waits for the step in flight while the
/// step makes progress (store work on its thread), and gets EIO only after
/// the stall limit with no progress (200 ms here). The step and the wait
/// are on a `ManualClock` (Phase 45, VT-03): the step sleeps on the clock,
/// and the test moves the clock only while the waiting writer and the step
/// wait on it.
#[test]
fn a_writer_waits_for_a_step_while_it_makes_progress() {
    /// One round of the step: a store put (or none), then a sleep of the clock.
    const ROUND: Duration = Duration::from_millis(20);
    /// The rounds of the step: 1 s of the clock.
    const ROUNDS: u64 = 50;
    /// The most virtual time that the test lets pass for one step.
    const LIMIT: Duration = Duration::from_secs(10);
    let _dog = common::watchdog("a_writer_waits_for_a_step_while_it_makes_progress", Duration::from_secs(60));
    let manual = ManualClock::new();
    let app = common::manual_app(Arc::clone(&manual), storage_engine::Tuning::default());
    let (fs, _dir) = fs_of(&app);
    fs.test_set_stall_limit(Duration::from_millis(200));
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(130, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    // A step of 1 s of the clock: with a store put each 20 ms (progress), or none.
    let run = |fs: &SliceFsFilesystem, at: usize, puts: bool| {
        let (parked_tx, parked) = channel();
        let (once, cs, clock) = (AtomicBool::new(true), Arc::clone(fs.content()), fs.clock());
        fs.test_set_push_hook(Some(Arc::new(move || {
            if once.swap(false, Ordering::SeqCst) {
                parked_tx.send(()).ok();
                for i in 0..ROUNDS {
                    if puts {
                        cs.put(&(at as u64 * 1000 + i).to_le_bytes()).unwrap();
                    }
                    clock.sleep(ROUND);
                }
            }
        })));
        let (a, b) = (seeded(at as u64, 64 * KIB), seeded(at as u64 + 1, 64 * KIB));
        let r = std::thread::scope(|s| {
            let (done_tx, done) = channel();
            let (a, clock) = (&a, fs.clock());
            s.spawn(move || {
                // The clock waits for this writer while it runs (also after
                // the hook, until its step is published), not only while it
                // sleeps in the hook. The writer sends its result before it
                // ends its track: after the end of the track the clock counts
                // the writer as settled, so `advance_until` can use all of
                // its limit before a late send (#486).
                let _track = clock.track("the writer of the step");
                done_tx.send(fs.test_write(fh, at as u64, a)).ok();
            });
            parked.recv_timeout(WAIT).expect("the step reached its I/O phase");
            // The clock moves only while this writer waits for the step.
            let r = manual.drive(ROUND, LIMIT, || fs.test_write(other, (at + 64 * KIB) as u64, &b));
            // The step goes on to its end on the clock.
            let mut first = None;
            manual.advance_until(ROUND, LIMIT, || {
                first = first.take().or_else(|| done.try_recv().ok());
                first.is_some()
            });
            assert_eq!(first.unwrap(), Ok(a.len() as u32));
            r
        });
        fs.test_set_push_hook(None);
        (a, b, r)
    };
    // EVID-01: deltas, not totals; the counters are the ones of the `App`.
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    let (a, b, r) = run(&fs, 64 * KIB, true);
    assert_eq!(r, Ok(b.len() as u32), "the writer waits while the step makes progress");
    assert_eq!(counters.snapshot(), before, "a wait with progress counts no busy source");
    assert!(manual.now() >= ROUND * ROUNDS as u32, "the step did not run on the manual clock: {:?}", manual.now());
    put(&mut model, 64 * KIB, &a);
    put(&mut model, 128 * KIB, &b);
    let (a, _, r) = run(&fs, 192 * KIB, false);
    assert_eq!(r, Err(libc::EIO), "a step with no progress for the stall limit gives EIO");
    assert_eq!(
        counters.snapshot(),
        storage_engine::BusySnapshot { step_wait: before.step_wait + 1, ..before },
        "one exit for no progress counts one step_wait, and no request_deadline"
    );
    put(&mut model, 192 * KIB, &a);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content with the handles open");
    fs.test_release(ino, other).unwrap();
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
}

/// WR-06: a panic in the I/O phase of a step clears the step token, so the
/// next writer of the cell does not wait for a step that never ends.
#[test]
fn a_panic_in_a_step_clears_the_step_token() {
    let (fs, _dir) = fresh_fs();
    fs.test_set_stall_limit(Duration::from_millis(200));
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(140, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let once = AtomicBool::new(true);
    fs.test_set_push_hook(Some(Arc::new(move || {
        if once.swap(false, Ordering::SeqCst) {
            panic!("a test panic in the I/O phase of a step");
        }
    })));
    let more = seeded(141, 64 * KIB);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fs.test_write(fh, 64 * KIB as u64, &more)));
    assert!(r.is_err(), "the step panicked");
    fs.test_set_push_hook(None);
    assert_eq!(fs.test_write(fh, 64 * KIB as u64, &more), Ok(more.len() as u32), "the next write");
    put(&mut model, 64 * KIB, &more);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content with the handle open");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
}

/// A hook that counts its calls.
fn counter(fs: &SliceFsFilesystem) -> Arc<std::sync::atomic::AtomicUsize> {
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = Arc::clone(&n);
    fs.test_set_push_hook(Some(Arc::new(move || {
        c.fetch_add(1, Ordering::SeqCst);
    })));
    n
}

/// RESEARCH Pitfall 5: fsync 1 snapshots the stream and parks in its I/O
/// phase; a write and fsync 2 publish a newer root; then fsync 1 ends. The
/// manifest stays at fsync 2's root, every old root is released once, and
/// the state stays clean (no write came after the published snapshot).
#[test]
fn fsyncs_publish_in_order() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(30, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let r1 = slicefs_cli::content::put_all(fs.content(), &model).unwrap();
    let (parked, go) = park_first_push(&fs);
    let more = seeded(31, 64 * KIB);
    put(&mut model, 64 * KIB, &more);
    std::thread::scope(|s| {
        let f1 = s.spawn(|| fs.test_fsync(ino, fh));
        parked.recv_timeout(WAIT).expect("fsync 1 reached its I/O phase");
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_eq!(fs.test_write(fh, 64 * KIB as u64, &more), Ok(more.len() as u32));
            assert_eq!(fs.test_fsync(ino, fh), Ok(()));
        }));
        go.send(()).ok();
        if let Err(e) = r {
            std::panic::resume_unwind(e);
        }
        assert_eq!(f1.join().unwrap(), Ok(()));
    });
    let r2 = slicefs_cli::content::put_all(fs.content(), &model).unwrap();
    assert_ne!(r1, r2);
    assert_eq!(fs.meta().get_manifest(ino).unwrap(), vec![r2], "the newer root stays");
    // Clean: another fsync has nothing to store (no stream step runs).
    let pushes = counter(&fs);
    fs.test_fsync(ino, fh).unwrap();
    assert_eq!(pushes.load(Ordering::SeqCst), 0, "no write after the published snapshot: clean");
    let tail = seeded(32, 4 * KIB);
    fs.test_write(fh, 128 * KIB as u64, &tail).unwrap();
    put(&mut model, 128 * KIB, &tail);
    let before = pushes.load(Ordering::SeqCst);
    fs.test_fsync(ino, fh).unwrap();
    assert!(pushes.load(Ordering::SeqCst) > before, "a write after it makes the state dirty");
    fs.test_set_push_hook(None);
    assert_ne!(fs.meta().get_manifest(ino).unwrap(), vec![r2], "the new root replaces the old one");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
}

/// RESEARCH Pitfall 5, truncate case: an fsync parked in its I/O phase
/// must not install its snapshot after a truncate to 0 (the old content
/// would come back, and the release would not correct it).
#[test]
fn a_parked_fsync_does_not_install_over_a_truncate() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    fs.test_write(fh, 0, &seeded(33, 64 * KIB)).unwrap();
    let (parked, go) = park_first_push(&fs);
    std::thread::scope(|s| {
        let f = s.spawn(|| fs.test_fsync(ino, fh));
        parked.recv_timeout(WAIT).expect("the fsync reached its I/O phase");
        let r = fs.test_setattr_size(ino, Some(fh), 0);
        go.send(()).unwrap();
        assert_eq!(r, Ok(()));
        assert_eq!(f.join().unwrap(), Ok(()));
    });
    fs.test_set_push_hook(None);
    assert!(fs.meta().get_manifest(ino).unwrap().is_empty(), "the truncate wins");
    assert_eq!(fs.test_getattr(ino).unwrap().size, 0);
    fs.test_release(ino, fh).unwrap();
    assert!(fs.meta().get_manifest(ino).unwrap().is_empty(), "still empty after release");
    assert_eq!(fs.test_getattr(ino).unwrap().size, 0);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap().is_empty());
}

/// A 1 MiB file, closed, then open with eight 32 KiB extents in its
/// overlay (cost above a final step of 64 KiB). Returns the handle and the
/// model.
fn dirty_overlay(fs: &SliceFsFilesystem, ino_out: &mut u64) -> (u64, Vec<u8>) {
    let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(40, 1 << 20);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_release(ino, fh).unwrap();
    fs.test_set_final_step(64 * KIB);
    let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    for i in 0..8u64 {
        let piece = seeded(41 + i, 32 * KIB);
        let off = i as usize * 128 * KIB + 16 * KIB;
        fs.test_write(fh, off as u64, &piece).unwrap();
        put(&mut model, off, &piece);
    }
    *ino_out = ino;
    (fh, model)
}

/// A file system with a write log; every request below goes through its
/// handler, so a replay of the log gives the same tree.
fn logged_fs(store: &Path) -> SliceFsFilesystem {
    common::new_fs_with(store, WalConfig::PerOp)
}

fn h_create(fs: &SliceFsFilesystem, name: &str) -> (u64, u64) {
    match h::handle_create(fs, 1, name, S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        CreateResult::Error(e) => panic!("create {name} errno {e}"),
    }
}

fn h_write(fs: &SliceFsFilesystem, fh: u64, off: usize, data: &[u8]) {
    match h::handle_write(fs, fh, off as u64, data) {
        WriteResult::Ok(n) => assert_eq!(n as usize, data.len(), "short write"),
        WriteResult::Error(e) => panic!("write errno {e}"),
    }
}

fn h_open(fs: &SliceFsFilesystem, ino: u64) -> u64 {
    match h::handle_open(fs, ino, libc::O_RDWR) {
        OpenResult::Ok(fh, _) => fh,
        OpenResult::Error(e) => panic!("open errno {e}"),
    }
}

fn h_release(fs: &SliceFsFilesystem, ino: u64, fh: u64) -> Result<(), i32> {
    match h::handle_release(fs, ino, fh) {
        EmptyResult::Ok => Ok(()),
        EmptyResult::Error(e) => Err(e),
    }
}

/// `dirty_overlay` with a write log (see `logged_fs`); the final step is
/// left as it is. Returns the inode, the handle and the model.
fn logged_dirty_overlay(fs: &SliceFsFilesystem) -> (u64, u64, Vec<u8>) {
    let (ino, fh) = h_create(fs, "f");
    let mut model = seeded(40, 1 << 20);
    h_write(fs, fh, 0, &model);
    h_release(fs, ino, fh).unwrap();
    let fh = h_open(fs, ino);
    for i in 0..8u64 {
        let piece = seeded(41 + i, 32 * KIB);
        let off = i as usize * 128 * KIB + 16 * KIB;
        h_write(fs, fh, off, &piece);
        put(&mut model, off, &piece);
    }
    (ino, fh, model)
}

/// A crash, then a replay of the log: the tree after the replay equals the
/// tree now.
fn assert_replays(fs: SliceFsFilesystem, store: &Path) {
    fs.meta().flush_wal().unwrap();
    let live = common::dump(&fs);
    drop(fs); // a crash: no commit, no destroy (the journal lock and the lease go with the drop)
    assert_eq!(common::dump(&common::reload_and_replay(store)), live, "the replay gives the same tree");
}

/// The last release tries a dropped step again with the cell unlocked: a
/// read passes while the retry is parked in its I/O phase, and the release
/// ends with the cell retired and the content right.
#[test]
fn the_last_release_retries_dropped_steps_unlocked() {
    let dir = TempDir::new().unwrap();
    let fs = logged_fs(dir.path());
    let (ino, fh, model) = logged_dirty_overlay(&fs);
    fs.test_set_final_step(64 * KIB);
    assert!(fs.test_dirty_cost(ino) > 3 * 64 * KIB);
    // The first attempt and the first retry are dropped; the hook parks
    // that retry (call 2).
    fs.test_drop_steps(2);
    let (hook, parked, go) = parker_at(&[2]);
    fs.test_set_rebase_hook(Some(hook));
    let before = fs.test_rebase_count();
    std::thread::scope(|s| {
        let rel = s.spawn(|| h_release(&fs, ino, fh));
        let reached = parked.recv_timeout(WAIT);
        let (tx, rx) = channel();
        let fs = &fs;
        s.spawn(move || tx.send(fs.test_read(ino, 144 * KIB as u64, 4096)).ok());
        let read = rx.recv_timeout(WAIT);
        go.send(()).ok();
        reached.expect("the retry after a dropped step reached its I/O phase");
        let got = read.expect("the read waited for the retry of the release").unwrap();
        assert!(got == model[144 * KIB..148 * KIB], "the read sees the written bytes");
        assert_eq!(rel.join().unwrap(), Ok(()));
    });
    fs.test_set_rebase_hook(None);
    assert!(fs.test_rebase_count() - before > 3, "two dropped attempts, then the steps: {}", fs.test_rebase_count() - before);
    assert_eq!(fs.test_dirty_cost(ino), 0, "the cell is retired");
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
    assert_replays(fs, dir.path());
}

/// With every step forced to drop, the last release still ends: after
/// `FINAL_TRIES` (8) drops in a row it stops consulting the hook, so the
/// next step publishes, and the cell is retired.
#[test]
fn finalize_ends_under_forced_drops() {
    let dir = TempDir::new().unwrap();
    let fs = logged_fs(dir.path());
    let (ino, fh, model) = logged_dirty_overlay(&fs);
    // One final step holds the whole overlay.
    fs.test_set_final_step(8 << 20);
    fs.test_drop_every(1);
    let before = fs.test_rebase_count();
    let r = h_release(&fs, ino, fh);
    fs.test_drop_every(0);
    assert_eq!(r, Ok(()));
    assert_eq!(fs.test_rebase_count() - before, 9, "8 dropped attempts, then the published one");
    assert_eq!(fs.test_dirty_cost(ino), 0, "the cell is retired");
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
    assert_replays(fs, dir.path());
}

/// WR-04: a last release whose step fails keeps the bytes it could not
/// store. The cell stays with no write handle: reads see the bytes, a
/// commit cut keeps them, and the next open and release store them. An
/// unlink of the file drops such a cell with the inode.
#[test]
fn a_failed_last_release_keeps_the_unstored_bytes() {
    let (fs, _dir) = fresh_fs();
    let mut ino = 0;
    let (fh, model) = dirty_overlay(&fs, &mut ino);
    fs.test_fail_steps(1);
    let r = fs.test_release(ino, fh);
    fs.test_fail_steps(0);
    assert_eq!(r, Err(libc::EIO), "the release reports the failed step");
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "the unstored bytes are kept");
    assert!(fs.test_dirty_cost(ino) > 0, "the cell keeps its dirty state");
    fs.commit_cut().expect("a commit with the kept cell");
    let (fh2, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    fs.test_release(ino, fh2).unwrap();
    assert_eq!(fs.test_dirty_cost(ino), 0, "the next release stored the bytes");
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after the next release");
    // Keep a dirty cell again, then unlink the file.
    let (fh3, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    fs.test_write(fh3, 4 * KIB as u64, &seeded(51, 4 * KIB)).unwrap();
    fs.test_fail_steps(1);
    let r = fs.test_release(ino, fh3);
    fs.test_fail_steps(0);
    assert_eq!(r, Err(libc::EIO));
    assert!(fs.test_dirty_cost(ino) > 0, "the cell is kept again");
    fs.simulate_unlink(1, "f").unwrap();
    assert_eq!(fs.test_dirty_cost(ino), 0, "the unlink dropped the kept cell");
    fs.commit_cut().expect("a commit after the unlink");
}

/// The last release of a stream flushes it with the cell unlocked: a read
/// passes while the flush is parked in its I/O phase.
#[test]
fn the_last_release_of_a_stream_flushes_unlocked() {
    let dir = TempDir::new().unwrap();
    let fs = logged_fs(dir.path());
    let (ino, fh) = h_create(&fs, "s");
    let model = seeded(45, 256 * KIB);
    h_write(&fs, fh, 0, &model);
    let (parked, go) = park_first_push(&fs);
    std::thread::scope(|s| {
        let rel = s.spawn(|| h_release(&fs, ino, fh));
        let reached = parked.recv_timeout(WAIT);
        let (tx, rx) = channel();
        let fs = &fs;
        s.spawn(move || tx.send(fs.test_read(ino, 0, 64 * KIB as u32)).ok());
        let read = rx.recv_timeout(WAIT);
        go.send(()).ok();
        reached.expect("the flush of the release reached its I/O phase");
        assert!(read.expect("the read waited for the flush").unwrap() == model[..64 * KIB], "the read sees the prefix");
        assert_eq!(rel.join().unwrap(), Ok(()));
    });
    fs.test_set_push_hook(None);
    assert_eq!(fs.test_dirty_cost(ino), 0, "the cell is retired");
    assert_eq!(fs.test_getattr(ino).unwrap().size, model.len() as u64);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
    assert_replays(fs, dir.path());
}

/// The last release stores an overlay dirtier than the final step in
/// several steps (never all of it at once, #98).
#[test]
fn the_last_release_finalizes_in_steps() {
    let (fs, _dir) = fresh_fs();
    let mut ino = 0;
    let (fh, model) = dirty_overlay(&fs, &mut ino);
    assert!(fs.test_dirty_cost(ino) > 3 * 64 * KIB);
    let before = fs.test_rebase_count();
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_rebase_count() - before > 1, "more than one step: {}", fs.test_rebase_count() - before);
    assert_eq!(fs.test_dirty_cost(ino), 0, "the cell is gone");
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
}

/// RESEARCH Pitfall 4: a write handle opened while the last release is in
/// a step's I/O phase keeps the cell alive, and its bytes are kept.
#[test]
fn a_writer_that_opens_during_the_finalize_keeps_the_cell() {
    let (fs, _dir) = fresh_fs();
    let mut ino = 0;
    let (fh, mut model) = dirty_overlay(&fs, &mut ino);
    let (parked, go) = park_first(&fs);
    let patch = seeded(50, 4 * KIB);
    put(&mut model, 700 * KIB, &patch);
    let fh2 = std::thread::scope(|s| {
        let rel = s.spawn(|| fs.test_release(ino, fh));
        parked.recv_timeout(WAIT).expect("the finalize reached a step's I/O phase");
        let (tx, rx) = channel();
        let (fs, patch) = (&fs, &patch);
        s.spawn(move || {
            let r = fs.test_open(ino, libc::O_RDWR).map(|(h, _)| (h, fs.test_write(h, 700 * KIB as u64, patch)));
            tx.send(r).ok();
        });
        let got = match rx.recv_timeout(WAIT) {
            Ok(r) => r,
            Err(e) => {
                go.send(()).ok();
                panic!("the open and write waited for the finalize: {e:?}");
            }
        };
        go.send(()).unwrap();
        let (fh2, w) = got.unwrap();
        assert_eq!(w, Ok(patch.len() as u32), "the cell is alive for the new writer");
        assert_eq!(rel.join().unwrap(), Ok(()));
        fh2
    });
    fs.test_set_rebase_hook(None);
    assert!(fs.test_dirty_cost(ino) > 0, "the finalize stopped: the cell lives on with dirty bytes");
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content with the new handle open");
    fs.test_release(ino, fh2).unwrap();
    assert_eq!(fs.test_dirty_cost(ino), 0, "the second release retired the cell");
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after release");
}

/// A size change of a closed file runs in a transient cell: it shrinks and
/// extends the file, and an open of the inode meanwhile waits for it only,
/// then sees the new size.
#[test]
fn a_closed_file_truncate_runs_in_a_transient_cell() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "t", 0o644, 0, 0, 0).unwrap();
    let model = seeded(60, 256 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_release(ino, fh).unwrap();
    let (parked, go) = park_first(&fs);
    let short = 100 * KIB as u64;
    let fh2 = std::thread::scope(|s| {
        let t = s.spawn(|| fs.test_setattr_size(ino, None, short));
        parked.recv_timeout(WAIT).expect("the truncate reached its splice");
        let (tx, rx) = channel();
        let fs = &fs;
        s.spawn(move || tx.send(fs.test_open(ino, libc::O_RDWR)).ok());
        // The open waits for the transient cell (the event of its wait), so
        // it has no result yet.
        let waits = until(|| fs.test_cell_waiters() == 1);
        let early = rx.try_recv();
        go.send(()).unwrap();
        assert!(waits, "the open waits for the cell lock");
        assert!(early.is_err(), "the open waited for the transient cell");
        let opened = rx.recv_timeout(WAIT).expect("the open went on after the truncate");
        assert_eq!(t.join().unwrap(), Ok(()));
        opened.unwrap().0
    });
    fs.test_set_rebase_hook(None);
    assert_eq!(fs.test_getattr(ino).unwrap().size, short, "the open sees the new size");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model[..short as usize], "shrunk");
    fs.test_release(ino, fh2).unwrap();
    fs.test_setattr_size(ino, None, 300 * KIB as u64).unwrap();
    let mut want = model[..short as usize].to_vec();
    want.resize(300 * KIB, 0);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == want, "extended with zeros");
    assert_eq!(fs.test_dirty_cost(ino), 0, "no cell is left");
}

/// A size change of an open stream (a cut inside it) streams its pending
/// writes and switches to an overlay as unlocked steps under the step
/// token: a read passes while its first stream step is parked.
#[test]
fn a_size_change_of_an_open_stream_runs_its_steps_unlocked() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(80, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let (x, y) = (seeded(81, 16 * KIB), seeded(82, 16 * KIB));
    fs.test_write(fh, 128 * KIB as u64, &x).unwrap();
    fs.test_write(fh, 192 * KIB as u64, &y).unwrap();
    put(&mut model, 128 * KIB, &x);
    put(&mut model, 192 * KIB, &y);
    let prefix = model[..64 * KIB].to_vec();
    let cut = 160 * KIB;
    let (parked, go) = park_first_push(&fs);
    std::thread::scope(|s| {
        let t = s.spawn(|| fs.test_setattr_size(ino, Some(fh), cut as u64));
        let reached = parked.recv_timeout(WAIT);
        let (tx, rx) = channel();
        let fs = &fs;
        s.spawn(move || tx.send(fs.test_read(ino, 0, 64 * KIB as u32)).ok());
        let read = rx.recv_timeout(WAIT);
        go.send(()).ok();
        reached.expect("a stream step of the size change reached its I/O phase");
        assert!(read.expect("the read waited for the size change").unwrap() == prefix, "the read sees the prefix");
        assert_eq!(t.join().unwrap(), Ok(()));
    });
    fs.test_set_push_hook(None);
    model.truncate(cut);
    assert_eq!(fs.test_getattr(ino).unwrap().size, cut as u64);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content with the handle open");
    fs.test_release(ino, fh).unwrap();
    assert_eq!(fs.test_getattr(ino).unwrap().size, cut as u64);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after release");
}

/// A read of a closed file whose size change is in its splice does not
/// lock the transient cell: it reads the committed content (the old one),
/// and after the change the new one.
#[test]
fn a_read_does_not_wait_for_a_closed_file_truncate() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "t", 0o644, 0, 0, 0).unwrap();
    let model = seeded(83, 256 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_release(ino, fh).unwrap();
    let (parked, go) = park_first(&fs);
    let short = 100 * KIB;
    std::thread::scope(|s| {
        let t = s.spawn(|| fs.test_setattr_size(ino, None, short as u64));
        let reached = parked.recv_timeout(WAIT);
        let (tx, rx) = channel();
        let fs = &fs;
        s.spawn(move || tx.send(fs.test_read(ino, 0, 1 << 20)).ok());
        let read = rx.recv_timeout(WAIT);
        go.send(()).ok();
        reached.expect("the truncate reached its splice");
        assert!(read.expect("the read waited for the splice").unwrap() == model, "the read sees the old content");
        assert_eq!(t.join().unwrap(), Ok(()));
    });
    fs.test_set_rebase_hook(None);
    assert_eq!(fs.test_getattr(ino).unwrap().size, short as u64);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model[..short], "the new content");
    assert_eq!(fs.test_dirty_cost(ino), 0, "no cell is left");
}

/// A size change waits for a step of the last release with the cell
/// released (a read passes meanwhile), so it does not drop that step. The
/// release then retires the cell, and the size change applies to the
/// closed file.
#[test]
fn a_size_change_waits_for_a_finalize_step_without_the_cell() {
    let (fs, _dir) = fresh_fs();
    let mut ino = 0;
    let (fh, mut model) = dirty_overlay(&fs, &mut ino);
    let (parked, go) = park_first(&fs);
    let short = 600 * KIB;
    std::thread::scope(|s| {
        let rel = s.spawn(|| fs.test_release(ino, fh));
        let reached = parked.recv_timeout(WAIT);
        let fs = &fs;
        let (stx, srx) = channel();
        s.spawn(move || stx.send(fs.test_setattr_size(ino, None, short as u64)).ok());
        // The size change waits for the finalize step (the event of its
        // wait), so it has no result yet.
        let waits = until(|| fs.test_step_waiters() == 1);
        let early = srx.try_recv();
        let (rtx, rrx) = channel();
        s.spawn(move || rtx.send(fs.test_read(ino, 0, 4096)).ok());
        let read = rrx.recv_timeout(WAIT);
        go.send(()).ok();
        reached.expect("the finalize reached a step's I/O phase");
        assert!(waits, "the size change waits for the step in flight");
        assert!(early.is_err(), "the size change waited for the finalize step: {early:?}");
        assert!(read.expect("the read waited for the finalize step").unwrap() == model[..4096], "the read");
        assert_eq!(rel.join().unwrap(), Ok(()));
        assert_eq!(srx.recv_timeout(WAIT).expect("the size change went on after the release"), Ok(()));
    });
    fs.test_set_rebase_hook(None);
    assert_eq!(fs.test_dirty_cost(ino), 0, "the release retired the cell");
    model.truncate(short);
    assert_eq!(fs.test_getattr(ino).unwrap().size, short as u64);
    assert!(fs.test_read(ino, 0, 2 << 20).unwrap() == model, "content after the size change");
}

/// An O_TRUNC open waits for a step of the last release with the cell
/// released and no stripe held (WR-02): a chmod of the inode (it takes the
/// inode's stripe) goes on meanwhile. The new handle stops the finalize,
/// and the truncate applies.
#[test]
fn an_o_trunc_open_waits_for_a_finalize_step() {
    let (fs, _dir) = fresh_fs();
    let mut ino = 0;
    let (fh, _model) = dirty_overlay(&fs, &mut ino);
    let (parked, go) = park_first(&fs);
    let fh2 = std::thread::scope(|s| {
        let rel = s.spawn(|| fs.test_release(ino, fh));
        let reached = parked.recv_timeout(WAIT);
        let fs = &fs;
        let (tx, rx) = channel();
        s.spawn(move || tx.send(fs.test_open(ino, libc::O_RDWR | libc::O_TRUNC)).ok());
        // The truncate waits for the finalize step (the event of its wait),
        // so it has no result yet.
        let waits = until(|| fs.test_step_waiters() == 1);
        let early = rx.try_recv();
        let (ctx, crx) = channel();
        s.spawn(move || ctx.send(fs.test_setattr_mode(ino, 0o600)).ok());
        let chmod = crx.recv_timeout(WAIT);
        go.send(()).ok();
        reached.expect("the finalize reached a step's I/O phase");
        assert!(waits, "the truncate waits for the step in flight");
        assert!(early.is_err(), "the truncate waited for the finalize step: {early:?}");
        assert_eq!(chmod.expect("the chmod waited for the stripe of the waiting open"), Ok(()));
        let opened = rx.recv_timeout(WAIT).expect("the open went on after the step");
        assert_eq!(rel.join().unwrap(), Ok(()));
        opened.unwrap().0
    });
    fs.test_set_rebase_hook(None);
    assert_eq!(fs.test_getattr(ino).unwrap().size, 0, "truncated");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap().is_empty());
    fs.test_release(ino, fh2).unwrap();
    assert_eq!(fs.test_dirty_cost(ino), 0, "the second release retired the cell");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap().is_empty(), "empty after release");
}

/// ROADMAP criterion 2: a thread parked in the I/O phase of file X does not
/// delay a write, a read or an fsync of file Y.
#[test]
fn many_files_no_cross_file_wait() {
    let (fs, _dir) = fresh_fs();
    let (x, fx, mut model_x) = overlay_file(&fs);
    let (y, fy) = fs.test_create(1, "y", 0o644, 0, 0, 0).unwrap();
    let data_y = seeded(70, 64 * KIB);
    let (parked, go) = park_first(&fs);
    let big = seeded(71, 128 * KIB);
    put(&mut model_x, 256 * KIB, &big);
    std::thread::scope(|s| {
        let w = s.spawn(|| fs.test_write(fx, 256 * KIB as u64, &big));
        parked.recv_timeout(WAIT).expect("the rebase of X reached its I/O phase");
        let (tx, rx) = channel();
        let (fs, data_y) = (&fs, &data_y);
        s.spawn(move || {
            let r = fs.test_write(fy, 0, data_y)
                .and_then(|_| fs.test_read(y, 0, 64 * KIB as u32))
                .and_then(|got| fs.test_fsync(y, fy).map(|_| got));
            tx.send(r).ok();
        });
        let got = match rx.recv_timeout(WAIT) {
            Ok(r) => r,
            Err(e) => {
                go.send(()).ok();
                panic!("file Y waited for the parked I/O of file X: {e:?}");
            }
        };
        go.send(()).unwrap();
        assert!(got.unwrap() == *data_y, "Y reads back its write");
        assert_eq!(w.join().unwrap(), Ok(big.len() as u32));
    });
    fs.test_set_rebase_hook(None);
    assert!(fs.test_read(x, 0, 2 << 20).unwrap() == model_x, "X with the handle open");
    fs.test_release(x, fx).unwrap();
    fs.test_release(y, fy).unwrap();
    assert!(fs.test_read(x, 0, 2 << 20).unwrap() == model_x, "X after release");
    assert!(fs.test_read(y, 0, 1 << 20).unwrap() == data_y, "Y after release");
}

