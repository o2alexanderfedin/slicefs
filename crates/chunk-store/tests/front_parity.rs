//! The engine front (`EngineStore`) against the old `ChunkStore`: the same
//! test bodies run on both, and the front has tests of its own for what the
//! old store does not have (the error map, the lost lease, the read-only front).

use chunk_store::engine::{EngineStore, FrontOptions};
use chunk_store::{Blake3_256, ObjectHasher, ObjectId};
use tempfile::TempDir;

/// Deterministic bytes that zstd cannot make smaller.
fn random(n: usize, seed: u64) -> Vec<u8> {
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

#[test]
fn engine_store_round_trip_on_a_directory() {
    let dir = TempDir::new().unwrap();
    let mut want: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    {
        let s = EngineStore::open_dir(dir.path(), FrontOptions::default()).unwrap();
        for i in 0..1000u64 {
            let data = random(64 + (i as usize % 300), i + 1);
            let id = s.put(&data).unwrap();
            assert_eq!(id, Blake3_256.id(&data), "the id is the BLAKE3-256 id of the bytes");
            want.push((id, data));
        }
        let id = s.put(&[]).unwrap();
        assert_eq!(id, Blake3_256.id(&[]));
        want.push((id, Vec::new()));
        s.sync().unwrap();
        s.close().unwrap();
    }
    let s = EngineStore::open_dir(dir.path(), FrontOptions::default()).unwrap();
    for (id, data) in &want {
        assert_eq!(&s.read(id).unwrap(), data);
    }
    s.close().unwrap();
}
