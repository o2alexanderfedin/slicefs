//! A busy chunk store does not fail a write with EIO (issue #170).
//!
//! When a disk is slow (10 to 40 s per pack in the S7 runs), the uploads of
//! full packs stay in flight. A put that needs one more upload slot waits for
//! one. In a request with a park (a write, a flush or an fsync of a mount),
//! the put gives a busy error after the hand-back of its caller (`SLOT_YIELD`,
//! 10 s). A write used to turn a busy error into EIO, and the flusher counted
//! it as a failed step. Now a write request tries again, with the commit gate
//! released between the attempts, until the store is free or the store made
//! no progress for `stall_limit`; the flusher treats the busy step as "try
//! later".
//!
//! The tests use the in-memory pack storage of the engine, with its pack
//! writes held (the slow disk), small packs, and the real file system core.
//! Each thread that puts in a test has a short hand-back (`STORE_WAIT`): a
//! `HandBack` scope on the thread, or a park with that `slot_yield`. So a put
//! that waits for a slot gives the busy error quickly. Two helper threads fill two packs, so both upload slots
//! wait in the held backend; the next put that fills a pack finds no free
//! slot. No fixed sleeps decide an order: a thread frees the disk when the
//! file system has tried a write again twice, and the writer must go on after it.
//!
//! Each test runs on a `ManualClock` (Phase 45, VT-03): the slot wait of the
//! engine store, the busy retries and their pauses, the stall limit, the park
//! and the flusher back-off read it. A test thread that blocks in one of these
//! waits runs in `ManualClock::drive`, so the clock moves only while it waits.
//!
//! The last two tests are for the park of the retry (`slicefs_cli::retry`): a
//! write that meets a busy store does not keep its thread. The test thread
//! plays the reader thread of a mount with `--workers 1`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chunk_store::ChunkStore;
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::pool::Progress;
use slicefs_cli::request::RequestScope;
use slicefs_cli::retry::{retry_or_park, RetryPark};
use slicefs_traits::metadata::MetadataStore;
use slicefs_cli::handlers::{self as h, retry_busy, CreateResult, DataResult, EmptyResult, EntryResult, GiveUp, Retried, WriteResult};
use storage::mem_shared::{MemShared, Switch};
use slicefs_cli::retry::PAUSE_MIN;
use storage_engine::{Clock, HandBack, ManualClock};

const MIB: usize = 1 << 20;
/// The short hand-back of each thread that puts in these tests: a put that
/// waits for a free upload slot gives a busy error after it.
const STORE_WAIT: Duration = Duration::from_millis(150);
/// The bytes of a pack. Small, so a few MiB of writes fill the packs.
const PACK: usize = 4 * MIB;
/// Pieces of one MiB, more than the open pack can take: the writes meet it.
const PIECES: usize = PACK / MIB + 6;
const WAIT: Duration = Duration::from_secs(60);
/// The real-time bound of the wait for the two held uploads (below `WAIT`,
/// so the test fails with a message before the watchdog aborts).
const HELD_WAIT: Duration = Duration::from_secs(30);
/// The step of the manual clock: the first pause of a busy retry.
const STEP: Duration = PAUSE_MIN;
/// The most virtual time that a test lets pass while it waits for a result.
const LIMIT: Duration = Duration::from_secs(30);

struct Rig {
    fs: Arc<SliceFsFilesystem>,
    /// The chunk store under `fs` (a test loads another metadata store on it).
    cs: Arc<ChunkStore>,
    mem: Arc<MemShared>,
    /// The clock of the engine store and of the file system.
    manual: Arc<ManualClock>,
    /// The scratch directory of the store.
    _scratch: tempfile::TempDir,
}

/// The file system on an in-memory engine store with small packs, on a new
/// `ManualClock` (the store gets the clock before the
/// front starts).
fn rig() -> Rig {
    rig_with(|_| {})
}

/// [`rig`] with a change of the tuning of the engine store before it opens.
fn rig_with(tune: impl FnOnce(&mut storage_engine::Tuning)) -> Rig {
    rig_with_wal(tune, None)
}

/// A write log that says it keeps the requests, for the rule of the destroy
/// work (#846: with such a log, a failed finalize makes no final commit).
/// It holds nothing: the e2e tests of `slicefs` replay a real log.
struct KeepsRequests;

impl metadata::wal::WalStrategy for KeepsRequests {
    fn append(&self, _: &metadata::wal::WalEntry) -> Result<metadata::wal::Lsn, metadata::wal::WalError> {
        Ok(metadata::wal::Lsn(1))
    }
    fn write_out(&self, _: metadata::wal::Lsn) -> Result<(), metadata::wal::WalError> {
        Ok(())
    }
    fn flush_and_sync(&self) -> Result<(), metadata::wal::WalError> {
        Ok(())
    }
    fn shutdown(&self) -> Result<(), metadata::wal::WalError> {
        Ok(())
    }
}

/// `rig_with`, with the write log `wal` (`None`: no write log).
fn rig_with_wal(tune: impl FnOnce(&mut storage_engine::Tuning), wal: Option<Box<dyn metadata::wal::WalStrategy>>) -> Rig {
    rig_and_node_store(tune, wal).0
}

/// `rig_with_wal`, and the node store of the metadata of the file system
/// (a test keeps a put error in it with `StoreIo::test_keep_put_error`). The
/// node store holds the chunk store: drop it before a check of the drop of
/// the store.
fn rig_and_node_store(tune: impl FnOnce(&mut storage_engine::Tuning), wal: Option<Box<dyn metadata::wal::WalStrategy>>) -> (Rig, Arc<Mutex<StoreIo>>) {
    let manual = ManualClock::new();
    let mem = Arc::new(MemShared::new());
    // Only an event or the test ends a hold, never real time.
    mem.hold_with_no_cap(true);
    let scratch = tempfile::tempdir().unwrap();
    let mut store = storage_engine::Store::new(mem.clone(), mem.clone(), scratch.path().to_path_buf());
    store.t.pack_bytes = PACK;
    tune(&mut store.t);
    store.clock = manual.clone() as Arc<dyn Clock>;
    let cs = Arc::new(ChunkStore::new(store, metadata::refs::options()).unwrap());
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&cs))));
    let io_keep = Arc::clone(&io);
    let mut meta = DictMetadataStore::new(io.clone());
    if let Some(wal) = wal {
        meta.set_wal(wal);
    }
    let fs = Arc::new(SliceFsFilesystem::new(meta, io, None));
    fs.meta().commit().unwrap();
    (Rig { fs, cs, mem, manual, _scratch: scratch }, io_keep)
}

/// No unbounded wait: abort the process if the test does not end.
fn watchdog() -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    thread::spawn(move || {
        // real time: watchdog: the real-time bound of a test that hangs
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(WAIT) {
            eprintln!("store_busy_tests watchdog: no finish after {} s", WAIT.as_secs());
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
    let _hand_back = HandBack::enter(Some(STORE_WAIT));
    let admit = fs.throttle_write();
    h::handle_write_retrying(fs, || {
        let _op = fs.gate_shared();
        h::handle_write_admitted(fs, fh, offset, data, flags, admit)
    })
}

/// Stops the helpers of `slow_disk` and frees the disk when it drops (also
/// on a panic). The hold of the disk has no real-time cap in these tests
/// (`rig`), so only this guard or the test ends it.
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
            // A put that finds no free slot gives up quickly.
            let _hand_back = HandBack::enter(Some(STORE_WAIT));
            let mut n = 0;
            while !stop.load(Ordering::SeqCst) {
                // An error is a busy store (a third helper cannot be: only two
                // helpers put): the loop looks at `stop` and goes on.
                let _ = r.fs.content().put(&filler(h, n));
                n += 1;
            }
        });
    }
    // The first two packs take the two free slots: no wait on the clock. The
    // hold has no real-time cap: the two uploads stay parked until the test
    // frees the disk.
    let t = Instant::now();
    while r.mem.held_writes() < 2 {
        assert!(t.elapsed() < HELD_WAIT, "the two uploads did not reach the held disk");
        // real time: event poll: the held-writes count of the test backend (no event)
        thread::sleep(Duration::from_millis(2));
    }
    ended
}

/// Hold the pack writes of the disk and run `body` in `drive` (its slot waits
/// and retry pauses are on the clock). The disk finishes its writes as soon as
/// the file system has tried a write again twice after a busy store: an event,
/// not a timer, so a slow machine cannot miss the busy case. If that never
/// happens, the disk is freed after `LIMIT` of the clock (the test then fails
/// on its own checks). Real time does not end the hold (`rig`).
///
/// Only the pump of `drive` moves the clock. The thread that frees the disk is
/// a tracked loop of the clock: it sleeps one step of the clock, then reads
/// the count of retries. The clock does not move on until this thread has
/// read the count and sleeps again, so the thread sees each step. Before, this
/// thread moved the clock itself, and so did the pump. On a loaded machine the
/// thread did not get the lock of `advance` for many steps (up to 0.7 s of
/// real time), the pump moved the clock to `LIMIT`, and the disk stayed held
/// for the full time (issue #588).
///
/// To free the disk, the thread stops the helpers, ends the hold, and waits
/// until both helpers have ended. The clock does not move during this wait:
/// the thread is a tracked loop that runs its pass. Why no busy error can come
/// after it: a helper ends only after its put has returned, and its put
/// returns only after its upload has ended and has removed its pack from the
/// list of uploads. So when both helpers have ended, no upload of a helper
/// takes a slot. The only other thread that puts is the body (the rig has no
/// flusher and no other writer), and its put uploads a pack on its own thread
/// before it returns, so it has at most one upload in flight. There are two
/// slots (`seals_in_flight`), so from then on a put of the body always finds
/// a free slot, however slowly the OS runs the threads.
///
/// The thread starts inside the closure of `drive`, when `drive` already
/// tracks the body as running (issue #492). The body starts only when the
/// clock tracks the thread.
fn with_slow_disk<R>(r: &Rig, body: impl FnOnce() -> R) -> R {
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let freed = AtomicBool::new(false);
    let out = thread::scope(|s| {
        let helpers = slow_disk(r, s, &stop);
        let (stop, done, freed) = (&stop, &done, &freed);
        // Also when the body panics: the disk thread ends at its next wake.
        let _end = EndDisk { r, done, freed };
        let before = r.manual.now();
        r.manual.drive(STEP, LIMIT, || {
            let (tracked, is_tracked) = mpsc::channel();
            s.spawn(move || {
                // The clock does not move while this loop runs its pass.
                let _track = r.manual.track("the slow disk of store_busy_tests");
                // Also when a clock wait panics (a failed `drive`).
                let _free = FreeDisk(r, stop);
                tracked.send(()).unwrap();
                let start = r.manual.now();
                while r.fs.store_busy_retries() < 2 && !done.load(Ordering::SeqCst) && r.manual.now() - start < LIMIT {
                    r.manual.sleep(STEP);
                }
                stop.store(true, Ordering::SeqCst);
                r.mem.hold_writes(false);
                // An event: the channel disconnects when both helpers have ended.
                for () in helpers.iter() {}
                freed.store(true, Ordering::SeqCst);
            });
            // The body starts only when the clock tracks the disk thread: a
            // thread that the OS starts late cannot miss the busy writes.
            // The clock does not move in this wait: `drive` tracks this
            // closure as running. A hang here ends at the watchdog.
            is_tracked.recv().expect("the disk thread ended before it was tracked");
            // The body runs: no thread can move the clock until it waits on it.
            assert_eq!(r.manual.now(), before, "the clock moved before the body ran");
            let _hand_back = HandBack::enter(Some(STORE_WAIT));
            body()
        })
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    // A busy write waited one slot wait of the manual clock at least.
    assert!(r.manual.now() >= STORE_WAIT, "the busy waits did not run on the manual clock: {:?}", r.manual.now());
    out
}

/// The end of the body of `with_slow_disk`, also on a panic: it moves the
/// clock one step if the disk thread still sleeps on it, so that the thread
/// sees `done`, frees the disk, and ends.
struct EndDisk<'a> {
    r: &'a Rig,
    done: &'a AtomicBool,
    freed: &'a AtomicBool,
}

impl Drop for EndDisk<'_> {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        if !self.freed.load(Ordering::SeqCst) {
            self.r.manual.advance(STEP);
        }
    }
}

/// The file holds `pieces` MiB in order: every MiB is read and compared.
fn check_content(fs: &SliceFsFilesystem, ino: u64, pieces: usize) {
    for i in 0..pieces {
        let _op = fs.gate_shared();
        match h::handle_read(fs, ino, (i * MIB) as u64, MIB as u32) {
            DataResult::Ok(d) => assert!(d == piece(i), "MiB {i} differs"),
            DataResult::Error(e) => panic!("read MiB {i}: errno {e}"),
        }
    }
}

#[test]
fn a_write_waits_for_a_busy_store_and_succeeds() {
    let _dog = watchdog();
    let r = rig();
    let (ino, fh) = create(&r.fs, "big", 0);
    let t = Instant::now();
    with_slow_disk(&r, || {
        for i in 0..PIECES {
            match request_write(&r.fs, fh, (i * MIB) as u64, &piece(i), 0) {
                WriteResult::Ok(n) => assert_eq!(n as usize, MIB, "short write {i}"),
                WriteResult::Error(e) => panic!("write {i} of {PIECES} MiB failed with errno {e} after {:?}", t.elapsed()),
            }
        }
    });
    assert!(r.fs.store_busy_retries() >= 2, "no write met a busy store: the test did not run the case");
    check_content(&r.fs, ino, PIECES);
    let _op = r.fs.gate_shared();
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok));
}

#[test]
fn an_append_that_meets_a_busy_store_is_in_the_file_once() {
    let _dog = watchdog();
    let r = rig();
    let (ino, fh) = create(&r.fs, "log", libc::O_APPEND);
    with_slow_disk(&r, || {
        for i in 0..PIECES {
            // The offset is ignored: the write goes to the end of file.
            match request_write(&r.fs, fh, 0, &piece(i), libc::O_APPEND) {
                WriteResult::Ok(n) => assert_eq!(n as usize, MIB, "short append {i}"),
                WriteResult::Error(e) => panic!("append {i} of {PIECES} MiB failed with errno {e}"),
            }
        }
    });
    assert!(r.fs.store_busy_retries() >= 2, "no write met a busy store: the test did not run the case");
    check_content(&r.fs, ino, PIECES);
    let _op = r.fs.gate_shared();
    match h::handle_getattr(&r.fs, ino) {
        h::AttrResult::Ok(a) => assert_eq!(a.size, (PIECES * MIB) as u64, "an append was applied twice or lost"),
        h::AttrResult::Error(e) => panic!("getattr: errno {e}"),
    }
}

/// A store that stays busy with no progress: the disk is held, and no pack
/// upload ends while it is held (an upload end is progress of the store).
/// The write ends with EIO at the stall limit and counts one `busy_limit`.
#[test]
fn a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit() {
    let _dog = watchdog();
    let r = rig();
    let (_ino, fh) = create(&r.fs, "stuck", 0);
    let limit = Duration::from_millis(500);
    r.fs.test_set_stall_limit(limit);
    let counted_before = r.fs.busy_counters().snapshot();
    // The upper bound: the limit, one more attempt that waits `STORE_WAIT` for
    // a slot, and the steps of the clock. A write that the limit does not end
    // reaches it, and `drive` fails the test.
    let drive_limit = limit + STORE_WAIT * 2 + STEP * 2;
    let stop = AtomicBool::new(false);
    let failed = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed also when an assert below fails.
        let _end = FreeDisk(&r, &stop);
        // The hold ends only when this test ends it, so no upload ends: only
        // the stall limit ends the write. The times are on the manual clock.
        let ended_before = r.fs.content().progress();
        let failed = r.manual.drive(STEP, drive_limit, || {
            for i in 0..PIECES {
                let started = r.manual.now();
                if let WriteResult::Error(e) = request_write(&r.fs, fh, (i * MIB) as u64, &piece(i), 0) {
                    return Some((i, e, started, r.manual.now() - started));
                }
            }
            None
        });
        assert_eq!(r.fs.content().progress(), ended_before, "an upload ended while the disk was held");
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
        failed
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    let (i, e, at, took) = failed.expect("every write passed with a store that stays busy: the cap was not met");
    assert_eq!(e, libc::EIO, "write {i}: the errno at the limit");
    assert!(took >= limit, "write {i} gave up after {took:?} of the clock, before the limit {limit:?}");
    assert!(r.fs.store_busy_retries() >= 1, "the write did not try again before the limit");
    // The one write that ended with EIO at the limit counts one `busy_limit`
    // and no `request_deadline` (there is no request scope).
    let counted = r.fs.busy_counters().snapshot();
    assert_eq!(counted.busy_limit - counted_before.busy_limit, 1, "the exit at the limit counts one busy_limit");
    assert_eq!(counted.request_deadline, counted_before.request_deadline, "no request deadline passed");
    eprintln!("limit test: write {i} started at {at:?} and gave up after {took:?} of the clock (drive limit {drive_limit:?})");
}

/// Fill the open pack with small objects while the uploads of two packs wait:
/// the put that fills it finds no free slot and gives a busy error after
/// `STORE_WAIT` (its hand-back).
fn fill_to_the_cap(fs: &SliceFsFilesystem) {
    let _hand_back = HandBack::enter(Some(STORE_WAIT));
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
            // IN-04 of the Phase 70 review: the hand-back exit says how long
            // the put waited.
            assert!(e.to_string().contains("the chunk store waited 150 ms for a free upload slot of a pack"), "put {i}: {e}");
            return;
        }
        assert!(i < (PACK / 4096) as u64 + 8, "the store never met the cap");
    }
}

#[test]
fn a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again() {
    use slicefs_cli::flusher;
    let _dog = watchdog();
    let r = rig();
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
    let (st, stats) = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed also when an assert below fails.
        let _end = FreeDisk(&r, &stop);
        // The put that fills the pack and the step wait for a slot on the clock.
        let (st, stats) = r.manual.drive(STEP, LIMIT, || {
            // The step of the flusher has the short hand-back too.
            let _hand_back = HandBack::enter(Some(STORE_WAIT));
            fill_to_the_cap(&r.fs);
            // Any dirty byte is over this budget: the flusher takes the file.
            r.fs.test_set_dirty_budget(1);
            let st = flusher::flush_pass(&r.fs);
            (st, r.fs.test_flusher_stats())
        });
        // The disk finishes its writes; the cell leaves its back-off and the step publishes.
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
        (st, stats)
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    assert_eq!((st.errors, stats.errors), (0, 0), "a busy store counted as a failed step: {st:?}");
    assert_eq!((st.busy, stats.busy), (1, 1), "the busy step was not counted: {st:?}");
    // The back-off of the cell (100 ms after the busy step) is on the clock: a
    // pass after each move of 20 ms; the step publishes when the back-off ends.
    let used = r.manual.advance_until(Duration::from_millis(20), Duration::from_secs(1), || {
        flusher::flush_pass(&r.fs);
        r.fs.test_flusher_stats().published > 0
    });
    assert!(used > Duration::ZERO, "the step published before the clock moved: the back-off is not on the clock");
    assert_eq!(r.fs.test_flusher_stats().errors, 0);
    // The file is as written, with the patch.
    let mut want = base;
    want[8192..8192 + patch.len()].copy_from_slice(&patch);
    let _op = r.fs.gate_shared();
    match h::handle_read(&r.fs, ino, 0, MIB as u32) {
        DataResult::Ok(d) => assert!(d == want, "the file differs after the busy step"),
        DataResult::Error(e) => panic!("read: errno {e}"),
    }
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok));
}

/// A busy manifest-page put installs no ZERO digest (EVID-04 of Phase 67,
/// issue #830).
///
/// The seam: a flush of a streamed file ends the stream (`end_padded`: the data
/// chunk and the root node of the content), then puts the manifest page
/// (`prepare_manifest`), then installs the digest (`set_manifest_digest`).
/// Before #830 a failed page put gave `ObjectKey::ZERO` with no error: the
/// flush installed ZERO and gave Ok, a read after the release gave EIO, the
/// first commit failed once, and the next commit made ZERO durable.
///
/// Here both upload slots are held and the ordinary open pack is at its object
/// count (`fill_to_the_cap`), so a new node (class Ordinary) finds no slot. The
/// data chunk and the root node of the file are in the store before the disk is
/// held (a put of the same bytes), so `end_padded` meets only hits. Only the
/// manifest page of the flush is new, and its put is the busy one.
///
/// The contract: the busy page put is a busy outcome of the flush, as a busy
/// content put is. The flush waits and tries again (busy retries on the
/// clock); when the disk is free it installs a real digest and gives Ok. The
/// data then reads back intact before and after the release, and after a
/// commit, which succeeds (no stale put error is kept for it).
#[test]
fn a_busy_manifest_page_put_installs_no_zero_digest() {
    use slicefs_traits::key::ObjectKey;
    let _dog = watchdog();
    // The ordinary open pack is at its object count when `fill_to_the_cap`
    // ends: a pack with room for bytes would still take the small page (a put
    // that is busy leaves the open pack as it was).
    let r = rig_with(|t| t.pack_objects = 64);
    let (ino, fh) = create(&r.fs, "page", 0);
    // Fresh bytes, below the small object bound: one data chunk.
    let data = filler(7, 0)[..1000].to_vec();
    match request_write(&r.fs, fh, 0, &data, 0) {
        WriteResult::Ok(n) => assert_eq!(n as usize, data.len()),
        WriteResult::Error(e) => panic!("the write: errno {e}"),
    }
    // The data chunk and the root node of the content, with no manifest page.
    let content = slicefs_cli::content::put_all(r.fs.content(), &data).expect("the put of the content before the disk is held");
    let (flush, took, again_took) = with_slow_disk(&r, || {
        fill_to_the_cap(&r.fs);
        // The content of the file needs no new object: no wait for a slot.
        let before = r.manual.now();
        let again = slicefs_cli::content::put_all(r.fs.content(), &data).expect("the content of the file met a busy store: end_padded would be busy");
        assert_eq!(again, content, "the same bytes gave another content key");
        let again_took = r.manual.now() - before;
        let t0 = r.manual.now();
        let flush = h::handle_flush(&r.fs, ino, fh);
        (flush, r.manual.now() - t0, again_took)
    });
    let digest = r.fs.meta().manifest_digest(ino);
    let retries = r.fs.store_busy_retries();
    assert_eq!(again_took, Duration::ZERO, "the content put moved the clock: it was not a hit");
    assert!(took >= STORE_WAIT, "the seam did not reach the page put: the flush waited only {took:?} on the clock");
    assert!(retries > 0, "the busy page put was not a busy outcome of the flush: no busy retry (flush took {took:?})");
    assert!(matches!(flush, EmptyResult::Ok), "the flush failed after the store was free: {flush:?}");
    assert!(digest.is_some_and(|d| d != ObjectKey::ZERO), "a busy manifest-page put installed the digest {digest:?}");
    let read_back = |when: &str| {
        let _op = r.fs.gate_shared();
        match h::handle_read(&r.fs, ino, 0, 4096) {
            DataResult::Ok(d) => assert!(d == data, "the file differs {when}"),
            DataResult::Error(e) => panic!("read {when}: errno {e}"),
        }
    };
    read_back("after the flush");
    {
        let _op = r.fs.gate_shared();
        assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok));
    }
    read_back("after the release");
    r.fs.meta().commit().expect("the commit after the busy page put");
    assert_eq!(r.fs.meta().manifest_digest(ino), digest, "the commit changed the manifest digest");
    read_back("after the commit");
}

/// STALL-03, criterion 4: a commit on a busy store gives an error, and the
/// thread that ran the commit still sees the busy mark, which `chunk_store`
/// sets where the store wait ends. The commit runs on the test thread here.
///
/// The test does not fix the `MetaError` variant. In this rig the tree-apply
/// puts of `finish_inner` (`metadata/src/store.rs` about line 1278) fail first
/// and give `MetaError::Io`. The `Corrupted(String)` path (the root-record and
/// commit-object puts, and the sync steps) is covered by the chunk-store test
/// `a_store_wait_timeout_sets_the_busy_mark_for_any_error_type`. The full
/// retry of a commit on a busy store is Phase 71.
#[test]
fn a_commit_that_meets_a_busy_store_keeps_the_busy_mark() {
    let _dog = watchdog();
    // The ordinary open pack is at its object count when `fill_to_the_cap`
    // ends: a new small node finds no slot.
    let r = rig_with(|t| t.pack_objects = 64);
    // A new entry, made before the disk is held: the commit must put new nodes.
    let (_ino, _fh) = create(&r.fs, "dirty", 0);
    let (res, busy, busy_after_take, took) = with_slow_disk(&r, || {
        fill_to_the_cap(&r.fs);
        // The last put of the fill set the mark on this thread. Without this
        // clear the test would pass with no mark from the commit.
        chunk_store::clear_store_busy();
        let t0 = r.manual.now();
        let res = r.fs.meta().commit();
        (res, chunk_store::take_store_busy(), chunk_store::take_store_busy(), r.manual.now() - t0)
    });
    assert!(res.is_err(), "the commit on a busy store gave {res:?}");
    assert!(busy, "the commit thread lost the busy mark: {res:?}");
    assert!(!busy_after_take, "take did not clear the mark");
    assert!(took >= STORE_WAIT, "the commit did not wait for a slot: it took {took:?} on the clock ({res:?})");
}

/// The stall limit of the tests of `MetaError::Busy` (Phase 71, owner
/// answer Q1).
const STALL: Duration = Duration::from_secs(10);

/// Run `body` on the test thread in `drive`, with no hand-back, while both
/// upload slots wait in the held disk (`slow_disk`: the uploads of its two
/// helpers are parked in the held backend write). The open pack is not
/// filled to its cap, so the puts of `body` go into it and pass. Returns the
/// result of `body`, the clock time that it took and how much
/// `busy.slot_wait` grew during it. The disk stays held until `body` has
/// returned: no upload ends during `body`.
fn on_a_stalled_store<R>(r: &Rig, body: impl FnOnce() -> R) -> (R, Duration, u64) {
    stalled(r, false, body)
}

/// [`on_a_stalled_store`], with the ordinary open pack also at its object
/// cap (`fill_to_the_cap`, before `body`; the rig needs a small
/// `pack_objects`): each put of a new ordinary object in `body` finds no
/// free slot and waits in the slot wait of the put until the stall limit.
fn on_a_full_stalled_store<R>(r: &Rig, body: impl FnOnce() -> R) -> (R, Duration, u64) {
    stalled(r, true, body)
}

fn stalled<R>(r: &Rig, fill: bool, body: impl FnOnce() -> R) -> (R, Duration, u64) {
    let stop = AtomicBool::new(false);
    let got = thread::scope(|s| {
        let _helpers = slow_disk(r, s, &stop);
        // The helpers stop and the disk is freed also when an assert fails.
        let _end = FreeDisk(r, &stop);
        if fill {
            // Its last put gives up at its hand-back (one slot wait) and
            // sets the busy mark of this thread.
            r.manual.drive(STEP, LIMIT, || fill_to_the_cap(&r.fs));
            chunk_store::clear_store_busy();
        }
        let waits = r.fs.busy_counters().snapshot().slot_wait;
        let t0 = r.manual.now();
        r.manual.drive(STEP, LIMIT, || {
            let got = body();
            (got, r.manual.now() - t0, r.fs.busy_counters().snapshot().slot_wait - waits)
        })
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    got
}

/// Check that `res` is `MetaError::Busy` of a stall exit at `STALL`, with
/// a source that `is_store_busy` knows and the text of owner answer Q1.
fn assert_stall_busy<T: std::fmt::Debug>(res: &Result<T, slicefs_traits::metadata::MetaError>, what: &str) {
    if let Err(problem) = stall_busy(res, what) {
        panic!("{problem}");
    }
}

/// [`assert_stall_busy`] that gives the problem as text.
fn stall_busy<T: std::fmt::Debug>(res: &Result<T, slicefs_traits::metadata::MetaError>, what: &str) -> Result<(), String> {
    use slicefs_traits::metadata::MetaError;
    use std::error::Error as _;
    let Err(e @ MetaError::Busy { stall, .. }) = res else {
        return Err(format!("{what} on a stalled store gave {res:?}: it must give MetaError::Busy"));
    };
    if *stall != Some(STALL) {
        return Err(format!("{what}: the stall limit of the busy error is {stall:?}, not {STALL:?}: {e}"));
    }
    let Some(source) = e.source() else {
        return Err(format!("{what}: the busy error has no source: {e:?}"));
    };
    if !chunk_store::is_store_busy(source) {
        return Err(format!("{what}: the source is not the busy error of the store: {source:?}"));
    }
    let text = e.to_string();
    if !(text.contains("made no progress for 10 s") && text.contains("try")) {
        return Err(format!("{what}: the text: {text}"));
    }
    Ok(())
}

/// Owner answer Q1 of Phase 71: a commit whose store sync (`cs.sync()`)
/// meets a stalled store gives `MetaError::Busy` with the stall limit, not
/// `Corrupted("commit: object sync failed: ..")`.
///
/// The rig: both upload slots wait in the held disk (`slow_disk`), and the
/// open pack is under its object cap. The puts of the commit go into the
/// open pack and pass. Nodes and file content share one chunk store, so the
/// store sync is the first flush of the commit: it finds no free slot and
/// waits in `flush_wait_slot` (Plan 71-03). No upload ends, so the wait ends
/// busy at the stall limit and counts one `busy.slot_wait`. The head does
/// not move.
#[test]
fn a_commit_whose_store_sync_meets_a_stalled_store_gives_meta_error_busy() {
    let _dog = watchdog();
    let r = rig_with(|t| t.slot_stall = STALL);
    // A new entry, made before the disk is held: the commit must put nodes.
    create(&r.fs, "dirty", 0);
    let head = r.fs.meta().head_commit();
    let (res, took, waits) = on_a_stalled_store(&r, || r.fs.meta().commit());
    eprintln!("store sync: took={took:?} slot_waits={waits} res={res:?}");
    assert_stall_busy(&res, "the commit");
    let Err(e) = &res else { unreachable!() };
    assert!(!e.to_string().contains("object sync failed"), "{e}");
    assert_eq!(waits, 1, "the commit did not end in one stall wait of the store sync ({took:?})");
    assert!(took >= STALL, "the commit did not wait the stall limit: {took:?}");
    assert_eq!(r.fs.meta().head_commit(), head, "the head moved after a busy commit");
}

/// The tuning of the stalled-store tests of `MetaError::Busy`: the stall
/// limit `STALL`, and a small object cap of a pack (`fill_to_the_cap`).
fn stall_tuning(t: &mut storage_engine::Tuning) {
    t.slot_stall = STALL;
    t.pack_objects = 64;
}

/// Owner answer Q1 of Phase 71: a commit whose node write (the root record
/// and the commit object, `NodeWriter`, checked by `w.result()`) meets a
/// stalled store gives `MetaError::Busy`, not
/// `Corrupted("commit: node write failed: ..")`.
///
/// The rig: all file times are frozen at one time. A commit stores the
/// state with the entry "dirty". Then "gone" is made and removed again, so
/// the map trees are the trees of that commit (their puts are hits that need
/// no slot), and only the root record is new (its next inode number moved).
/// Both upload slots wait in the held disk and the ordinary open pack is at
/// its object cap, so the put of the root record waits in the slot wait of
/// the put until the stall limit. The `NodeWriter` keeps the error and the
/// commit checks it before any install: the head does not move.
#[test]
fn a_commit_whose_node_write_meets_a_stalled_store_gives_meta_error_busy() {
    let _dog = watchdog();
    let r = rig_with(stall_tuning);
    let _time = slicefs_cli::oplog::Clock::freeze_at((1_700_000_000, 0));
    create(&r.fs, "dirty", 0);
    r.fs.meta().commit().expect("the commit with the disk free");
    let (ino, fh) = create(&r.fs, "gone", 0);
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok));
    assert!(matches!(h::handle_unlink(&r.fs, 1, "gone"), EmptyResult::Ok));
    let head = r.fs.meta().head_commit();
    let (res, took, waits) = on_a_full_stalled_store(&r, || r.fs.meta().commit());
    eprintln!("node write: took={took:?} slot_waits={waits} res={res:?}");
    assert_stall_busy(&res, "the commit");
    assert!(waits >= 1 && took >= STALL, "the commit did not wait the stall limit in a slot wait ({waits} waits in {took:?})");
    assert_eq!(r.fs.meta().head_commit(), head, "the head moved after a busy node write");
    r.fs.meta().commit().expect("the commit after the store is free");
    assert_ne!(r.fs.meta().head_commit(), head, "the next commit moved the head");
}

/// A way to keep a busy put error for the next commit of the rig.
type KeepBusy = fn(&Rig, &Mutex<StoreIo>);

/// Owner answer Q1 of Phase 71: the put errors that a commit gets back at
/// its object sync give `MetaError::Busy` when they are busy, not
/// `Corrupted("commit: object sync failed: ..")`. Three ways to keep one,
/// each made by a real stall of the store (a put with no hand-back in the
/// slot wait of the put, `on_a_full_stalled_store`), and each given back by
/// the next commit after the store is free:
///
/// - a hot-path put of the metadata store (`kept`, then `begin_put_sync`);
/// - a flush of a map tree on the hot path (`flush_trees`, then
///   `begin_put_sync`);
/// - a put error kept in the node store (`StoreIo::test_keep_put_error`,
///   then `begin_commit_sync`).
///
/// A commit after the busy one succeeds: the kept error is gone.
#[test]
fn an_object_sync_that_is_busy_gives_meta_error_busy() {
    let _dog = watchdog();
    let cases: [(&str, KeepBusy); 3] = [
        ("a hot-path put", |r, _| {
            // A page of 200 keys (above `small_object_max`): an ordinary
            // object, so it meets the full ordinary open pack.
            let keys: Vec<slicefs_traits::key::ObjectKey> = (1..=200u8).map(|i| slicefs_traits::key::ObjectKey([i; slicefs_traits::key::KEY_BYTES])).collect();
            let (_, took, waits) = on_a_full_stalled_store(r, || r.fs.meta().test_prepare_raw_manifest(&keys));
            assert!(waits >= 1 && took >= STALL, "the put did not wait the stall limit ({waits} waits in {took:?})");
        }),
        ("a hot-path flush of a tree", |r, _| {
            // Each change flushes its tree on the hot path. The first change
            // flushes every dirty tree while the store is free; on the
            // stalled store only the xattr tree is dirty, so one flush puts.
            r.fs.meta().test_set_tree_flush(1);
            let ino = r.fs.meta().lookup(1, "dirty").expect("the entry");
            r.fs.meta().set_xattr(ino, "user.a", b"free").expect("an xattr on a free store");
            let (set, took, waits) = on_a_full_stalled_store(r, || r.fs.meta().set_xattr(ino, "user.b", b"stalled"));
            set.expect("a change whose tree flush fails keeps the error for the commit");
            assert!(waits >= 1 && took >= STALL, "the flush did not wait the stall limit ({waits} waits in {took:?})");
        }),
        ("a put error kept in the node store", |r, io| {
            let (put, took, _) = on_a_full_stalled_store(r, || r.cs.put(&filler(9, 0)[..8192]));
            let e = put.expect_err("a put of a new object on a stalled store");
            assert!(chunk_store::is_store_busy(&e) && took >= STALL, "{e} after {took:?}");
            io.lock().unwrap().test_keep_put_error(std::io::Error::other(e));
        }),
    ];
    // Each case runs; the test fails at the end with every problem.
    let mut problems = Vec::new();
    for (what, keep) in cases {
        let (r, io) = rig_and_node_store(stall_tuning, None);
        create(&r.fs, "dirty", 0);
        keep(&r, &io);
        let head = r.fs.meta().head_commit();
        let res = r.manual.drive(STEP, LIMIT, || r.fs.meta().commit());
        eprintln!("{what}: res={res:?}");
        problems.extend(stall_busy(&res, what).err());
        assert_eq!(r.fs.meta().head_commit(), head, "{what}: the head moved after a busy object sync");
        if let Err(e) = r.manual.drive(STEP, LIMIT, || r.fs.meta().commit()) {
            problems.push(format!("{what}: the next commit: {e}"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Owner answer Q1 of Phase 71: the cut of a commit (`commit_cut_begin`)
/// flushes each open file under the exclusive gate. A flush that meets a
/// stalled store gives `MetaError::Busy`, not
/// `Corrupted("cut: flush of open file ..")`. The errno of the flush says
/// nothing about busy; the busy mark of the flush itself does (the cut
/// clears the mark before the flush and takes it after the error).
///
/// The rig: a file with written bytes is open. Both upload slots wait in
/// the held disk and the ordinary open pack is at its object cap, so a put
/// of the flush waits in the slot wait of the put until the stall limit.
///
/// Then the other case (research pitfall P6): a stale busy mark on the
/// thread before the cut, and a flush that fails for another reason (the
/// disk fails each pack write, and the put of the flush seals a pack and
/// uploads it). The cut gives `Corrupted`, not `Busy`.
#[test]
fn a_cut_whose_flush_of_an_open_file_is_busy_gives_meta_error_busy() {
    use slicefs_traits::metadata::MetaError;
    let _dog = watchdog();
    let r = rig_with(stall_tuning);
    let (_ino, fh) = create(&r.fs, "open.bin", 0);
    let data = filler(12, 0);
    assert!(matches!(request_write(&r.fs, fh, 0, &data, 0), WriteResult::Ok(_)));
    let (got, took, waits) = on_a_full_stalled_store(&r, || {
        chunk_store::clear_store_busy();
        let res = r.fs.commit_cut_begin().map(drop);
        (res, chunk_store::take_store_busy())
    });
    let (res, marked) = got;
    eprintln!("cut: took={took:?} slot_waits={waits} res={res:?}");
    assert!(matches!(res, Err(MetaError::Busy { .. })), "the cut on a stalled store gave {res:?}: it must give MetaError::Busy");
    assert!(marked, "a busy cut cleared the busy mark: a retry loop (retry_busy) tells busy by the mark");
    assert!(waits >= 1 && took >= STALL, "the flush of the cut did not wait the stall limit ({waits} waits in {took:?})");

    // P6: a stale mark does not make a real error busy.
    let r = rig_with(stall_tuning);
    let (_ino, fh) = create(&r.fs, "open.bin", 0);
    assert!(matches!(request_write(&r.fs, fh, 0, &data, 0), WriteResult::Ok(_)));
    // The open pack is empty after the sync; then it holds `pack_objects`
    // objects, so the next new ordinary object seals it (a free slot: the
    // put uploads it on this thread) and the write of the pack fails.
    r.manual.drive(STEP, LIMIT, || r.cs.sync()).expect("the sync on a free disk");
    for n in 0..64 {
        r.cs.put(&filler(13, n)[..4096]).expect("a put under the object cap");
    }
    r.mem.fail_writes(true);
    chunk_store::mark_store_busy();
    let (res, marked) = r.manual.drive(STEP, LIMIT, || (r.fs.commit_cut_begin().map(drop), chunk_store::take_store_busy()));
    r.mem.fail_writes(false);
    assert!(!marked, "a failed flush that is not busy left the busy mark set ({res:?})");
    assert!(r.mem.fired(Switch::FailWrites) > 0, "no pack write failed: the flush did not upload ({res:?})");
    assert!(
        matches!(&res, Err(MetaError::Corrupted(t)) if t.starts_with("cut: flush of open file")),
        "a failed flush after a stale busy mark gave {res:?}: it must stay Corrupted"
    );
}

/// Holds the pack writes of `mem`, and parks two full packs of `cs` in
/// their uploads (the shape of `slow_disk`, for a store with no file
/// system). Returns when both uploads wait in the held disk. The helpers
/// end after `stop` is set and the disk lets them go; the returned channel
/// disconnects when both have ended.
fn hold_both_slots<'s>(cs: &'s ChunkStore, mem: &'s MemShared, s: &'s thread::Scope<'s, '_>, stop: &'s AtomicBool) -> mpsc::Receiver<()> {
    mem.hold_writes(true);
    let (alive, ended) = mpsc::channel::<()>();
    for h in 0..2u64 {
        let alive = alive.clone();
        s.spawn(move || {
            let _alive = alive;
            let _hand_back = HandBack::enter(Some(STORE_WAIT));
            let mut n = 0;
            while !stop.load(Ordering::SeqCst) {
                let _ = cs.put(&filler(h + 20, n));
                n += 1;
            }
        });
    }
    let t = Instant::now();
    while mem.held_writes() < 2 {
        assert!(t.elapsed() < HELD_WAIT, "the two uploads of the second store did not reach the held disk");
        // real time: event poll: the held-writes count of the test backend (no event)
        thread::sleep(Duration::from_millis(2));
    }
    ended
}

/// Owner answer Q1 of Phase 71: a commit whose content sync
/// (`pre_root_sync`) is busy gives `MetaError::Busy`, not
/// `Corrupted("commit: content sync failed: ..")`.
///
/// The rig: the node store of the commit is free, so its store sync passes.
/// The content sync is the sync of a second chunk store on the same manual
/// clock, with the stall limit `STALL` and its own in-memory disk. Both
/// upload slots of the second store wait in its held disk, and one small
/// object is in its open pack (under the object cap). So its sync waits in
/// `flush_wait_slot` and ends busy at the stall limit; it never uploads into
/// the held disk on the commit thread.
#[test]
fn a_commit_whose_content_sync_is_busy_gives_meta_error_busy() {
    let _dog = watchdog();
    let r = rig_with(|t| t.slot_stall = STALL);
    let mem2 = Arc::new(MemShared::new());
    mem2.hold_with_no_cap(true);
    let scratch2 = tempfile::tempdir().unwrap();
    let mut store2 = storage_engine::Store::new(mem2.clone(), mem2.clone(), scratch2.path().to_path_buf());
    store2.t.pack_bytes = PACK;
    store2.t.slot_stall = STALL;
    store2.clock = r.manual.clone() as Arc<dyn Clock>;
    let cs2 = Arc::new(ChunkStore::new(store2, chunk_store::Options::default()).unwrap());
    create(&r.fs, "dirty", 0);
    let head = r.fs.meta().head_commit();
    let stop = AtomicBool::new(false);
    let (res, took) = thread::scope(|s| {
        let _helpers = hold_both_slots(&cs2, &mem2, s, &stop);
        // The helpers stop and the second disk is freed also when an assert fails.
        struct Free<'a>(&'a MemShared, &'a AtomicBool);
        impl Drop for Free<'_> {
            fn drop(&mut self) {
                self.1.store(true, Ordering::SeqCst);
                self.0.hold_writes(false);
            }
        }
        let _free = Free(&mem2, &stop);
        cs2.put(b"one small object in the open pack").expect("a put under the object cap");
        let sync2 = Arc::clone(&cs2);
        r.fs.meta().set_pre_root_sync(Arc::new(move || sync2.sync().map_err(std::io::Error::other)));
        let t0 = r.manual.now();
        r.manual.drive(STEP, LIMIT, || (r.fs.meta().commit(), r.manual.now() - t0))
    });
    eprintln!("content sync: took={took:?} res={res:?}");
    assert_stall_busy(&res, "the commit");
    assert!(took >= STALL, "the content sync did not wait the stall limit: {took:?}");
    assert_eq!(r.fs.meta().head_commit(), head, "the head moved after a busy content sync");
    r.fs.meta().set_pre_root_sync(Arc::new(|| Ok(())));
}

/// Owner answer Q1 of Phase 71: an xattr value that is too big for its
/// leaf entry is put like file content (`xattr::spill`). On a stalled store
/// that put gives `MetaError::Busy` with the stall limit, not a
/// `MetaError::Io` that holds only the text of the store error.
#[test]
fn an_xattr_put_on_a_busy_store_keeps_the_busy_type() {
    let _dog = watchdog();
    let r = rig_with(stall_tuning);
    let (ino, _fh) = create(&r.fs, "x", 0);
    let big = filler(11, 0)[..16 * 1024].to_vec();
    let (res, took, waits) = on_a_full_stalled_store(&r, || r.fs.meta().set_xattr(ino, "user.big", &big));
    eprintln!("xattr spill: took={took:?} slot_waits={waits} res={res:?}");
    assert_stall_busy(&res, "the xattr put");
}

/// One round of real uploads on the clock (for a script thread that is a
/// tracked loop of the clock): first it waits until a busy attempt of the
/// retry has ended (the count of busy retries moved), so the retry now
/// sleeps its pause, and the clock does not move in the round. Then the held
/// uploads end (the store makes progress), the hold comes back, the helpers
/// fill both upload slots again, and the open pack is filled to the cap. So
/// the retry cannot take a slot that the round frees, and the store is busy
/// for it again.
fn upload_round(r: &Rig) {
    let seen = r.fs.store_busy_retries();
    let start = r.manual.now();
    while r.fs.store_busy_retries() == seen {
        assert!(r.manual.now() - start < LIMIT, "no busy attempt of the retry before the upload round");
        r.manual.sleep(Duration::from_millis(10));
    }
    let before = r.fs.content().progress();
    r.mem.hold_writes(false);
    let t = Instant::now();
    while r.fs.content().progress() == before {
        assert!(t.elapsed() < HELD_WAIT, "no held upload ended");
        // real time: event poll: the progress count of the store (no event)
        thread::sleep(Duration::from_millis(1));
    }
    r.mem.hold_writes(true);
    let t = Instant::now();
    while r.mem.held_writes() < 2 {
        assert!(t.elapsed() < HELD_WAIT, "the helpers did not fill both upload slots again");
        // real time: event poll: the held-writes count of the test backend (no event)
        thread::sleep(Duration::from_millis(2));
    }
    fill_to_the_cap(&r.fs);
}

/// WAIT-03: a commit (the caller that Phase 71 moves to `retry_busy`) on a
/// busy store waits in `retry_busy` while real uploads end. The disk holds
/// the uploads of both slots and the open pack is full. At 50 s real uploads
/// end (progress) and the slots fill again; at 80 s the disk is free. The
/// commit gives `Done(Ok)`: it does not give up at 60 s, the stall limit
/// from its start. Then, with the disk held and no upload end, a commit
/// gives the typed give-up `Stalled` at the stall limit and counts one
/// `busy_limit`. No code is changed for this test: a commit has the shape
/// that `retry_busy` takes (`failed` = `Result::is_err`).
#[test]
fn a_commit_on_a_busy_store_waits_in_retry_busy_while_uploads_end() {
    let _dog = watchdog();
    // The ordinary open pack is at its object count when `fill_to_the_cap`
    // ends: a new small node finds no slot.
    let r = rig_with(|t| t.pack_objects = 64);
    let stall = r.fs.stall_limit();
    let (round_at, free_at) = (Duration::from_secs(50), Duration::from_secs(80));
    assert!(free_at > stall && free_at - round_at < stall, "the times of the test");
    // A new entry, made before the disk is held: the commit must put new nodes.
    create(&r.fs, "dirty", 0);
    let retries_before = r.fs.store_busy_retries();
    let stop = AtomicBool::new(false);
    // Set by the disk script after its last event, while it is still tracked.
    let done = AtomicBool::new(false);
    let (got, at) = thread::scope(|s| {
        let helpers = slow_disk(&r, s, &stop);
        let _end = FreeDisk(&r, &stop);
        let start = r.manual.now();
        let (tracked, is_tracked) = mpsc::channel();
        let (stop, r, done) = (&stop, &r, &done);
        let script = s.spawn(move || {
            let _track = r.manual.track("the disk script of the commit test");
            tracked.send(()).unwrap();
            r.manual.sleep(start + round_at - r.manual.now());
            upload_round(r);
            r.manual.sleep(start + free_at - r.manual.now());
            stop.store(true, Ordering::SeqCst);
            r.mem.hold_writes(false);
            // An event: the channel disconnects when both helpers have ended.
            for () in helpers.iter() {}
            // Still a tracked loop: the clock cannot move before this store.
            done.store(true, Ordering::SeqCst);
        });
        is_tracked.recv().expect("the script ended before it was tracked");
        // The fill waits one slot wait on the clock: it runs in `drive` too.
        let got = r.manual.drive(STEP, 2 * free_at, || {
            let _hand_back = HandBack::enter(Some(STORE_WAIT));
            fill_to_the_cap(&r.fs);
            retry_busy(&r.fs, "commit", || r.fs.meta().commit(), Result::is_err)
        });
        let at = r.manual.now() - start;
        // Not `is_finished` alone: after its track ends, the script still
        // exits in real time, which the clock does not see.
        r.manual.advance_until(STEP, LIMIT, || done.load(Ordering::SeqCst) || script.is_finished());
        let t = Instant::now();
        while !script.is_finished() {
            assert!(t.elapsed() < HELD_WAIT, "the disk script did not end");
            // real time: event poll: the exit of the script thread (no event)
            thread::sleep(Duration::from_millis(1));
        }
        script.join().expect("the disk script");
        (got, at)
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    assert!(r.fs.store_busy_retries() - retries_before >= 2, "the commit did not meet a busy store: the test did not run the case");
    assert!(matches!(got, Retried::Done(Ok(_))), "the commit gave {got:?} at {at:?}: it must wait while uploads end");
    assert!(at >= free_at, "the commit ended at {at:?}, before the disk was free at {free_at:?}");

    // The disk held, no upload end: the typed give-up at the stall limit.
    create(&r.fs, "dirty again", 0);
    let counted_before = r.fs.busy_counters().snapshot();
    let stop = AtomicBool::new(false);
    let got = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        let _end = FreeDisk(&r, &stop);
        let ended_before = r.fs.content().progress();
        let got = r.manual.drive(STEP, 2 * stall, || {
            let _hand_back = HandBack::enter(Some(STORE_WAIT));
            fill_to_the_cap(&r.fs);
            retry_busy(&r.fs, "commit", || r.fs.meta().commit(), Result::is_err)
        });
        assert_eq!(r.fs.content().progress(), ended_before, "an upload ended while the disk was held");
        got
    });
    let Retried::GaveUp { last, why, waited } = got else { panic!("the commit on a disk that stays held gave {got:?}") };
    assert_eq!(why, GiveUp::Stalled);
    assert!(last.is_err(), "the last result is the busy error: {last:?}");
    assert!(waited >= stall, "the commit gave up after {waited:?}, before the stall limit {stall:?}");
    let counted = r.fs.busy_counters().snapshot();
    assert_eq!(counted.busy_limit - counted_before.busy_limit, 1, "the give-up counts one busy_limit");
    assert_eq!(counted.request_deadline, counted_before.request_deadline, "no request deadline passed");
    r.fs.meta().commit().expect("the commit after the disk is free");
}

/// A symlink create whose manifest-page put meets a busy store gives an I/O
/// error and leaves no entry (#830, review of #831). The page is put before
/// the entry is made, so a failed put has no side effect. When the store is
/// free, the same symlink is made and reads back.
///
/// The target bytes are in the store before the disk is held (a put of the
/// same bytes), so only the manifest page of the symlink is new, and its put
/// is the busy one (as in `a_busy_manifest_page_put_installs_no_zero_digest`).
/// A symlink has no busy retry: it fails with EIO, as a busy put of its
/// target did before.
#[test]
fn a_busy_manifest_page_put_of_a_symlink_leaves_no_entry() {
    let _dog = watchdog();
    let r = rig_with(|t| t.pack_objects = 64);
    let target = "a/target/of/the/symlink";
    slicefs_cli::content::put_all(r.fs.content(), target.as_bytes()).expect("the put of the target before the disk is held");
    let (made, took) = with_slow_disk(&r, || {
        fill_to_the_cap(&r.fs);
        let t0 = r.manual.now();
        let _op = r.fs.gate_shared();
        let made = h::handle_symlink(&r.fs, 1, "l", target, 501, 20);
        (made, r.manual.now() - t0)
    });
    assert!(took >= STORE_WAIT, "the seam did not reach the page put: the symlink waited only {took:?} on the clock");
    assert!(matches!(made, EntryResult::Error(libc::EIO)), "a busy page put did not fail the symlink with EIO: {made:?}");
    let _op = r.fs.gate_shared();
    assert!(matches!(h::handle_lookup(&r.fs, 1, "l"), EntryResult::Error(libc::ENOENT)), "the failed symlink left an entry");
    // The store is free: the same symlink is made (no EEXIST) and reads back.
    let ino = match h::handle_symlink(&r.fs, 1, "l", target, 501, 20) {
        EntryResult::Ok(ino, _) => ino,
        EntryResult::Error(e) => panic!("the symlink after the store was free: errno {e}"),
    };
    match h::handle_readlink(&r.fs, ino) {
        DataResult::Ok(d) => assert_eq!(d, target.as_bytes()),
        DataResult::Error(e) => panic!("readlink: errno {e}"),
    }
}

// ── The park: a busy write does not keep its thread (Phase 44, CORR-04) ─────

/// One write request as the FUSE job does it with the park: the first attempt
/// on this thread; if the store is busy, the request is parked and this
/// returns. `done` gets the tag and the result, on this thread or on the retry
/// thread. Each attempt asks for its own budget admission and takes the gate
/// for its own span, as the callback does.
fn park_write(
    fs: &Arc<SliceFsFilesystem>,
    park: &RetryPark,
    tag: usize,
    fh: u64,
    offset: u64,
    data: Vec<u8>,
    done: mpsc::Sender<(usize, WriteResult)>,
) {
    let attempt = move |fs: &SliceFsFilesystem, data: &[u8]| {
        let admit = fs.throttle_write();
        let _op = fs.gate_shared();
        h::handle_write_admitted(fs, fh, offset, data, 0, admit)
    };
    retry_or_park(
        fs,
        park,
        "write",
        1,
        data.len(),
        || attempt(fs, &data),
        || {
            let fs = Arc::clone(fs);
            let data = data.clone();
            Box::new(move || attempt(&fs, &data))
        },
        move |r| done.send((tag, r)).unwrap(),
    );
}

/// Write pieces from `first` on until one write is parked (no reply yet).
/// Returns the index of the parked piece.
fn write_until_parked(
    r: &Rig,
    park: &RetryPark,
    fh: u64,
    first: usize,
    tx: &mpsc::Sender<(usize, WriteResult)>,
    rx: &mpsc::Receiver<(usize, WriteResult)>,
) -> usize {
    for i in first..PIECES {
        park_write(&r.fs, park, i, fh, (i * MIB) as u64, piece(i), tx.clone());
        match rx.try_recv() {
            Ok((tag, WriteResult::Ok(n))) => assert_eq!((tag, n as usize), (i, MIB), "write {i}"),
            Ok((_, WriteResult::Error(e))) => panic!("write {i} failed with errno {e}"),
            Err(mpsc::TryRecvError::Empty) => return i,
            Err(mpsc::TryRecvError::Disconnected) => panic!("the done channel is closed"),
        }
    }
    panic!("no write of {PIECES} MiB met a busy store: the test did not run the case");
}

/// The next `n` results of parked writes, in the order they come. The retry
/// thread of the park waits on the clock between its attempts: the clock
/// moves until all `n` have come (at most `LIMIT` of the clock).
fn next_results(r: &Rig, rx: &mpsc::Receiver<(usize, WriteResult)>, n: usize) -> Vec<(usize, WriteResult)> {
    let mut got = Vec::new();
    r.manual.advance_until(STEP, LIMIT, || {
        loop {
            match rx.try_recv() {
                Ok(x) => got.push(x),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => panic!("the done channel is closed"),
            }
        }
        got.len() >= n
    });
    got
}

/// With the disk held, a write whose first attempt meets a busy store returns
/// at once (it is parked). The same thread then answers `getattr` while the
/// write waits; this is the case of a mount with one worker, where the thread
/// is the reader. When the disk is free, the write completes with the right
/// content.
#[test]
fn a_parked_write_lets_other_requests_run() {
    let _dog = watchdog();
    let r = rig();
    // The park on the clock of the mount, as `mount::start` starts it.
    let park = RetryPark::start(Arc::new(Progress::default()), r.fs.clock(), r.fs.busy_counters()).unwrap().with_slot_yield(Some(STORE_WAIT));
    let (ino, fh) = create(&r.fs, "parked", 0);
    let (tx, rx) = mpsc::channel();
    let stop = AtomicBool::new(false);
    let parked = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed also when an assert below fails.
        let _end = FreeDisk(&r, &stop);
        // The first attempt waits for a slot on the clock.
        let parked = r.manual.drive(STEP, LIMIT, || write_until_parked(&r, &park, fh, 0, &tx, &rx));
        // The write has not replied. This thread is free: getattr is answered.
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)), "the parked write replied while the disk is held");
        {
            let _op = r.fs.gate_shared();
            assert!(matches!(h::handle_getattr(&r.fs, ino), h::AttrResult::Ok(_)), "getattr while a write is parked");
        }
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)), "the parked write is still parked");
        // The disk finishes its writes.
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
        parked
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    // The park tries the write again after its pause on the clock.
    let first = next_results(&r, &rx, 1);
    match &first[..] {
        [(tag, WriteResult::Ok(n))] => assert_eq!((*tag, *n as usize), (parked, MIB)),
        [(tag, WriteResult::Error(e))] => panic!("the parked write {tag} failed with errno {e}"),
        _ => unreachable!(),
    }
    assert!(r.fs.store_busy_retries() >= 1, "the write did not meet a busy store");
    // The rest of the file, then the whole content.
    r.manual.drive(STEP, LIMIT, || {
        for i in parked + 1..PIECES {
            park_write(&r.fs, &park, i, fh, (i * MIB) as u64, piece(i), tx.clone());
        }
    });
    for (i, got) in (parked + 1..PIECES).zip(next_results(&r, &rx, PIECES - parked - 1)) {
        match got {
            (tag, WriteResult::Ok(n)) => assert_eq!((tag, n as usize), (i, MIB)),
            (tag, WriteResult::Error(e)) => panic!("write {tag} failed with errno {e}"),
        }
    }
    check_content(&r.fs, ino, PIECES);
    park.close_and_drain(WAIT).expect("the park drains");
    let _op = r.fs.gate_shared();
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok));
}

/// A write to a file that has a parked write waits behind it: with the same
/// range written twice, the file has the bytes of the second write.
#[test]
fn two_parked_writes_to_one_file_keep_their_order() {
    let _dog = watchdog();
    let r = rig();
    // The park on the clock of the mount, as `mount::start` starts it.
    let park = RetryPark::start(Arc::new(Progress::default()), r.fs.clock(), r.fs.busy_counters()).unwrap().with_slot_yield(Some(STORE_WAIT));
    let (ino, fh) = create(&r.fs, "ordered", 0);
    let (tx, rx) = mpsc::channel();
    let stop = AtomicBool::new(false);
    let parked = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed also when an assert below fails.
        let _end = FreeDisk(&r, &stop);
        // The first attempt waits for a slot on the clock.
        let parked = r.manual.drive(STEP, LIMIT, || write_until_parked(&r, &park, fh, 0, &tx, &rx));
        // The second write has the same range and other bytes. It queues
        // behind the first one: no reply, and its first attempt is not made
        // here.
        let retries = r.fs.store_busy_retries();
        park_write(&r.fs, &park, 1000, fh, (parked * MIB) as u64, piece(1000 + parked), tx.clone());
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)), "the second write replied before the first");
        assert_eq!(park.len(), 2, "both writes are in the park");
        assert_eq!(r.fs.store_busy_retries(), retries, "the second write made an attempt on this thread");
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
        parked
    });
    // Both complete, the first one first (the park tries again on the clock).
    let mut tags = Vec::new();
    for got in next_results(&r, &rx, 2) {
        match got {
            (tag, WriteResult::Ok(n)) => {
                assert_eq!(n as usize, MIB);
                tags.push(tag);
            }
            (tag, WriteResult::Error(e)) => panic!("write {tag} failed with errno {e}"),
        }
    }
    assert_eq!(tags, vec![parked, 1000], "the writes completed out of order");
    // The pieces before the parked one are as written; its range has the second write.
    for i in 0..=parked {
        let want = if i == parked { piece(1000 + parked) } else { piece(i) };
        let _op = r.fs.gate_shared();
        match h::handle_read(&r.fs, ino, (i * MIB) as u64, MIB as u32) {
            DataResult::Ok(d) => assert!(d == want, "MiB {i} differs"),
            DataResult::Error(e) => panic!("read MiB {i}: errno {e}"),
        }
    }
    park.close_and_drain(WAIT).expect("the park drains");
    let _op = r.fs.gate_shared();
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok));
}

/// The park on the clock of the mount (Phase 45, VT-01; Phase 69): a parked
/// write gives up with EIO when the manual clock passes the stall limit with
/// no store progress, with no real wait for the limit. The disk stays held,
/// so no pack upload ends (no progress) and only the limit ends the write.
/// The engine store is on the same clock: a put waits for an upload slot for
/// `STORE_WAIT` of the clock, also in the first attempt on this thread. So the
/// clock must move while that attempt waits (#434); else the attempt waits
/// until the held pack writes let go by themselves, and no write is parked.
///
/// With no request scope the exit counts one `busy_limit`. Inside a scope of
/// `stall_limit` the deadline and the stall end at the same time (or the
/// deadline first), and the deadline wins: one `request_deadline`, no
/// `busy_limit`.
#[test]
fn a_parked_write_gives_up_on_the_manual_clock() {
    let _dog = watchdog();
    let plain = parked_write_gives_up(false);
    assert_eq!(plain.busy_limit, 1, "with no scope the exit at the stall limit counts one busy_limit: {plain:?}");
    assert_eq!(plain.request_deadline, 0, "no request deadline: {plain:?}");
    let scoped = parked_write_gives_up(true);
    assert_eq!(scoped.request_deadline, 1, "in a scope the deadline wins the tie: one request_deadline: {scoped:?}");
    assert_eq!(scoped.busy_limit, 0, "in a scope the deadline wins the tie: no busy_limit: {scoped:?}");
}

/// One run of `a_parked_write_gives_up_on_the_manual_clock` on a new rig with
/// a stall limit of 2 s, in a request scope of `stall_limit` when `scoped`.
/// It returns the counts that the run added.
fn parked_write_gives_up(scoped: bool) -> storage_engine::BusySnapshot {
    let r = rig();
    let manual = r.manual.clone();
    r.fs.test_set_stall_limit(Duration::from_secs(2));
    let counted_before = r.fs.busy_counters().snapshot();
    // The park on the clock of the mount, as `mount::start` starts it.
    let park = RetryPark::start(Arc::new(Progress::default()), r.fs.clock(), r.fs.busy_counters()).unwrap().with_slot_yield(Some(STORE_WAIT));
    let (_ino, fh) = create(&r.fs, "stuck", 0);
    let (tx, rx) = mpsc::channel();
    let stop = AtomicBool::new(false);
    let mut got = None;
    let progress = r.fs.content().progress();
    let used = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed also when an assert below fails.
        let _end = FreeDisk(&r, &stop);
        let parked = {
            let _scope = scoped.then(|| RequestScope::enter(r.fs.clock(), r.fs.stall_limit()));
            // The first attempt waits for a slot on the clock: a pump moves
            // the clock until the write is parked.
            manual.drive(Duration::from_millis(50), STORE_WAIT * 2, || write_until_parked(&r, &park, fh, 0, &tx, &rx))
        };
        manual.advance(Duration::from_secs(1));
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)), "the parked write ended before the clock passed the stall limit");
        // A retry pass can wait on the clock: wait for the result, not for one advance.
        let used = manual.advance_until(Duration::from_millis(50), Duration::from_secs(10), || match rx.try_recv() {
            Ok(x) => {
                got = Some(x);
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => panic!("the done channel is closed"),
        });
        assert_eq!(r.fs.content().progress(), progress, "a pack upload ended while the disk was held: the test has progress");
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
        assert!(matches!(got, Some((tag, WriteResult::Error(libc::EIO))) if tag == parked), "the parked write {parked} must end with EIO: {:?}", got.as_ref().map(|g| g.0));
        used
    });
    assert!(r.fs.store_busy_retries() >= 2, "the write did not try again on the retry thread");
    eprintln!("manual clock test (scoped {scoped}): the parked write gave up after {used:?} more of the clock");
    park.close_and_drain(WAIT).expect("the park drains");
    let counted = r.fs.busy_counters().snapshot();
    storage_engine::BusySnapshot {
        busy_limit: counted.busy_limit - counted_before.busy_limit,
        request_deadline: counted.request_deadline - counted_before.request_deadline,
        ..storage_engine::BusySnapshot::default()
    }
}

/// The stall limit of the destroy tests below.
const DESTROY_STALL: Duration = Duration::from_secs(1);

/// The rig of the destroy tests: `open.bin` with 2 MiB of written bytes is
/// still open (a forced unmount). Returns the rig and the inode.
fn open_file_at_destroy(wal: Option<Box<dyn metadata::wal::WalStrategy>>) -> (Rig, u64) {
    let r = rig_with_wal(|t| t.slot_stall = DESTROY_STALL, wal);
    // The no-progress form (Plan 71-09): the stall limit of the busy retry
    // of the final unit is the slot stall, so a finalize that waits one slot
    // stall with no upload end gives up the retry at once.
    r.fs.test_set_stall_limit(DESTROY_STALL);
    let (ino, fh) = create(&r.fs, "open.bin", 0);
    for i in 0..2 {
        match request_write(&r.fs, fh, (i * MIB) as u64, &piece(i), 0) {
            WriteResult::Ok(n) => assert_eq!(n as usize, MIB),
            WriteResult::Error(e) => panic!("write {i}: errno {e}"),
        }
    }
    (r, ino)
}

/// The destroy work (`shutdown`) while both upload slots wait in the held
/// disk and the open pack is full, so the put of the finalize gives up at
/// the stall limit of the slot wait (`slot_stall`: no upload ends). The
/// stall limit of the file system is the same (`open_file_at_destroy`), so
/// the busy retry of the final unit (Plan 71-09) gives up after that first
/// try: its no-progress time started before it. Since Plan 71-09 the disk
/// is free only at that give-up (the retry counts `busy_limit`), not at the
/// end of the slot wait: an upload end before the give-up is progress, and
/// the retry then makes the final commit (D-14). After the give-up the
/// #846 branch runs once, so a commit after the finalize (no usable log)
/// can finish. Returns the result of `shutdown`, the clock time and the
/// slot waits.
///
/// The thread that frees the disk is a tracked loop of the clock (the rule
/// of `with_slow_disk`, #588): at each step of the clock it reads the count
/// of busy give-ups. At the first change it stops the helpers, ends the hold,
/// and waits until both helpers have ended, so their uploads have ended and
/// the store counted them. The clock does not move during that pass. Since
/// Plan 71-03 (owner answer Q3) the sync of the commit after the finalize
/// waits for the held uploads on the clock, and gives the busy error after
/// `slot_stall` with no progress. A free of the disk off the clock let the
/// pump of `drive` pass the stall limit of that sync before the uploads
/// ended.
fn busy_shutdown(r: &Rig) -> (bool, Duration, u64) {
    busy_shutdown_with(r, false)
}

/// [`busy_shutdown`] whose disk is free at the start of the final commit
/// (`Pause::FinalCommitBegin`, after the finalize gave up), so the store
/// made progress since that give-up and the final commit has its own stall
/// limit. Plan 71-18: a commit right after a give-up with no progress since
/// ends busy at once. Here the commit of all that is stored is made.
fn busy_shutdown_freed_before_the_commit(r: &Rig) -> (bool, Duration, u64) {
    busy_shutdown_with(r, true)
}

/// [`busy_shutdown`], with the free of the disk at the start of the final
/// commit when `at_commit`.
fn busy_shutdown_with(r: &Rig, at_commit: bool) -> (bool, Duration, u64) {
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let freed = AtomicBool::new(false);
    let got = thread::scope(|s| {
        let helpers = slow_disk(r, s, &stop);
        // The helpers stop and the disk is freed also when an assert fails.
        let _end = FreeDisk(r, &stop);
        r.manual.drive(STEP, LIMIT, || fill_to_the_cap(&r.fs));
        // After the fill: its hand-back counts on `slot_wait` too.
        let slot_waits = r.fs.busy_counters().snapshot().slot_wait;
        let gave_up = r.fs.busy_counters().snapshot().busy_limit;
        let (stop, done, freed) = (&stop, &done, &freed);
        // A destroy that gives up and returns before the disk thread saw the
        // count: the guard moves the clock one step, so the thread wakes,
        // frees the disk and ends (also when the destroy panics).
        let _end_disk = EndDisk { r, done, freed };
        let t0 = r.manual.now();
        r.manual.drive(STEP, LIMIT, || {
            let (tracked, is_tracked) = mpsc::channel();
            // The disk is free at an event: the busy retry of the final unit
            // gave up (it counts one `busy_limit`). Not at a time of the clock.
            s.spawn(move || {
                // The clock does not move while this loop runs its pass.
                let _track = r.manual.track("the free of the disk at the give-up of the final unit");
                tracked.send(()).unwrap();
                let start = r.manual.now();
                while r.fs.busy_counters().snapshot().busy_limit == gave_up && !done.load(Ordering::SeqCst) && r.manual.now() - start < LIMIT {
                    r.manual.sleep(STEP);
                }
                stop.store(true, Ordering::SeqCst);
                r.mem.hold_writes(false);
                // An event: the channel disconnects when both helpers have
                // ended, so their uploads have ended.
                for () in helpers.iter() {}
                freed.store(true, Ordering::SeqCst);
            });
            // The destroy starts only when the clock tracks the disk thread.
            // The clock does not move in this wait: `drive` tracks this
            // closure as running. A hang here ends at the watchdog.
            is_tracked.recv().expect("the disk thread ended before it was tracked");
            if at_commit {
                // On the destroy thread, before the final commit: end the
                // hold and wait (real time, bounded) until the store counted
                // an upload end. The disk thread stops the helpers.
                let armed = AtomicBool::new(true);
                let (progress, mem) = (Arc::clone(r.fs.content()), Arc::clone(&r.mem));
                r.fs.test_set_pause_hook(Some(Arc::new(move |p| {
                    if p != slicefs_cli::filesystem::Pause::FinalCommitBegin || !armed.swap(false, Ordering::SeqCst) {
                        return;
                    }
                    let before = progress.progress();
                    mem.hold_writes(false);
                    let t = Instant::now();
                    while progress.progress() == before {
                        assert!(t.elapsed() < HELD_WAIT, "no upload ended after the free of the disk");
                        // real time: event poll: the count of the upload ends of the store (no event)
                        thread::sleep(Duration::from_millis(1));
                    }
                })));
            }
            // No hand-back: the destroy thread waits by the rule of the engine.
            let committed = r.fs.shutdown();
            r.fs.test_set_pause_hook(None);
            (committed, r.manual.now() - t0, r.fs.busy_counters().snapshot().slot_wait - slot_waits)
        })
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    got
}

/// #846 (D-28 of Phase 71): the destroy work meets a busy store and makes no
/// final commit, when the write log keeps the requests.
///
/// A file with written bytes is still open at the destroy (a forced
/// unmount), and its finalize meets the busy store (see `busy_shutdown`).
/// Before #846 the commit after it was made: it covered the write log, and
/// the bytes of the file were in no commit. Now `shutdown` gives false, the
/// head does not move, and the file stays dirty with all its bytes. A
/// second destroy, with the disk free, commits the file.
#[test]
fn a_busy_finalize_at_destroy_makes_no_final_commit() {
    let _dog = watchdog();
    let (r, ino) = open_file_at_destroy(Some(Box::new(KeepsRequests)));
    let head = r.fs.meta().head_commit();
    let (committed, took, counted) = busy_shutdown(&r);
    eprintln!("busy destroy: committed={committed} took={took:?} slot_waits={counted}");
    assert!(counted == 1 && took >= DESTROY_STALL, "the finalize did not wait the stall limit for a slot: the store was not busy for it ({counted} slot waits in {took:?})");
    assert!(!committed, "the final commit was made after a finalize that failed: it covers the write log of the open file");
    assert!(!r.fs.final_commit_ok(), "the file system must keep the failed final commit");
    assert_eq!(r.fs.meta().head_commit(), head, "the head moved: a commit covers the write log");
    assert!(r.fs.has_open_writes(), "the open file must stay dirty after a finalize that failed");
    let text = r.fs.final_failure().expect("the failure text");
    assert!(text.contains(&format!("inode {ino} failed at the unmount (errno ")) && text.contains("replays a write log"), "{text}");
    check_content(&r.fs, ino, 2);
    // The disk is free now: a second destroy stores the file and commits.
    assert!(r.manual.drive(STEP, LIMIT, || r.fs.shutdown()), "a destroy on a free store commits");
    assert_ne!(r.fs.meta().head_commit(), head, "the second destroy made the final commit");
    assert!(!r.fs.has_open_writes(), "the second destroy stored the file");
    assert_eq!(r.fs.final_failure(), None, "a clean destroy has no failure text");
}

/// CR-01 of the #846 review: the same busy destroy with no write log. Only
/// a commit keeps the changes of the mount, so the final commit is made
/// with all that is stored. `shutdown` still gives false (exit code 1),
/// and the failure text names the inode whose bytes were not stored and
/// promises no replay.
#[test]
fn a_busy_finalize_at_destroy_with_no_write_log_commits_the_rest() {
    let _dog = watchdog();
    let (r, ino) = open_file_at_destroy(None);
    let head = r.fs.meta().head_commit();
    let (committed, took, counted) = busy_shutdown_freed_before_the_commit(&r);
    eprintln!("busy destroy, no write log: committed={committed} took={took:?} slot_waits={counted} failure={:?}", r.fs.final_failure());
    assert!(counted >= 1 && took >= DESTROY_STALL, "the finalize did not wait the stall limit for a slot ({counted} slot waits in {took:?})");
    assert!(!committed, "a file whose bytes were not stored must fail the unmount");
    assert_ne!(r.fs.meta().head_commit(), head, "with no write log the final commit must be made");
    let text = r.fs.final_failure().expect("the failure text");
    assert!(text.contains(&format!("inode {ino} (errno ")) && text.contains("no write log"), "{text}");
    assert!(!text.contains("replay"), "no write log: no replay: {text}");
}

/// The `Truncate` arm of the replay of a write log (D-10 (1) of Phase 71,
/// the same shape as #846 and #792). The open with `O_TRUNC` of the arm puts
/// the empty manifest page (`setattr_size_open` to 0), so it can meet a busy
/// store. Before #847 the arm counted a failed open as a skipped record and
/// went on: the later write of the log went on the old bytes, the replay
/// ended Ok, and the commit after a replay covers the log. The file then
/// kept the old tail and the old size for good.
///
/// Here the file holds 1 MiB. The log has a truncate and a write of 3000
/// bytes. Both upload slots wait in the held disk and the ordinary open pack
/// is at its object count, so the new empty manifest page finds no slot and
/// its put gives up at the slot stall (1 s). Since Phase 71 the open waits
/// on the retry while the store makes progress (D-10). The disk stays held
/// for the whole replay (no progress), so the open gives up at the stall
/// limit of the file system (7 s here). A truncate that did not replay must
/// fail the replay, so the log stays for the next mount. The disk is free
/// after the replay.
#[test]
fn a_busy_truncate_in_a_replay_fails_the_replay() {
    use slicefs_cli::oplog::{self, Op, Record};
    const STALL: Duration = Duration::from_secs(1);
    const STALL_LIMIT: Duration = Duration::from_secs(7);
    let _dog = watchdog();
    // The ordinary open pack is at its object count when `fill_to_the_cap`
    // ends: a new small node (the empty manifest page) finds no slot.
    let r = rig_with(|t| {
        t.pack_objects = 64;
        t.slot_stall = STALL;
    });
    r.fs.test_set_stall_limit(STALL_LIMIT);
    let (ino, fh) = create(&r.fs, "t.bin", 0);
    match request_write(&r.fs, fh, 0, &piece(0), 0) {
        WriteResult::Ok(n) => assert_eq!(n as usize, MIB),
        WriteResult::Error(e) => panic!("write: errno {e}"),
    }
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok), "release");
    r.fs.meta().commit().expect("the commit of the old version");
    let short = vec![7u8; 3000];
    let time = (1_700_000_000, 0);
    let records = vec![
        Record { time, op: Op::Truncate { ino } }.encode(),
        Record { time, op: Op::Write { ino, offset: 0, data: short.clone() } }.encode(),
    ];
    let stop = AtomicBool::new(false);
    let (replayed, counted, waited, ended) = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed when the scope ends, also
        // when an assert fails.
        let _end = FreeDisk(&r, &stop);
        r.manual.drive(STEP, LIMIT, || fill_to_the_cap(&r.fs));
        // After the fill: its hand-back counts on `slot_wait` too.
        let slot_waits = r.fs.busy_counters().snapshot().slot_wait;
        let ended_before = r.fs.content().progress();
        // The bound is above the stall limit plus one pause.
        assert!(LIMIT > STALL_LIMIT + slicefs_cli::retry::PAUSE_MAX);
        r.manual.drive(STEP, LIMIT, || {
            let start = r.manual.now();
            // No hand-back: the replay runs before the park of a mount.
            let replayed = oplog::replay(&r.fs, &records);
            let waited = r.manual.now() - start;
            (replayed, r.fs.busy_counters().snapshot().slot_wait - slot_waits, waited, r.fs.content().progress() - ended_before)
        })
    });
    let size = r.fs.test_getattr(ino).map(|m| m.size);
    eprintln!("busy truncate in a replay: replay={replayed:?} slot_waits={counted} waited={waited:?} size={size:?}");
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    assert!(counted >= 1, "no put of the replay waited the slot stall: the store was not busy for the truncate");
    assert_eq!(ended, 0, "an upload ended while the disk was held: the store made progress");
    let e = replayed.expect_err("a truncate that did not replay must fail the replay: the log must stay");
    assert!(e.starts_with(&format!("write log record 0 (truncate) did not replay: errno 5: Truncate {{ ino: {ino} }}")), "the error must name the truncate and its inode: {e}");
    assert!(e.contains("; the store made no progress for 7 s"), "the error must name the stall: {e}");
    assert!(
        waited >= STALL_LIMIT && waited < STALL_LIMIT + slicefs_cli::retry::PAUSE_MAX,
        "the replay must fail at the stall limit {STALL_LIMIT:?} (within one pause), not at the first busy result: {waited:?}"
    );
}

/// D-10, D-11: a record of each kind that puts (a write, a symbolic link,
/// a size change, a release and a flush of a replay handle), on a store with no
/// progress. Both upload slots wait in the held disk, the ordinary open pack
/// is at its object count, and a put gives up at the slot stall (1 s). The
/// replay waits on the retry and gives up at the stall limit of the file
/// system (7 s here), not at the first busy result. The error names the
/// record, its kind, its inode and the reason. A give-up is never counted as
/// applied: the replay fails, so the log stays.
#[test]
fn a_busy_record_with_no_progress_fails_the_replay_at_the_stall_limit() {
    use slicefs_cli::oplog::{self, Op, Record};
    const STALL: Duration = Duration::from_secs(1);
    const STALL_LIMIT: Duration = Duration::from_secs(7);
    type Ops = fn(u64) -> Vec<Op>;
    let _dog = watchdog();
    let cases: [(&str, Ops); 5] = [
        // A new file (a write over stored bytes goes to an overlay in RAM)
        // and 4 MiB: the stream steps of the write put during the record.
        ("write", |_| {
            vec![
                Op::Create { parent: 1, name: "w.bin".into(), mode: S_IFREG | 0o644, umask: 0o022, uid: 501, gid: 20, flags: libc::O_RDWR, ino: 1000 },
                Op::Write { ino: 1000, offset: 0, data: [piece(1), piece(2), piece(3), piece(4)].concat() },
            ]
        }),
        ("symlink", |_| vec![Op::Symlink { parent: 1, name: "l".into(), target: "the/target/of/a/busy/symlink".into(), uid: 501, gid: 20, ino: 1000 }]),
        ("setattr", |ino| vec![Op::Setattr { ino, mode: None, uid: None, gid: None, size: Some(3000), atime: None, mtime: None }]),
        ("release", |ino| vec![Op::Write { ino, offset: 0, data: vec![7; 3000] }, Op::Release { ino }]),
        // A new file: the write of 3000 bytes makes no put, the flush does.
        ("flush", |_| {
            vec![
                Op::Create { parent: 1, name: "f.bin".into(), mode: S_IFREG | 0o644, umask: 0o022, uid: 501, gid: 20, flags: libc::O_RDWR, ino: 1000 },
                Op::Write { ino: 1000, offset: 0, data: vec![7; 3000] },
                Op::Flush { ino: 1000 },
            ]
        }),
    ];
    assert!(LIMIT > STALL_LIMIT + slicefs_cli::retry::PAUSE_MAX);
    for (what, ops) in cases {
        let r = rig_with(|t| {
            t.pack_objects = 64;
            t.slot_stall = STALL;
        });
        r.fs.test_set_stall_limit(STALL_LIMIT);
        let (ino, fh) = create(&r.fs, "t.bin", 0);
        assert!(matches!(request_write(&r.fs, fh, 0, &piece(0), 0), WriteResult::Ok(_)), "{what}: write");
        assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok), "{what}: release");
        r.fs.meta().commit().expect("the commit of the file");
        let ops = ops(ino);
        let (last, of) = (ops.len() - 1, if matches!(what, "write" | "symlink" | "flush") { 1000 } else { ino });
        let records: Vec<_> = ops.into_iter().map(|op| Record { time: (1_700_000_000, 0), op }.encode()).collect();
        let stop = AtomicBool::new(false);
        let (replayed, counted, waited, ended) = thread::scope(|s| {
            slow_disk(&r, s, &stop);
            // The helpers stop and the disk is freed when the scope ends.
            let _end = FreeDisk(&r, &stop);
            r.manual.drive(STEP, LIMIT, || fill_to_the_cap(&r.fs));
            let slot_waits = r.fs.busy_counters().snapshot().slot_wait;
            let ended_before = r.fs.content().progress();
            r.manual.drive(STEP, LIMIT, || {
                let start = r.manual.now();
                // No hand-back: the replay runs before the park of a mount.
                let replayed = oplog::replay(&r.fs, &records);
                let waited = r.manual.now() - start;
                (replayed, r.fs.busy_counters().snapshot().slot_wait - slot_waits, waited, r.fs.content().progress() - ended_before)
            })
        });
        eprintln!("busy {what} with no progress: replay={replayed:?} slot_waits={counted} waited={waited:?}");
        assert!(counted >= 1, "{what}: no put of the replay waited the slot stall: the store was not busy for it");
        assert_eq!(ended, 0, "{what}: an upload ended while the disk was held");
        let e = replayed.expect_err(what);
        assert!(e.starts_with(&format!("write log record {last} ({what}) did not replay: errno 5: ")), "{what}: {e}");
        assert!(e.contains(&format!("ino: {of}")), "{what}: the error must name the inode {of}: {e}");
        assert!(e.ends_with("; the store made no progress for 7 s"), "{what}: the error must name the stall: {e}");
        assert!(
            waited >= STALL_LIMIT && waited < STALL_LIMIT + slicefs_cli::retry::PAUSE_MAX,
            "{what}: the replay must fail at the stall limit {STALL_LIMIT:?} (within one pause): {waited:?}"
        );
    }
}

// ── A store read error of the inode in a replay (#846 review CR-02, WR-03) ──

/// The empty files that the read-error tests make before `t.bin`: the inode
/// tree then has more than one leaf, so a new load of the tree reads the
/// leaf of `t.bin` only when the replay asks for it (a cold inode).
const MANY: usize = 1500;

/// A metadata store and a file system on the store of `r` at the commit
/// `root`, on a new node cache: as the start of a mount loads it, only the
/// path to the root inode is read.
fn cold_load(r: &Rig, root: &slicefs_traits::key::ObjectKey) -> SliceFsFilesystem {
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&r.cs))));
    let meta = DictMetadataStore::load_from_root(io.clone(), root).expect("load the commit");
    SliceFsFilesystem::new(meta, io, None)
}

/// The rig of the read-error tests: `MANY` empty files, then `t.bin` with
/// `old` and the xattr `user.k`, committed. Returns the root of the commit
/// and the inode of `t.bin`.
fn committed_cold_file(r: &Rig, old: &[u8]) -> (slicefs_traits::key::ObjectKey, u64) {
    r.manual.drive(STEP, LIMIT, || {
        for i in 0..MANY {
            let (ino, fh) = create(&r.fs, &format!("f{i}"), 0);
            assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok), "release f{i}");
        }
        let (ino, fh) = create(&r.fs, "t.bin", 0);
        match request_write(&r.fs, fh, 0, old, 0) {
            WriteResult::Ok(n) => assert_eq!(n as usize, old.len()),
            WriteResult::Error(e) => panic!("write t.bin: errno {e}"),
        }
        assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok), "release t.bin");
        assert!(matches!(h::handle_setxattr(&r.fs, ino, "user.k", b"old"), EmptyResult::Ok), "setxattr user.k");
        r.fs.meta().commit().expect("the commit of t.bin");
        (r.fs.meta().current_root().expect("the root of the commit"), ino)
    })
}

/// Replays `records` on `fs`, while each pack read of the store fails
/// during the record `at` only (a read error of the store for a short
/// time). The stream turns the error on before it gives the record `at`,
/// and off before the next record and before the end of the replay.
fn replay_failing_at(fs: &SliceFsFilesystem, mem: &MemShared, records: &[Vec<u8>], at: usize) -> Result<slicefs_cli::oplog::ReplayStats, String> {
    assert!(at < records.len(), "the record with the read error is in the log");
    let mut i = 0;
    let feed = std::iter::from_fn(|| {
        mem.fail_reads(i == at);
        let next = records.get(i).map(|b| Ok::<&[u8], String>(b.as_slice()));
        i += 1;
        next
    });
    let got = slicefs_cli::oplog::replay_stream(fs, feed);
    mem.fail_reads(false);
    got
}

/// What a read-error case saw: the first replay, the pack reads that the
/// error failed, the file system that the next mount sees, and the inode.
struct ReadErrorCase {
    first: Result<slicefs_cli::oplog::ReplayStats, String>,
    failed_reads: u64,
    next: SliceFsFilesystem,
    ino: u64,
}

/// One read-error case on a new rig: the log of `ops` (made from the inode
/// of `t.bin`) is replayed on a cold load of the commit, and every pack read
/// fails while the first record applies. The commit after a replay that
/// ended Ok covers the log, so the next mount sees what that replay made. A
/// replay that failed keeps the log, and the head did not move: the next
/// mount loads the head again and replays the kept log with reads that work.
fn read_error_case(old: &[u8], ops: impl FnOnce(u64) -> Vec<slicefs_cli::oplog::Op>) -> ReadErrorCase {
    use slicefs_cli::oplog::Record;
    let _dog = watchdog();
    let r = rig();
    let (root, ino) = committed_cold_file(&r, old);
    let records: Vec<Vec<u8>> = ops(ino).into_iter().map(|op| Record { time: (1_700_000_000, 0), op }.encode()).collect();
    let cold = cold_load(&r, &root);
    let before = r.mem.fired(Switch::FailReads);
    let first = r.manual.drive(STEP, LIMIT, || replay_failing_at(&cold, &r.mem, &records, 0));
    let failed_reads = r.mem.fired(Switch::FailReads) - before;
    let next = match &first {
        Ok(_) => cold,
        Err(_) => {
            let fs = cold_load(&r, &root);
            r.manual.drive(STEP, LIMIT, || slicefs_cli::oplog::replay(&fs, &records)).expect("the replay of the kept log");
            fs
        }
    };
    ReadErrorCase { first, failed_reads, next, ino }
}

/// The checks of each read-error case after the check of the data: the
/// first replay failed at record 0 with an I/O error (errno 5), and the
/// error came from pack reads of the store (the inode was cold).
fn assert_read_error_stopped(case: &ReadErrorCase, what: &str) {
    let err = case.first.as_ref().expect_err("a record whose inode read failed must fail the replay: the log must stay");
    assert!(err.starts_with(&format!("write log record 0 ({what}) did not replay: errno 5")), "{what}: {err}");
    assert!(case.failed_reads > 0, "{what}: no pack read failed: the inode of t.bin was not cold");
}

/// CR-02 of the #846 review, with the store: the log has a truncate of
/// `t.bin` and a write of 3000 bytes. While the truncate applies, the reads
/// of the inode tree fail (both the read of the open with `O_TRUNC` and the
/// read of the check of a gone inode). Then the reads work again. Before the
/// fix the check took any read error for a gone inode: the truncate was
/// skipped, the write went on the old bytes, the replay ended Ok and its
/// commit covered the log (#847 by another way). The replay must fail, and
/// the next mount must read the 3000 new bytes only.
#[test]
fn a_store_read_error_of_the_inode_does_not_drop_a_truncate_in_a_replay() {
    use slicefs_cli::oplog::Op;
    let old = piece(0)[..64 << 10].to_vec();
    let new = vec![7u8; 3000];
    let case = read_error_case(&old, |ino| vec![Op::Truncate { ino }, Op::Write { ino, offset: 0, data: new.clone() }, Op::Release { ino }]);
    let got = case.next.test_read(case.ino, 0, 1 << 20);
    eprintln!("read error in a truncate: first={:?} failed_reads={} next: {:?}", case.first, case.failed_reads, got.as_ref().map(Vec::len));
    assert!(got.as_ref().is_ok_and(|b| *b == new), "the next mount must read the 3000 new bytes only: {:?} bytes", got.map(|b| b.len()));
    assert_read_error_stopped(&case, "truncate");
}

/// WR-03 of the #846 review, with the store: the log has a write of 3000
/// bytes at the start of `t.bin`. While it applies, the read of the inode of
/// its open fails. Before the fix the open gave ENOENT for any read error,
/// and the arm dropped the bytes as "skipped". The replay must fail, and the
/// next mount must read the new bytes.
#[test]
fn a_store_read_error_of_the_inode_does_not_drop_a_write_in_a_replay() {
    use slicefs_cli::oplog::Op;
    let old = piece(1)[..64 << 10].to_vec();
    let new = vec![9u8; 3000];
    let case = read_error_case(&old, |ino| vec![Op::Write { ino, offset: 0, data: new.clone() }, Op::Release { ino }]);
    let mut want = old.clone();
    want[..new.len()].copy_from_slice(&new);
    let got = case.next.test_read(case.ino, 0, 1 << 20);
    eprintln!("read error in a write: first={:?} failed_reads={} next: new bytes={:?}", case.first, case.failed_reads, got.as_ref().map(|b| b.get(..new.len()) == Some(&new[..])));
    assert!(got.as_ref().is_ok_and(|b| *b == want), "the next mount must read the written bytes");
    assert_read_error_stopped(&case, "write");
}

/// WR-03 of the #846 review, with the store: a setattr, a setxattr and a
/// removexattr of `t.bin`. While the change applies, the read of the check
/// of a gone inode fails. Before the fix the check took any read error for
/// a gone inode, and the change was dropped as "skipped". The replay must
/// fail, and the next mount must see the change.
#[test]
fn a_store_read_error_of_the_inode_does_not_drop_a_change_in_a_replay() {
    use slicefs_cli::oplog::Op;
    let old = piece(2)[..16 << 10].to_vec();
    let value = |fs: &SliceFsFilesystem, ino: u64, name: &str| match h::handle_getxattr(fs, ino, name, 64, 0) {
        h::XattrResult::Data(v) => Some(v),
        _ => None,
    };
    // setattr: the mode.
    let case = read_error_case(&old, |ino| vec![Op::Setattr { ino, mode: Some(0o600), uid: None, gid: None, size: None, atime: None, mtime: None }]);
    let mode = case.next.test_getattr(case.ino).map(|m| m.mode & 0o7777);
    eprintln!("read error in a setattr: first={:?} failed_reads={} next mode={mode:?}", case.first, case.failed_reads);
    assert_eq!(mode.ok(), Some(0o600), "the next mount must see the new mode");
    assert_read_error_stopped(&case, "setattr");
    // setxattr: a new name.
    let case = read_error_case(&old, |ino| vec![Op::Setxattr { ino, name: "user.n".into(), value: b"new".to_vec() }]);
    let got = value(&case.next, case.ino, "user.n");
    eprintln!("read error in a setxattr: first={:?} failed_reads={} next user.n={got:?}", case.first, case.failed_reads);
    assert_eq!(got.as_deref(), Some(&b"new"[..]), "the next mount must see the new xattr");
    assert_read_error_stopped(&case, "setxattr");
    // removexattr: the name of the commit.
    let case = read_error_case(&old, |ino| vec![Op::Removexattr { ino, name: "user.k".into() }]);
    let got = value(&case.next, case.ino, "user.k");
    eprintln!("read error in a removexattr: first={:?} failed_reads={} next user.k={got:?}", case.first, case.failed_reads);
    assert_eq!(got, None, "the next mount must not see the removed xattr");
    assert_read_error_stopped(&case, "removexattr");
}

// ── The destroy work: a failed log append (WR-01) and the early sync (IN-01) ──

/// WR-01 of the #846 review: the busy destroy of
/// `a_busy_finalize_at_destroy_makes_no_final_commit`, after an append of
/// the write log failed (the create record of `hole.bin`): the log has a
/// hole, so only a commit can keep the changes of the mount. The final
/// commit must be made with all that is stored (`hole.bin` was closed after
/// the failed append), `shutdown` gives false, and the failure text names
/// the inode of the open file and says that the log is not complete. Before
/// the fix no commit was made, and the text promised a replay of the log.
#[test]
fn a_busy_finalize_at_destroy_after_a_failed_log_append_commits_what_is_stored() {
    let _dog = watchdog();
    let (r, ino) = open_file_at_destroy(Some(Box::new(KeepsRequests)));
    r.fs.meta().test_fail_next_log_append();
    let (hole_ino, fh) = create(&r.fs, "hole.bin", 0);
    let hole = piece(5)[..64 << 10].to_vec();
    match request_write(&r.fs, fh, 0, &hole, 0) {
        WriteResult::Ok(n) => assert_eq!(n as usize, hole.len()),
        WriteResult::Error(e) => panic!("write hole.bin: errno {e}"),
    }
    assert!(matches!(h::handle_release(&r.fs, hole_ino, fh), EmptyResult::Ok), "release hole.bin");
    let head = r.fs.meta().head_commit();
    let (committed, took, counted) = busy_shutdown_freed_before_the_commit(&r);
    let text = r.fs.final_failure();
    eprintln!("busy destroy, failed log append: committed={committed} took={took:?} slot_waits={counted} failure={text:?}");
    assert!(counted >= 1 && took >= DESTROY_STALL, "the finalize did not wait the stall limit for a slot ({counted} slot waits in {took:?})");
    assert!(!committed, "a file whose bytes were not stored must fail the unmount");
    assert_ne!(r.fs.meta().head_commit(), head, "a log with a hole: the final commit must be made");
    let text = text.expect("the failure text");
    assert!(text.contains(&format!("inode {ino} (errno ")) && text.contains("the write log is not complete"), "{text}");
    assert!(!text.contains("replay"), "a log with a hole: no replay: {text}");
    // The destroy work closed the content store: the next mount opens a new
    // front on the same disk and loads the head.
    let root = r.fs.meta().current_root().expect("the root of the final commit");
    let fs = reopened_load(&r, &root);
    let got = fs.test_read(hole_ino, 0, 1 << 20);
    assert!(got.as_ref().is_ok_and(|b| *b == hole), "the final commit keeps hole.bin, stored after the failed append: {:?}", got.map(|b| b.len()));
}

/// A new front on the disk of `r` (its old front can be closed) and a file
/// system at the commit `root`: what the next mount loads.
fn reopened_load(r: &Rig, root: &slicefs_traits::key::ObjectKey) -> SliceFsFilesystem {
    let mut store = storage_engine::Store::new(r.mem.clone(), r.mem.clone(), r._scratch.path().to_path_buf());
    store.t.pack_bytes = PACK;
    store.clock = r.manual.clone() as Arc<dyn Clock>;
    let cs = Arc::new(ChunkStore::new(store, metadata::refs::options()).unwrap());
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", cs)));
    let meta = DictMetadataStore::load_from_root(io.clone(), root).expect("load the commit");
    SliceFsFilesystem::new(meta, io, None)
}

/// A write log that holds nothing and says that it keeps the requests. At
/// each `flush_and_sync` it records the slot-wait count of the store (set
/// in `busy` after the rig is made), so a test sees the order of the syncs
/// and of the slot wait of a finalize.
struct SlotWaitsAtSync {
    busy: Arc<std::sync::OnceLock<Arc<storage_engine::BusyCounters>>>,
    seen: Arc<Mutex<Vec<u64>>>,
}

impl metadata::wal::WalStrategy for SlotWaitsAtSync {
    fn append(&self, _: &metadata::wal::WalEntry) -> Result<metadata::wal::Lsn, metadata::wal::WalError> {
        Ok(metadata::wal::Lsn(1))
    }
    fn write_out(&self, _: metadata::wal::Lsn) -> Result<(), metadata::wal::WalError> {
        Ok(())
    }
    fn flush_and_sync(&self) -> Result<(), metadata::wal::WalError> {
        if let Some(busy) = self.busy.get() {
            self.seen.lock().unwrap().push(busy.snapshot().slot_wait);
        }
        Ok(())
    }
    fn shutdown(&self) -> Result<(), metadata::wal::WalError> {
        Ok(())
    }
}

/// IN-01 of the #846 review: the busy destroy of
/// `a_busy_finalize_at_destroy_makes_no_final_commit`, with a write log that
/// records the slot-wait count at each sync. The destroy work must sync the
/// log before the finalize waits for a slot (one stall limit): a stop that
/// kills the process in that wait then keeps the records of a buffered log.
/// So the first sync of the destroy work sees the slot-wait count of before
/// the finalize. Before the fix the first sync came after the finalize gave
/// up (one more slot wait).
#[test]
fn a_busy_destroy_syncs_the_write_log_before_the_finalize_waits() {
    let _dog = watchdog();
    let busy = Arc::new(std::sync::OnceLock::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (r, _ino) = open_file_at_destroy(Some(Box::new(SlotWaitsAtSync { busy: Arc::clone(&busy), seen: Arc::clone(&seen) })));
    assert!(busy.set(r.fs.busy_counters()).is_ok(), "the counters are set once");
    let (committed, took, counted) = busy_shutdown(&r);
    let end = r.fs.busy_counters().snapshot().slot_wait;
    let seen = seen.lock().unwrap().clone();
    eprintln!("busy destroy, early sync: committed={committed} took={took:?} slot_waits={counted}; slot waits at each sync: {seen:?}, at the end {end}");
    assert!(counted == 1 && took >= DESTROY_STALL, "the finalize did not wait the stall limit for a slot ({counted} slot waits in {took:?})");
    assert!(!committed, "no final commit after a finalize that failed");
    assert_eq!(seen.first(), Some(&(end - counted)), "the first sync of the destroy work must come before the slot wait of the finalize: {seen:?}");
}

/// The lease records of the store of the rig (a front that is not on a
/// branch keeps its lease in `Space::Lease`).
fn lease_records(mem: &MemShared) -> usize {
    storage::Values::list(mem, storage::Space::Lease, "", None, 1000).expect("list the leases").len()
}

/// IN-05 of the #846 review, a second `shutdown` (a program that embeds
/// SliceFS can call it again). The first one cannot store the open file and
/// leaves the write log, so it keeps the lease. Then an append of the log
/// fails (the log has a hole), and in the second `shutdown` the finalize and
/// the final commit fail too: no usable log and no commit stay. The drop of
/// the file system must give the lease back. Without the reset of the keep
/// at the start of the destroy work, the keep of the first call stays.
#[test]
fn a_second_shutdown_that_leaves_no_usable_log_gives_the_lease_back() {
    let _dog = watchdog();
    let r = rig_with_wal(|_| {}, Some(Box::new(KeepsRequests)));
    let (ino, fh) = create(&r.fs, "f.bin", 0);
    let base = piece(6)[..64 << 10].to_vec();
    match request_write(&r.fs, fh, 0, &base, 0) {
        WriteResult::Ok(n) => assert_eq!(n as usize, base.len()),
        WriteResult::Error(e) => panic!("write f.bin: errno {e}"),
    }
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok), "release f.bin");
    r.fs.meta().commit().expect("the commit of f.bin");
    let h::OpenResult::Ok(fh, true) = h::handle_open(&r.fs, ino, libc::O_RDWR) else { panic!("open f.bin for write") };
    match request_write(&r.fs, fh, 0, &[9u8; 4096], 0) {
        WriteResult::Ok(n) => assert_eq!(n, 4096),
        WriteResult::Error(e) => panic!("write the overlay: errno {e}"),
    }
    r.fs.test_fail_steps(1);
    assert!(!r.manual.drive(STEP, LIMIT, || r.fs.shutdown()), "the first shutdown leaves the write log");
    let first = r.fs.final_failure().expect("the failure text of the first shutdown");
    assert!(first.contains(slicefs_cli::filesystem::LEASE_STAYS), "{first}");
    r.fs.meta().test_fail_next_log_append();
    r.fs.meta().log_op(b"lost".to_vec());
    r.fs.test_fail_steps(1);
    r.fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply);
    assert!(!r.manual.drive(STEP, LIMIT, || r.fs.shutdown()), "the second shutdown fails too");
    let text = r.fs.final_failure().expect("the failure text of the second shutdown");
    let live = lease_records(&r.mem);
    let Rig { fs, cs, mem, manual: _manual, _scratch } = r;
    drop(fs);
    drop(cs);
    let after = lease_records(&mem);
    eprintln!("a second shutdown with no usable log: {text}; lease records while open {live}, after the drop {after}");
    assert!(text.contains("the write log is not complete") && text.contains("the final commit failed too"), "{text}");
    assert!(!text.contains(slicefs_cli::filesystem::LEASE_STAYS), "no usable log: the text must not say that the lease stays: {text}");
    assert_eq!(live, 1, "the front holds its lease while it is open");
    assert_eq!(after, 0, "no usable log and no commit stay: the drop must give the lease back");
}
