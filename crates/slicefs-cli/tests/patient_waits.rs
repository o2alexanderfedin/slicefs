//! The criterion tests of Phase 69 on a real store, with real pack uploads.
//!
//! The file system core runs on an engine store with the in-memory pack
//! storage (`MemShared`) and small packs, on a `ManualClock`. Each thread
//! that puts in a test has a short hand-back (`RIG_HAND_BACK`): a `HandBack`
//! scope on the thread, or a park with that `slot_yield`. The pack writes of the disk are held (a slow disk); the
//! progress of the store is the end of a real pack upload: the test ends the
//! hold, an upload ends, and `Store.progress` goes up. Each test was red on
//! the phase base (commit `09609318`): there a wait ended with EIO at a
//! fixed limit while uploads still ended. The plan named in the ignore text
//! of a test makes it green and removes the ignore.
//!
//! Real time is used only as the bound of an event wait.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chunk_store::ChunkStore;
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers::{self as h, CreateResult, DataResult, EmptyResult, WriteResult};
use slicefs_cli::pool::Progress;
use slicefs_cli::retry::{retry_or_park, RetryPark};
use slicefs_traits::metadata::MetadataStore;
use storage::mem_shared::{MemShared, Switch};
use storage_engine::{Clock, HandBack, LoopTrack, ManualClock};

const MIB: usize = 1 << 20;
const KIB: usize = 1 << 10;
/// The short hand-back of each thread that puts in these tests: a put that
/// waits for a free upload slot gives a busy error after it.
const RIG_HAND_BACK: Duration = Duration::from_millis(150);
/// The bytes of a pack. Small, so a few MiB of writes fill the packs.
const PACK: usize = 4 * MIB;
/// Pieces of one MiB, more than the open pack can take: the writes meet it.
const PIECES: usize = PACK / MIB + 6;
/// The no-progress limit of every wait: the default `mount.stall_limit`.
const LIMIT: Duration = slicefs_cli::config::STALL_LIMIT_DEFAULT;
/// The step of each drive and advance of the clock.
const STEP: Duration = Duration::from_secs(1);
/// The step of the clock while the script looks for the end of a busy attempt.
const LOOK: Duration = Duration::from_millis(10);
/// The real-time bound of a wait for an event that comes soon in a passing run.
const EVENT: Duration = Duration::from_secs(20);
/// No test of this file runs longer than this in real time.
const WAIT: Duration = Duration::from_secs(120);

struct Rig {
    fs: Arc<SliceFsFilesystem>,
    mem: Arc<MemShared>,
    /// The clock of the engine store and of the file system.
    manual: Arc<ManualClock>,
    /// The progress count of the store (+1 at each end of a pack upload).
    progress: Arc<AtomicU64>,
    /// The scratch directory of the store.
    _scratch: tempfile::TempDir,
}

/// The file system on an in-memory engine store with small packs, on a new
/// `ManualClock` (the store gets the clock before the
/// front starts).
fn rig() -> Arc<Rig> {
    let manual = ManualClock::new();
    let mem = Arc::new(MemShared::new());
    // Only an event or the test ends a hold, never real time.
    mem.hold_with_no_cap(true);
    let scratch = tempfile::tempdir().unwrap();
    let mut store = storage_engine::Store::new(mem.clone(), mem.clone(), scratch.path().to_path_buf());
    store.t.pack_bytes = PACK;
    store.clock = manual.clone() as Arc<dyn Clock>;
    let progress = Arc::clone(&store.progress);
    let cs = ChunkStore::new(store, metadata::refs::options()).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::new(cs))));
    let fs = Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None));
    fs.meta().commit().unwrap();
    Arc::new(Rig { fs, mem, manual, progress, _scratch: scratch })
}

impl Rig {
    fn uploads_ended(&self) -> u64 {
        self.progress.load(Ordering::Acquire)
    }
}

/// No unbounded wait: abort the process if the test does not end.
fn watchdog() -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    thread::spawn(move || {
        // real time: watchdog: the real-time bound of a test that hangs
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(WAIT) {
            eprintln!("patient_waits watchdog: no finish after {} s", WAIT.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// Wait in real time until `cond` is true; fail the test after `EVENT`.
fn until(what: &str, mut cond: impl FnMut() -> bool) {
    let t = Instant::now();
    while !cond() {
        assert!(t.elapsed() < EVENT, "no event: {what}");
        // real time: event poll: a state of another thread or of the test backend (no event)
        thread::sleep(Duration::from_millis(1));
    }
}

/// The next message of `rx`; fail the test after `EVENT`.
fn recv<T>(rx: &mpsc::Receiver<T>, what: &str) -> T {
    rx.recv_timeout(EVENT).unwrap_or_else(|e| panic!("no event: {what}: {e}"))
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

/// Incompressible bytes for a helper (`n` of helper `h`), 256 KiB.
fn filler(h: u64, n: u64) -> Vec<u8> {
    let mut x = (h * 1_000_003 + n + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..256 * KIB)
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
    let _hand_back = HandBack::enter(Some(RIG_HAND_BACK));
    let admit = fs.throttle_write();
    h::handle_write_retrying(fs, || {
        let _op = fs.gate_shared();
        h::handle_write_admitted(fs, fh, offset, data, flags, admit)
    })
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

/// The slow disk: the pack writes are held, and `n` helper threads put until
/// each one waits in a held upload, so `n` upload slots of the front wait in
/// the backend. The helpers are not tracked by the clock (they block in the
/// backend). `free` (or the drop) stops the helpers and ends the hold.
struct Disk {
    rig: Arc<Rig>,
    stop: Arc<AtomicBool>,
    helpers: Vec<JoinHandle<()>>,
}

impl Disk {
    fn hold(rig: &Arc<Rig>, n: usize) -> Disk {
        rig.mem.hold_writes(true);
        let stop = Arc::new(AtomicBool::new(false));
        let helpers = (0..n as u64)
            .map(|h| {
                let (r, stop) = (Arc::clone(rig), Arc::clone(&stop));
                thread::spawn(move || {
                    // A put that finds no free slot gives up quickly.
                    let _hand_back = HandBack::enter(Some(RIG_HAND_BACK));
                    let mut n = 0;
                    while !stop.load(Ordering::SeqCst) {
                        // An error is a busy store: the loop looks at `stop` and goes on.
                        let _ = r.fs.content().put(&filler(h, n));
                        n += 1;
                    }
                })
            })
            .collect();
        until("the uploads reached the held disk", || rig.mem.held_writes() >= n);
        Disk { rig: Arc::clone(rig), stop, helpers }
    }

    /// Stop the helpers, end the hold and wait until the helpers ended (a
    /// helper ends only after its put, and so its upload, ended).
    fn free(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.rig.mem.hold_writes(false);
        let helpers = std::mem::take(&mut self.helpers);
        until("the helpers of the disk ended", || helpers.iter().all(JoinHandle::is_finished));
        for h in helpers {
            h.join().expect("a helper of the disk panicked");
        }
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        if !self.helpers.is_empty() {
            self.free();
        }
    }
}

/// The events of a test on the clock: a thread that is a tracked loop of the
/// clock sleeps to each time (absolute virtual time) and runs its event. The
/// clock does not pass an event time before the event ran. It returns when
/// the thread has its track.
fn script(rig: &Rig, events: Vec<(Duration, Box<dyn FnOnce() + Send>)>) -> Script {
    let clock = rig.fs.clock();
    let (ready_tx, ready) = mpsc::channel();
    let done = Arc::new(AtomicBool::new(false));
    let set = Arc::clone(&done);
    let h = thread::spawn(move || {
        let _track = clock.track("the script of patient_waits");
        ready_tx.send(()).ok();
        for (at, event) in events {
            let now = clock.now();
            if at > now {
                clock.sleep(at - now);
            }
            event();
        }
        // Still a tracked loop: the clock cannot move before this store.
        set.store(true, Ordering::SeqCst);
    });
    recv(&ready, "the script has its track on the clock");
    (done, h)
}

/// The thread of a script, and its flag that is set after the last event,
/// before the track of the thread ends.
type Script = (Arc<AtomicBool>, JoinHandle<()>);

/// Move the clock until the script has run its last event, then wait for
/// its end. Not `is_finished` alone as the condition: after its track ends,
/// the thread still exits in real time, which the clock does not see, so the
/// clock could run to the limit before `is_finished` is true.
fn finish(rig: &Rig, (done, h): Script) {
    rig.manual.advance_until(STEP, 3 * LIMIT, || done.load(Ordering::SeqCst) || h.is_finished());
    until("the script thread ended", || h.is_finished());
    h.join().expect("the script ended with no panic");
}

/// Fill the open pack with small objects while both upload slots wait: the
/// put that fills it finds no free slot and gives a busy error after
/// `RIG_HAND_BACK`, its hand-back (on the clock). Then the next put of the writer also needs a
/// slot: the store stays busy for it.
fn fill_open_pack(r: &Rig, seed: u64) {
    let _hand_back = HandBack::enter(Some(RIG_HAND_BACK));
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for i in 0u64.. {
        let obj: Vec<u8> = (0..4096)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        if let Err(e) = r.fs.content().put(&obj) {
            assert!(chunk_store::is_store_busy(&e), "put {i}: {e}");
            return;
        }
        assert!(i < (PACK / 4096) as u64 + 8, "the store never met the cap");
    }
}

/// One round of real uploads, as an event of a script: the held uploads end
/// (the store makes progress), then the hold comes back, the helpers fill
/// both upload slots again, and the open pack is filled to the cap (the
/// helpers leave it with room, and the writer would then not meet a busy
/// store). The round starts just after a busy attempt of
/// the writer ended (the count of busy retries moved): the writer then
/// sleeps its pause (50 ms or more) on the clock, which does not move in
/// the round, so it cannot take a slot that the round frees. With no busy
/// attempt for 5 s of the clock (the writer has ended), the round runs
/// anyway.
fn upload_round(r: &Rig, seed: u64) {
    let seen = r.fs.store_busy_retries();
    for _ in 0..500 {
        if r.fs.store_busy_retries() != seen {
            break;
        }
        r.manual.sleep(LOOK);
    }
    let before = r.uploads_ended();
    r.mem.hold_writes(false);
    until("a held upload ended", || r.uploads_ended() != before);
    r.mem.hold_writes(true);
    until("the helpers fill both upload slots again", || r.mem.held_writes() >= 2);
    fill_open_pack(r, seed);
}

/// The disk script of the busy tests: a round of real uploads at 50 s and
/// at 100 s (past the old 60 s busy window and 120 s request limit with
/// no 60 s gap), then the disk is free at 130 s.
fn busy_script(r: &Arc<Rig>, disk: Disk) -> Script {
    let (a, b) = (Arc::clone(r), Arc::clone(r));
    let mut disk = disk;
    script(
        r,
        vec![
            (Duration::from_secs(50), Box::new(move || upload_round(&a, 50))),
            (Duration::from_secs(100), Box::new(move || upload_round(&b, 100))),
            (Duration::from_secs(130), Box::new(move || disk.free())),
        ],
    )
}

/// WAIT-01 on a real store: the holder of a step waits for a real pack
/// upload that takes 40 s of the clock (its push hook sleeps on the clock
/// until the progress count of the store moves). At 40 s the disk lets the
/// upload end. The waiter on the second handle gets no EIO, and both writes
/// read back. On the base: EIO at 15 s.
#[test]
fn a_step_waiter_gets_no_eio_while_a_real_pack_upload_takes_40_s() {
    let _dog = watchdog();
    let r = rig();
    let fs = &r.fs;
    let (ino, fh) = fs.test_create(1, "held", 0o644, 0, 0, 0).unwrap();
    let first = piece(0)[..64 * KIB].to_vec();
    assert_eq!(fs.test_write(fh, 0, &first), Ok(first.len() as u32));
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    // One pack upload waits in the held disk.
    let mut disk = Disk::hold(&r, 1);
    let (parked_tx, parked) = mpsc::channel::<()>();
    let (once, parked_tx, clock, p) = (AtomicBool::new(true), Mutex::new(parked_tx), fs.clock(), Arc::clone(&r.progress));
    fs.test_set_push_hook(Some(Arc::new(move || {
        if once.swap(false, Ordering::SeqCst) {
            let seen = p.load(Ordering::Acquire);
            parked_tx.lock().unwrap().send(()).ok();
            // The step waits for the upload: until the store moves.
            while p.load(Ordering::Acquire) == seen {
                clock.sleep(STEP);
            }
        }
    })));
    let holder = piece(1)[..64 * KIB].to_vec();
    let (result_tx, result) = mpsc::channel();
    let (fs2, data, clock) = (Arc::clone(fs), holder.clone(), fs.clock());
    let holder_thread = thread::spawn(move || {
        // The clock waits for the holder while it runs (not while it sleeps in the hook).
        let _track: Option<Box<dyn LoopTrack>> = clock.track("the holder of the step");
        result_tx.send(fs2.test_write(fh, 64 * KIB as u64, &data)).ok();
    });
    recv(&parked, "the holder step reached its I/O phase");
    let free_at = Duration::from_secs(40);
    let script = script(&r, vec![(free_at, Box::new(move || disk.free()))]);
    let waiter = piece(2)[..64 * KIB].to_vec();
    let got = r.manual.drive(STEP, 2 * LIMIT, || fs.test_write(other, 128 * KIB as u64, &waiter));
    let at = r.manual.now();
    finish(&r, script);
    let mut held = None;
    r.manual.advance_until(STEP, LIMIT, || {
        held = held.take().or_else(|| result.try_recv().ok());
        held.is_some()
    });
    holder_thread.join().expect("the holder thread");
    fs.test_set_push_hook(None);
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    assert_eq!(got, Ok(waiter.len() as u32), "the waiter got {got:?} at {at:?}: it must wait while the upload takes 40 s");
    assert!(at >= free_at, "the waiter ended at {at:?}, before the upload ended at {free_at:?}");
    assert_eq!(held, Some(Ok(holder.len() as u32)), "the holder write");
    let mut model = first;
    model.extend_from_slice(&holder);
    model.extend_from_slice(&waiter);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "both writes read back");
}

/// WAIT-03 on a real store: a blocking write retry (no scope) meets a store
/// whose upload slots stay full. At 50 s and at 100 s real uploads end
/// (progress), and the slots fill again; at 130 s the disk is free. The
/// write gets no EIO (not at 60 s, not at 120 s) and the file reads back.
/// On the base: EIO 60 s after the first busy attempt.
#[test]
fn a_blocking_write_retry_waits_while_real_uploads_end() {
    let _dog = watchdog();
    let r = rig();
    let (ino, fh) = create(&r.fs, "big", 0);
    let disk = Disk::hold(&r, 2);
    let script = busy_script(&r, disk);
    let fs = Arc::clone(&r.fs);
    let failed = r.manual.drive(STEP, 3 * LIMIT, || {
        for i in 0..PIECES {
            if let WriteResult::Error(e) = request_write(&fs, fh, (i * MIB) as u64, &piece(i), 0) {
                return Some((i, e, fs.clock().now()));
            }
        }
        None
    });
    let at = r.manual.now();
    finish(&r, script);
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    assert!(r.fs.store_busy_retries() >= 2, "no write met a busy store: the test did not run the case");
    assert_eq!(failed, None, "a write failed (piece, errno, time) while real uploads ended");
    assert!(at >= Duration::from_secs(130), "the writes ended at {at:?}, before the disk was free at 130 s");
    check_content(&r.fs, ino, PIECES);
    let _op = r.fs.gate_shared();
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok));
}

/// One write request as the FUSE job does it with the park: the first attempt
/// on this thread; if the store is busy, the request is parked and this
/// returns. `done` gets the tag and the result, on this thread or on the retry
/// thread.
fn park_write(fs: &Arc<SliceFsFilesystem>, park: &RetryPark, tag: usize, fh: u64, data: Vec<u8>, done: mpsc::Sender<(usize, WriteResult)>) {
    let offset = (tag * MIB) as u64;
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
        move |r| done.send((tag, r)).unwrap_or(()),
    );
}

/// Write pieces from `first` on until one write is parked (no reply yet).
/// Returns the index of the parked piece.
fn write_until_parked(r: &Rig, park: &RetryPark, fh: u64, tx: &mpsc::Sender<(usize, WriteResult)>, rx: &mpsc::Receiver<(usize, WriteResult)>) -> usize {
    for i in 0..PIECES {
        park_write(&r.fs, park, i, fh, piece(i), tx.clone());
        match rx.try_recv() {
            Ok((tag, WriteResult::Ok(n))) => assert_eq!((tag, n as usize), (i, MIB), "write {i}"),
            Ok((_, WriteResult::Error(e))) => panic!("write {i} failed with errno {e}"),
            Err(mpsc::TryRecvError::Empty) => return i,
            Err(mpsc::TryRecvError::Disconnected) => panic!("the done channel is closed"),
        }
    }
    panic!("no write of {PIECES} MiB met a busy store: the test did not run the case");
}

/// WAIT-02 on a real store: a write whose first attempt meets the busy store
/// is parked (no scope). The disk script of
/// `a_blocking_write_retry_waits_while_real_uploads_end` runs: real uploads
/// end at 50 s and 100 s, the disk is free at 130 s. The parked write
/// completes with no EIO after 130 s, and the file reads back. On the base:
/// EIO 60 s after the first attempt.
#[test]
fn a_parked_write_waits_while_real_uploads_end() {
    let _dog = watchdog();
    let r = rig();
    let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &r.fs).unwrap().with_slot_yield(Some(RIG_HAND_BACK));
    let (ino, fh) = create(&r.fs, "parked", 0);
    let (tx, rx) = mpsc::channel();
    let disk = Disk::hold(&r, 2);
    // The first attempts wait for a slot on the clock, until one write is parked.
    let parked = r.manual.drive(STEP, LIMIT, || write_until_parked(&r, &park, fh, &tx, &rx));
    let script = busy_script(&r, disk);
    let mut got = None;
    r.manual.advance_until(STEP, 3 * LIMIT, || {
        got = got.take().or_else(|| rx.try_recv().ok());
        got.is_some()
    });
    let at = r.manual.now();
    finish(&r, script);
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    match got {
        Some((tag, WriteResult::Ok(n))) => assert_eq!((tag, n as usize), (parked, MIB), "the parked write"),
        Some((tag, WriteResult::Error(e))) => panic!("the parked write {tag} failed with errno {e} at {at:?}"),
        None => unreachable!(),
    }
    assert!(at >= Duration::from_secs(130), "the parked write completed at {at:?}, before the disk was free at 130 s");
    // The rest of the file, then the whole content.
    r.manual.drive(STEP, LIMIT, || {
        for i in parked + 1..PIECES {
            park_write(&r.fs, &park, i, fh, piece(i), tx.clone());
        }
    });
    let mut rest = Vec::new();
    r.manual.advance_until(STEP, LIMIT, || {
        while let Ok(x) = rx.try_recv() {
            rest.push(x);
        }
        rest.len() >= PIECES - parked - 1
    });
    for (tag, res) in rest {
        assert!(matches!(res, WriteResult::Ok(n) if n as usize == MIB), "write {tag}: {res:?}");
    }
    check_content(&r.fs, ino, PIECES);
    park.close_and_drain(WAIT).expect("the park drains");
    let _op = r.fs.gate_shared();
    assert!(matches!(h::handle_release(&r.fs, ino, fh), EmptyResult::Ok));
}
