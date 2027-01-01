//! The bytes of a pack: the stored objects one after the other, then a table
//! of them, then a tail.
//!
//! ```text
//! table: per object, id 33, offset u32, stored u32, raw u32, kind u8
//! tail:  magic 8, count u32, data length u32, hash 16, writer 16, number u64
//! ```
//!
//! An object is stored as it is, or as one zstd frame when that is smaller.
//!
//! The writer and the number are the origin of the pack. The hash of the tail
//! covers the table and the origin, so a changed origin gives `Corrupt`. Two
//! packs never have the same origin, so the hash of all bytes of a pack (its
//! key, see [`key_of`]) is unique also when two packs hold the same objects.

use crate::codecs::Codecs;
use object_core::ObjectId;
use object_core::hash::{DEFAULT_HASHER, ObjectHasher};
use storage::{ErrorKind, PackName, Result, SharedPacks, StoreError, WriterId};

pub const ID: usize = 33;
/// The bytes of a table entry.
pub const ENTRY: usize = ID + 13;
pub const TAIL: usize = 56;
const MAGIC: &[u8; 8] = b"slfspak2";
/// The offsets in the tail: the hash and the origin.
const T_HASH: usize = 16;
const T_ORIGIN: usize = 32;
/// The bytes that the first read of a table takes.
const FIRST_READ: u64 = 64 << 10;

/// The writer of a pack and the number that it gave the pack.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Origin {
    pub writer: WriterId,
    pub num: u64,
}

impl Origin {
    fn bytes(&self) -> [u8; TAIL - T_ORIGIN] {
        let mut b = [0; TAIL - T_ORIGIN];
        b[..16].copy_from_slice(&self.writer.0.to_le_bytes());
        b[16..].copy_from_slice(&self.num.to_le_bytes());
        b
    }

    fn of(b: &[u8]) -> Origin {
        let writer = u128::from_le_bytes(b[..16].try_into().expect("16 bytes"));
        Origin {
            writer: WriterId(writer),
            num: u64_at(b, 16),
        }
    }
}

/// The hash of the tail: the table, then the origin.
fn tail_hash(table: &[u8], origin: &[u8]) -> [u8; 16] {
    let mut h = blake3::Hasher::new();
    h.update(table);
    h.update(origin);
    let mut out = [0; 16];
    out.copy_from_slice(&h.finalize().as_bytes()[..16]);
    out
}

/// The table of a pack and its origin.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Table {
    pub origin: Origin,
    pub entries: Vec<(ObjectId, Loc)>,
}

/// The key of a pack: the hash of the store over all bytes of the pack. The
/// tail holds the origin, so two packs never have the same key. The backend
/// stores a pack under this key (`pack/<h2>/<hex>`).
pub fn key_of(hasher: &dyn ObjectHasher, bytes: &[u8]) -> ObjectId {
    hasher.id(bytes)
}

/// Where an object is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Loc {
    /// The number of the pack in a list of its owner.
    pub pack: u64,
    pub off: u32,
    /// The stored bytes.
    pub stored: u32,
    /// The bytes of the object.
    pub raw: u32,
    /// 0: as it is. 1: one zstd frame.
    pub kind: u8,
}

impl Loc {
    pub fn end(&self) -> u64 {
        u64::from(self.off) + u64::from(self.stored)
    }
}

/// The id of an object under the default hash (BLAKE3). A store that uses
/// another hash makes its ids with `Store::object_id`.
pub fn object_id(data: &[u8]) -> ObjectId {
    DEFAULT_HASHER.id(data)
}

pub fn corrupt(op: &'static str) -> StoreError {
    StoreError::new(ErrorKind::Corrupt, op)
}

/// The first 16 bytes of the hash.
pub fn short_hash(data: &[u8]) -> [u8; 16] {
    let mut h = [0; 16];
    h.copy_from_slice(&blake3::hash(data).as_bytes()[..16]);
    h
}

pub fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

pub fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

pub fn id_at(b: &[u8], at: usize) -> ObjectId {
    ObjectId(b[at..at + ID].try_into().expect("33 bytes"))
}

/// Objects longer than this are compressed one at a time, into one buffer
/// that all threads share (see [`Codecs::compress`]).
pub const BIG_OBJECT: usize = 1 << 20;

/// The stored form of an object, or `None` when it is stored as it is (see
/// [`Codecs::compress`]).
pub fn compress(codecs: &Codecs, data: &[u8], level: i32) -> Option<Vec<u8>> {
    codecs.compress(data, level)
}

/// The object of stored bytes, checked with the hash of the store. An id of
/// another hash is never right. The same checks as [`check_into`], into a new
/// `Vec`: for the collector and for the buffers of a writer.
pub fn check(
    codecs: &Codecs,
    hasher: &dyn ObjectHasher,
    id: &ObjectId,
    loc: &Loc,
    stored: &[u8],
) -> Option<Vec<u8>> {
    if id.tag() != hasher.tag() {
        return None;
    }
    match loc.kind {
        0 => check_into(codecs, hasher, id, loc, stored, &mut []).map(<[u8]>::to_vec),
        // No zeros first: zstd writes each byte of the new Vec.
        1 => codecs.decompress(stored, loc.raw as usize).filter(|data| verified(hasher, id, loc, data)),
        _ => None,
    }
}

/// The object of stored bytes, checked where it lies, with the hash of the
/// store. An id of another hash is never right.
///
/// - Kind 0 (as it is): the hash of `stored` is checked, and the result is
///   `stored` itself, with no copy. `out` is not used: an empty slice is
///   fine.
/// - Kind 1 (one zstd frame): the frame is decompressed into
///   `out[..loc.raw]`, and the hash of these bytes is checked. `out` must
///   have at least `loc.raw` bytes; the bytes of `out` past `loc.raw` do not
///   change.
///
/// On `None` the bytes of `out` are not checked: the caller must not use
/// them.
pub fn check_into<'a>(
    codecs: &Codecs,
    hasher: &dyn ObjectHasher,
    id: &ObjectId,
    loc: &Loc,
    stored: &'a [u8],
    out: &'a mut [u8],
) -> Option<&'a [u8]> {
    if id.tag() != hasher.tag() {
        return None;
    }
    let raw = loc.raw as usize;
    let data: &'a [u8] = match loc.kind {
        0 => stored,
        1 => {
            let out = out.get_mut(..raw)?;
            if codecs.decompress_into(stored, out)? != raw {
                return None;
            }
            out
        }
        _ => return None,
    };
    verified(hasher, id, loc, data).then_some(data)
}

/// The bytes of an object have the length and the hash that the store expects.
fn verified(hasher: &dyn ObjectHasher, id: &ObjectId, loc: &Loc, data: &[u8]) -> bool {
    data.len() == loc.raw as usize && hasher.id(data) == *id
}

fn loc_at(b: &[u8], at: usize) -> (ObjectId, Loc) {
    let n = at + ID;
    let loc = Loc {
        pack: 0,
        off: u32_at(b, n),
        stored: u32_at(b, n + 4),
        raw: u32_at(b, n + 8),
        kind: b[n + 12],
    };
    (id_at(b, at), loc)
}

/// Adds the table and the tail to the data of a pack.
pub fn seal(data: &mut Vec<u8>, entries: &[(ObjectId, Loc)], origin: Origin) {
    let objects = data.len() as u32;
    let start = data.len();
    for (id, l) in entries {
        data.extend_from_slice(&id.0);
        for n in [l.off, l.stored, l.raw] {
            data.extend_from_slice(&n.to_le_bytes());
        }
        data.push(l.kind);
    }
    let origin = origin.bytes();
    let hash = tail_hash(&data[start..], &origin);
    data.extend_from_slice(MAGIC);
    data.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    data.extend_from_slice(&objects.to_le_bytes());
    data.extend_from_slice(&hash);
    data.extend_from_slice(&origin);
}

/// Puts another origin into a sealed pack, with the hash of the tail that
/// goes with it. The data and the table do not change.
pub fn set_origin(pack: &mut [u8], origin: Origin) {
    let tail = pack.len() - TAIL;
    let table = tail - u32_at(pack, tail + 8) as usize * ENTRY;
    let origin = origin.bytes();
    let hash = tail_hash(&pack[table..tail], &origin);
    pack[tail + T_HASH..tail + T_ORIGIN].copy_from_slice(&hash);
    pack[tail + T_ORIGIN..].copy_from_slice(&origin);
}

/// Reads the table of a pack.
pub fn read_table(packs: &dyn SharedPacks, name: PackName) -> Result<Table> {
    read_table_hint(packs, name, false)
}

/// A one-entry candidate from an advisory index lets the first range be
/// exactly the entry and tail. The actual table, including its hash and
/// bounds, is still checked. A wrong hint merely needs a second range.
pub(crate) fn read_table_hint(packs: &dyn SharedPacks, name: PackName, one_entry: bool) -> Result<Table> {
    let len = name.len;
    let bad = || corrupt("pack.table");
    let read = |n: u64| -> Result<Vec<u8>> {
        let mut buf = vec![0; n as usize];
        if packs.read(name, len - n, &mut buf)? < buf.len() {
            return Err(bad());
        }
        Ok(buf)
    };
    if len < TAIL as u64 {
        return Err(bad());
    }
    let first = if one_entry { (ENTRY + TAIL) as u64 } else { FIRST_READ };
    let mut buf = read(len.min(first))?;
    let tail: [u8; TAIL] = buf[buf.len() - TAIL..].try_into().expect("a tail");
    let count = u32_at(&tail, 8) as usize;
    let want = count as u64 * ENTRY as u64 + TAIL as u64;
    let data = u32_at(&tail, 12);
    if &tail[..8] != MAGIC || want + u64::from(data) != len {
        return Err(bad());
    }
    if want > buf.len() as u64 {
        buf = read(want)?;
    }
    let table = &buf[buf.len() - want as usize..buf.len() - TAIL];
    if tail_hash(table, &tail[T_ORIGIN..]) != tail[T_HASH..T_ORIGIN] {
        return Err(bad());
    }
    let all: Vec<_> = (0..count).map(|i| loc_at(table, i * ENTRY)).collect();
    let origin = Origin::of(&tail[T_ORIGIN..]);
    match all.iter().all(|(_, l)| l.end() <= u64::from(data)) {
        true => Ok(Table {
            origin,
            entries: all,
        }),
        false => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The codecs of the tests: a pool, so the tests also reuse contexts.
    fn codecs() -> Codecs {
        Codecs::pooled(2)
    }

    #[test]
    fn stored_forms() {
        let same = vec![7u8; 5000];
        let z = compress(&codecs(), &same, 1).expect("it is smaller");
        let loc = Loc {
            pack: 1,
            off: 0,
            stored: z.len() as u32,
            raw: 5000,
            kind: 1,
        };
        assert_eq!(
            check(&codecs(), DEFAULT_HASHER, &object_id(&same), &loc, &z),
            Some(same)
        );
        assert_eq!(compress(&codecs(), b"short", 1), None);
        for (kind, stored) in [(0, &b"y"[..]), (1, b"no frame"), (2, b"x")] {
            let l = Loc {
                kind,
                raw: 1,
                ..loc
            };
            assert_eq!(check(&codecs(), DEFAULT_HASHER, &object_id(b"x"), &l, stored), None);
        }
    }

    fn origin(num: u64) -> Origin {
        Origin {
            writer: WriterId(0xab_cdef),
            num,
        }
    }

    /// A pack of three objects, sealed with `origin`.
    fn sealed(origin: Origin) -> (Vec<u8>, Vec<(ObjectId, Loc)>) {
        let mut data = Vec::new();
        let mut entries = Vec::new();
        for n in 0..3u8 {
            let obj = vec![n; 100 + n as usize];
            let loc = Loc {
                pack: 0,
                off: data.len() as u32,
                stored: obj.len() as u32,
                raw: obj.len() as u32,
                kind: 0,
            };
            entries.push((object_id(&obj), loc));
            data.extend_from_slice(&obj);
        }
        seal(&mut data, &entries, origin);
        (data, entries)
    }

    fn put(m: &storage::mem_shared::MemShared, bytes: &[u8]) -> PackName {
        let name = PackName {
            key: storage::PackKey(key_of(DEFAULT_HASHER, bytes).0),
            len: bytes.len() as u64,
        };
        m.write(name, bytes).unwrap();
        name
    }

    #[test]
    fn the_table_read_gives_the_origin_of_the_tail() {
        let m = storage::mem_shared::MemShared::new();
        let (bytes, entries) = sealed(origin(7));
        let t = read_table(&m, put(&m, &bytes)).unwrap();
        assert_eq!(t.origin, origin(7));
        assert_eq!(t.entries, entries);
        // Another origin: the same data and table, a good tail, another key.
        let mut other = bytes.clone();
        set_origin(&mut other, origin(8));
        assert_eq!(other, sealed(origin(8)).0);
        let t = read_table(&m, put(&m, &other)).unwrap();
        assert_eq!((t.origin, t.entries), (origin(8), entries));
        assert_ne!(key_of(DEFAULT_HASHER, &bytes), key_of(DEFAULT_HASHER, &other));
    }

    #[test]
    fn one_entry_hint_still_checks_the_actual_table_and_tail_hash() {
        let m = storage::mem_shared::MemShared::new();
        let mut bytes = noise(128 << 10, 91);
        let id = object_id(&bytes);
        let loc = loc_of(0, &bytes, &bytes);
        seal(&mut bytes, &[(id, loc)], origin(9));
        let name = put(&m, &bytes);
        let normal = read_table(&m, name).unwrap();
        let short = read_table_hint(&m, name, true).unwrap();
        assert_eq!(normal.entries, short.entries);
        assert_eq!(normal.origin, short.origin);
        // A wrong hint does not skip the other entries.
        let (many, entries) = sealed(origin(8));
        assert_eq!(read_table_hint(&m, put(&m, &many), true).unwrap().entries, entries);
        // A corrupted table still fails.
        let at = bytes.len() - TAIL - ENTRY;
        bytes[at] ^= 1;
        assert_eq!(read_table_hint(&m, put(&m, &bytes), true).unwrap_err().kind, ErrorKind::Corrupt);
    }

    #[test]
    fn a_changed_byte_of_the_tail_is_corrupt() {
        let m = storage::mem_shared::MemShared::new();
        let (bytes, _) = sealed(origin(7));
        let tail = bytes.len() - TAIL;
        for at in [tail, tail + T_HASH, tail + T_ORIGIN, tail + T_ORIGIN + 16, bytes.len() - 1] {
            let mut b = bytes.clone();
            b[at] ^= 1;
            let e = read_table(&m, put(&m, &b)).unwrap_err();
            assert_eq!(e.kind, ErrorKind::Corrupt, "a change at {at}");
        }
    }

    /// Bytes that compress by a good factor, `n` of them.
    fn text(n: usize) -> Vec<u8> {
        (0..n).map(|i| b"abcdefgh"[(i / 7 + i % 3) % 8]).collect()
    }

    /// Bytes that do not compress, `n` of them.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// The place of `data` stored as `stored`, of `kind`.
    fn loc_of(kind: u8, stored: &[u8], data: &[u8]) -> Loc {
        Loc {
            pack: 1,
            off: 0,
            stored: stored.len() as u32,
            raw: data.len() as u32,
            kind,
        }
    }

    /// The stored form of `data` and its place, as a writer stores it.
    fn stored_form(data: &[u8]) -> (Vec<u8>, Loc) {
        match compress(&codecs(), data, 3) {
            Some(z) => {
                let loc = loc_of(1, &z, data);
                (z, loc)
            }
            None => (data.to_vec(), loc_of(0, data, data)),
        }
    }

    #[test]
    fn check_into_of_kind_0_gives_the_stored_slice_with_no_copy() {
        let data = noise(8 << 10, 3);
        let loc = loc_of(0, &data, &data);
        let got = check_into(&codecs(), DEFAULT_HASHER, &object_id(&data), &loc, &data, &mut []).unwrap();
        assert!(std::ptr::eq(got, &data[..]), "the same bytes, not a copy");
        assert_eq!(got.len(), data.len());
    }

    #[test]
    fn check_into_of_kind_1_fills_the_front_of_out_and_keeps_its_tail() {
        let data = text(8 << 10);
        let z = compress(&codecs(), &data, 3).expect("text is smaller");
        let loc = loc_of(1, &z, &data);
        let mut out = vec![0x5A; data.len() + 100];
        let front = out.as_ptr();
        let got = check_into(&codecs(), DEFAULT_HASHER, &object_id(&data), &loc, &z, &mut out).unwrap();
        assert_eq!(got, &data[..]);
        assert_eq!(got.as_ptr(), front, "the result is &out[..raw]");
        assert!(out[data.len()..].iter().all(|b| *b == 0x5A), "the tail of out does not change");
    }

    #[test]
    fn check_into_gives_none_for_a_wrong_input() {
        let c = codecs();
        let plain = noise(8 << 10, 4);
        let data = text(8 << 10);
        let z = compress(&c, &data, 3).expect("text is smaller");
        let (p_id, d_id) = (object_id(&plain), object_id(&data));
        let (p_loc, d_loc) = (loc_of(0, &plain, &plain), loc_of(1, &z, &data));
        let mut out = vec![0; data.len()];
        // Both are good as they are.
        assert!(check_into(&c, DEFAULT_HASHER, &p_id, &p_loc, &plain, &mut []).is_some());
        assert!(check_into(&c, DEFAULT_HASHER, &d_id, &d_loc, &z, &mut out).is_some());
        // An id of another hash.
        let sha = &object_core::hash::Sha256;
        assert_eq!(check_into(&c, sha, &p_id, &p_loc, &plain, &mut []), None);
        assert_eq!(check_into(&c, sha, &d_id, &d_loc, &z, &mut out), None);
        // An unknown kind.
        let k2 = Loc { kind: 2, ..p_loc };
        assert_eq!(check_into(&c, DEFAULT_HASHER, &p_id, &k2, &plain, &mut out), None);
        // Kind 0 with another length.
        let short = Loc { raw: p_loc.raw - 1, ..p_loc };
        assert_eq!(check_into(&c, DEFAULT_HASHER, &p_id, &short, &plain, &mut []), None);
        assert_eq!(check_into(&c, DEFAULT_HASHER, &p_id, &p_loc, &plain[1..], &mut []), None);
        // Kind 1 with an out shorter than raw.
        assert_eq!(check_into(&c, DEFAULT_HASHER, &d_id, &d_loc, &z, &mut out[..data.len() - 1]), None);
        assert_eq!(check_into(&c, DEFAULT_HASHER, &d_id, &d_loc, &z, &mut []), None);
        // Kind 1 with a raw above the size of the frame.
        let long = Loc { raw: d_loc.raw + 1, ..d_loc };
        let mut more = vec![0; data.len() + 1];
        assert_eq!(check_into(&c, DEFAULT_HASHER, &d_id, &long, &z, &mut more), None);
        // One changed byte: the first, a middle and the last.
        for (id, loc, stored) in [(&p_id, &p_loc, &plain), (&d_id, &d_loc, &z)] {
            for at in [0, stored.len() / 2, stored.len() - 1] {
                let mut bad = stored.clone();
                bad[at] ^= 0x01;
                assert_eq!(check_into(&c, DEFAULT_HASHER, id, loc, &bad, &mut out), None, "kind {}, byte {at}", loc.kind);
            }
        }
    }

    #[test]
    fn check_gives_what_check_into_gives_as_a_vec() {
        let c = codecs();
        for n in [1, 100, 8 << 10, 32 << 10] {
            for data in [noise(n, n as u64), text(n)] {
                let (stored, loc) = stored_form(&data);
                let id = object_id(&data);
                let mut out = vec![0; data.len()];
                let into = check_into(&c, DEFAULT_HASHER, &id, &loc, &stored, &mut out).map(<[u8]>::to_vec);
                assert_eq!(check(&c, DEFAULT_HASHER, &id, &loc, &stored), into, "kind {}, {n} bytes", loc.kind);
                assert_eq!(into.as_deref(), Some(&data[..]));
                // A wrong id: both give None.
                let other = object_id(b"other");
                assert_eq!(check(&c, DEFAULT_HASHER, &other, &loc, &stored), None);
                assert_eq!(check_into(&c, DEFAULT_HASHER, &other, &loc, &stored, &mut out), None);
            }
        }
    }

    #[test]
    fn a_big_object_compresses_to_the_same_bytes_as_a_small_path_would() {
        let data = text(3 * BIG_OBJECT);
        let z = compress(&codecs(), &data, 1).expect("text is smaller");
        assert_eq!(z, zstd::bulk::compress(&data, 1).unwrap());
        assert_eq!(zstd::bulk::decompress(&z, data.len()).unwrap(), data);
    }

    #[test]
    fn a_big_object_of_noise_is_stored_as_it_is() {
        assert_eq!(compress(&codecs(), &noise(2 * BIG_OBJECT, 5), 1), None);
        // The edge: one byte above the limit, and exactly the limit.
        assert_eq!(compress(&codecs(), &noise(BIG_OBJECT + 1, 6), 1), None);
        assert_eq!(compress(&codecs(), &noise(BIG_OBJECT, 7), 1), None);
    }

    #[test]
    fn threads_that_compress_big_objects_at_the_same_time_get_their_own_bytes() {
        std::thread::scope(|s| {
            let jobs: Vec<_> = (0..8usize)
                .map(|t| {
                    s.spawn(move || {
                        for round in 0..4 {
                            let mut data = text((2 + t % 3) * BIG_OBJECT);
                            data[round * 1000] = t as u8;
                            let z = compress(&codecs(), &data, 1).expect("text is smaller");
                            assert_eq!(zstd::bulk::decompress(&z, data.len()).unwrap(), data);
                            assert_eq!(compress(&codecs(), &noise(BIG_OBJECT + 7, t as u64 + 1), 1), None);
                        }
                    })
                })
                .collect();
            for j in jobs {
                j.join().unwrap();
            }
        });
    }
}
