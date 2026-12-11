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
use slicefs_cli::handlers::{self as h, CreateResult, DataResult, EmptyResult, WriteResult};
use storage::mem_shared::{MemShared, Switch};
use storage_engine::{Clock, ManualClock, SystemClock};

const MIB: usize = 1 << 20;
/// A put that needs a free upload slot waits this long for one before it gives
/// a busy error.
const STORE_WAIT: Duration = Duration::from_millis(150);
/// The bytes of a pack. Small, so a few MiB of writes fill the packs.
const PACK: usize = 4 * MIB;
/// Pieces of one MiB, more than the open pack can take: the writes meet it.
const PIECES: usize = PACK / MIB + 6;
const WAIT: Duration = Duration::from_secs(60);

struct Rig {
    fs: Arc<SliceFsFilesystem>,
    mem: Arc<MemShared>,
}

fn rig() -> Rig {
    let mem = Arc::new(MemShared::new());
    let cs = ChunkStore::on_mem_tuned(mem.clone(), metadata::refs::options(), |t| {
        t.pack_bytes = PACK;
        t.slot_wait = STORE_WAIT;
    })
    .unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::new(cs))));
    let fs = Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None));
    fs.meta().commit().unwrap();
    Rig { fs, mem }
}

/// `rig`, with the engine store on `clock` (it gets the clock before the front
/// starts). The scratch directory of the store lives as long as the `TempDir`.
fn rig_on(clock: Arc<dyn Clock>) -> (Rig, tempfile::TempDir) {
    let mem = Arc::new(MemShared::new());
    let scratch = tempfile::tempdir().unwrap();
    let mut store = storage_engine::Store::new(mem.clone(), mem.clone(), scratch.path().to_path_buf());
    store.t.pack_bytes = PACK;
    store.t.slot_wait = STORE_WAIT;
    store.clock = clock;
    let cs = ChunkStore::new(store, metadata::refs::options()).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::new(cs))));
    let fs = Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None));
    fs.meta().commit().unwrap();
    (Rig { fs, mem }, scratch)
}

/// No unbounded wait: abort the process if the test does not end.
fn watchdog() -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    thread::spawn(move || {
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

/// Sets the flag when it drops (also on a panic).
struct SetOnDrop<'a>(&'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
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
/// The helpers end after `stop` is set and the disk lets them go.
fn slow_disk<'s>(r: &'s Rig, s: &'s thread::Scope<'s, '_>, stop: &'s AtomicBool) {
    r.mem.hold_writes(true);
    for h in 0..2u64 {
        s.spawn(move || {
            let mut n = 0;
            while !stop.load(Ordering::SeqCst) {
                // An error is a busy store (a third helper cannot be: only two
                // helpers put): the loop looks at `stop` and goes on.
                let _ = r.fs.content().put(&filler(h, n));
                n += 1;
            }
        });
    }
    let t = Instant::now();
    while r.mem.held_writes() < 2 {
        assert!(t.elapsed() < Duration::from_secs(8), "the uploads of two packs did not park: {}", r.mem.held_writes());
        thread::sleep(Duration::from_millis(2));
    }
    // The hold lets go by itself after 10 s: a test body ends before that.
}

/// Hold the pack writes of the disk and run `body`. The disk finishes its
/// writes as soon as the file system has tried a write again twice after a
/// busy store: an event, not a timer, so a slow machine cannot miss the busy
/// case. If that never happens, the disk is freed after 30 s (the test then
/// fails on its own checks).
fn with_slow_disk<R>(r: &Rig, body: impl FnOnce() -> R) -> R {
    let done = AtomicBool::new(false);
    let out = thread::scope(|s| {
        slow_disk(r, s, &done);
        s.spawn(|| {
            let t = Instant::now();
            while r.fs.store_busy_retries() < 2 && !done.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(30) {
                thread::sleep(Duration::from_millis(5));
            }
            r.mem.hold_writes(false);
        });
        let _end = SetOnDrop(&done);
        body()
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    out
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
    let stop = AtomicBool::new(false);
    let mut failed = None;
    let t = Instant::now();
    thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The hold ends only when this test ends it: only the limit ends the write.
        for i in 0..PIECES {
            let started = Instant::now();
            if let WriteResult::Error(e) = request_write(&r.fs, fh, (i * MIB) as u64, &piece(i), 0) {
                failed = Some((i, e, started.elapsed()));
                break;
            }
        }
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    let (i, e, took) = failed.expect("every write passed with a store that stays busy: the cap was not met");
    assert_eq!(e, libc::EIO, "write {i}: the errno at the limit");
    assert!(took >= limit, "write {i} gave up after {took:?}, before the limit {limit:?}");
    // The held sync never ends: only the limit can end the write, so a wide bound is enough.
    assert!(took < limit + Duration::from_secs(10), "write {i} took {took:?}: the limit does not bound it");
    assert!(r.fs.store_busy_retries() >= 1, "the write did not try again before the limit");
    eprintln!("limit test: write {i} gave up after {took:?}, total {:?}", t.elapsed());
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
        fill_to_the_cap(&r.fs);
        // Any dirty byte is over this budget: the flusher takes the file.
        r.fs.test_set_dirty_budget(1);
        let st = flusher::flush_pass(&r.fs);
        let stats = r.fs.test_flusher_stats();
        // The disk finishes its writes; the cell leaves its back-off and the step publishes.
        stop.store(true, Ordering::SeqCst);
        r.mem.hold_writes(false);
        (st, stats)
    });
    assert!(r.mem.fired(Switch::HoldWrites) > 0, "no pack write was held: the disk was not slow");
    assert_eq!((st.errors, stats.errors), (0, 0), "a busy store counted as a failed step: {st:?}");
    assert_eq!((st.busy, stats.busy), (1, 1), "the busy step was not counted: {st:?}");
    let t = Instant::now();
    while r.fs.test_flusher_stats().published == 0 {
        assert!(t.elapsed() < Duration::from_secs(20), "the flusher did not step the file again: {:?}", r.fs.test_flusher_stats());
        flusher::flush_pass(&r.fs);
        thread::sleep(Duration::from_millis(20));
    }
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

/// With the disk held, a write whose first attempt meets a busy store returns
/// at once (it is parked). The same thread then answers `getattr` while the
/// write waits; this is the case of a mount with one worker, where the thread
/// is the reader. When the disk is free, the write completes with the right
/// content.
#[test]
fn a_parked_write_lets_other_requests_run() {
    let _dog = watchdog();
    let r = rig();
    let park = RetryPark::start(Arc::new(Progress::default()), Arc::new(SystemClock::default())).unwrap();
    let (ino, fh) = create(&r.fs, "parked", 0);
    let (tx, rx) = mpsc::channel();
    let stop = AtomicBool::new(false);
    let parked = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        let parked = write_until_parked(&r, &park, fh, 0, &tx, &rx);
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
    match rx.recv_timeout(WAIT).expect("the parked write completes when the store is free") {
        (tag, WriteResult::Ok(n)) => assert_eq!((tag, n as usize), (parked, MIB)),
        (tag, WriteResult::Error(e)) => panic!("the parked write {tag} failed with errno {e}"),
    }
    assert!(r.fs.store_busy_retries() >= 1, "the write did not meet a busy store");
    // The rest of the file, then the whole content.
    for i in parked + 1..PIECES {
        park_write(&r.fs, &park, i, fh, (i * MIB) as u64, piece(i), tx.clone());
    }
    for i in parked + 1..PIECES {
        match rx.recv_timeout(WAIT).expect("write completes") {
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
    let park = RetryPark::start(Arc::new(Progress::default()), Arc::new(SystemClock::default())).unwrap();
    let (ino, fh) = create(&r.fs, "ordered", 0);
    let (tx, rx) = mpsc::channel();
    let stop = AtomicBool::new(false);
    let parked = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        let parked = write_until_parked(&r, &park, fh, 0, &tx, &rx);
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
    // Both complete, the first one first.
    let mut tags = Vec::new();
    for _ in 0..2 {
        match rx.recv_timeout(WAIT).expect("a parked write completes when the store is free") {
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
    let manual = ManualClock::new();
    let (r, _scratch) = rig_on(manual.clone());
    r.fs.test_set_store_busy_limit(Duration::from_secs(2));
    // The park on the clock of the mount, as `mount::start` starts it.
    let park = RetryPark::start(Arc::new(Progress::default()), r.fs.clock()).unwrap();
    let (_ino, fh) = create(&r.fs, "stuck", 0);
    let (tx, rx) = mpsc::channel();
    let stop = AtomicBool::new(false);
    let mut got = None;
    let used = thread::scope(|s| {
        slow_disk(&r, s, &stop);
        // The helpers stop also when an assert below fails.
        let _end = SetOnDrop(&stop);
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
