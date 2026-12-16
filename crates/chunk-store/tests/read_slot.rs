//! The decoded-chunk slot of a reader (READ-04): a chunk larger than the
//! READ is fetched and checked once, and the READs that follow inside it use
//! the shared buffer of the slot with no fetch, no hash and no copy.

use chunk_store::engine::ReadCounts;
use chunk_store::file::{for_each_entry, FileReader, FileWriter};
use chunk_store::{ChunkProfile, ChunkStore, ObjectId, Options};
use std::sync::Arc;
use storage::mem_shared::MemShared;
use storage::{PackName, SharedPacks};
use storage_engine::{read_table, Buffers, ByteClasses, Loc, Poison, SlotStats, Store, BUFFER_CLASSES, DEFAULT_BUFFER_BYTES, POISON};

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;
const READ: usize = 128 * KIB;
const CHUNK: usize = 16 * MIB;

fn xorshift(n: usize, seed: u64, map: impl Fn(u64) -> u8) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            map(x)
        })
        .collect()
}

/// Bytes that zstd cannot make smaller: chunks of kind 0.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    xorshift(n, seed, |x| x as u8)
}

/// Letters of a random stream over 16 letters: zstd makes them smaller
/// (chunks of kind 1), and they do not repeat with a short period.
fn text(n: usize, seed: u64) -> Vec<u8> {
    xorshift(n, seed, |x| b'a' + (x >> 20 & 15) as u8)
}

/// The profile of 1 MiB / 4 MiB / 16 MiB chunks.
fn big_profile() -> ChunkProfile {
    ChunkProfile::new(MIB as u32, 4 * MIB as u32, CHUNK as u32).unwrap()
}

fn big_opts() -> Options {
    Options { profile: big_profile(), ..Options::default() }
}

/// The place of the object `id` in the packs of `m`.
fn place_of(m: &MemShared, id: &ObjectId) -> (PackName, Loc) {
    let mut found = None;
    m.each(&mut |l| {
        if found.is_none() {
            found = read_table(m, l.name).unwrap().entries.into_iter().find(|(i, _)| i == id).map(|(_, loc)| (l.name, loc));
        }
        Ok(())
    })
    .unwrap();
    found.expect("a pack has the chunk")
}

/// A file of the chunks `chunks`, each put as one object.
fn file_of_chunks(s: &ChunkStore, chunks: &[&[u8]]) -> (ObjectId, Vec<ObjectId>) {
    let mut w = FileWriter::new();
    let mut ids = Vec::new();
    for c in chunks {
        let id = s.put(c).unwrap();
        w.push_chunk(s, id, c.len() as u64).unwrap();
        ids.push(id);
    }
    let key = w.finish(s).unwrap();
    s.sync().unwrap();
    (key, ids)
}

/// A file of one 16 MiB chunk of noise (kind 0) and one of text (kind 1).
struct OneChunkFiles {
    files: Vec<(&'static str, Vec<u8>, ObjectId, ObjectId)>,
}

fn one_chunk_files(mem: &MemShared, s: &ChunkStore) -> OneChunkFiles {
    let mut files = Vec::new();
    for (kind, (name, data)) in [("noise", noise(CHUNK, 1)), ("text", text(CHUNK, 2))].into_iter().enumerate() {
        let (key, ids) = file_of_chunks(s, &[&data]);
        let (_, loc) = place_of(mem, &ids[0]);
        assert_eq!(loc.kind as usize, kind, "{name}: a chunk of kind {kind}");
        files.push((name, data, key, ids[0]));
    }
    OneChunkFiles { files }
}

/// A read-only front over the packs of `mem`, with the hasher and the
/// profile of `w`.
fn read_only(mem: &Arc<MemShared>, w: &ChunkStore) -> ChunkStore {
    ChunkStore::read_only(Store::new(mem.clone(), mem.clone(), std::env::temp_dir()), w.hasher(), w.profile()).unwrap()
}

fn delta(a: ReadCounts, b: ReadCounts) -> ReadCounts {
    ReadCounts {
        reads: b.reads - a.reads,
        preads: b.preads - a.preads,
        extent_bytes: b.extent_bytes - a.extent_bytes,
        decoded_bytes: b.decoded_bytes - a.decoded_bytes,
        copied_bytes: b.copied_bytes - a.copied_bytes,
        decodes: b.decodes - a.decodes,
        node_loads: b.node_loads - a.node_loads,
    }
}

fn slot_delta(a: SlotStats, b: SlotStats) -> (u64, u64, u64) {
    (b.hits - a.hits, b.misses - a.misses, b.kept - a.kept)
}

/// The source bytes of a read: fewer at the end.
fn want(src: &[u8], offset: u64, size: usize) -> &[u8] {
    let a = (offset as usize).min(src.len());
    &src[a..(a + size).min(src.len())]
}

/// ROADMAP Phase 55 criterion 1: 128 sequential READs of 128 KiB inside one
/// 16 MiB chunk fetch and check it once, for both kinds and both fronts.
#[test]
fn sequential_reads_in_one_big_chunk_decode_once() {
    let mem = Arc::new(MemShared::new());
    let w = ChunkStore::on_mem(mem.clone(), big_opts()).unwrap();
    let files = one_chunk_files(&mem, &w);
    let r = read_only(&mem, &w);
    for (front, s) in [("write", &w), ("read-only", &r)] {
        for (name, data, key, id) in &files.files {
            let mut reader = FileReader::open(s, *key).unwrap();
            let (before, slots) = (s.read_counters(), s.buffers().slots().stats());
            for k in 0..CHUNK / READ {
                let offset = (k * READ) as u64;
                let out = reader.read_into(s, offset, READ).unwrap();
                assert!(out.to_vec() == want(data, offset, READ), "{front} {name} at {offset}");
            }
            let d = delta(before, s.read_counters());
            let (hits, misses, kept) = slot_delta(slots, s.buffers().slots().stats());
            let held = s.buffers().slots().stats().held_bytes;
            println!("SLOT {front} {name}: reads={} decodes={} hits={hits} misses={misses} kept={kept} copied_bytes={} held_bytes={held}", d.reads, d.decodes, d.copied_bytes);
            // A chunk fetched alone: a buffer of its exact size, with no
            // room for a gap.
            assert_eq!(held, CHUNK as u64, "{front} {name}: held_bytes");
            assert_eq!((d.reads, d.decodes), (128, 1), "{front} {name}: {d:?}");
            assert_eq!((hits, misses, kept), (127, 1, 1), "{front} {name}");
            assert_eq!(d.copied_bytes, 0, "{front} {name}: a slot hit copies nothing");

            // The reply of a hit is a slice of the shared buffer of the slot.
            let out = reader.read_into(s, READ as u64, READ).unwrap();
            let c = reader.slot().get(id).expect("the chunk is in the slot");
            assert_eq!(out.segments(), 1);
            assert_eq!(out.io_slices()[0].as_ptr(), c.bytes()[READ..].as_ptr(), "{front} {name}: no copy");
        }
    }
}

/// A write front on `mem` with the profile of `opts` and the read buffers
/// `buffers`.
fn front_with(mem: &Arc<MemShared>, opts: Options, buffers: Buffers) -> ChunkStore {
    let mut st = Store::new(mem.clone(), mem.clone(), std::env::temp_dir());
    st.buffers = Arc::new(buffers);
    ChunkStore::new(st, opts).unwrap()
}

/// A file written with `FileWriter` (FastCDC cuts).
fn write(s: &ChunkStore, data: &[u8]) -> ObjectId {
    let mut w = FileWriter::new();
    for p in data.chunks(MIB) {
        w.write(s, p).unwrap();
    }
    let key = w.finish(s).unwrap();
    s.sync().unwrap();
    key
}

fn entries(s: &ChunkStore, key: ObjectId) -> Vec<(ObjectId, u64)> {
    let mut v = Vec::new();
    for_each_entry(s, key, |id, len| v.push((id, len))).unwrap();
    v
}

/// Buffers with no slot (a slot cap of 0): each READ inside a big chunk
/// fetches and checks it again. The reference of the slot tests.
fn no_slot() -> Buffers {
    Buffers::with_slot_bytes(Arc::new(storage_engine::NoBuffers::new()), 0)
}

/// The 128 READs of 128 KiB of one 16 MiB chunk with `buffers`: the read
/// counters and the slot counters.
fn reads_of_one_big_chunk(buffers: Buffers) -> (ReadCounts, SlotStats) {
    let mem = Arc::new(MemShared::new());
    let s = front_with(&mem, big_opts(), buffers);
    let data = noise(CHUNK, 3);
    let (key, _) = file_of_chunks(&s, &[&data]);
    let mut reader = FileReader::open(&s, key).unwrap();
    let before = s.read_counters();
    for k in 0..CHUNK / READ {
        let offset = (k * READ) as u64;
        assert!(reader.read_into(&s, offset, READ).unwrap().to_vec() == want(&data, offset, READ), "at {offset}");
    }
    (delta(before, s.read_counters()), s.buffers().slots().stats())
}

/// With no slot, each READ inside a big chunk fetches and checks it again.
#[test]
fn no_slot_decodes_each_read() {
    let (d, st) = reads_of_one_big_chunk(no_slot());
    assert_eq!((d.reads, d.decodes), (128, 128), "{d:?}");
    assert_eq!((st.hits, st.kept, st.held, st.held_bytes), (0, 0, 0, 0), "{st}");
}

/// CONTEXT [Switch]: `Buffers::none()` (the key `pools = false`) keeps the
/// slot, so the chunk is fetched and checked once, in a plain allocation.
#[test]
fn pools_off_decodes_a_big_chunk_once() {
    let (d, st) = reads_of_one_big_chunk(Buffers::none());
    println!("SLOT pools off noise: reads={} decodes={} hits={} misses={} kept={} held_bytes={}", d.reads, d.decodes, st.hits, st.misses, st.kept, st.held_bytes);
    assert_eq!((d.reads, d.decodes), (128, 1), "{d:?}");
    assert_eq!((st.hits, st.misses, st.kept, st.held, st.held_bytes), (127, 1, 1, 1, CHUNK as u64), "{st}");
}

/// Sequential READs of a whole file of big FastCDC chunks fetch each chunk
/// once; only a chunk not larger than the READ (the last one) can be
/// fetched by two READs.
#[test]
fn each_chunk_of_a_big_chunk_file_is_decoded_once() {
    let mem = Arc::new(MemShared::new());
    let s = ChunkStore::on_mem(mem, big_opts()).unwrap();
    let data = noise(40 * MIB, 4);
    let key = write(&s, &data);
    let e = entries(&s, key);
    let n = e.len() as u64;
    let small = |limit: usize| e.iter().filter(|x| x.1 <= limit as u64).count() as u64;
    assert!(n >= 3, "{n} chunks");
    assert!(e[..e.len() - 1].iter().all(|x| x.1 >= MIB as u64), "only the last chunk is below 1 MiB");

    let mut reader = FileReader::open(&s, key).unwrap();
    let before = s.read_counters();
    let mut offset = 0u64;
    while offset < data.len() as u64 {
        assert!(reader.read_into(&s, offset, READ).unwrap().to_vec() == want(&data, offset, READ), "at {offset}");
        offset += READ as u64;
    }
    let d = delta(before, s.read_counters());
    let k = small(READ);
    assert!(n <= d.decodes && d.decodes <= n + k, "128 KiB READs: {n} chunks, {k} small, {d:?}");

    let before = s.read_counters();
    let got = FileReader::open(&s, key).unwrap().read(&s, 0, data.len()).unwrap();
    assert!(got == data, "a whole-file read");
    let d = delta(before, s.read_counters());
    let k = small(MIB);
    assert!(n <= d.decodes && d.decodes <= n + k, "1 MiB windows: {n} chunks, {k} of at most 1 MiB, {d:?}");
}

/// CONTEXT [Slot] when: of the chunks not larger than the READ, the slot
/// keeps only the chunk that a READ ends in, as a copy of its exact size,
/// and the next READ, which starts in it, takes it from the slot (review
/// IN-08 of plan 55-07, as Phase 54 did); a READ smaller than the chunks
/// uses the slot for every chunk.
#[test]
fn small_chunks_keep_only_the_chunk_a_read_ends_in() {
    let s = ChunkStore::on_mem(Arc::new(MemShared::new()), Options::default()).unwrap();
    let data = text(4 * MIB, 5);
    let key = write(&s, &data);
    let slots = Arc::clone(s.buffers().slots());
    let mut reader = FileReader::open(&s, key).unwrap();
    let mut offset = 0u64;
    while offset < data.len() as u64 {
        assert!(reader.read_into(&s, offset, READ).unwrap().to_vec() == want(&data, offset, READ), "at {offset}");
        offset += READ as u64;
    }
    let st = slots.stats();
    let max = s.profile().max() as u64;
    assert!(st.kept > 0 && st.misses == 0 && st.hits == st.kept, "128 KiB READs: each kept chunk is the head of the next READ: {st}");
    assert!(st.held as usize <= storage_engine::DEFAULT_SLOT_CHUNKS && st.held_bytes <= st.held * max, "exact copies, no class buffer: {st}");
    let st0 = st;

    let small = 4 * KIB;
    let mut offset = 0u64;
    while offset < data.len() as u64 {
        assert!(reader.read_into(&s, offset, small).unwrap().to_vec() == want(&data, offset, small), "at {offset}");
        offset += small as u64;
    }
    let st = slots.stats();
    assert!(st.kept > st0.kept && st.hits > st0.hits, "4 KiB READs: {st}");
    assert_eq!(st.held as usize, storage_engine::DEFAULT_SLOT_CHUNKS, "a reader keeps its last chunks: {st}");
}

/// CONTEXT [Slot] busy slot: a fork shares the slot of its reader, so a
/// second READ in flight uses the checked bytes; a reader given the slot
/// with `with_slot` shares it too.
#[test]
fn a_fork_shares_the_slot() {
    let mem = Arc::new(MemShared::new());
    let s = ChunkStore::on_mem(mem.clone(), big_opts()).unwrap();
    let files = one_chunk_files(&mem, &s);
    let (_, data, key, _) = &files.files[0];
    let slots = Arc::clone(s.buffers().slots());
    let mut r = FileReader::open(&s, *key).unwrap();
    let before = s.read_counters();
    assert!(r.read_into(&s, 0, READ).unwrap().to_vec() == want(data, 0, READ));
    assert_eq!(delta(before, s.read_counters()).decodes, 1);

    let mut f = r.fork();
    assert!(Arc::ptr_eq(f.slot(), r.slot()));
    let (before, st) = (s.read_counters(), slots.stats());
    assert!(f.read_into(&s, READ as u64, READ).unwrap().to_vec() == want(data, READ as u64, READ));
    assert_eq!(delta(before, s.read_counters()).decodes, 0, "the fork uses the slot");
    assert_eq!(slot_delta(st, slots.stats()), (1, 0, 0));

    let (before, st) = (s.read_counters(), slots.stats());
    assert!(r.read_into(&s, 2 * READ as u64, READ).unwrap().to_vec() == want(data, 2 * READ as u64, READ));
    assert_eq!(delta(before, s.read_counters()).decodes, 0);
    assert_eq!(slot_delta(st, slots.stats()), (1, 0, 0));

    // A new reader with the slot of `r`: a hit too, and its own slot drops.
    let mut g = FileReader::open(&s, *key).unwrap();
    assert_eq!(slots.stats().held, 1);
    g = g.with_slot(Arc::clone(r.slot()));
    assert!(Arc::ptr_eq(g.slot(), r.slot()));
    let before = s.read_counters();
    assert!(g.read_into(&s, 3 * READ as u64, READ).unwrap().to_vec() == want(data, 3 * READ as u64, READ));
    assert_eq!(delta(before, s.read_counters()).decodes, 0);
    assert_eq!(slots.stats().held, 1, "one entry for the reader, its fork and g");
    drop((r, f, g));
    assert_eq!(slots.stats().held, 0, "the last holder of the slot frees the entry");
}

/// CONTEXT Trust policy: bytes in the slot were checked at their fetch, and
/// a hit does not check them again; every fetch from a pack is checked.
#[test]
fn a_slot_hit_is_not_checked_again_but_a_fetch_is() {
    let mem = Arc::new(MemShared::new());
    let w = ChunkStore::on_mem(mem.clone(), big_opts()).unwrap();
    let files = one_chunk_files(&mem, &w);
    let s = read_only(&mem, &w);
    for (name, data, key, id) in &files.files {
        let mut r = FileReader::open(&s, *key).unwrap();
        assert!(r.read_into(&s, 0, READ).unwrap().to_vec() == want(data, 0, READ), "{name}");
        let (pack, loc) = place_of(&mem, id);
        mem.damage(pack, loc.off as u64 + loc.stored as u64 / 2);

        let before = s.read_counters();
        let out = r.read_into(&s, READ as u64, READ).unwrap();
        assert!(out.to_vec() == want(data, READ as u64, READ), "{name}: the slot keeps the checked bytes");
        assert_eq!(delta(before, s.read_counters()).decodes, 0, "{name}: memory is trusted");

        r.slot().clear();
        let e = r.read_into(&s, 2 * READ as u64, READ).unwrap_err();
        assert!(matches!(e, chunk_store::Error::Corrupt(_)), "{name}: the fetch after the clear of the slot is checked: {e}");
        let e = FileReader::open(&s, *key).unwrap().read_into(&s, 0, READ).unwrap_err();
        assert!(matches!(e, chunk_store::Error::Corrupt(_)), "{name}: a new reader fetches and checks: {e}");
    }
}

/// The pooled pool of `Buffers::pooled`, by itself.
fn class_pool() -> ByteClasses {
    ByteClasses::new("test", &BUFFER_CLASSES, DEFAULT_BUFFER_BYTES)
}

/// A read-only front over the packs of `mem` with the read buffers
/// `buffers`.
fn read_only_with(mem: &Arc<MemShared>, w: &ChunkStore, buffers: Buffers) -> ChunkStore {
    let mut st = Store::new(mem.clone(), mem.clone(), std::env::temp_dir());
    st.buffers = Arc::new(buffers);
    ChunkStore::new(st, Options { read_only: true, hasher: w.hasher(), profile: w.profile(), ..Options::default() }).unwrap()
}

/// An xorshift stream with a fixed seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A value in `[0, n)`.
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// CONTEXT [Slot] memory bound: the slots of many readers stay under one
/// global cap, and the cap counts the memory of the kept buffers.
#[test]
fn the_slot_bytes_stay_under_the_global_cap() {
    const CAP: usize = 40 * MIB;
    let mem = Arc::new(MemShared::new());
    let s = front_with(&mem, big_opts(), Buffers::with_slot_bytes(Arc::new(class_pool()), CAP));
    let slots = Arc::clone(s.buffers().slots());
    let datas = [noise(CHUNK, 11), noise(CHUNK, 12), text(CHUNK, 13), text(CHUNK, 14)];
    let mut readers: Vec<Option<(FileReader, &[u8], ObjectId)>> = datas
        .iter()
        .map(|d| {
            let (key, ids) = file_of_chunks(&s, &[d]);
            Some((FileReader::open(&s, key).unwrap(), &d[..], ids[0]))
        })
        .collect();
    for round in 0..16u64 {
        for (i, r) in readers.iter_mut().enumerate() {
            let (r, data, _) = r.as_mut().unwrap();
            let offset = round * READ as u64;
            assert!(r.read_into(&s, offset, READ).unwrap().to_vec() == want(data, offset, READ), "reader {i} at {offset}");
            let st = slots.stats();
            assert!(st.held_bytes <= CAP as u64, "reader {i} at {offset}: {st}");
        }
    }
    let st = slots.stats();
    assert!(st.kept >= 64 && st.evicted > 0 && st.held == 2, "two 16 MiB chunks fit under 40 MiB: {st}");

    // The last reader put last: its next READ is a hit.
    let (r3, data3, id3) = readers[3].as_mut().unwrap();
    let before = s.read_counters();
    assert!(r3.read_into(&s, 16 * READ as u64, READ).unwrap().to_vec() == want(data3, 16 * READ as u64, READ));
    assert_eq!(delta(before, s.read_counters()).decodes, 0);
    assert!(slots.stats().hits > 0);
    let held3 = r3.slot().get(id3).expect("the entry of the last reader").held_bytes() as u64;
    assert!(held3 >= CHUNK as u64, "the capacity of the buffer: {held3}");

    // Reader 0 lost its entry to the cap: its drop frees nothing.
    let before = slots.stats().held_bytes;
    let (r0, _, id0) = readers[0].take().unwrap();
    assert!(r0.slot().get(&id0).is_none(), "the entry of reader 0 was evicted");
    drop(r0);
    assert_eq!(slots.stats().held_bytes, before);
    readers[3] = None;
    assert_eq!(slots.stats().held_bytes, before - held3, "the drop of reader 3 frees its entry");
}

/// `DEFAULT_SLOT_BYTES` is 4 x 16 MiB: four readers of 16 MiB kind 0 chunks
/// that read in turn keep all four chunks. A chunk fetched alone is kept in
/// a buffer of its exact size, so after the first round every READ is a hit.
#[test]
fn four_big_chunks_fit_under_the_default_cap() {
    let mem = Arc::new(MemShared::new());
    let s = ChunkStore::on_mem(mem, big_opts()).unwrap();
    assert_eq!(s.buffers().slots().cap_bytes(), 4 * CHUNK);
    let datas: Vec<Vec<u8>> = (0..4).map(|i| noise(CHUNK, 31 + i)).collect();
    let mut readers: Vec<(FileReader, &[u8])> = datas
        .iter()
        .map(|d| {
            let (key, _) = file_of_chunks(&s, &[d]);
            (FileReader::open(&s, key).unwrap(), &d[..])
        })
        .collect();
    let slots = Arc::clone(s.buffers().slots());
    let mut first = None;
    for round in 0..8u64 {
        if round == 1 {
            first = Some((s.read_counters(), slots.stats()));
        }
        for (i, (r, data)) in readers.iter_mut().enumerate() {
            let offset = round * READ as u64;
            assert!(r.read_into(&s, offset, READ).unwrap().to_vec() == want(data, offset, READ), "reader {i} at {offset}");
        }
    }
    let (counts, stats) = first.unwrap();
    let st = slots.stats();
    let (hits, misses, kept) = slot_delta(stats, st);
    assert_eq!(delta(counts, s.read_counters()).decodes, 0, "no fetch after the first round: {st}");
    assert_eq!((hits, misses, kept), (28, 0, 0), "rounds 2 to 8 are hits: {st}");
    assert_eq!((st.evicted, st.held, st.held_bytes), (0, 4, 4 * CHUNK as u64), "{st}");
}

/// A crafted manifest names a chunk of the slot with another length: the
/// hit is Corrupt, not a slice out of range.
#[test]
fn a_slot_hit_with_another_length_is_corrupt() {
    let mem = Arc::new(MemShared::new());
    let s = ChunkStore::on_mem(mem, big_opts()).unwrap();
    let data = noise(CHUNK, 7);
    let id = s.put(&data).unwrap();
    let mut w = FileWriter::new();
    w.push_chunk(&s, id, CHUNK as u64).unwrap();
    w.push_chunk(&s, id, CHUNK as u64 - 1).unwrap();
    let key = w.finish(&s).unwrap();
    let mut r = FileReader::open(&s, key).unwrap();
    assert!(r.read_into(&s, 0, READ).unwrap().to_vec() == want(&data, 0, READ));
    let e = r.read_into(&s, CHUNK as u64, READ).unwrap_err();
    assert!(matches!(&e, chunk_store::Error::Corrupt(m) if m.contains("manifest says")), "{e}");
}

/// Doc 9.2 rule 4: no byte of one file and no stale byte of a reused buffer
/// reaches a reply through the slot. A poison pool fills each returned
/// buffer, so a stale byte shows. The third file has 300 KiB chunks: their
/// buffers are of a pool class, so they go back to the pool and are reused
/// after the slot drops them.
#[test]
fn poison_shows_no_stale_bytes_through_the_slot() {
    let mem = Arc::new(MemShared::new());
    // Room for one 16 MiB chunk, not for two.
    let pool = Poison::new(class_pool(), POISON);
    let s = front_with(&mem, big_opts(), Buffers::with_slot_bytes(Arc::new(pool), 17 * MIB));
    let a = [noise(CHUNK, 21), noise(CHUNK, 22)];
    let b = [text(CHUNK, 23), text(CHUNK, 24)];
    const SMALL: usize = 300 * KIB;
    let c = [noise(SMALL, 25), noise(SMALL, 26), noise(SMALL, 27)];
    let (ka, _) = file_of_chunks(&s, &[&a[0], &a[1]]);
    let (kb, _) = file_of_chunks(&s, &[&b[0], &b[1]]);
    let (kc, _) = file_of_chunks(&s, &[&c[0], &c[1], &c[2]]);
    let (a, b, c) = (a.concat(), b.concat(), c.concat());
    let mut readers = [
        (FileReader::open(&s, ka).unwrap(), &a, CHUNK as u64, 0u64),
        (FileReader::open(&s, kb).unwrap(), &b, CHUNK as u64, 0u64),
        (FileReader::open(&s, kc).unwrap(), &c, SMALL as u64, 0u64),
    ];
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for i in 0..300u64 {
        // The readers take turns in runs of five READs.
        let (r, src, chunk, next) = &mut readers[(i / 5 % 3) as usize];
        let len = src.len() as u64;
        let size = 1 + rng.below(READ as u64) as usize;
        let offset = match i % 4 {
            0 => rng.below(len),
            // Up to the end of the file, and past it.
            1 => len - rng.below(2 * READ as u64).min(len),
            // Across the edge of the first two chunks.
            2 => *chunk - 1 - rng.below(size as u64),
            // Where the last READ of this reader ended.
            _ => *next,
        };
        let out = r.read_into(&s, offset, size).unwrap().to_vec();
        assert!(out == want(src, offset, size), "READ {i}: {size} bytes at {offset}");
        *next = (offset + out.len() as u64) % len;
    }
    let st = s.buffers().slots().stats();
    assert!(st.kept > 0 && st.hits > 0 && st.held_bytes <= 17 * MIB as u64, "{st}");
    let pool = s.buffers().stats().pool;
    assert!(pool.hits > 0 && pool.returns > 0, "class buffers were reused: {pool}");
}

/// The slot changes no byte of a reply: random READs give the same bytes
/// with pools on, with pools off (a slot of plain allocations) and with no
/// slot (the reference).
#[test]
fn pools_off_and_pools_on_give_the_same_bytes() {
    let mem = Arc::new(MemShared::new());
    let w = ChunkStore::on_mem(mem.clone(), big_opts()).unwrap();
    let data = noise(40 * MIB, 4);
    let key = write(&w, &data);
    let on = read_only_with(&mem, &w, Buffers::pooled());
    let off = read_only_with(&mem, &w, Buffers::none());
    let none = read_only_with(&mem, &w, no_slot());
    let mut r_on = FileReader::open(&on, key).unwrap();
    let mut r_off = FileReader::open(&off, key).unwrap();
    let mut r_none = FileReader::open(&none, key).unwrap();
    let len = data.len() as u64;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for i in 0..1000 {
        let offset = rng.below(len + READ as u64);
        let size = 1 + rng.below(READ as u64) as usize;
        let a = r_on.read_into(&on, offset, size).unwrap().to_vec();
        let b = r_off.read_into(&off, offset, size).unwrap().to_vec();
        let c = r_none.read_into(&none, offset, size).unwrap().to_vec();
        assert!(a == c && b == c, "READ {i}: {size} bytes at {offset}");
        assert!(c == want(&data, offset, size), "READ {i}: {size} bytes at {offset}");
    }
    let (on, off, none) = (on.buffers().slots().stats(), off.buffers().slots().stats(), none.buffers().slots().stats());
    assert!(on.kept > 0 && on.hits > 0, "{on}");
    assert!(off.kept > 0 && off.hits > 0, "{off}");
    assert_eq!((none.hits, none.kept, none.held_bytes), (0, 0, 0), "{none}");
}

/// The order of the 1 MiB READs of a sequential `dd bs=1m` of a 64 MiB file
/// on a macOS FSKit mount, as the daemon got them (SLICEFS_FUSE_TRACE, plan
/// 55-07): up to 4 READs in flight, some after READs of later offsets (6, 7,
/// then 5 MiB).
const MACOS_ORDER: [u64; 64] = [
    0, 1, 2, 3, 4, 6, 7, 5, 8, 10, 12, 13, 9, 11, 14, 16, 15, 19, 17, 20, 18, 23, 21, 24, 22, 25, 26, 27, 28, 30, 29, 31, 32, 36, 34, 33,
    35, 37, 38, 39, 41, 40, 42, 44, 43, 46, 45, 48, 47, 49, 50, 51, 52, 53, 54, 56, 55, 59, 57, 58, 60, 61, 63, 62,
];

/// The decodes and the slot counters of 1 MiB READs of a 64 MiB file of big
/// FastCDC chunks in the order `order` (in MiB), through one reader, and the
/// count of chunks of the file.
fn reads_in_order(buffers: Buffers, order: &[u64]) -> (u64, SlotStats, usize) {
    let mem = Arc::new(MemShared::new());
    let w = ChunkStore::on_mem(mem.clone(), big_opts()).unwrap();
    let data = noise(64 * MIB, 77);
    let key = write(&w, &data);
    let chunks = entries(&w, key);
    assert!(chunks.iter().all(|(_, l)| *l > MIB as u64), "every chunk is larger than the READ");
    let r = read_only_with(&mem, &w, buffers);
    let mut rd = FileReader::open(&r, key).unwrap();
    let before = r.read_counters();
    for m in order {
        let off = m * MIB as u64;
        assert!(rd.read_into(&r, off, MIB).unwrap().to_vec() == want(&data, off, MIB), "READ at {m} MiB");
    }
    (delta(before, r.read_counters()).decodes, r.buffers().slots().stats(), chunks.len())
}

/// Item 3 of plan 55-07: READs that come out of order (a READ after the
/// READs of the next chunk, as macOS FSKit sends them) still fetch each
/// chunk once. With one chunk for each slot owner, the late READ put its
/// chunk in place of the next one, and the next READ fetched that again:
/// 32 decodes for 14 chunks.
#[test]
fn reads_out_of_order_fetch_each_chunk_once() {
    let (seq, _, chunks) = reads_in_order(Buffers::pooled(), &(0..64).collect::<Vec<u64>>());
    assert_eq!(seq as usize, chunks, "in order: one decode for each chunk");
    let (decodes, st, chunks) = reads_in_order(Buffers::pooled(), &MACOS_ORDER);
    println!("SLOT macOS order: chunks={chunks} decodes={decodes} {st}");
    assert_eq!(decodes as usize, chunks, "out of order: one decode for each chunk: {st}");
    assert!(st.held_bytes <= st.cap_bytes, "{st}");
}

/// Waits for `done`, at most 5 s.
fn wait_for(what: &str, done: impl Fn() -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !done() {
        assert!(std::time::Instant::now() < end, "no {what} in 5 s");
        // real time: event poll: a parked pack read or a waiting READ of the test
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Item 3 of plan 55-07: two READs in flight that miss one big chunk (a
/// reader and its fork, on two threads, as two FUSE workers) fetch it once.
/// A's pack read is parked; B needs the same chunk while A fetches it, so B
/// waits for that fetch and reads the chunk from the slot. Before, B read
/// and checked the chunk again (two parked pack reads, two decodes).
#[test]
fn two_reads_that_miss_one_chunk_fetch_it_once() {
    let mem = Arc::new(MemShared::new());
    let w = ChunkStore::on_mem(mem.clone(), big_opts()).unwrap();
    let data = noise(CHUNK, 21);
    let (key, _) = file_of_chunks(&w, &[&data]);
    let r = read_only_with(&mem, &w, Buffers::pooled());
    let mut a = FileReader::open(&r, key).unwrap();
    let mut b = a.fork();
    let before = r.read_counters();
    let slots = Arc::clone(r.buffers().slots());
    let (r, mem2) = (&r, &mem);
    let watchdog = std::sync::mpsc::channel::<()>();
    let (tx, rx) = watchdog;
    std::thread::spawn(move || {
        // real time: fixed wait (watchdog): a hang guard, not a check of how long a call takes
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(std::time::Duration::from_secs(60)) {
            eprintln!("watchdog: two_reads_that_miss_one_chunk_fetch_it_once did not finish in 60 s");
            std::process::abort();
        }
    });
    mem.hold_reads(true);
    let (ga, gb, parked) = std::thread::scope(|sc| {
        let ta = sc.spawn(move || a.read_into(r, 0, READ).unwrap().to_vec());
        wait_for("parked pack read of A", || mem2.held_reads() == 1);
        let tb = sc.spawn(move || b.read_into(r, READ as u64, READ).unwrap().to_vec());
        wait_for("second pack read or wait of B", || mem2.held_reads() == 2 || slots.stats().waits == 1);
        let parked = mem2.held_reads();
        mem2.hold_reads(false);
        (ta.join().unwrap(), tb.join().unwrap(), parked)
    });
    drop(tx);
    assert!(ga == want(&data, 0, READ) && gb == want(&data, READ as u64, READ), "the bytes of A and B");
    let st = r.buffers().slots().stats();
    assert_eq!(parked, 1, "B read no pack: it waited for the fetch of A: {st}");
    assert_eq!(delta(before, r.read_counters()).decodes, 1, "{st}");
    assert_eq!((st.hits, st.misses, st.waits), (1, 1, 1), "{st}");
}

/// The decodes of 1 MiB READs of `files` (each 32 MiB) in turn, one reader
/// (one slot owner) for each file, as one program that reads several big
/// files at once.
fn files_in_turn(mem: &Arc<MemShared>, w: &ChunkStore, files: &[(Vec<u8>, ObjectId)], buffers: Buffers) -> (u64, SlotStats) {
    let r = read_only_with(mem, w, buffers);
    let mut rds: Vec<FileReader> = files.iter().map(|f| FileReader::open(&r, f.1).unwrap()).collect();
    let before = r.read_counters();
    for m in 0..32u64 {
        for (k, rd) in rds.iter_mut().enumerate() {
            let off = m * MIB as u64;
            assert!(rd.read_into(&r, off, MIB).unwrap().to_vec() == want(&files[k].0, off, MIB), "file {k} at {m} MiB");
        }
    }
    (delta(before, r.read_counters()).decodes, r.buffers().slots().stats())
}

/// Six files of big chunks read in turn fetch each chunk once: the slots
/// of all six fit under the 64 MiB cap when each chunk counts the bytes of
/// a buffer of about its size. A read buffer that is much larger than its
/// chunk (a reused buffer of the largest size) takes room of the cap from
/// the chunks: 229 decodes for 44 chunks.
#[test]
fn six_files_read_in_turn_fetch_each_chunk_once() {
    let mem = Arc::new(MemShared::new());
    let w = ChunkStore::on_mem(mem.clone(), big_opts()).unwrap();
    let files: Vec<(Vec<u8>, ObjectId)> = (0..6u64)
        .map(|k| {
            let d = noise(32 * MIB, 300 + k);
            let key = write(&w, &d);
            (d, key)
        })
        .collect();
    let chunks: usize = files.iter().map(|f| entries(&w, f.1).len()).sum();
    let (decodes, st) = files_in_turn(&mem, &w, &files, Buffers::pooled());
    println!("SLOT six files: chunks={chunks} decodes={decodes} {st}");
    assert_eq!(decodes as usize, chunks, "each chunk once: {st}");
    assert!(st.held_bytes <= st.cap_bytes, "{st}");
}

/// Review (c) of plan 55-07: READs that wait for the fetch of a chunk take
/// that chunk from the fetch, not from the slots. Here the chunk cannot
/// stay in the slots (their cap is below its size), so the put rejects it.
/// Three READs of one reader and its forks need the chunk at once: the
/// first fetches it, the two others wait and use its bytes. Before, each
/// waiter looked in the slots, found nothing and fetched the chunk again,
/// one after the other: 3 decodes.
#[test]
fn waiters_use_the_chunk_of_the_fetch_also_when_the_slots_reject_it() {
    let mem = Arc::new(MemShared::new());
    let w = ChunkStore::on_mem(mem.clone(), big_opts()).unwrap();
    let data = noise(CHUNK, 23);
    let (key, _) = file_of_chunks(&w, &[&data]);
    let r = read_only_with(&mem, &w, Buffers::with_slots(Arc::new(class_pool()), Arc::new(storage_engine::Slots::new(MIB))));
    let mut a = FileReader::open(&r, key).unwrap();
    let mut forks = [a.fork(), a.fork()];
    let before = r.read_counters();
    let slots = Arc::clone(r.buffers().slots());
    let (r, mem2) = (&r, &mem);
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        // real time: fixed wait (watchdog): a hang guard, not a check of how long a call takes
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(std::time::Duration::from_secs(60)) {
            eprintln!("watchdog: waiters_use_the_chunk_of_the_fetch did not finish in 60 s");
            std::process::abort();
        }
    });
    mem.hold_reads(true);
    let outs = std::thread::scope(|sc| {
        let ta = sc.spawn(move || a.read_into(r, 0, READ).unwrap().to_vec());
        wait_for("parked pack read of the first READ", || mem2.held_reads() == 1);
        let [f1, f2] = &mut forks;
        let t1 = sc.spawn(move || f1.read_into(r, READ as u64, READ).unwrap().to_vec());
        let t2 = sc.spawn(move || f2.read_into(r, 2 * READ as u64, READ).unwrap().to_vec());
        wait_for("two waiting READs", || slots.stats().waits == 2);
        mem2.hold_reads(false);
        [ta.join().unwrap(), t1.join().unwrap(), t2.join().unwrap()]
    });
    drop(tx);
    for (k, out) in outs.iter().enumerate() {
        assert!(*out == want(&data, (k * READ) as u64, READ), "the bytes of READ {k}");
    }
    let st = r.buffers().slots().stats();
    assert_eq!(st.kept, 0, "the slots rejected the chunk: {st}");
    assert_eq!(delta(before, r.read_counters()).decodes, 1, "one fetch for three READs: {st}");
}
