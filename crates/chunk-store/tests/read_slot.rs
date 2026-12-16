//! The decoded-chunk slot of a reader (READ-04): a chunk larger than the
//! READ is fetched and checked once, and the READs that follow inside it use
//! the shared buffer of the slot with no fetch, no hash and no copy.

use chunk_store::engine::ReadCounts;
use chunk_store::file::{for_each_entry, FileReader, FileWriter};
use chunk_store::{ChunkProfile, ChunkStore, ObjectId, Options};
use std::sync::Arc;
use storage::mem_shared::MemShared;
use storage::{PackName, SharedPacks};
use storage_engine::{read_table, Buffers, Loc, SlotStats, Store};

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
            println!("SLOT {front} {name}: reads={} decodes={} hits={hits} misses={misses} kept={kept} copied_bytes={}", d.reads, d.decodes, d.copied_bytes);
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

/// CONTEXT [Switch]: with `Buffers::none()` (the key `pools = false`) each
/// READ inside a big chunk fetches and checks it again.
#[test]
fn pools_off_decodes_each_read() {
    let mem = Arc::new(MemShared::new());
    let s = front_with(&mem, big_opts(), Buffers::none());
    let data = noise(CHUNK, 3);
    let (key, _) = file_of_chunks(&s, &[&data]);
    let mut reader = FileReader::open(&s, key).unwrap();
    let before = s.read_counters();
    for k in 0..CHUNK / READ {
        let offset = (k * READ) as u64;
        assert!(reader.read_into(&s, offset, READ).unwrap().to_vec() == want(&data, offset, READ), "at {offset}");
    }
    let d = delta(before, s.read_counters());
    let st = s.buffers().slots().stats();
    println!("SLOT pools off noise: reads={} decodes={} hits={} misses={} kept={} held_bytes={}", d.reads, d.decodes, st.hits, st.misses, st.kept, st.held_bytes);
    assert_eq!((d.reads, d.decodes), (128, 128), "{d:?}");
    assert_eq!((st.hits, st.kept, st.held, st.held_bytes), (0, 0, 0, 0), "{st}");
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

/// CONTEXT [Slot] when: a chunk not larger than the READ never touches the
/// slot; a READ smaller than the chunks uses it.
#[test]
fn small_chunks_never_use_the_slot() {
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
    assert_eq!((st.hits, st.misses, st.kept, st.held, st.held_bytes), (0, 0, 0, 0, 0), "128 KiB READs: {st}");

    let small = 4 * KIB;
    let mut offset = 0u64;
    while offset < data.len() as u64 {
        assert!(reader.read_into(&s, offset, small).unwrap().to_vec() == want(&data, offset, small), "at {offset}");
        offset += small as u64;
    }
    let st = slots.stats();
    assert!(st.kept > 0 && st.hits > 0 && st.held == 1, "4 KiB READs: {st}");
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

        r.drop_slot();
        let e = r.read_into(&s, 2 * READ as u64, READ).unwrap_err();
        assert!(matches!(e, chunk_store::Error::Corrupt(_)), "{name}: the fetch after drop_slot is checked: {e}");
        let e = FileReader::open(&s, *key).unwrap().read_into(&s, 0, READ).unwrap_err();
        assert!(matches!(e, chunk_store::Error::Corrupt(_)), "{name}: a new reader fetches and checks: {e}");
    }
}
