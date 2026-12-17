//! Spike #685: READs with the shared decoded-chunk cache
//! (`Buffers::pooled_weak`) against the per-reader slot (`Buffers::pooled`).
//! The bytes are the same; the counts of decodes differ.

use chunk_store::engine::ReadCounts;
use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkProfile, ChunkStore, ObjectId, Options};
use pools::{Pressure, Relieve};
use std::sync::Arc;
use storage::mem_shared::MemShared;
use storage_engine::{Buffers, Store};

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;
const READ: usize = 128 * KIB;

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

fn front(mem: &Arc<MemShared>, profile: ChunkProfile, buffers: Buffers) -> ChunkStore {
    let mut st = Store::new(mem.clone(), mem.clone(), std::env::temp_dir());
    st.buffers = Arc::new(buffers);
    ChunkStore::new(st, Options { profile, ..Options::default() }).unwrap()
}

fn write(s: &ChunkStore, data: &[u8]) -> ObjectId {
    let mut w = FileWriter::new();
    for p in data.chunks(MIB) {
        w.write(s, p).unwrap();
    }
    let key = w.finish(s).unwrap();
    s.sync().unwrap();
    key
}

/// Reads all of `key` in READs of `size` and checks the bytes.
fn read_all(s: &ChunkStore, key: ObjectId, want: &[u8], size: usize) {
    let mut r = FileReader::open(s, key).unwrap();
    let mut pos = 0;
    while pos < want.len() {
        let out = r.read_into(s, pos as u64, size).unwrap();
        let n = out.len();
        assert_eq!(out.to_vec(), want[pos..pos + n], "at {pos}");
        pos += n;
    }
}

fn delta(a: ReadCounts, b: ReadCounts) -> ReadCounts {
    ReadCounts { reads: b.reads - a.reads, decodes: b.decodes - a.decodes, ..ReadCounts::default() }
}

/// Two files that share their first half: decodes of a read of A then B,
/// for the slot and for the weak cache.
fn shared_half(profile: ChunkProfile, size: usize, weak: bool) -> (ReadCounts, ReadCounts) {
    let mem = Arc::new(MemShared::new());
    let s = front(&mem, profile, if weak { Buffers::pooled_weak() } else { Buffers::pooled() });
    let a = noise(size, 1);
    let mut b = a[..size / 2].to_vec();
    b.extend_from_slice(&noise(size / 2, 2));
    let (ka, kb) = (write(&s, &a), write(&s, &b));
    let c0 = s.read_counters();
    read_all(&s, ka, &a, READ);
    let c1 = s.read_counters();
    read_all(&s, kb, &b, READ);
    let c2 = s.read_counters();
    (delta(c0, c1), delta(c1, c2))
}

#[test]
fn two_files_that_share_chunks_decode_them_once_with_the_weak_cache() {
    let small = ChunkProfile::new(4 * KIB as u32, 8 * KIB as u32, 32 * KIB as u32).unwrap();
    let big = ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap();
    for (name, p, size) in [("4/8/32 KiB", small, 8 * MIB), ("1/4/16 MiB", big, 64 * MIB)] {
        let (sa, sb) = shared_half(p, size, false);
        let (wa, wb) = shared_half(p, size, true);
        println!(
            "SHARED {name} {} MiB files, half shared: slot A reads={} decodes={} B reads={} decodes={}; weak A reads={} decodes={} B reads={} decodes={}",
            size / MIB,
            sa.reads, sa.decodes, sb.reads, sb.decodes, wa.reads, wa.decodes, wb.reads, wb.decodes
        );
        assert!(wa.decodes <= sa.decodes, "{name}");
        assert!(wb.decodes < sb.decodes, "{name}: B decodes the shared half again with the slot only");
    }
}

#[test]
fn the_weak_cache_gives_the_same_bytes_and_decodes_a_cut_chunk_once() {
    let small = ChunkProfile::new(4 * KIB as u32, 8 * KIB as u32, 32 * KIB as u32).unwrap();
    let data = noise(4 * MIB, 3);
    let mem = Arc::new(MemShared::new());
    let s = front(&mem, small, Buffers::pooled_weak());
    let key = write(&s, &data);
    let c0 = s.read_counters();
    read_all(&s, key, &data, READ);
    let d = delta(c0, s.read_counters());
    let cache = s.buffers().chunks().cloned().unwrap();
    let st = cache.stats();
    println!("WEAK 4/8/32 one read: reads={} decodes={} {st}", d.reads, d.decodes);
    // Each READ boundary cuts one chunk; the second READ finds it.
    assert!(st.hits >= d.reads - 1, "{st}");
    assert_eq!(st.dead, 0);
    // Odd sizes and offsets too.
    let mut r = FileReader::open(&s, key).unwrap();
    for (off, len) in [(0, 1), (12345, 70000), (4 * MIB - 10, 100), (MIB + 7, 3 * READ)] {
        let out = r.read_into(&s, off as u64, len).unwrap();
        let end = (off + len).min(data.len());
        assert_eq!(out.to_vec(), data[off..end]);
    }
}

#[test]
fn concurrent_reads_share_loads_and_leave_no_dead_entry() {
    let small = ChunkProfile::new(4 * KIB as u32, 8 * KIB as u32, 32 * KIB as u32).unwrap();
    let data = noise(2 * MIB, 4);
    let mem = Arc::new(MemShared::new());
    let s = front(&mem, small, Buffers::pooled_weak());
    let key = write(&s, &data);
    std::thread::scope(|sc| {
        for t in 0..8 {
            let (s, data) = (&s, &data);
            sc.spawn(move || {
                let mut r = FileReader::open(s, key).unwrap();
                for k in 0..64usize {
                    let off = (k * 31 * KIB + t * 4 * KIB) % data.len();
                    let out = r.read_into(s, off as u64, READ).unwrap();
                    let end = (off + READ).min(data.len());
                    assert_eq!(out.to_vec(), data[off..end]);
                }
            });
        }
    });
    let cache = s.buffers().chunks().cloned().unwrap();
    let st = cache.stats();
    println!("WEAK 8 threads: {st}");
    assert_eq!((st.dead, st.waiting), (0, 0), "{st}");
    assert_eq!(st.index_len, st.tail_len, "no READ holds a chunk now: {st}");
}

#[test]
fn pressure_frees_the_tail_and_the_buffers_go_back_to_the_pool() {
    let small = ChunkProfile::new(4 * KIB as u32, 8 * KIB as u32, 32 * KIB as u32).unwrap();
    let data = noise(2 * MIB, 5);
    let mem = Arc::new(MemShared::new());
    let s = front(&mem, small, Buffers::pooled_weak());
    let key = write(&s, &data);
    read_all(&s, key, &data, READ);
    let buffers = s.buffers();
    let cache = buffers.chunks().cloned().unwrap();
    assert!(cache.stats().tail_len > 0);
    let (relief, took) = pools::timed_relieve(cache.as_ref(), Pressure::Critical);
    let st = cache.stats();
    println!("PRESSURE store critical: {relief} in {took:?}; {st}");
    assert_eq!((st.tail_len, st.index_len, st.dead), (0, 0, 0), "{st}");
    let p = buffers.stats().pool;
    assert_eq!(p.hits + p.misses, p.returns + p.dropped_at_cap, "every taken buffer came back: {p}");
    // A read after the pressure still works; with the cap at 0 the cache
    // keeps nothing, so a second read decodes again.
    let misses = cache.stats().misses;
    read_all(&s, key, &data, READ);
    assert!(cache.stats().misses > misses);
    cache.relieve(Pressure::Normal);
    read_all(&s, key, &data, READ);
    assert!(cache.stats().tail_len > 0);
}

/// Spike #685 measurement (by hand, release): one pressure event at a full
/// tail cap (64 MiB): the bytes that the tail stopped holding, the buffers
/// that went back, and the time. Each round: a read of a 128 MiB file fills
/// the tail, then one `Warning` and one `Critical`.
/// `cargo test --release -p chunk-store --test weak_cache_read -- --ignored --nocapture pressure_at_full_cap`
#[test]
#[ignore]
fn pressure_at_full_cap() {
    let small = ChunkProfile::new(4 * KIB as u32, 8 * KIB as u32, 32 * KIB as u32).unwrap();
    let big = ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap();
    for (name, p) in [("4/8/32", small), ("1024/4096/16384", big)] {
        let data = noise(128 * MIB, 9);
        let mem = Arc::new(MemShared::new());
        let s = front(&mem, p, Buffers::pooled_weak());
        let key = write(&s, &data);
        let buffers = s.buffers();
        let cache = buffers.chunks().cloned().unwrap();
        for round in 1..=3 {
            cache.relieve(Pressure::Normal);
            read_all(&s, key, &data, READ);
            let full = cache.stats();
            let (w, wt) = pools::timed_relieve(cache.as_ref(), Pressure::Warning);
            let mid = cache.stats();
            let (c, ct) = pools::timed_relieve(cache.as_ref(), Pressure::Critical);
            let end = cache.stats();
            println!(
                "PRESSURE profile={name} round={round} full_tail_bytes={} full_tail_len={} full_index_cap={} warning_bytes={} warning_items={} warning_us={} critical_bytes={} critical_items={} critical_us={} end_index_len={} end_index_cap={} dead={} mid_index_cap={}",
                full.tail_bytes, full.tail_len, full.index_capacity, w.bytes, w.items, wt.as_micros(), c.bytes, c.items, ct.as_micros(), end.index_len, end.index_capacity, end.dead, mid.index_capacity
            );
            assert_eq!((end.index_len, end.dead, end.tail_bytes), (0, 0, 0));
        }
    }
}

/// A reply in flight keeps its chunks findable: pressure drops the tail, but
/// a READ beside the reply finds the chunks of the reply (no second decode).
#[test]
fn a_reply_in_flight_keeps_its_chunks_findable_under_pressure() {
    let small = ChunkProfile::new(4 * KIB as u32, 8 * KIB as u32, 32 * KIB as u32).unwrap();
    let data = noise(MIB, 6);
    let mem = Arc::new(MemShared::new());
    let s = front(&mem, small, Buffers::pooled_weak());
    let key = write(&s, &data);
    let mut first = None;
    chunk_store::file::for_each_entry(&s, key, |id, _| {
        first.get_or_insert(id);
    })
    .unwrap();
    let first = first.unwrap();
    let mut r = FileReader::open(&s, key).unwrap();
    let reply = r.read_into(&s, 0, READ).unwrap();
    let cache = s.buffers().chunks().cloned().unwrap();
    cache.relieve(Pressure::Critical);
    let st = cache.stats();
    assert_eq!(st.tail_len, 0, "{st}");
    assert!(st.index_len > 0, "the reply holds its chunks: {st}");
    assert!(cache.get(&first).is_some(), "the first chunk of the reply is findable");
    let c0 = s.read_counters();
    let again = r.read_into(&s, 0, READ).unwrap();
    assert_eq!(again.to_vec(), reply.to_vec());
    assert_eq!(delta(c0, s.read_counters()).decodes, 0, "no second decode while the reply lives");
    drop((reply, again));
    let st = cache.stats();
    assert_eq!((st.index_len, st.dead), (0, 0), "the last reply gone, the entries go: {st}");
}
