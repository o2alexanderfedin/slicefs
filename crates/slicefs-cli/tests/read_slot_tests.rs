//! The decoded-chunk slot of an inode (READ-04, Phase 55): all the readers
//! of an inode share one slot, so a second READ in flight on the inode uses
//! the chunk that the first one fetched and checked, with no reader lock and
//! no second fetch. Requests go through the handlers, as the FUSE callbacks
//! call them.

pub mod common;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::{ChunkProfile, ChunkStore};
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers::{self as h, CreateResult, DataResult, EmptyResult, OpenResult, WriteResult};
use slicefs_traits::metadata::MetadataStore;
use storage_engine::Buffers;
use tempfile::TempDir;

const S_IFREG: u32 = 0o100_000;
const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;
/// The READ of the tests (the Linux FUSE `max_read` of the mount).
const READ: usize = 128 * KIB;

/// A file system on a directory store with the chunk profile `profile` and
/// the read buffers `buffers`, and the content store of the file system
/// (for its read counters and its slots).
fn new_fs(store: &Path, profile: ChunkProfile, buffers: Buffers) -> (SliceFsFilesystem, Arc<ChunkStore>) {
    new_fs_with(store, profile, Arc::new(buffers))
}

/// [`new_fs`] with buffers that a caller shares (for example those of an
/// `App`).
fn new_fs_with(store: &Path, profile: ChunkProfile, buffers: Arc<Buffers>) -> (SliceFsFilesystem, Arc<ChunkStore>) {
    let opts = chunk_store::Options { profile, ..metadata::refs::options() };
    let mut es = chunk_store::engine::dir_store(store).unwrap();
    es.buffers = buffers;
    let es = ChunkStore::prepare(es, &opts).unwrap();
    let (writer, log) = common::open_log(&es, &common::branch(), &store.join("local"));
    let cs = Arc::new(ChunkStore::on_branch(es, writer, opts).unwrap());
    let wal = create_wal(WalConfig::PerOp, Arc::new(log)).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new(store, Arc::clone(&cs))));
    let mut meta = DictMetadataStore::new(io.clone());
    meta.set_wal(wal);
    let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
    fs.meta().commit().unwrap();
    (fs, cs)
}

/// The profile of 1 MiB / 4 MiB / 16 MiB chunks.
fn big_profile() -> ChunkProfile {
    ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap()
}

/// Bytes that do not compress, from a xorshift stream.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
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
    match h::handle_create(fs, 1, name, S_IFREG | 0o644, 0o022, (501, 20), libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    }
}

fn write(fs: &SliceFsFilesystem, fh: u64, bytes: &[u8]) {
    for (i, piece) in bytes.chunks(MIB).enumerate() {
        assert!(matches!(h::handle_write(fs, fh, (i * MIB) as u64, piece), WriteResult::Ok(_)), "write fh {fh}");
    }
}

fn open(fs: &SliceFsFilesystem, ino: u64, flags: i32) -> u64 {
    match h::handle_open(fs, ino, flags) {
        OpenResult::Ok(fh, _) => fh,
        OpenResult::Error(e) => panic!("open {ino}: errno {e}"),
    }
}

fn release(fs: &SliceFsFilesystem, ino: u64, fh: u64) {
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok), "release fh {fh}");
}

fn read(fs: &SliceFsFilesystem, ino: u64, off: usize, size: usize) -> Vec<u8> {
    match h::handle_read(fs, ino, off as u64, size as u32) {
        DataResult::Ok(d) => d,
        DataResult::Error(e) => panic!("read {ino}: errno {e}"),
    }
}

/// A closed file `name` with the bytes `data`, written in 1 MiB pieces.
fn put(fs: &SliceFsFilesystem, name: &str, data: &[u8]) -> u64 {
    let (ino, fh) = create(fs, name);
    write(fs, fh, data);
    release(fs, ino, fh);
    ino
}

/// [`put`], then a commit.
fn file(fs: &SliceFsFilesystem, name: &str, data: &[u8]) -> u64 {
    let ino = put(fs, name, data);
    fs.meta().commit().unwrap();
    ino
}

/// The bound of a wait for an event of another thread of a test: a guard
/// against a hang, not a check of a time (as `LIMIT` of follow_tests).
const LIMIT: Duration = Duration::from_secs(60);

/// A pool that parks the first take of a big buffer (the fetch of a chunk of
/// 1 MiB or more) once it is armed, until the test lets it go.
struct GatePool {
    inner: Arc<dyn storage_engine::BufferPool>,
    armed: AtomicBool,
    parked: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    go: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl storage_engine::Shrink for GatePool {
    fn name(&self) -> &'static str {
        "gate"
    }

    fn shrink_to(&self, keep: usize) -> usize {
        self.inner.shrink_to(keep)
    }
}

impl storage_engine::BufferPool for GatePool {
    fn take(&self, min_len: usize) -> Vec<u8> {
        if min_len >= MIB && self.armed.swap(false, Ordering::SeqCst) {
            if let Some(tx) = self.parked.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.go.lock().unwrap().take() {
                // real time: watchdog: the parked take goes on by itself after LIMIT, so a test that fails does not hang
                let _ = rx.recv_timeout(LIMIT);
            }
        }
        self.inner.take(min_len)
    }

    fn give(&self, buf: Vec<u8>) {
        self.inner.give(buf)
    }

    fn stats(&self) -> storage_engine::BufferStats {
        self.inner.stats()
    }
}

/// CONTEXT [Proof]: two READs in flight on one inode of a store with 16 MiB
/// chunks that both miss its first chunk. A holds the per-inode reader and
/// is parked inside its fetch of the chunk (the take of its read buffer);
/// B finds the reader busy, forks the seed and needs the same chunk. With a
/// slot, B waits for the fetch of A and uses its chunk; with no slot, B
/// fetches the chunk itself and is done while A is still parked. No cold
/// reader is opened. Returns the growth of `decodes`, of the slot hits and
/// of the slot waits.
fn two_reads_in_flight(pool: Arc<dyn storage_engine::BufferPool>, slot_bytes: usize) -> (u64, u64, u64) {
    let (parked_tx, parked_rx) = channel::<()>();
    let (go_tx, go_rx) = channel::<()>();
    let gate = Arc::new(GatePool { inner: pool, armed: AtomicBool::new(false), parked: Mutex::new(Some(parked_tx)), go: Mutex::new(Some(go_rx)) });
    let buffers = Buffers::with_slots(gate.clone(), Arc::new(storage_engine::Slots::new(slot_bytes)));
    let dir = TempDir::new().unwrap();
    let (fs, cs) = new_fs(dir.path(), big_profile(), buffers);
    let data = noise(24 * MIB, 5);
    let ino = file(&fs, "big", &data);
    // Every chunk but the last is at least 1 MiB, so [0, 256 KiB) is in the
    // first chunk. The warm read (of the tail) makes the entry and its seed.
    let tail = data.len() - READ;
    assert!(read(&fs, ino, tail, READ) == data[tail..], "warm read");
    let cold = fs.test_cold_reader_opens();
    let slots = Arc::clone(cs.buffers().slots());
    let (decodes, before) = (cs.read_counters().decodes, slots.stats());
    gate.armed.store(true, Ordering::SeqCst);
    let fs = &fs;
    let b_done = AtomicBool::new(false);
    let (a, b) = std::thread::scope(|sc| {
        let a = sc.spawn(|| read(fs, ino, 0, READ));
        parked_rx.recv_timeout(LIMIT).expect("A parked inside its fetch");
        let b = sc.spawn(|| {
            let out = read(fs, ino, READ, READ);
            b_done.store(true, Ordering::SeqCst);
            out
        });
        // B waits for the fetch of A (a slot), or B is done (no slot).
        let end = std::time::Instant::now() + LIMIT;
        while slots.stats().waits == before.waits && !b_done.load(Ordering::SeqCst) {
            assert!(std::time::Instant::now() < end, "B neither waited nor finished: {}", slots.stats());
            // real time: event poll: the wait of B or its end, on another thread of the test
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = go_tx.send(());
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!(a == data[..READ], "A's read");
    assert!(b == data[READ..2 * READ], "B's read");
    assert_eq!(fs.test_cold_reader_opens(), cold, "B forked the seed: no cold reader");
    let after = slots.stats();
    (cs.read_counters().decodes - decodes, after.hits - before.hits, after.waits - before.waits)
}

fn class_pool() -> Arc<dyn storage_engine::BufferPool> {
    Arc::new(storage_engine::ByteClasses::new("test", &storage_engine::BUFFER_CLASSES, storage_engine::DEFAULT_BUFFER_BYTES))
}

#[test]
fn two_reads_in_flight_that_miss_one_chunk_decode_it_once() {
    let (decodes, hits, waits) = two_reads_in_flight(class_pool(), storage_engine::DEFAULT_SLOT_BYTES);
    assert_eq!(decodes, 1, "A fetched the chunk, B used it");
    assert_eq!((hits, waits), (1, 1), "B waited for the fetch of A and got its chunk");
}

#[test]
fn two_reads_in_flight_with_no_slot_decode_twice() {
    let (decodes, hits, waits) = two_reads_in_flight(Arc::new(storage_engine::NoBuffers::new()), 0);
    assert_eq!(decodes, 2, "with no slot each READ fetches the chunk");
    assert_eq!((hits, waits), (0, 0));
}

/// The key `pools` off (the buffers that `App` picks for it) keeps the
/// decoded-chunk slot: the buffers are plain allocations, but a chunk larger
/// than the READ is fetched and checked once, and the next READs inside it
/// are slot hits. Before R1 a reader kept its last chunk in every config, so
/// `pools = off` must not fetch a big chunk again for each READ.
#[test]
fn pools_off_decodes_a_big_chunk_once_across_reads() {
    let dir = TempDir::new().unwrap();
    let app = slicefs_cli::App::new(slicefs_cli::Config::builder().pools(false).build().unwrap()).unwrap();
    let (fs, cs) = new_fs_with(dir.path(), big_profile(), app.buffers());
    let data = noise(24 * MIB, 11);
    let ino = file(&fs, "big", &data);
    // Every chunk but the last is at least 1 MiB, so the first 8 READs of
    // 128 KiB are inside the first chunk.
    let (decodes, slots) = (cs.read_counters().decodes, slot_stats(&cs));
    for k in 0..8 {
        assert!(read(&fs, ino, k * READ, READ) == data[k * READ..(k + 1) * READ], "READ {k}");
    }
    let s = slot_stats(&cs);
    assert_eq!(cs.read_counters().decodes - decodes, 1, "the first chunk is fetched and checked once: {s}");
    assert_eq!((s.hits - slots.hits, s.misses - slots.misses), (7, 1), "{s}");
    assert_eq!(cs.buffers().stats().pool.hits, 0, "pools off: no buffer is reused");
}

/// A reader opened again for a new content of the inode keeps the slot of
/// the inode: a chunk id names its checked bytes, so the first chunk, which
/// a write at the end of the file does not change, stays a hit.
#[test]
fn a_new_content_keeps_the_slot_of_the_inode() {
    let dir = TempDir::new().unwrap();
    let (fs, cs) = new_fs(dir.path(), big_profile(), Buffers::pooled());
    let mut data = noise(24 * MIB, 7);
    let ino = file(&fs, "big", &data);
    // A read handle stays open, so the release of the write handle is not
    // the last close (which frees the slot).
    let ro = open(&fs, ino, libc::O_RDONLY);
    assert!(read(&fs, ino, 0, READ) == data[..READ], "the first chunk goes into the slot");

    let fh = open(&fs, ino, libc::O_RDWR);
    let patch = noise(READ, 8);
    let at = data.len() - MIB;
    assert!(matches!(h::handle_write(&fs, fh, at as u64, &patch), WriteResult::Ok(_)));
    data[at..at + READ].copy_from_slice(&patch);
    release(&fs, ino, fh);
    fs.meta().commit().unwrap();

    let (cold, decodes) = (fs.test_cold_reader_opens(), cs.read_counters().decodes);
    assert!(read(&fs, ino, READ, READ) == data[READ..2 * READ], "a READ of the new content");
    assert_eq!(fs.test_cold_reader_opens(), cold + 1, "the reader was opened again for the new content");
    assert_eq!(cs.read_counters().decodes, decodes, "the first chunk came from the slot of the inode");
    assert!(read(&fs, ino, at, READ) == patch, "the new bytes");
    release(&fs, ino, ro);
}

/// Review IN-03 of plan 55-07: the first READ of an inode makes one slot
/// owner, the one of the inode. Before, `FileReader::open` made an owner of
/// its own, which `with_slot` dropped at once (a lock of the slots table for
/// nothing).
#[test]
fn a_cold_open_makes_one_slot_owner() {
    let dir = TempDir::new().unwrap();
    let (fs, cs) = new_fs(dir.path(), ChunkProfile::DEFAULT, Buffers::pooled());
    let data = noise(64 * KIB, 17);
    let ino = file(&fs, "f", &data);
    let owners = cs.buffers().slots().owners_made();
    assert!(read(&fs, ino, 0, 1024) == data[..1024]);
    assert_eq!(cs.buffers().slots().owners_made(), owners + 1, "one owner for the inode");
}

/// A READ of 1 KiB: every chunk of the default 4/8/32 KiB profile is larger,
/// so the slot keeps the chunk of the READ.
const SMALL: usize = KIB;

/// A file system with the default chunk profile and pooled buffers.
fn small_fs(store: &Path) -> (SliceFsFilesystem, Arc<ChunkStore>) {
    new_fs(store, ChunkProfile::DEFAULT, Buffers::pooled())
}

fn slot_stats(cs: &ChunkStore) -> storage_engine::SlotStats {
    cs.buffers().slots().stats()
}

/// CONTEXT [Slot] idle trim: the slot of an inode stays while a handle of it
/// is open and goes at its last release.
#[test]
fn the_last_release_frees_the_slot() {
    let dir = TempDir::new().unwrap();
    let (fs, cs) = small_fs(dir.path());
    let data = noise(64 * KIB, 9);
    let ino = file(&fs, "f", &data);
    let h1 = open(&fs, ino, libc::O_RDONLY);
    let h2 = open(&fs, ino, libc::O_RDONLY);
    assert!(read(&fs, ino, 0, SMALL) == data[..SMALL]);
    assert!(slot_stats(&cs).held >= 1, "the chunk is kept: {}", slot_stats(&cs));
    release(&fs, ino, h1);
    assert!(slot_stats(&cs).held >= 1, "h2 is open: {}", slot_stats(&cs));
    release(&fs, ino, h2);
    let st = slot_stats(&cs);
    assert_eq!((st.held, st.held_bytes), (0, 0), "the last release frees the slot: {st}");
    // The next READ fetches the chunk again and keeps it again.
    assert!(read(&fs, ino, SMALL, SMALL) == data[SMALL..2 * SMALL]);
    assert_eq!(slot_stats(&cs).held, 1);
}

/// CONTEXT [Slot] memory bound and idle trim: the readers map keeps at most
/// 64 inodes; a new inode empties a full map, which frees the slots of its
/// entries. The bytes of the slots stay under the slot cap all the time.
#[test]
fn evicted_readers_free_their_slots() {
    let dir = TempDir::new().unwrap();
    let (fs, cs) = small_fs(dir.path());
    let files: Vec<(u64, Vec<u8>)> = (0..65)
        .map(|i| {
            let data = noise(64 * KIB, 100 + i);
            (put(&fs, &format!("f{i}"), &data), data)
        })
        .collect();
    fs.meta().commit().unwrap();
    // All handles stay open: a last release would drop the slot by itself.
    let handles: Vec<u64> = files.iter().map(|(ino, _)| open(&fs, *ino, libc::O_RDONLY)).collect();
    let cap = storage_engine::DEFAULT_SLOT_BYTES as u64;
    for (i, (ino, data)) in files.iter().enumerate() {
        assert!(read(&fs, *ino, 0, SMALL) == data[..SMALL], "file {i}");
        let st = slot_stats(&cs);
        assert!(st.held_bytes <= cap, "file {i}: {st}");
        match i {
            63 => assert_eq!(st.held, 64, "64 entries, each with its slot: {st}"),
            64 => assert_eq!(st.held, 1, "the 65th inode emptied the map: {st}"),
            _ => {}
        }
    }
    for ((ino, _), fh) in files.iter().zip(handles) {
        release(&fs, *ino, fh);
    }
    assert_eq!(slot_stats(&cs).held, 0, "{}", slot_stats(&cs));
}

/// The reclaim of a deleted inode removes its readers entry, which frees
/// its slot.
#[test]
fn a_deleted_inode_frees_its_slot() {
    let dir = TempDir::new().unwrap();
    let (fs, cs) = small_fs(dir.path());
    let data = noise(64 * KIB, 11);
    let ino = file(&fs, "gone", &data);
    // A READ with no open handle: the unlink reclaims the inode at once.
    assert!(read(&fs, ino, 0, SMALL) == data[..SMALL]);
    assert_eq!(slot_stats(&cs).held, 1);
    assert!(matches!(h::handle_unlink(&fs, 1, "gone"), EmptyResult::Ok));
    let st = slot_stats(&cs);
    assert_eq!((st.held, st.held_bytes), (0, 0), "{st}");
}

/// CONTEXT [Proof]: the unmount line keeps its parts and adds the slot
/// counters at the end, on one line (`ab.sh` greps it as one line).
#[test]
fn the_pools_line_shows_the_slots() {
    let dir = TempDir::new().unwrap();
    let (fs, _cs) = small_fs(dir.path());
    let data = noise(64 * KIB, 13);
    let ino = file(&fs, "f", &data);
    let fh = open(&fs, ino, libc::O_RDONLY);
    assert!(read(&fs, ino, 0, SMALL) == data[..SMALL]);
    release(&fs, ino, fh);
    let line = fs.pools_line();
    assert!(line.starts_with("pools: compress hits="), "{line}");
    assert!(!line.contains('\n'), "{line}");
    let buffers = line.find(" buffers hits=").unwrap_or_else(|| panic!("{line}"));
    let slots = line.find(" slots hits=").unwrap_or_else(|| panic!("{line}"));
    assert!(buffers < slots, "{line}");
    let kept: u64 = line[slots..].split(" kept=").nth(1).and_then(|r| r.split(' ').next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("{line}"));
    assert!(kept >= 1, "{line}");
    for part in ["misses=", "evicted=", "held=", "held_bytes="] {
        assert!(line[slots..].contains(part), "{part}: {line}");
    }
}

/// The file system that [`LockProbe`] asks (set only during
/// `no_buffer_is_freed_under_the_readers_lock`).
static PROBED: std::sync::atomic::AtomicPtr<SliceFsFilesystem> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// A pool that counts the buffers given back while the readers map of
/// [`PROBED`] is locked.
struct LockProbe {
    inner: storage_engine::ByteClasses,
    under_lock: std::sync::atomic::AtomicU64,
}

impl storage_engine::Shrink for LockProbe {
    fn name(&self) -> &'static str {
        "lock probe"
    }

    fn shrink_to(&self, keep: usize) -> usize {
        self.inner.shrink_to(keep)
    }
}

impl storage_engine::BufferPool for LockProbe {
    fn take(&self, min_len: usize) -> Vec<u8> {
        self.inner.take(min_len)
    }

    fn give(&self, buf: Vec<u8>) {
        let fs = PROBED.load(Ordering::SeqCst);
        // SAFETY: the test sets the pointer to a file system that lives on
        // its stack and clears it before that file system drops.
        if !fs.is_null() && !unsafe { &*fs }.test_readers_unlocked() {
            self.under_lock.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.give(buf)
    }

    fn stats(&self) -> storage_engine::BufferStats {
        self.inner.stats()
    }
}

/// Review IN-02 of plan 55-07: a buffer of a slot is never freed while the
/// readers map is locked (every READ takes that lock). 65 files read with no
/// open handle keep their slots; the READ of the 65th empties the full map,
/// which drops 64 slot owners and gives their buffers back. Before, that
/// ran under the map lock.
#[test]
fn no_buffer_is_freed_under_the_readers_lock() {
    let dir = TempDir::new().unwrap();
    let probe = Arc::new(LockProbe {
        inner: storage_engine::ByteClasses::new("probe", &storage_engine::BUFFER_CLASSES, storage_engine::DEFAULT_BUFFER_BYTES),
        under_lock: std::sync::atomic::AtomicU64::new(0),
    });
    let buffers = Buffers::with_slots(probe.clone(), Arc::new(storage_engine::Slots::new(storage_engine::DEFAULT_SLOT_BYTES)));
    let (fs, cs) = new_fs(dir.path(), ChunkProfile::DEFAULT, buffers);
    let data = noise(8 * KIB, 21);
    let inos: Vec<u64> = (0..65).map(|i| put(&fs, &format!("f{i}"), &data)).collect();
    fs.meta().commit().unwrap();
    PROBED.store(&fs as *const SliceFsFilesystem as *mut SliceFsFilesystem, Ordering::SeqCst);
    // Clears the pointer also when an assert below panics: the guard drops
    // before `fs`, because it is declared after it.
    struct Unprobe;
    impl Drop for Unprobe {
        fn drop(&mut self) {
            PROBED.store(std::ptr::null_mut(), Ordering::SeqCst);
        }
    }
    let unprobe = Unprobe;
    for &ino in &inos {
        assert!(read(&fs, ino, 0, SMALL) == data[..SMALL]);
    }
    drop(unprobe);
    let st = slot_stats(&cs);
    assert_eq!(st.held, 1, "the 65th READ emptied the map: {st}");
    assert_eq!(probe.under_lock.load(Ordering::SeqCst), 0, "buffers given back while the readers map was locked");
}
