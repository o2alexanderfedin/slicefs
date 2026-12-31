//! The criterion tests of Phase 70 (#734) on a real `ChunkStore` and the
//! file system core: a caller with no park (the flusher, a commit) gets no
//! hand-back, and its put waits for a free upload slot while the store makes
//! progress. Each test was red on the phase base (`030a3894`), where the put
//! gave a busy error at the fixed 10 s slot wait; the plan named in its
//! ignore text makes it green.
//!
//! The rig: the in-memory pack storage of the engine with its pack writes
//! held (a slow disk), two helper threads whose packs hold both upload slots,
//! and an open pack at its cap. A script thread (a tracked loop of the
//! `ManualClock`) adds 1 to the progress count of the store at 59 s and
//! 118 s (store progress with no freed slot: the holds stay on), and frees
//! the disk at 150 s.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chunk_store::ChunkStore;
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers::{self as h, CreateResult, DataResult, EmptyResult, WriteResult};
use slicefs_traits::metadata::MetadataStore;
use storage::mem_shared::{MemShared, Switch};
use storage_engine::{Clock, ManualClock};

const MIB: usize = 1 << 20;
/// The bytes of a pack. Small, so a few MiB of writes fill the packs.
const PACK: usize = 4 * MIB;
/// The real-time bound of a test that hangs.
const WAIT: Duration = Duration::from_secs(120);
/// The real-time bound of the wait for the two held uploads (below `WAIT`,
/// so the test fails with a message before the watchdog aborts).
const HELD_WAIT: Duration = Duration::from_secs(30);
/// The step of the manual clock.
const STEP: Duration = Duration::from_secs(1);
/// The progress events of the script: just below the stall limit (60 s).
const ROUND: Duration = Duration::from_secs(59);
/// The disk is free at this time of the script.
const FREE_AT: Duration = Duration::from_secs(150);
/// The most virtual time that a test lets pass while it waits for a result.
const LIMIT: Duration = Duration::from_secs(300);

struct Rig {
    fs: Arc<SliceFsFilesystem>,
    mem: Arc<MemShared>,
    /// The clock of the engine store and of the file system.
    manual: Arc<ManualClock>,
    /// The progress count of the engine store (`Store::progress`).
    progress: Arc<AtomicU64>,
    /// The scratch directory of the store.
    _scratch: tempfile::TempDir,
}

/// The file system on an in-memory engine store with small packs and the
/// default slot wait, on a new `ManualClock` (the store gets the clock before
/// the front starts), with a change of the tuning before it opens.
fn rig_with(tune: impl FnOnce(&mut storage_engine::Tuning)) -> Rig {
    let manual = ManualClock::new();
    let mem = Arc::new(MemShared::new());
    // Only an event or the test ends a hold, never real time.
    mem.hold_with_no_cap(true);
    let scratch = tempfile::tempdir().unwrap();
    let mut store = storage_engine::Store::new(mem.clone(), mem.clone(), scratch.path().to_path_buf());
    store.t.pack_bytes = PACK;
    tune(&mut store.t);
    store.clock = manual.clone() as Arc<dyn Clock>;
    let progress = store.progress.clone();
    let cs = ChunkStore::new(store, metadata::refs::options()).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::new(cs))));
    let fs = Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None));
    fs.meta().commit().unwrap();
    Rig { fs, mem, manual, progress, _scratch: scratch }
}

/// No unbounded wait: abort the process if the test does not end.
fn watchdog() -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    thread::spawn(move || {
        // real time: watchdog: the real-time bound of a test that hangs
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(WAIT) {
            eprintln!("upload_slot_waits watchdog: no finish after {} s", WAIT.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// Incompressible bytes (the store does not compress them), different for each `i`.
fn piece(i: usize) -> Vec<u8> {
    let mut x = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..MIB)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// The file type bits of a regular file (libc gives `mode_t`: u16 on macOS, u32 on Linux).
const S_IFREG: u32 = 0o100_000;

fn create(fs: &SliceFsFilesystem, name: &str, flags: i32) -> (u64, u64) {
    match h::handle_create(fs, 1, name, S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR | flags) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        CreateResult::Error(e) => panic!("create {name}: errno {e}"),
    }
}

/// One write request as the FUSE job does it: the throttle with no lock, then
/// the attempts, each one under the commit gate.
fn request_write(fs: &SliceFsFilesystem, fh: u64, offset: u64, data: &[u8], flags: i32) -> WriteResult {
    let admit = fs.throttle_write();
    h::handle_write_retrying(fs, || {
        let _op = fs.gate_shared();
        h::handle_write_admitted(fs, fh, offset, data, flags, admit)
    })
}

/// Stops the helpers of `slow_disk` and frees the disk when it drops (also
/// on a panic). The hold of the disk has no real-time cap in these tests
/// (`rig_with`), so only this guard or the test ends it.
struct FreeDisk<'a>(&'a Rig, &'a AtomicBool);

impl Drop for FreeDisk<'_> {
    fn drop(&mut self) {
        self.1.store(true, Ordering::SeqCst);
        self.0.mem.hold_writes(false);
    }
}

/// Incompressible bytes for a helper (`n` of helper `h`), 256 KiB.
fn filler(h: u64, n: u64) -> Vec<u8> {
    let mut x = (h * 1_000_003 + n + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..256 * 1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// Holds the pack writes of the disk, and parks two full packs in their
/// uploads (two helper threads put until each one has filled a pack), so
/// both upload slots of the front wait in the backend. Returns when both do.
/// The helpers end after `stop` is set and the disk lets them go. The
/// returned channel disconnects when both helpers have ended.
fn slow_disk<'s>(r: &'s Rig, s: &'s thread::Scope<'s, '_>, stop: &'s AtomicBool) -> mpsc::Receiver<()> {
    r.mem.hold_writes(true);
    let (alive, ended) = mpsc::channel::<()>();
    for h in 0..2u64 {
        let alive = alive.clone();
        s.spawn(move || {
            // Dropped when the helper ends: the channel disconnects after both.
            let _alive = alive;
            let mut n = 0;
            while !stop.load(Ordering::SeqCst) {
                // An error is a busy store: the loop looks at `stop` and goes on.
                let _ = r.fs.content().put(&filler(h, n));
                n += 1;
            }
        });
    }
    let t = Instant::now();
    while r.mem.held_writes() < 2 {
        assert!(t.elapsed() < HELD_WAIT, "the two uploads did not reach the held disk");
        // real time: event poll: the held-writes count of the test backend (no event)
        thread::sleep(Duration::from_millis(2));
    }
    ended
}

/// Fill the open pack with small objects while the uploads of two packs wait:
/// the put that fills it finds no free slot and gives a busy error.
///
/// The fill is rig work: it runs in a short hand-back scope, so its busy put
/// hands back and is no give-up of the store (plan 71-18: after a give-up
/// with no progress since, a later wait of the test would end at once).
fn fill_to_the_cap(fs: &SliceFsFilesystem) {
    let _hand_back = storage_engine::HandBack::enter(Some(Duration::from_millis(150)));
    let mut x = 0x1234_5678_9abc_def1u64;
    for i in 0u64.. {
        let obj: Vec<u8> = (0..4096)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        if let Err(e) = fs.content().put(&obj) {
            assert!(chunk_store::is_store_busy(&e), "put {i}: {e}");
            return;
        }
        assert!(i < (PACK / 4096) as u64 + 8, "the store never met the cap");
    }
}

/// The script of the tests, from the time of the clock now: +1 on the
/// progress count of the store at 59 s and 118 s (the holds stay on), and
/// the disk free at 150 s (the helpers stop, the hold ends, and the script
/// waits until both helpers have ended). It is a tracked loop of the clock:
/// the clock does not move while it runs an event. `done` is set after the
/// last event, while the thread is still tracked.
fn upload_ends<'s>(
    r: &'s Rig,
    s: &'s thread::Scope<'s, '_>,
    helpers: mpsc::Receiver<()>,
    stop: &'s AtomicBool,
    done: &'s AtomicBool,
) -> thread::ScopedJoinHandle<'s, ()> {
    let start = r.manual.now();
    let (tracked, is_tracked) = mpsc::channel();
    let script = s.spawn(move || {
        let _track = r.manual.track("the upload ends of upload_slot_waits");
        tracked.send(()).unwrap();
        for at in [ROUND, 2 * ROUND] {
            r.manual.sleep(start + at - r.manual.now());
            r.progress.fetch_add(1, Ordering::Release);
        }
        r.manual.sleep(start + FREE_AT - r.manual.now());
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
        // An event: the channel disconnects when both helpers have ended.
        for () in helpers.iter() {}
        done.store(true, Ordering::SeqCst);
    });
    // real time: watchdog: the script thread has its track before the clock moves
    is_tracked.recv_timeout(HELD_WAIT).expect("the script ended before it was tracked");
    script
}

/// Ends a test with a script: moves the clock until the script has run its
/// last event, then waits for the exit of its thread.
fn end_script(r: &Rig, done: &AtomicBool, script: thread::ScopedJoinHandle<'_, ()>) {
    r.manual.advance_until(STEP, LIMIT, || done.load(Ordering::SeqCst) || script.is_finished());
    let t = Instant::now();
    while !script.is_finished() {
        assert!(t.elapsed() < HELD_WAIT, "the script did not end");
        // real time: event poll: the exit of the script thread (no event)
        thread::sleep(Duration::from_millis(1));
    }
    script.join().expect("the script");
}

/// ENG-01 / D-10: a flusher step has no park, so it gets no hand-back. The
/// step of a dirty overlay file meets a store whose upload slots wait in the
/// held disk and whose open pack is at its cap; the store makes progress at
/// 59 s and 118 s; the disk is free at 150 s. The step stores its data with
/// no busy result, at or after 150 s, and the file reads back. On the base:
/// a busy step at 10 s.
#[test]
fn a_flusher_step_waits_for_a_slot_while_uploads_end() {
    use slicefs_cli::flusher;
    let _dog = watchdog();
    let r = rig_with(|_| {});
    let (ino, fh) = create(&r.fs, "dirty", 0);
    // A streamed MiB, then a small write inside it: the file becomes an
    // overlay with dirty data that the flusher stores (a rebase step).
    let base = piece(0);
    match request_write(&r.fs, fh, 0, &base, 0) {
        WriteResult::Ok(n) => assert_eq!(n as usize, MIB),
        WriteResult::Error(e) => panic!("the first write: errno {e}"),
    }
    let patch = vec![0xA5u8; 4096];
    match request_write(&r.fs, fh, 8192, &patch, 0) {
        WriteResult::Ok(n) => assert_eq!(n as usize, patch.len()),
        WriteResult::Error(e) => panic!("the patch: errno {e}"),
    }
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let (st, stats, at, yielded) = thread::scope(|s| {
        let helpers = slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed also when an assert below fails.
        let _end = FreeDisk(&r, &stop);
        // The put that fills the pack waits for a slot on the clock.
        r.manual.drive(STEP, LIMIT, || fill_to_the_cap(&r.fs));
        // No thread of this rig has a hand-back scope after the fill.
        let yields = r.fs.content().slot_yields();
        let start = r.manual.now();
        let script = upload_ends(&r, s, helpers, &stop, &done);
        let (st, stats) = r.manual.drive(STEP, LIMIT, || {
            // Any dirty byte is over this budget: the flusher takes the file.
            r.fs.test_set_dirty_budget(1);
            let st = flusher::flush_pass(&r.fs);
            (st, r.fs.test_flusher_stats())
        });
        let at = r.manual.now() - start;
        let yielded = r.fs.content().slot_yields() - yields;
        end_script(&r, &done, script);
        (st, stats, at, yielded)
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    assert_eq!((st.errors, stats.errors), (0, 0), "the step failed after {at:?}: {st:?}");
    assert_eq!((st.busy, stats.busy), (0, 0), "the step was busy after {at:?}: with no park it gets no hand-back and waits while uploads end: {st:?}");
    assert!(st.published > 0, "the step did not store its data after {at:?}: {st:?}");
    assert_eq!(yielded, 0, "a put handed back while the step waited: a flusher step has no park");
    assert!(at >= FREE_AT, "the step ended after {at:?}, before the disk was free at {FREE_AT:?}");
    // The file is as written, with the patch.
    let mut want = base;
    want[8192..8192 + patch.len()].copy_from_slice(&patch);
    let _op = r.fs.gate_shared();
    match h::handle_read(&r.fs, ino, 0, MIB as u32) {
        DataResult::Ok(d) => assert!(d == want, "the file differs after the step"),
        DataResult::Error(e) => panic!("read: errno {e}"),
    }
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok));
}

/// ENG-01 / D-10: a commit has no park, so it gets no hand-back. The commit
/// must put new nodes while the upload slots wait in the held disk and the
/// ordinary open pack is at its object count; the store makes progress at
/// 59 s and 118 s; the disk is free at 150 s. The commit gives Ok at or after
/// 150 s, and the busy mark of its thread is clear. On the base: `Err` at
/// 10 s.
#[test]
fn a_commit_waits_for_a_slot_while_uploads_end() {
    let _dog = watchdog();
    // The ordinary open pack is at its object count when `fill_to_the_cap`
    // ends: a new small node finds no slot.
    let r = rig_with(|t| t.pack_objects = 64);
    // A new entry, made before the disk is held: the commit must put new nodes.
    create(&r.fs, "dirty", 0);
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let (res, busy, at, yielded) = thread::scope(|s| {
        let helpers = slow_disk(&r, s, &stop);
        let _end = FreeDisk(&r, &stop);
        r.manual.drive(STEP, LIMIT, || fill_to_the_cap(&r.fs));
        // The last put of the fill set the mark on this thread.
        chunk_store::clear_store_busy();
        // No thread of this rig has a hand-back scope after the fill.
        let yields = r.fs.content().slot_yields();
        let start = r.manual.now();
        let script = upload_ends(&r, s, helpers, &stop, &done);
        let (res, busy) = r.manual.drive(STEP, LIMIT, || {
            let res = r.fs.meta().commit();
            (res, chunk_store::take_store_busy())
        });
        let at = r.manual.now() - start;
        let yielded = r.fs.content().slot_yields() - yields;
        end_script(&r, &done, script);
        (res, busy, at, yielded)
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    assert!(res.is_ok(), "the commit gave {res:?} after {at:?}: with no park it gets no hand-back and waits while uploads end");
    assert!(!busy, "the commit thread has the busy mark after {at:?}");
    assert_eq!(yielded, 0, "a put handed back while the commit waited: a commit has no park");
    assert!(at >= FREE_AT, "the commit ended after {at:?}, before the disk was free at {FREE_AT:?}");
}
