//! One READ of a file: one walk of the leaf cursor, one batched fetch of its
//! chunks, and a reply of slices of pooled buffers (`FileReader::read_into`).

use chunk_store::file::{for_each_entry, FileReader, FileWriter, LEAF_ENTRIES, NODE_CUT_ONE_IN, NODE_MIN};
use chunk_store::{ChunkStore, ObjectId, Options, DIGEST_LEN};
use std::collections::HashSet;
use std::sync::Arc;
use storage::mem_shared::MemShared;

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

