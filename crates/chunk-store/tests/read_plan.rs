//! One READ of a file: one walk of the leaf cursor, one batched fetch of its
//! chunks, and a reply of slices of pooled buffers (`FileReader::read_into`).

use chunk_store::file::{for_each_entry, FileReader, FileWriter, LEAF_ENTRIES, NODE_CUT_ONE_IN, NODE_MIN};
use chunk_store::engine::ReadCounts;
use chunk_store::read_out::MAX_SEGMENTS;
use chunk_store::{ChunkProfile, ChunkStore, ObjectId, Options, DIGEST_LEN};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use storage::mem_shared::MemShared;
use storage::{Listed, PackName, SharedPacks, SnapName};
use storage_engine::{read_table, Buffers, ByteClasses, Loc, Poison, Store, BUFFER_CLASSES, DEFAULT_BUFFER_BYTES, POISON};

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;
const READ: usize = 128 * KIB;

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
/// (chunks of kind 1), and they do not repeat with a short period, so the
/// chunks are distinct.
fn text(n: usize, seed: u64) -> Vec<u8> {
    xorshift(n, seed, |x| b'a' + (x >> 20 & 15) as u8)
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

fn entries(s: &ChunkStore, key: ObjectId) -> Vec<(ObjectId, u64)> {
    let mut v = Vec::new();
    for_each_entry(s, key, |id, len| v.push((id, len))).unwrap();
    v
}

/// The offsets where a leaf node ends inside the file (the cut rule of the
/// writer: at least `NODE_MIN` entries and a cut ID, or `LEAF_ENTRIES`).
fn leaf_edges(entries: &[(ObjectId, u64)]) -> Vec<u64> {
    let (mut edges, mut n, mut pos) = (Vec::new(), 0, 0u64);
    for (id, len) in entries {
        n += 1;
        pos += len;
        let w = u32::from_le_bytes(id.digest()[DIGEST_LEN - 4..].try_into().unwrap());
        if n == LEAF_ENTRIES || (n >= NODE_MIN && w & (NODE_CUT_ONE_IN - 1) == 0) {
            edges.push(pos);
            n = 0;
        }
    }
    let total: u64 = entries.iter().map(|e| e.1).sum();
    edges.retain(|&e| e < total);
    edges
}

/// The source bytes of a read: fewer at the end.
fn want(src: &[u8], offset: u64, size: usize) -> &[u8] {
    let a = (offset as usize).min(src.len());
    &src[a..(a + size).min(src.len())]
}

/// Two 4 MiB files: noise (kind 0) and text (kind 1). The seeds give each
/// file two leaf edges, so READs cross from one leaf to the next.
fn two_files(s: &ChunkStore) -> Vec<(&'static str, Vec<u8>, ObjectId)> {
    let mut files = Vec::new();
    for (name, data) in [("noise", noise(4 * MIB, 10)), ("text", text(4 * MIB, 9))] {
        let key = write(s, &data);
        let e = entries(s, key);
        let distinct: HashSet<_> = e.iter().map(|x| x.0).collect();
        assert!(distinct.len() >= 100, "{name}: {} distinct chunks", distinct.len());
        files.push((name, data, key));
    }
    files
}

#[test]
fn read_into_gives_the_bytes_of_the_file() {
    let mem = Arc::new(MemShared::new());
    let s = ChunkStore::on_mem(mem, Options::default()).unwrap();
    for (name, data, key) in two_files(&s) {
        let len = data.len() as u64;
        let edges = leaf_edges(&entries(&s, key));
        assert!(!edges.is_empty(), "{name}: the file has more than one leaf");
        let edge = edges[0];
        let ranges = [
            (0, 0),
            (0, 1),
            (1, 4096),
            (4095, 4096),
            (0, READ),
            (1000, READ),
            (edge - 5000, READ),
            (edge - 1, 2),
            (edge, 1),
            (3, MIB + 3),
            (len - 100, READ),
            (len, 10),
            (len + 5, 10),
            (0, data.len()),
        ];
        let mut warm = FileReader::open(&s, key).unwrap();
        for (offset, size) in ranges {
            let src = want(&data, offset, size);
            let mut cold = FileReader::open(&s, key).unwrap();
            let out = cold.read_into(&s, offset, size).unwrap();
            assert_eq!(out.len(), src.len(), "{name} {offset}+{size}");
            assert_eq!(out.is_empty(), src.is_empty());
            assert!(out.to_vec() == src, "{name} {offset}+{size}: read_into");
            let joined: Vec<u8> = out.io_slices().iter().flat_map(|s| s.iter().copied()).collect();
            assert!(joined == src, "{name} {offset}+{size}: io_slices");
            assert!(warm.read_into(&s, offset, size).unwrap().to_vec() == src, "{name} {offset}+{size}: warm");
            assert!(FileReader::open(&s, key).unwrap().read(&s, offset, size).unwrap() == src, "{name} {offset}+{size}: read");
        }
        // Sequential READs, aligned and not, with one reader each.
        for shift in [0u64, 1000] {
            let mut r = FileReader::open(&s, key).unwrap();
            let mut offset = shift;
            while offset < len {
                let out = r.read_into(&s, offset, READ).unwrap();
                assert!(out.to_vec() == want(&data, offset, READ), "{name} sequential at {offset}");
                if name == "noise" {
                    assert!(out.segments() <= 3, "{name} at {offset}: {out:?}");
                }
                offset += READ as u64;
            }
        }
    }
}


// ── Preads and copies of a READ ───────────────────────────────────────────────

/// The memory backend. When armed, it records each pack read as (pack,
/// offset, length).
struct Counting {
    m: Arc<MemShared>,
    armed: AtomicBool,
    reads: Mutex<Vec<(PackName, u64, usize)>>,
}

impl Counting {
    fn new() -> Arc<Counting> {
        Arc::new(Counting { m: Arc::new(MemShared::new()), armed: AtomicBool::new(false), reads: Mutex::new(Vec::new()) })
    }

    fn arm(&self) {
        self.reads.lock().unwrap().clear();
        self.armed.store(true, Ordering::SeqCst);
    }

    fn take(&self) -> Vec<(PackName, u64, usize)> {
        std::mem::take(&mut *self.reads.lock().unwrap())
    }

    /// A store on this wrapper.
    fn store(self: &Arc<Self>) -> Store {
        Store::new(self.clone(), self.m.clone(), std::env::temp_dir())
    }
}

impl SharedPacks for Counting {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        if self.armed.load(Ordering::SeqCst) {
            self.reads.lock().unwrap().push((name, off, buf.len()));
        }
        self.m.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.m.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.m.each(f)
    }
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.m.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.m.snap_read(name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.m.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.m.snap_remove(names)
    }
}

/// For each pack: the stored ranges of the chunks of the files.
fn data_ranges(m: &MemShared, chunks: &HashSet<ObjectId>) -> HashMap<PackName, Vec<Range<u64>>> {
    let mut names = Vec::new();
    m.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    let mut out = HashMap::new();
    for name in names {
        let t = read_table(m, name).unwrap();
        let v: Vec<Range<u64>> = t
            .entries
            .iter()
            .filter(|(id, _)| chunks.contains(id))
            .map(|(_, l)| l.off as u64..l.off as u64 + l.stored as u64)
            .collect();
        if !v.is_empty() {
            out.insert(name, v);
        }
    }
    out
}

/// The reads of each pack that overlap a data range of it.
fn data_reads(reads: &[(PackName, u64, usize)], ranges: &HashMap<PackName, Vec<Range<u64>>>) -> HashMap<PackName, usize> {
    let mut n = HashMap::new();
    for (name, off, len) in reads {
        let end = off + *len as u64;
        if ranges.get(name).is_some_and(|v| v.iter().any(|r| r.start < end && *off < r.end)) {
            *n.entry(*name).or_insert(0) += 1;
        }
    }
    n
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

#[test]
fn at_most_two_preads_per_pack_per_read() {
    let c = Counting::new();
    let w = ChunkStore::new(c.store(), Options::default()).unwrap();
    let files = two_files(&w);
    let mut chunks = HashSet::new();
    let mut edges = Vec::new();
    for (_, _, key) in &files {
        let e = entries(&w, *key);
        chunks.extend(e.iter().map(|x| x.0));
        edges.push(leaf_edges(&e));
    }
    let ranges = data_ranges(&c.m, &chunks);
    assert!(!ranges.is_empty(), "the chunks are in packs of the backend");
    let r = ChunkStore::read_only(c.store(), w.hasher(), w.profile()).unwrap();
    for (front, s) in [("write", &w), ("read-only", &r)] {
        let mut total = 0;
        for (f, (name, data, key)) in files.iter().enumerate() {
            for shift in [0u64, 1000] {
                let mut reader = FileReader::open(s, *key).unwrap();
                let mut offset = shift;
                let mut first = true;
                while offset < data.len() as u64 {
                    let before = s.read_counters();
                    c.arm();
                    let out = reader.read_into(s, offset, READ).unwrap();
                    let reads = c.take();
                    let d = delta(before, s.read_counters());
                    assert!(out.to_vec() == want(data, offset, READ), "{front} {name} at {offset}");
                    for (pack, n) in data_reads(&reads, &ranges) {
                        assert!(n <= 2, "{front} {name} at {offset}: {n} data reads of pack {pack}");
                        total += n;
                    }
                    let end = offset + READ as u64;
                    let in_one_leaf = !edges[f].iter().any(|&e| offset < e && e < end) && !edges[f].contains(&offset);
                    if !first && in_one_leaf {
                        assert_eq!(d.node_loads, 0, "{front} {name} at {offset}: a READ inside the leaf of the last one");
                    }
                    assert_eq!(d.reads, 1, "{front} {name} at {offset}");
                    first = false;
                    offset = end;
                }
            }
        }
        assert!(total > 0, "the {front} front reads the chunks from the packs");
    }
    c.armed.store(false, Ordering::SeqCst);
}

#[test]
fn read_counters_bound_the_copies() {
    let mem = Arc::new(MemShared::new());
    let w = ChunkStore::on_mem(mem.clone(), Options::default()).unwrap();
    let files = two_files(&w);
    let max = w.profile().max() as u64;
    // A cold read-only front: each chunk comes from a pread of a pack.
    let s = ChunkStore::read_only(Store::new(mem.clone(), mem, std::env::temp_dir()), w.hasher(), w.profile()).unwrap();
    for (name, data, key) in &files {
        let mut reader = FileReader::open(&s, *key).unwrap();
        let start = s.read_counters();
        let mut offset = 0u64;
        while offset < data.len() as u64 {
            let before = s.read_counters();
            let out = reader.read_into(&s, offset, READ).unwrap();
            assert!(out.to_vec() == want(data, offset, READ), "{name} at {offset}");
            let d = delta(before, s.read_counters());
            assert_eq!(d.reads, 1);
            assert!(d.preads >= 1, "{name} at {offset}: {d:?}");
            // The tail chunk; the head chunk comes from the slot (review
            // IN-08 of plan 55-07: the Phase 54 bound).
            assert!(d.extent_bytes <= READ as u64 + max, "{name} at {offset}: {d:?}");
            assert!(d.copied_bytes <= 2 * max, "{name} at {offset}: {d:?}");
            if *name == "noise" {
                assert_eq!(d.decoded_bytes, 0, "{name} at {offset}: {d:?}");
            } else {
                assert!(d.decoded_bytes > 0 && d.decoded_bytes <= READ as u64 + 2 * max, "{name} at {offset}: {d:?}");
            }
            offset += READ as u64;
        }
        let t = delta(start, s.read_counters());
        let mib = data.len() as u64 / MIB as u64;
        println!(
            "READ COUNTERS {name} per MiB: preads={} extent_bytes={} decoded_bytes={} copied_bytes={} decodes={}",
            t.preads / mib,
            t.extent_bytes / mib,
            t.decoded_bytes / mib,
            t.copied_bytes / mib,
            t.decodes
        );
        // Review IN-08 of plan 55-07: a sequential read fetches each chunk
        // of the default profile once (the chunk that a READ ends in comes
        // from the slot for the next READ), as in Phase 54.
        let mut chunks = 0u64;
        for_each_entry(&s, *key, |_, _| chunks += 1).unwrap();
        assert_eq!(t.decodes, chunks, "{name}: each chunk once");
    }
}

/// WR-02: three files written at the same time put their chunks in turn into
/// one pack. A READ of one file then has a gap after each chunk. The bytes
/// that one READ reads and holds stay at the chunks it needs plus `read_gap`:
/// the request plus two chunks, on a sequential reader and on a fresh one.
/// (The slot is only for a chunk larger than the READ, so with the default
/// profile a sequential READ fetches its head chunk again.)
#[test]
fn interleaved_files_read_at_most_the_needed_chunks_plus_read_gap() {
    let mem = Arc::new(MemShared::new());
    let w = ChunkStore::on_mem(mem.clone(), Options::default()).unwrap();
    let datas: Vec<Vec<u8>> = (0..3).map(|k| noise(2 * MIB, 40 + k)).collect();
    let mut writers: Vec<FileWriter> = (0..3).map(|_| FileWriter::new()).collect();
    for at in (0..2 * MIB).step_by(16 * KIB) {
        for (fw, data) in writers.iter_mut().zip(&datas) {
            fw.write(&w, &data[at..at + 16 * KIB]).unwrap();
        }
    }
    let keys: Vec<ObjectId> = writers.into_iter().map(|fw| fw.finish(&w).unwrap()).collect();
    w.sync().unwrap();
    let max = w.profile().max() as u64;
    let gap = Store::new(mem.clone(), mem.clone(), std::env::temp_dir()).t.read_gap;
    // The precondition: the chunks of the first file have chunks of the
    // other files between them.
    let chunks: HashSet<ObjectId> = entries(&w, keys[0]).iter().map(|e| e.0).collect();
    let (mut gaps, mut n) = (0, 0);
    for mut v in data_ranges(&mem, &chunks).into_values() {
        v.sort_by_key(|r| r.start);
        gaps += v.windows(2).filter(|p| p[1].start > p[0].end).count();
        n += v.len();
    }
    assert!(gaps * 2 > n, "{gaps} gaps in a pack between {n} chunks");

    let s = ChunkStore::read_only(Store::new(mem.clone(), mem, std::env::temp_dir()), w.hasher(), w.profile()).unwrap();
    let (data, key) = (&datas[0], keys[0]);
    let mut reader = FileReader::open(&s, key).unwrap();
    for (sequential, shift) in [(true, 0u64), (false, 1000)] {
        let mut offset = shift;
        while offset < data.len() as u64 {
            let before = s.read_counters();
            let out = if sequential {
                reader.read_into(&s, offset, READ).unwrap()
            } else {
                FileReader::open(&s, key).unwrap().read_into(&s, offset, READ).unwrap()
            };
            assert!(out.to_vec() == want(data, offset, READ), "at {offset}");
            let d = delta(before, s.read_counters());
            let chunks = if sequential { 1 } else { 2 };
            let bound = READ as u64 + chunks * max + gap;
            assert_eq!(d.decoded_bytes, 0, "noise is stored as it is");
            // The batch holds its extent buffers (and no decode buffer).
            assert!(d.extent_bytes <= bound, "sequential {sequential} at {offset}: {d:?}, bound {bound}");
            assert!(d.copied_bytes <= 2 * max, "at {offset}: {d:?}");
            offset += READ as u64;
        }
    }
}

// ── A second READ, stale bytes, changed bytes, odd trees, big chunks ─────────

#[test]
fn fork_keeps_the_nodes_warm() {
    let s = ChunkStore::on_mem(Arc::new(MemShared::new()), Options::default()).unwrap();
    let files = two_files(&s);
    let (_, data, key) = &files[0];
    let edge = leaf_edges(&entries(&s, *key))[0];
    assert!(edge > 3 * READ as u64, "the first three READs are in the first leaf");
    let mut r = FileReader::open(&s, *key).unwrap();
    assert!(r.read_into(&s, 0, READ).unwrap().to_vec() == want(data, 0, READ));
    let before = s.read_counters();
    let mut f = r.fork();
    assert_eq!(f.key(), r.key());
    assert_eq!(f.len(), r.len());
    let out = f.read_into(&s, READ as u64, READ).unwrap();
    let d = delta(before, s.read_counters());
    assert!(out.to_vec() == want(data, READ as u64, READ), "the fork reads right");
    assert_eq!(d.node_loads, 0, "the fork has the nodes of the reader");
    assert!(Arc::ptr_eq(f.slot(), r.slot()), "the fork and its reader share one slot");
    let max = s.profile().max() as u64;
    assert!(d.copied_bytes > 0 && d.copied_bytes <= max, "the fork keeps the chunk that it ends in, a copy of at most one chunk: {d:?}");
    // The reader still reads right after the fork read, and the next READ
    // starts in the chunk that the fork kept in the shared slot.
    let before = s.read_counters();
    assert!(r.read_into(&s, READ as u64, READ).unwrap().to_vec() == want(data, READ as u64, READ));
    let d = delta(before, s.read_counters());
    assert_eq!(d.node_loads, 0);
    let hits = s.buffers().slots().stats().hits;
    let before = s.read_counters();
    assert!(r.read_into(&s, 2 * READ as u64, READ).unwrap().to_vec() == want(data, 2 * READ as u64, READ));
    let d = delta(before, s.read_counters());
    assert_eq!(s.buffers().slots().stats().hits, hits + 1, "the head chunk of the READ comes from the slot");
    assert!(d.extent_bytes <= READ as u64 + max, "{d:?}");
}

#[test]
fn poison_shows_no_stale_bytes_in_replies() {
    let mem = Arc::new(MemShared::new());
    let mut st = Store::new(mem.clone(), mem.clone(), std::env::temp_dir());
    st.buffers = Arc::new(Buffers::new(Arc::new(Poison::new(ByteClasses::new("test", &BUFFER_CLASSES, DEFAULT_BUFFER_BYTES), POISON))));
    let s = ChunkStore::new(st, Options::default()).unwrap();
    let a = noise(MIB + 17, 3);
    let b = text(300 * KIB + 5, 5);
    let (ka, kb) = (write(&s, &a), write(&s, &b));
    let mut readers = [(FileReader::open(&s, ka).unwrap(), &a), (FileReader::open(&s, kb).unwrap(), &b)];
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for i in 0..200 {
        let (r, src) = &mut readers[i % 2];
        let len = src.len() as u64;
        let size = 1 + (next() % (2 * READ as u64)) as usize;
        // Every fifth READ ends at the end of the file.
        let offset = if i % 5 == 4 { len.saturating_sub(size as u64) } else { next() % len };
        let out = r.read_into(&s, offset, size).unwrap();
        assert!(out.to_vec() == want(src, offset, size), "READ {i}: {offset}+{size} of {len}");
    }
    assert!(s.buffers().stats().pool.hits > 0, "buffers were used again: {:?}", s.buffers().stats());
}

/// The pack and the place of the chunk `id`.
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

#[test]
fn one_changed_byte_fails_read_into() {
    let mem = Arc::new(MemShared::new());
    let s = ChunkStore::on_mem(mem.clone(), Options::default()).unwrap();
    let files = two_files(&s);
    let mut damaged = Vec::new();
    for (kind, (name, _, key)) in files.iter().enumerate() {
        // A chunk near the middle of the file, of the kind of the file.
        let e = entries(&s, *key);
        let (mut at, mut k) = (0u64, 0);
        while at < 2 * MIB as u64 {
            at += e[k].1;
            k += 1;
        }
        let (pack, loc) = place_of(&mem, &e[k].0);
        assert_eq!(loc.kind as usize, kind, "{name}: a chunk of kind {kind}");
        mem.damage(pack, loc.off as u64 + loc.stored as u64 / 2);
        damaged.push((at, e[k].1));
    }
    let r = ChunkStore::read_only(Store::new(mem.clone(), mem.clone(), std::env::temp_dir()), s.hasher(), s.profile()).unwrap();
    for (front, s) in [("write", &s), ("read-only", &r)] {
        for ((name, data, key), (at, len)) in files.iter().zip(&damaged) {
            let mut fr = FileReader::open(s, *key).unwrap();
            let e = fr.read_into(s, at + len / 2 - 10, 20).unwrap_err();
            assert!(matches!(e, chunk_store::Error::Corrupt(_)), "{front} {name}: {e}");
            let e = FileReader::open(s, *key).unwrap().read_into(s, at - 1000, READ).unwrap_err();
            assert!(matches!(e, chunk_store::Error::Corrupt(_)), "{front} {name}: {e}");
            let out = FileReader::open(s, *key).unwrap().read_into(s, 0, READ).unwrap();
            assert!(out.to_vec() == want(data, 0, READ), "{front} {name}: a READ away from the changed chunk");
        }
    }
}

#[test]
fn many_tiny_chunks_stay_under_the_segment_cap() {
    let s = ChunkStore::on_mem(Arc::new(MemShared::new()), Options::default()).unwrap();
    let zeros = s.zero_chunk().1.len();
    let objects: Vec<(ObjectId, Vec<u8>)> = (0..2000u64)
        .map(|k| {
            let b = noise(64, 1000 + k);
            (s.put(&b).unwrap(), b)
        })
        .collect();
    s.sync().unwrap();
    // A permuted order: neighbours in the file are not neighbours in a pack.
    let mut w = FileWriter::new();
    let mut src = Vec::new();
    for k in 0..2000usize {
        let (id, b) = &objects[k * 7 % 2000];
        w.push_chunk(&s, *id, 64).unwrap();
        src.extend_from_slice(b);
        if k % 500 == 499 {
            w.write_zeros(&s, zeros as u64).unwrap();
            src.resize(src.len() + zeros, 0);
        }
    }
    let key = w.finish(&s).unwrap();
    let zid = s.zero_chunk().0[0];
    assert_eq!(entries(&s, key).iter().filter(|e| e.0 == zid).count(), 4, "zero chunks between the tiny ones");
    for offset in [0u64, 7, 32 * KIB as u64 + 3] {
        let out = FileReader::open(&s, key).unwrap().read_into(&s, offset, READ).unwrap();
        assert!(out.to_vec() == want(&src, offset, READ), "at {offset}");
        assert!(out.segments() <= MAX_SEGMENTS, "at {offset}: {out:?}");
        assert!(out.segments() >= MAX_SEGMENTS - 1, "at {offset}: the cap cut the READ: {out:?}");
    }
}

#[test]
fn a_repeated_chunk_id_reads_twice() {
    let s = ChunkStore::on_mem(Arc::new(MemShared::new()), Options::default()).unwrap();
    let b = noise(5000, 77);
    let id = s.put(&b).unwrap();
    let mut w = FileWriter::new();
    w.push_chunk(&s, id, b.len() as u64).unwrap();
    w.push_chunk(&s, id, b.len() as u64).unwrap();
    let key = w.finish(&s).unwrap();
    let src = [&b[..], &b[..]].concat();
    for (offset, size) in [(0u64, 10_000usize), (100, 9000), (4999, 2)] {
        let out = FileReader::open(&s, key).unwrap().read_into(&s, offset, size).unwrap();
        assert!(out.to_vec() == want(&src, offset, size), "{offset}+{size}");
    }
    // A READ that ends inside the first entry keeps the chunk in the slot;
    // the next READ takes both entries from it.
    let mut r = FileReader::open(&s, key).unwrap();
    assert!(r.read_into(&s, 0, 100).unwrap().to_vec() == src[..100]);
    assert!(r.read_into(&s, 100, 9000).unwrap().to_vec() == src[100..9100]);
}

/// A tree that lists one chunk with two lengths: the slot holds the chunk
/// of the first entry, but the second entry says another length, so the
/// chunk is fetched and its length check fails (no slice past the slot).
#[test]
fn the_slot_needs_the_length_of_the_entry() {
    let s = ChunkStore::on_mem(Arc::new(MemShared::new()), Options::default()).unwrap();
    let b = noise(5000, 78);
    let id = s.put(&b).unwrap();
    let mut w = FileWriter::new();
    w.push_chunk(&s, id, 5000).unwrap();
    w.push_chunk(&s, id, 6000).unwrap();
    let key = w.finish(&s).unwrap();
    let mut warm = FileReader::open(&s, key).unwrap();
    assert!(warm.read_into(&s, 0, 100).unwrap().to_vec() == b[..100], "the READ fills the slot");
    for (name, r) in [("warm", &mut warm), ("cold", &mut FileReader::open(&s, key).unwrap())] {
        match r.read_into(&s, 10_500, 100) {
            Err(chunk_store::Error::Corrupt(m)) => assert!(m.contains("manifest says 6000"), "{name}: {m}"),
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn chunks_of_16_mib_read_in_128_kib_reads() {
    let profile = ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap();
    let s = ChunkStore::on_mem(Arc::new(MemShared::new()), Options { profile, ..Options::default() }).unwrap();
    let data = noise(40 * MIB, 21);
    let key = write(&s, &data);
    assert!(entries(&s, key).len() >= 3, "the file has chunks of several MiB");
    let mut r = FileReader::open(&s, key).unwrap();
    let mut offset = 0u64;
    while offset < data.len() as u64 {
        let out = r.read_into(&s, offset, READ).unwrap();
        assert!(out.to_vec() == want(&data, offset, READ), "at {offset}");
        offset += READ as u64;
    }
    let st = s.buffers().stats();
    assert!(st.held_bytes <= DEFAULT_BUFFER_BYTES as u64, "{st:?}");
}
