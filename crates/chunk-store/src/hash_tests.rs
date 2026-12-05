//! Tests of the store with more than one hash: the write hash can change and
//! the old objects stay readable. The hashers themselves are in `object-core`.

use crate::file::{file_objects, FileReader, FileWriter};
use crate::hash::{hashers, Blake3_256, ObjectHasher, TestKeyedBlake3};
use crate::mem::MemIo;
use crate::pack_io::{Kind, PackIo};
use crate::{LegacyStore, Error, ObjectId, LegacyOptions, DIGEST_LEN};
use std::collections::HashSet;
use std::sync::Arc;

/// The invariant of the tagged IDs: a store with any known write hash
/// puts a file and reads it back, and the key has the tag of that hash.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the zstd C code (ZSTD_createCCtx)")]
fn every_known_hasher_round_trips() {
    let bytes = data(7, 100_000);
    for &h in hashers() {
        let mem = MemIo::new();
        let s = open(&mem, h);
        let key = write_file(&s, &bytes);
        assert_eq!(key.tag(), h.tag(), "{}", h.name());
        assert!(file_objects(&s, key).unwrap().iter().all(|id| id.tag() == h.tag()), "{}", h.name());
        assert_eq!(read_file(&s, key), bytes, "{}", h.name());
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
}

fn open(mem: &MemIo, hasher: &'static dyn ObjectHasher) -> LegacyStore {
    LegacyStore::open_with(Arc::new(mem.clone()), LegacyOptions { hasher, ..LegacyOptions::default() }).unwrap()
}

fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}

fn write_file(s: &LegacyStore, bytes: &[u8]) -> ObjectId {
    let mut w = FileWriter::default();
    w.write(s, bytes).unwrap();
    w.finish(s).unwrap()
}

fn read_file(s: &LegacyStore, key: ObjectId) -> Vec<u8> {
    let mut r = FileReader::open(s, key).unwrap();
    let n = r.len() as usize;
    r.read(s, 0, n).unwrap()
}

/// Reopened with another write hash, the store reads and verifies the
/// old objects, and new objects carry the new tag.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the zstd C code (ZSTD_createCCtx)")]
fn a_new_write_hash_keeps_old_objects_readable() {
    let mem = MemIo::new();
    let a = data(1, 100_000);
    let ka = {
        let s = open(&mem, &Blake3_256);
        let k = write_file(&s, &a);
        s.close().unwrap();
        k
    };
    assert_eq!(ka.tag(), 0x1e);

    let s = open(&mem, &TestKeyedBlake3);
    assert_eq!(s.hasher().name(), "test-keyed-blake3");
    assert_eq!(read_file(&s, ka), a, "old file under the new write hash");
    let b = data(2, 100_000);
    let kb = write_file(&s, &b);
    assert_eq!(kb.tag(), 0xf0, "new objects carry the new tag");
    assert!(file_objects(&s, kb).unwrap().iter().all(|id| id.tag() == 0xf0));
    assert_eq!(read_file(&s, kb), b);
    s.close().unwrap();
    drop(s);

    // Without the indexes, the open scan of the sealed packs verifies
    // every record with the hasher of its tag: both tags pass.
    let mut nums = mem.list().unwrap();
    nums.sort_unstable();
    nums.pop(); // the newest pack is scanned as the active pack (no hash check)
    assert!(!nums.is_empty());
    for num in nums {
        mem.remove(num, Kind::Idx).unwrap();
    }
    let s = open(&mem, &Blake3_256);
    for k in [ka, kb] {
        for id in file_objects(&s, k).unwrap() {
            s.read(&id).unwrap();
        }
    }
    assert_eq!(read_file(&s, ka), a);
    assert_eq!(read_file(&s, kb), b);
}

/// GC keeps the live objects of both hashes and frees the dead ones.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the zstd C code (ZSTD_createCCtx)")]
fn gc_keeps_live_objects_of_both_hashes() {
    let mem = MemIo::new();
    let s = open(&mem, &Blake3_256);
    let (live_old, dead_old) = (write_file(&s, &data(1, 60_000)), write_file(&s, &data(2, 60_000)));
    s.close().unwrap();
    drop(s);
    let s = open(&mem, &TestKeyedBlake3);
    let (live_new, dead_new) = (write_file(&s, &data(3, 60_000)), write_file(&s, &data(4, 60_000)));

    let objects = |keys: [ObjectId; 2]| -> HashSet<ObjectId> {
        keys.iter().flat_map(|k| file_objects(&s, *k).unwrap()).collect()
    };
    let live = objects([live_old, live_new]);
    let dead: Vec<ObjectId> = objects([dead_old, dead_new]).into_iter().filter(|id| !live.contains(id)).collect();
    assert!(dead.iter().any(|id| id.tag() == 0x1e) && dead.iter().any(|id| id.tag() == 0xf0));

    let boundary = s.gc_begin().unwrap();
    let st = s.gc_finish(&live, boundary).unwrap();
    assert_eq!(st.removed_objects as usize, dead.len(), "{st:?}");
    assert!(dead.iter().all(|id| !s.contains(id)), "dead objects of both tags are freed");
    assert_eq!(read_file(&s, live_old), data(1, 60_000));
    assert_eq!(read_file(&s, live_new), data(3, 60_000));
}

/// An object whose tag this build does not know is an error: on read,
/// and in the open scan of a pack without its index. Never a panic.
#[test]
fn an_unknown_hash_tag_is_an_error() {
    let mem = MemIo::new();
    let s = open(&mem, &Unknown);
    let id = s.put(b"written by a newer SliceFS").unwrap();
    assert!(matches!(s.read(&id), Err(Error::UnknownHash(x)) if x == id));
    assert!(s.get(&id).is_none());
    assert!(s.read(&id).unwrap_err().to_string().contains("does not know"));
    let mut w = FileWriter::default();
    w.write(&s, b"a file").unwrap();
    let key = w.finish(&s).unwrap();
    assert!(matches!(FileReader::open(&s, key), Err(Error::UnknownHash(_))));
    s.close().unwrap();
    drop(s);

    // A second pack, so the first is a sealed pack; then lose its index.
    let s = open(&mem, &Blake3_256);
    s.put(b"known").unwrap();
    s.close().unwrap();
    drop(s);
    let first = *mem.list().unwrap().iter().min().unwrap();
    mem.remove(first, Kind::Idx).unwrap();
    let r = LegacyStore::open_with(Arc::new(mem.clone()), LegacyOptions::default());
    assert!(matches!(r, Err(Error::UnknownHash(_))), "the scan meets an unknown tag");
}

/// A pack of the older format (version 1: 32-byte IDs) is refused at
/// open, not misread.
#[test]
fn an_older_pack_format_is_refused() {
    let mem = MemIo::new();
    let mut f = mem.create(1).unwrap();
    let mut h = b"SFPK".to_vec();
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&1u64.to_le_bytes());
    f.write_at(&h, 0).unwrap();
    f.sync().unwrap();
    drop(f);
    let err = LegacyStore::open_with(Arc::new(mem.clone()), LegacyOptions::default()).err().expect("refused");
    assert!(err.to_string().contains("format version 1"), "{err}");
}
