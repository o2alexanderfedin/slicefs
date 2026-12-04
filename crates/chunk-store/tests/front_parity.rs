//! The engine front (`EngineStore`) against the old `ChunkStore`: the same
//! test bodies run on both, and the front has tests of its own for what the
//! old store does not have (the error map, the lost lease, the read-only front).

use chunk_store::engine::{EngineStore, FrontOptions};
use chunk_store::{Blake3_256, ChunkStore, Error, ObjectHasher, ObjectId, Options};
use std::path::Path;
use tempfile::TempDir;

/// The most bytes of an object in the engine (`Tuning::max_object`).
const ENGINE_MAX_OBJECT: usize = 1 << 20;

/// The bytes of all files below `dir`.
fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            if m.is_dir() {
                dir_bytes(&e.path())
            } else {
                m.len()
            }
        })
        .sum()
}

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

/// Each test body below runs on the old store and on the front. `$open` opens
/// the store of a directory; `$limit` is the most bytes of an object that the
/// store takes, or `None` when it has no limit near 1 MiB.
macro_rules! parity {
    ($m:ident, $ty:ty, $open:expr, $limit:expr) => {
        mod $m {
            use super::*;

            fn open(dir: &Path) -> $ty {
                ($open)(dir)
            }

            #[test]
            fn same_bytes_give_the_same_id_on_both_stores() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                for i in 0..100u64 {
                    let data = random(1 + (i as usize * 37) % 5000, i + 7);
                    assert_eq!(s.put(&data).unwrap(), Blake3_256.id(&data), "object {i}");
                }
            }

            #[test]
            fn a_second_put_of_the_same_bytes_is_a_dedup_hit() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                let data = random(64 * 1024, 3);
                let id = s.put(&data).unwrap();
                s.sync().unwrap();
                let before = dir_bytes(dir.path());
                assert_eq!(s.put(&data).unwrap(), id);
                s.sync().unwrap();
                let grown = dir_bytes(dir.path()) - before;
                assert!(grown < 4096, "the second put grew the store by {grown} bytes");
            }

            #[test]
            fn the_zero_chunk_needs_no_store_read() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                let (ids, zeros) = s.zero_chunk();
                assert_eq!(zeros.len(), s.profile().max() as usize);
                assert!(zeros.iter().all(|b| *b == 0));
                assert_eq!(ids[0], Blake3_256.id(zeros));
                assert!(ids.contains(&s.hasher().id(zeros)));
                // Nothing is stored, and the helper still has the answer.
                assert!(!s.contains(&ids[0]));
                assert_eq!(s.put(zeros).unwrap(), ids[0]);
            }

            #[test]
            fn contains_try_contains_get_and_stored_len_agree() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                let data = random(3000, 11);
                let id = s.put(&data).unwrap();
                assert!(s.contains(&id));
                assert!(s.try_contains(&id).unwrap());
                assert_eq!(s.get(&id).unwrap(), data);
                assert!(s.stored_len(&id).is_some());
                let unknown = Blake3_256.id(b"nobody put this");
                assert!(!s.contains(&unknown));
                assert!(!s.try_contains(&unknown).unwrap());
                assert!(s.get(&unknown).is_none());
                assert!(s.stored_len(&unknown).is_none());
                assert!(matches!(s.read(&unknown), Err(Error::Missing(m)) if m == unknown));
            }

            #[test]
            fn read_your_writes_before_sync() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                let data = random(777, 5);
                let id = s.put(&data).unwrap();
                assert_eq!(s.read(&id).unwrap(), data);
                assert!(s.contains(&id));
            }

            #[test]
            fn an_object_larger_than_the_limit_is_refused_the_same_way() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                match $limit {
                    Some(limit) => {
                        let big = vec![1u8; limit + 1];
                        assert!(matches!(s.put(&big), Err(Error::TooLarge(n)) if n == limit + 1));
                        // The refused object is not stored, and one of the limit is.
                        assert!(!s.contains(&Blake3_256.id(&big)));
                        assert!(s.put(&random(limit, 2)).is_ok());
                    }
                    // The engine is stricter: the old store has no limit near 1 MiB.
                    None => {
                        let big = random(ENGINE_MAX_OBJECT + 1, 2);
                        let id = s.put(&big).unwrap();
                        assert_eq!(s.read(&id).unwrap(), big);
                    }
                }
            }

            #[test]
            fn a_reopen_after_sync_keeps_every_object() {
                let dir = TempDir::new().unwrap();
                let mut want = Vec::new();
                {
                    let s = open(dir.path());
                    for i in 0..200u64 {
                        let data = random(100 + (i as usize * 13) % 4000, 100 + i);
                        want.push((s.put(&data).unwrap(), data));
                    }
                    s.sync().unwrap();
                    s.close().unwrap();
                }
                let s = open(dir.path());
                for (id, data) in &want {
                    assert!(s.contains(id));
                    assert_eq!(&s.read(id).unwrap(), data);
                }
            }
        }
    };
}

parity!(old, ChunkStore, |d: &Path| ChunkStore::open(d, Options::default()).unwrap(), None::<usize>);
parity!(
    engine,
    EngineStore,
    |d: &Path| EngineStore::open_dir(d, FrontOptions::default()).unwrap(),
    Some(ENGINE_MAX_OBJECT)
);

#[test]
fn both_stores_give_the_same_ids_for_the_same_bytes() {
    let a = TempDir::new().unwrap();
    let b = TempDir::new().unwrap();
    let old = ChunkStore::open(a.path(), Options::default()).unwrap();
    let new = EngineStore::open_dir(b.path(), FrontOptions::default()).unwrap();
    for i in 0..100u64 {
        let data = random((i as usize * 53) % 9000, 900 + i);
        assert_eq!(old.put(&data).unwrap(), new.put(&data).unwrap(), "object {i}");
    }
}
