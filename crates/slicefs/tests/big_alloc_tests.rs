//! Item 2 of plan 55-07: on macOS the memory of a read of big chunks must
//! not grow with the bytes read. Each fetch of a chunk above the largest
//! class of the read buffers (1152 KiB) has a buffer of the size of its
//! chunk, freed after its use. The macOS allocator keeps such freed blocks
//! dirty for later mallocs (its large cache), so the memory that SliceFS
//! frees stays charged to the daemon, and it grew with the count of chunks
//! read (the daemon of plan 55-05: a peak footprint of 83 / 180 / 212 /
//! 237 MiB for files of 64 / 256 / 512 / 1024 MiB).
//!
//! One test in this binary: the footprint is of the whole process. The
//! files are in a directory store and their bytes come from a seeded
//! stream, so no copy of a file is in memory.
#![cfg(target_os = "macos")]

use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkProfile, ChunkStore, ObjectId, Options};
use slicefs::alloc_tune;

const MIB: usize = 1 << 20;
/// The size of each file, in MiB.
const FILE_MIB: usize = 64;

/// MiB `i` of the file `seed`: bytes that do not compress (chunks of kind 0).
fn piece(seed: u64, i: usize) -> Vec<u8> {
    let mut x = (seed << 32 | i as u64).wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..MIB)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn mib(b: u64) -> f64 {
    b as f64 / MIB as f64
}

/// A directory store with 1 / 4 / 16 MiB chunks and the files `seeds`.
fn store(dir: &std::path::Path, seeds: &[u64]) -> (ChunkStore, Vec<ObjectId>) {
    let opts = Options { profile: ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap(), ..Options::default() };
    let es = chunk_store::engine::dir_store_with(dir, storage::FileSync::Skip).unwrap();
    let s = ChunkStore::new(ChunkStore::prepare(es, &opts).unwrap(), opts).unwrap();
    let keys = seeds
        .iter()
        .map(|&seed| {
            let mut w = FileWriter::new();
            for i in 0..FILE_MIB {
                w.write(&s, &piece(seed, i)).unwrap();
            }
            w.finish(&s).unwrap()
        })
        .collect();
    s.sync().unwrap();
    (s, keys)
}

/// The memory that the slot of a reader held goes back to the system when
/// the slot lets it go: the footprint goes down by about the held bytes.
/// With the system allocator of macOS it stays: the allocator keeps the
/// freed blocks dirty.
fn freed_slot_memory_goes_back(s: &ChunkStore, key: ObjectId, seed: u64) {
    let mut rd = FileReader::open(s, key).unwrap();
    for i in 0..FILE_MIB {
        let got = rd.read_into(s, (i * MIB) as u64, MIB).unwrap();
        assert!(got.to_vec() == piece(seed, i), "READ at {i} MiB");
    }
    let held = s.buffers().slots().stats().held_bytes;
    let (before, _) = alloc_tune::footprint().expect("macOS gives the footprint");
    drop(rd);
    let (after, _) = alloc_tune::footprint().unwrap();
    assert_eq!(s.buffers().slots().stats().held_bytes, 0, "the drop of the reader freed its slot");
    let gone = before.saturating_sub(after);
    println!("FOOTPRINT slots held {:.1} MiB; footprint {:.1} -> {:.1} MiB (-{:.1})", mib(held), mib(before), mib(after), mib(gone));
    assert!(held >= 16 * MIB as u64, "the slot held big chunks: {held}");
    assert!(gone >= held / 4 * 3, "the freed {:.1} MiB of the slot stay in the footprint (only {:.1} MiB went back)", mib(held), mib(gone));
}

/// A freed block of the size of a big chunk goes back to the system at
/// once: the footprint goes down by its size. Eight blocks of 9-16 MiB, each
/// filled, then freed. With the system allocator of macOS they stay in its
/// large cache, dirty.
fn freed_big_blocks_go_back() {
    let blocks: Vec<Vec<u8>> = (9..=16).map(|m| vec![0xA5; m * MIB]).collect();
    let total: u64 = blocks.iter().map(|b| b.len() as u64).sum();
    let (before, _) = alloc_tune::footprint().expect("macOS gives the footprint");
    drop(blocks);
    let (after, _) = alloc_tune::footprint().unwrap();
    let gone = before.saturating_sub(after);
    println!("FOOTPRINT freed {:.1} MiB of blocks; footprint {:.1} -> {:.1} MiB (-{:.1})", mib(total), mib(before), mib(after), mib(gone));
    assert!(gone >= total / 8 * 7, "the freed {:.1} MiB stay in the footprint (only {:.1} MiB went back)", mib(total), mib(gone));
}

#[test]
fn the_memory_of_big_chunks_goes_back_to_the_system() {
    freed_big_blocks_go_back();
    let dir = tempfile::tempdir().unwrap();
    let (s, keys) = store(dir.path(), &[1]);
    freed_slot_memory_goes_back(&s, keys[0], 1);
}
