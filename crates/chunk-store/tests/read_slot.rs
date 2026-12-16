//! The decoded-chunk slot of a reader (READ-04): a chunk larger than the
//! READ is fetched and checked once, and the READs that follow inside it use
//! the shared buffer of the slot with no fetch, no hash and no copy.

use chunk_store::engine::ReadCounts;
use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkProfile, ChunkStore, ObjectId, Options};
use std::sync::Arc;
use storage::mem_shared::MemShared;
use storage::{PackName, SharedPacks};
use storage_engine::{read_table, Loc, SlotStats, Store};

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
