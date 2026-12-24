//! INT-07 for the engine front: the memory of the process does not depend on
//! the size of the data that goes through it. These tests put the data
//! through `ChunkStore`.
//!
//! - `front_streams_64mib_with_bounded_memory`: the gate twin (4 MiB packs).
//! - `front_streams_1gib_with_bounded_memory`: the long test (see
//!   `LONG-TESTS.md`).
//! - `front_16mib_chunks_8_writers_stay_below_512mib`: the owner order of
//!   2026-12-04: 16 MiB chunks, 8 files written at the same time, peak RSS
//!   below 512 MiB (asserted on Linux only: macOS keeps freed blocks).
//!
//! The tests of this file run one after the other (the peak of the process is
//! one number), and each one sets the peak to the size of the process first.

pub mod common;

use chunk_store::engine::{ChunkStore, Options};
use chunk_store::{Blake3_256, ChunkProfile, ObjectHasher, ObjectId};
use common::{big_dir, random, write_stream, Meter, MIB};
use std::path::Path;
use std::sync::Mutex;
use storage::SharedDir;
use storage_engine::Store;

/// One test at a time: the peak of the process is shared.
static SERIAL: Mutex<()> = Mutex::new(());

/// The objects are this long.
const OBJECT: usize = 8 << 10;

/// A front on the directory `dir` with packs of `pack_bytes` (`None`: the
/// default of the front).
fn front_on(dir: &Path, pack_bytes: Option<usize>) -> ChunkStore {
    let shared = std::sync::Arc::new(SharedDir::open(dir).unwrap());
    let mut store = Store::new(shared.clone(), shared, dir.join("local").join("scratch"));
    if let Some(n) = pack_bytes {
        store.t.pack_bytes = n;
    }
    ChunkStore::new(store, Options::default()).unwrap()
}

/// Puts `n` distinct objects of 8 KiB (seeds `first..first + n`), syncs, and
/// returns their ids. `each` runs after every 1,024 objects.
fn put_objects(s: &ChunkStore, first: u64, n: u64, mut each: impl FnMut()) -> Vec<ObjectId> {
    let mut ids = Vec::with_capacity(n as usize);
    for i in 0..n {
        ids.push(s.put(&random(OBJECT, first + i)).unwrap());
        if i % 1024 == 1023 {
            each();
        }
    }
    s.sync().unwrap();
    ids
}

/// Reads `bytes` of objects from `ids` in random order, and checks the bytes.
fn read_back(s: &ChunkStore, ids: &[ObjectId], first: u64, bytes: u64, mut each: impl FnMut()) {
    let n = bytes / OBJECT as u64;
    assert!(n <= ids.len() as u64);
    // A walk in an order that jumps: a linear congruential step with a = 1 mod
    // 4 and an odd c over a power of two visits each index once per cycle.
    let len = (ids.len() as u64).next_power_of_two();
    let mut at = 1u64;
    let mut done = 0;
    while done < n {
        at = (at * 40_501 + 1) % len;
        if at >= ids.len() as u64 {
            continue;
        }
        let want = random(OBJECT, first + at);
        assert_eq!(s.read(&ids[at as usize]).unwrap(), want);
        done += 1;
        if done % 1024 == 0 {
            each();
        }
    }
}

/// Streams `total` bytes of objects in, reads `back` bytes out, and checks that
/// the memory grows by less than `most`. The data is more than twice `most`,
/// so a copy of it all would fail the check.
fn stream_and_check(pack_bytes: Option<usize>, total: u64, back: u64, most: u64) {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    assert!(total > 2 * most, "the data is too small to show a whole copy");
    let dir = big_dir();
    let s = front_on(dir.path(), pack_bytes);
    // A first small stream makes the buffers that stay: the open pack, the
    // spare one, the table and the compressor.
    let warm = 8 * s.tuning().pack_bytes as u64 / OBJECT as u64;
    put_objects(&s, 1 << 40, warm, || ());
    let mut m = Meter::start();
    let n = total / OBJECT as u64;
    let ids = put_objects(&s, 0, n, || m.sample());
    read_back(&s, &ids, 0, back, || m.sample());
    let grew = m.grew();
    println!(
        "FRONTMEM total_mib={} back_mib={} grew_mib={} peak_rss_mib={}",
        total >> 20,
        back >> 20,
        grew >> 20,
        common::resident() >> 20
    );
    s.close().unwrap();
    assert!(grew < most, "{grew} bytes of memory for {total} bytes of data");
}

#[test]
fn front_streams_64mib_with_bounded_memory() {
    let pack = 4 * MIB;
    let seals = storage_engine::Tuning::default().seals_in_flight as u64;
    // The open pack and the packs in flight, and 16 MiB for the table, the
    // compressor and the reads.
    let most = (1 + seals) * pack as u64 + (16 << 20);
    stream_and_check(Some(pack), 64 << 20, 16 << 20, most);
}

#[test]
#[ignore = "long: see LONG-TESTS.md"]
fn front_streams_1gib_with_bounded_memory() {
    let pack = storage_engine::Tuning::default().pack_bytes as u64;
    let seals = storage_engine::Tuning::default().seals_in_flight as u64;
    let most = (1 + seals) * pack + (64 << 20);
    stream_and_check(None, 1 << 30, 256 << 20, most);
}

/// Checks the bytes of one stream: the hash of each chunk must be its id, and
/// the chunks must add up to `total`.
fn check_stream(s: &ChunkStore, chunks: &[(ObjectId, usize)], total: usize) {
    let mut sum = 0;
    for (id, len) in chunks {
        let b = s.read(id).unwrap();
        assert_eq!(b.len(), *len);
        assert_eq!(Blake3_256.id(&b), *id);
        sum += len;
    }
    assert_eq!(sum, total);
}

#[test]
fn front_16mib_chunks_8_writers_stay_below_512mib() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // The profile of the owner order: 1/4/16 MiB chunks, so 64 MiB packs.
    let profile = ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap();
    let (writers, total) = (8u64, 64 * MIB);
    let dir = big_dir();
    let shared = std::sync::Arc::new(SharedDir::open(dir.path()).unwrap());
    let mut store = Store::new(shared.clone(), shared, dir.path().join("local").join("scratch"));
    // The writers are a batch (as a seed is): when all upload slots are
    // taken, a put waits for an upload to end, with no time limit. The busy
    // error after `slot_wait` is for a mount, and the real time of a slow
    // disk made this test fail (#541). A wait of zero shows that the test
    // never uses that timed wait: with it, each full set of slots would fail.
    store.t.slot_wait = std::time::Duration::ZERO;
    let s = ChunkStore::new(store, Options { profile, ..Options::default() }).unwrap();
    s.wait_for_upload_slots().unwrap();
    assert_eq!(s.tuning().pack_bytes, 64 * MIB);
    let mut m = Meter::start();
    let all: Vec<Vec<(ObjectId, usize)>> = std::thread::scope(|sc| {
        let front = &s;
        let jobs: Vec<_> =
            (0..writers).map(|w| sc.spawn(move || write_stream(front, profile, 100 + w, total))).collect();
        jobs.into_iter().map(|j| j.join().unwrap()).collect()
    });
    s.sync().unwrap();
    assert!(all.iter().flatten().any(|(_, len)| *len > MIB), "the chunks are big");
    for chunks in &all {
        check_stream(&s, chunks, total);
    }
    let grew = m.grew();
    // The peak of the whole process, the number that the limit is about.
    let rss = common::resident();
    println!("BIGCHUNK peak_rss_mib={} grew_mib={}", rss >> 20, grew >> 20);
    s.close().unwrap();
    if cfg!(target_os = "linux") {
        assert!(rss < 512 << 20, "peak RSS {} MiB with 16 MiB chunks and {writers} writers", rss >> 20);
    }
}
