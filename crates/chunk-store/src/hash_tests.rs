//! Tests of a front for each hash: a store has one hash for all its life, and
//! every id it makes has the tag of that hash. The hashers themselves are in
//! `object-core`.

use crate::file::{file_objects, FileReader, FileWriter};
use crate::hash::{hashers, ObjectHasher};
use crate::{ChunkStore, Error, ObjectId, Options, DIGEST_LEN};
use std::sync::Arc;
use storage::mem_shared::MemShared;

/// The invariant of the tagged IDs: a store with any known write hash
/// puts a file and reads it back, and the key has the tag of that hash.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the zstd C code (ZSTD_createCCtx)")]
fn every_known_hasher_round_trips() {
    let bytes = data(7, 100_000);
    for &h in hashers() {
        let s = open(&Arc::new(MemShared::new()), h);
        let key = write_file(&s, &bytes);
        assert_eq!(key.tag(), h.tag(), "{}", h.name());
        assert!(file_objects(&s, key).unwrap().iter().all(|id| id.tag() == h.tag()), "{}", h.name());
        assert_eq!(read_file(&s, key), bytes, "{}", h.name());
    }
}

/// A new front on the same store reads what the first front wrote, and every
/// object it writes has the tag of the one hash of the store. (An older store
/// could change its write hash and read objects of both; the engine verifies
/// every object with the hash of the store, so a store has one hash.)
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the zstd C code (ZSTD_createCCtx)")]
fn a_reopened_front_reads_the_file_of_the_first_for_each_hash() {
    for &h in hashers() {
        let mem = Arc::new(MemShared::new());
        let a = data(1, 100_000);
        let ka = {
            let s = open(&mem, h);
            let k = write_file(&s, &a);
            s.close().unwrap();
            k
        };
        let s = open(&mem, h);
        assert_eq!(read_file(&s, ka), a, "{}", h.name());
        let b = data(2, 100_000);
        let kb = write_file(&s, &b);
        assert_eq!(kb.tag(), h.tag(), "{}", h.name());
        assert!(file_objects(&s, kb).unwrap().iter().all(|id| id.tag() == h.tag()), "{}", h.name());
        assert_eq!(read_file(&s, kb), b, "{}", h.name());
    }
}

/// A hash that no build knows (as if a newer SliceFS wrote the store).
struct Unknown;
impl ObjectHasher for Unknown {
    fn name(&self) -> &'static str {
        "unknown-test"
    }
    fn tag(&self) -> u8 {
        0x77
    }
    fn digest(&self, data: &[u8]) -> [u8; DIGEST_LEN] {
        *blake3::hash(data).as_bytes()
    }
    fn stream(&self) -> Box<dyn object_core::hash::StreamDigest> {
        Box::new(object_core::hash::Blake3Stream::new(self.tag()))
    }
}

fn open(mem: &Arc<MemShared>, hasher: &'static dyn ObjectHasher) -> ChunkStore {
    ChunkStore::on_mem(mem.clone(), Options { hasher, ..Options::default() }).unwrap()
}

fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}

fn write_file(s: &ChunkStore, bytes: &[u8]) -> ObjectId {
    let mut w = FileWriter::default();
    w.write(s, bytes).unwrap();
    w.finish(s).unwrap()
}

fn read_file(s: &ChunkStore, key: ObjectId) -> Vec<u8> {
    let mut r = FileReader::open(s, key).unwrap();
    let n = r.len() as usize;
    r.read(s, 0, n).unwrap()
}

/// An object whose tag this build does not know is an error on read,
/// never a panic.
#[test]
fn an_unknown_hash_tag_is_an_error() {
    let mem = Arc::new(MemShared::new());
    let s = open(&mem, &Unknown);
    let id = s.put(b"written by a newer SliceFS").unwrap();
    assert!(matches!(s.read(&id), Err(Error::UnknownHash(x)) if x == id));
    assert!(s.get(&id).is_none());
    assert!(s.read(&id).unwrap_err().to_string().contains("does not know"));
    let mut w = FileWriter::default();
    w.write(&s, b"a file").unwrap();
    let key = w.finish(&s).unwrap();
    assert!(matches!(FileReader::open(&s, key), Err(Error::UnknownHash(_))));
}
