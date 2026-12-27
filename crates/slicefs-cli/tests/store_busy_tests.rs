//! A busy chunk store does not fail a write with EIO (issue #170).
//!
//! When a disk is slow (10 to 40 s per pack in the S7 runs), the uploads of
//! full packs stay in flight. A put that needs one more upload slot waits for
//! one, and after `Tuning::slot_wait` (10 s in a mount) it gives a busy error.
//! A write used to turn that into EIO, and the flusher counted it as a failed
//! step. Now a write request tries again, with the commit gate released
//! between the attempts, until the store is free or `store_busy_limit` has
//! passed; the flusher treats the busy step as "try later".
//!
//! The tests use the in-memory pack storage of the engine, with its pack
//! writes held (the slow disk), a short `slot_wait`, small packs, and the real
//! file system core. Two helper threads fill two packs, so both upload slots
//! wait in the held backend; the next put that fills a pack finds no free
//! slot. No fixed sleeps decide an order: a thread frees the disk when the
//! file system has tried a write again twice, and the writer must go on after it.
//!
//! Each test runs on a `ManualClock` (Phase 45, VT-03): the slot wait of the
//! engine store, the busy retries and their pauses, the busy limit, the park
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
use slicefs_cli::request::{RequestScope, REQUEST_MAX};
use slicefs_cli::retry::{retry_or_park, RetryPark};
use slicefs_traits::metadata::MetadataStore;
use slicefs_cli::handlers::{self as h, CreateResult, DataResult, EmptyResult, EntryResult, WriteResult};
use storage::mem_shared::{MemShared, Switch};
use slicefs_cli::retry::PAUSE_MIN;
use storage_engine::{Clock, ManualClock};

const MIB: usize = 1 << 20;
/// A put that needs a free upload slot waits this long for one before it gives
/// a busy error.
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

/// The file system on an in-memory engine store with small packs and a short
/// slot wait, on a new `ManualClock` (the store gets the clock before the
/// front starts).
fn rig() -> Rig {
    rig_with(|_| {})
}

/// [`rig`] with a change of the tuning of the engine store before it opens.
fn rig_with(tune: impl FnOnce(&mut storage_engine::Tuning)) -> Rig {
    rig_with_wal(tune, None)
}

/// A write log that says it keeps the requests, for the rule of the destroy
/// work (#846: with such a log, a failed store of an open file makes no
/// final commit). It holds nothing: the e2e tests of `slicefs` replay a real
/// log.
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
    let manual = ManualClock::new();
    let mem = Arc::new(MemShared::new());
    // Only an event or the test ends a hold, never real time.
    mem.hold_with_no_cap(true);
    let scratch = tempfile::tempdir().unwrap();
    let mut store = storage_engine::Store::new(mem.clone(), mem.clone(), scratch.path().to_path_buf());
    store.t.pack_bytes = PACK;
    store.t.slot_wait = STORE_WAIT;
    tune(&mut store.t);
    store.clock = manual.clone() as Arc<dyn Clock>;
    let cs = Arc::new(ChunkStore::new(store, metadata::refs::options()).unwrap());
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&cs))));
    let mut meta = DictMetadataStore::new(io.clone());
    if let Some(wal) = wal {
        meta.set_wal(wal);
    }
    let fs = Arc::new(SliceFsFilesystem::new(meta, io, None));
    fs.meta().commit().unwrap();
    Rig { fs, cs, mem, manual, _scratch: scratch }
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

#[test]
fn a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit() {
    let _dog = watchdog();
    let r = rig();
    let (_ino, fh) = create(&r.fs, "stuck", 0);
    let limit = Duration::from_millis(500);
    r.fs.test_set_store_busy_limit(limit);
    // The upper bound: the limit, one more attempt that waits `STORE_WAIT` for
    // a slot, and the steps of the clock. A write that the limit does not end
    // reaches it, and `drive` fails the test.
    let drive_limit = limit + STORE_WAIT * 2 + STEP * 2;
    let stop = AtomicBool::new(false);
    let failed = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed also when an assert below fails.
        let _end = FreeDisk(&r, &stop);
        // The hold ends only when this test ends it: only the limit ends the
        // write. The times are on the manual clock.
        let failed = r.manual.drive(STEP, drive_limit, || {
            for i in 0..PIECES {
                let started = r.manual.now();
                if let WriteResult::Error(e) = request_write(&r.fs, fh, (i * MIB) as u64, &piece(i), 0) {
                    return Some((i, e, started, r.manual.now() - started));
                }
            }
            None
        });
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
        failed
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    let (i, e, at, took) = failed.expect("every write passed with a store that stays busy: the cap was not met");
    assert_eq!(e, libc::EIO, "write {i}: the errno at the limit");
    assert!(took >= limit, "write {i} gave up after {took:?} of the clock, before the limit {limit:?}");
    assert!(r.fs.store_busy_retries() >= 1, "the write did not try again before the limit");
    eprintln!("limit test: write {i} started at {at:?} and gave up after {took:?} of the clock (drive limit {drive_limit:?})");
}

/// Fill the open pack with small objects while the uploads of two packs wait:
/// the put that fills it finds no free slot and gives a busy error after
/// `slot_wait`.
fn fill_to_the_cap(fs: &SliceFsFilesystem) {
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
    let park = RetryPark::start(Arc::new(Progress::default()), r.fs.clock()).unwrap();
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
    let park = RetryPark::start(Arc::new(Progress::default()), r.fs.clock()).unwrap();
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

/// The park on the clock of the mount (Phase 45, VT-01): a parked write gives
/// up with EIO when the manual clock passes the store-busy limit, with no real
/// wait for the limit. The disk stays held, so only the limit ends the write.
/// The engine store is on the same clock: a put waits for an upload slot for
/// `STORE_WAIT` of the clock, also in the first attempt on this thread. So the
/// clock must move while that attempt waits (#434); else the attempt waits
/// until the held pack writes let go by themselves, and no write is parked.
#[test]
fn a_parked_write_gives_up_on_the_manual_clock() {
    let _dog = watchdog();
    let r = rig();
    let manual = r.manual.clone();
    r.fs.test_set_store_busy_limit(Duration::from_secs(2));
    // The park on the clock of the mount, as `mount::start` starts it.
    let park = RetryPark::start(Arc::new(Progress::default()), r.fs.clock()).unwrap();
    let (_ino, fh) = create(&r.fs, "stuck", 0);
    let (tx, rx) = mpsc::channel();
    let stop = AtomicBool::new(false);
    let mut got = None;
    let used = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed also when an assert below fails.
        let _end = FreeDisk(&r, &stop);
        let parked = {
            let _scope = RequestScope::enter(r.fs.clock(), REQUEST_MAX);
            // The first attempt waits for a slot on the clock: a pump moves
            // the clock until the write is parked.
            manual.drive(Duration::from_millis(50), STORE_WAIT * 2, || write_until_parked(&r, &park, fh, 0, &tx, &rx))
        };
        manual.advance(Duration::from_secs(1));
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)), "the parked write ended before the clock passed the busy limit");
        // A retry pass can wait on the clock: wait for the result, not for one advance.
        let used = manual.advance_until(Duration::from_millis(50), Duration::from_secs(10), || match rx.try_recv() {
            Ok(x) => {
                got = Some(x);
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => panic!("the done channel is closed"),
        });
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
        assert!(matches!(got, Some((tag, WriteResult::Error(libc::EIO))) if tag == parked), "the parked write {parked} must end with EIO: {:?}", got.as_ref().map(|g| g.0));
        used
    });
    assert!(r.fs.store_busy_retries() >= 2, "the write did not try again on the retry thread");
    eprintln!("manual clock test: the parked write gave up after {used:?} more of the clock");
    park.close_and_drain(WAIT).expect("the park drains");
}

// ── The destroy work on a busy store (#846) ─────────────────────────────────

/// The slot wait of the destroy tests below.
const DESTROY_STALL: Duration = Duration::from_secs(1);
/// The time after the start of the destroy work at which the disk is free:
/// after the give-up of the store of the first open file (one slot wait),
/// and before a put that starts to wait after that give-up gives up.
const DESTROY_FREE: Duration = Duration::from_millis(1500);

/// Put objects of the small class, then of the ordinary class, until a put
/// of each class meets full upload slots and gives the busy error: the open
/// pack of each class is then at its object cap (packs of four objects).
fn fill_both_classes(fs: &SliceFsFilesystem) {
    for (size, class) in [(512usize, 1u64), (4096, 2)] {
        for i in 0..64u64 {
            match fs.content().put(&filler(1000 + class, i)[..size]) {
                Ok(_) => assert!(i < 63, "no put of {size} bytes met the full slots"),
                Err(e) if chunk_store::is_store_busy(&e) => break,
                Err(e) => panic!("put of {size} bytes: {e}"),
            }
        }
    }
}

/// The rig of the destroy tests: packs of four objects and the slot wait
/// `DESTROY_STALL`. `open.bin` with 2 MiB of written bytes is still open (a
/// forced unmount). Returns the rig and the inode.
fn open_file_at_destroy(wal: Option<Box<dyn metadata::wal::WalStrategy>>) -> (Rig, u64) {
    let r = rig_with_wal(
        |t| {
            t.slot_wait = DESTROY_STALL;
            t.pack_objects = 4;
        },
        wal,
    );
    let (ino, fh) = create(&r.fs, "open.bin", 0);
    for i in 0..2 {
        match request_write(&r.fs, fh, (i * MIB) as u64, &piece(i), 0) {
            WriteResult::Ok(n) => assert_eq!(n as usize, MIB),
            WriteResult::Error(e) => panic!("write {i}: errno {e}"),
        }
    }
    (r, ino)
}

/// What `busy_shutdown` saw.
struct BusyShutdown {
    /// The result of `shutdown` (the final commit was made).
    committed: bool,
    /// The clock time at the start of the destroy work.
    t0: Duration,
    /// The clock time of the destroy work.
    took: Duration,
}

/// The destroy work (`shutdown`) while both upload slots wait in the held
/// disk and the open packs of the small and of the ordinary class are at
/// their object cap, so the put of the store of the open file gives up at
/// the slot wait. A tracked thread frees the disk at `DESTROY_FREE` after the
/// start of the destroy work: after that give-up, and before a put that
/// starts to wait after it gives up. Then the clock moves until the disk is
/// free.
fn busy_shutdown(r: &Rig) -> BusyShutdown {
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let freed = AtomicBool::new(false);
    let got = thread::scope(|s| {
        let helpers = slow_disk(r, s, &stop);
        // The helpers stop and the disk is freed also when an assert fails.
        let _end = EndDisk { r, done: &done, freed: &freed };
        r.manual.drive(STEP, LIMIT, || fill_both_classes(&r.fs));
        let t0 = r.manual.now();
        let (stop, done, freed) = (&stop, &done, &freed);
        let (tracked, is_tracked) = mpsc::channel();
        s.spawn(move || {
            // The clock does not move while this loop runs its pass.
            let _track = r.manual.track("the free of the disk of the busy destroy");
            // Also when a clock wait panics (a failed `drive`).
            let _free = FreeDisk(r, stop);
            tracked.send(()).unwrap();
            while r.manual.now() < t0 + DESTROY_FREE && !done.load(Ordering::SeqCst) {
                r.manual.sleep(STEP);
            }
            stop.store(true, Ordering::SeqCst);
            r.mem.hold_writes(false);
            // An event: the channel disconnects when both helpers have ended.
            for () in helpers.iter() {}
            freed.store(true, Ordering::SeqCst);
        });
        // real time: watchdog: the free thread has its track before the clock moves
        is_tracked.recv_timeout(WAIT).expect("the free thread is tracked");
        let committed = r.manual.drive(STEP, LIMIT, || r.fs.shutdown());
        let took = r.manual.now() - t0;
        r.manual.advance_until(STEP, LIMIT, || freed.load(Ordering::SeqCst));
        BusyShutdown { committed, t0, took }
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    got
}

/// #846: the destroy work meets a busy store and makes no final commit,
/// when the write log keeps the requests.
///
/// A file with written bytes is still open at the destroy (a forced
/// unmount), and its store meets the busy store (see `busy_shutdown`).
/// Before #846 the commit after it was made: it covered the write log, and
/// the bytes of the file were in no commit. Now `shutdown` gives false, the
/// head does not move, and the file stays dirty with all its bytes. A
/// second destroy, with the disk free, commits the file.
#[test]
fn a_busy_finalize_at_destroy_makes_no_final_commit() {
    let _dog = watchdog();
    let (r, ino) = open_file_at_destroy(Some(Box::new(KeepsRequests)));
    let head = r.fs.meta().head_commit();
    let d = busy_shutdown(&r);
    let moved = r.fs.meta().head_commit() != head;
    eprintln!("busy destroy: committed={} took={:?} head moved={moved} failure={:?}", d.committed, d.took, r.fs.final_failure());
    assert!(d.took >= DESTROY_STALL, "the store of the open file did not wait the slot wait: the store was not busy for it ({:?})", d.took);
    assert!(!d.committed, "the final commit was made after the store of an open file failed: it covers the write log of the file");
    assert!(!r.fs.final_commit_ok(), "the file system must keep the failed final commit");
    assert!(!moved, "the head moved: a commit covers the write log");
    assert!(r.fs.has_open_writes(), "the open file must stay dirty after a store that failed");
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
    let d = busy_shutdown(&r);
    let moved = r.fs.meta().head_commit() != head;
    eprintln!("busy destroy, no write log: committed={} took={:?} head moved={moved} failure={:?}", d.committed, d.took, r.fs.final_failure());
    assert!(d.took >= DESTROY_STALL, "the store of the open file did not wait the slot wait ({:?})", d.took);
    assert!(moved, "with no write log the final commit must be made");
    assert!(!d.committed, "a file whose bytes were not stored must fail the unmount");
    let text = r.fs.final_failure().expect("the failure text");
    assert!(text.contains(&format!("inode {ino} (errno ")) && text.contains("no write log"), "{text}");
    assert!(!text.contains("replay"), "no write log: no replay: {text}");
}

/// WR-01 of the #846 review: the busy destroy of
/// `a_busy_finalize_at_destroy_makes_no_final_commit`, after an append of
/// the write log failed (the create record of `hole.bin`): the log has a
/// hole, so only a commit can keep the changes of the mount. The final
/// commit must be made with all that is stored (`hole.bin` was closed after
/// the failed append), `shutdown` gives false, and the failure text names
/// the inode of the open file and says that the log is not complete.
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
    let d = busy_shutdown(&r);
    let moved = r.fs.meta().head_commit() != head;
    let text = r.fs.final_failure();
    eprintln!("busy destroy, failed log append: committed={} took={:?} head moved={moved} failure={text:?}", d.committed, d.took);
    assert!(d.took >= DESTROY_STALL, "the store of the open file did not wait the slot wait ({:?})", d.took);
    assert!(moved, "a log with a hole: the final commit must be made");
    assert!(!d.committed, "a file whose bytes were not stored must fail the unmount");
    let text = text.expect("the failure text");
    assert!(text.contains(&format!("inode {ino} (errno ")) && text.contains("the write log is not complete"), "{text}");
    assert!(!text.contains("replay"), "a log with a hole: no replay: {text}");
    // The next mount opens a new front on the same disk and loads the head.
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
/// each `flush_and_sync` it records the time of the clock of the rig (set
/// in `clock` after the rig is made), so a test sees when the syncs come.
struct ClockAtSync {
    clock: Arc<std::sync::OnceLock<Arc<ManualClock>>>,
    seen: Arc<Mutex<Vec<Duration>>>,
}

impl metadata::wal::WalStrategy for ClockAtSync {
    fn append(&self, _: &metadata::wal::WalEntry) -> Result<metadata::wal::Lsn, metadata::wal::WalError> {
        Ok(metadata::wal::Lsn(1))
    }
    fn write_out(&self, _: metadata::wal::Lsn) -> Result<(), metadata::wal::WalError> {
        Ok(())
    }
    fn flush_and_sync(&self) -> Result<(), metadata::wal::WalError> {
        if let Some(clock) = self.clock.get() {
            self.seen.lock().unwrap().push(clock.now());
        }
        Ok(())
    }
    fn shutdown(&self) -> Result<(), metadata::wal::WalError> {
        Ok(())
    }
}

/// IN-01 of the #846 review: the busy destroy of
/// `a_busy_finalize_at_destroy_makes_no_final_commit`, with a write log that
/// records the time of the clock at each sync. The destroy work must sync
/// the log before the store of the open file waits for a slot (one slot
/// wait): a stop that kills the process in that wait then keeps the records
/// of a buffered log. So the first sync of the destroy work comes at the
/// start of the destroy work. Before the fix the first sync came after the
/// store gave up (one slot wait later).
#[test]
fn a_busy_destroy_syncs_the_write_log_before_the_finalize_waits() {
    let _dog = watchdog();
    let clock = Arc::new(std::sync::OnceLock::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (r, _ino) = open_file_at_destroy(Some(Box::new(ClockAtSync { clock: Arc::clone(&clock), seen: Arc::clone(&seen) })));
    assert!(clock.set(Arc::clone(&r.manual)).is_ok(), "the clock is set once");
    let d = busy_shutdown(&r);
    let seen = seen.lock().unwrap().clone();
    eprintln!("busy destroy, early sync: committed={} start {:?} took={:?}; the clock at each sync: {seen:?}", d.committed, d.t0, d.took);
    assert!(d.took >= DESTROY_STALL, "the store of the open file did not wait the slot wait ({:?})", d.took);
    assert_eq!(seen.first(), Some(&d.t0), "the first sync of the destroy work must come before the store of the open file waits for a slot: {seen:?}");
    assert!(!d.committed, "no final commit after the store of an open file failed");
}

/// The lease records of the store of the rig (a front that is not on a
/// branch keeps its lease in `Space::Lease`).
fn lease_records(mem: &MemShared) -> usize {
    storage::Values::list(mem, storage::Space::Lease, "", None, 1000).expect("list the leases").len()
}

/// #849, a second `shutdown` (a program that embeds SliceFS can call it
/// again). The first one cannot store the open file and leaves the write
/// log, so it keeps the lease. Then an append of the log fails (the log has
/// a hole), and in the second `shutdown` the store of the file and the
/// final commit fail too: no usable log and no commit stay. The drop of the
/// file system must give the lease back. Without the reset of the keep at
/// the start of the destroy work, the keep of the first call stays.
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

// ── A truncate in a replay on a busy store (#847) ───────────────────────────

/// #847: the `Truncate` arm of the replay of a write log. The open with
/// `O_TRUNC` of the arm puts the empty manifest page (a truncate to 0), so it
/// can meet a busy store. Before the fix the arm counted a failed open as a
/// skipped record and went on: the later write of the log went on the old
/// bytes, the replay ended Ok, and the commit after a replay covers the log.
/// The file then kept the old tail and the old size for good.
///
/// Here the file holds 1 MiB. The log has a truncate and a write of 3000
/// bytes. Both upload slots wait in the held disk and the ordinary open pack
/// is at its object count, so the new empty manifest page finds no slot and
/// its put gives up at the slot wait. Half a slot wait later the disk is
/// free (the later puts of the replay work). A truncate that did not replay
/// must fail the replay, so the log stays for the next mount.
#[test]
fn a_busy_truncate_in_a_replay_fails_the_replay() {
    use slicefs_cli::oplog::{self, Op, Record};
    const STALL: Duration = Duration::from_secs(1);
    const FREE_AT: Duration = Duration::from_millis(1500);
    let _dog = watchdog();
    // The ordinary open pack is at its object count when `fill_to_the_cap`
    // ends: a new small node (the empty manifest page) finds no slot.
    let r = rig_with(|t| {
        t.pack_objects = 64;
        t.slot_wait = STALL;
    });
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
    let done = AtomicBool::new(false);
    let freed = AtomicBool::new(false);
    let (replayed, took) = thread::scope(|s| {
        let helpers = slow_disk(&r, s, &stop);
        // The helpers stop and the disk is freed also when an assert fails.
        let _end = EndDisk { r: &r, done: &done, freed: &freed };
        r.manual.drive(STEP, LIMIT, || fill_to_the_cap(&r.fs));
        let t0 = r.manual.now();
        let (r, stop, done, freed) = (&r, &stop, &done, &freed);
        let (tracked, is_tracked) = mpsc::channel();
        s.spawn(move || {
            // The clock does not move while this loop runs its pass.
            let _track = r.manual.track("the free of the disk of the busy truncate");
            let _free = FreeDisk(r, stop);
            tracked.send(()).unwrap();
            while r.manual.now() < t0 + FREE_AT && !done.load(Ordering::SeqCst) {
                r.manual.sleep(STEP);
            }
            stop.store(true, Ordering::SeqCst);
            r.mem.hold_writes(false);
            for () in helpers.iter() {}
            freed.store(true, Ordering::SeqCst);
        });
        // real time: watchdog: the free thread has its track before the clock moves
        is_tracked.recv_timeout(WAIT).expect("the free thread is tracked");
        let replayed = r.manual.drive(STEP, LIMIT, || oplog::replay(&r.fs, &records));
        let took = r.manual.now() - t0;
        r.manual.advance_until(STEP, LIMIT, || freed.load(Ordering::SeqCst));
        (replayed, took)
    });
    let size = r.fs.test_getattr(ino).map(|m| m.size);
    eprintln!("busy truncate in a replay: replay={replayed:?} took={took:?} size={size:?}");
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    assert!(took >= STALL, "no put of the replay waited the slot wait: the store was not busy for the truncate ({took:?})");
    let e = replayed.expect_err("a truncate that did not replay must fail the replay: the log must stay");
    assert!(e.starts_with("write log record 0 (truncate) did not replay: errno 5"), "the error must name the truncate and the errno: {e}");
}

// ── A store read error of the inode in a replay (#847: CR-02, WR-03 of the #846 review) ──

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
