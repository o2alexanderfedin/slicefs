//! The bytes of a pack: the stored objects one after the other, then a table
//! of them, then a tail.
//!
//! ```text
//! table: per object, id 33, offset u32, stored u32, raw u32, kind u8
//! tail:  magic 8, count u32, data length u32, hash of the table 16
//! ```
//!
//! An object is stored as it is, or as one zstd frame when that is smaller.

use object_core::ObjectId;
use object_core::hash::{DEFAULT_HASHER, ObjectHasher};
use storage::{ErrorKind, PackName, Result, SharedPacks, StoreError};

pub const ID: usize = 33;
/// The bytes of a table entry.
pub const ENTRY: usize = ID + 13;
pub const TAIL: usize = 32;
const MAGIC: &[u8; 8] = b"slfspak1";
/// The bytes that the first read of a table takes.
const FIRST_READ: u64 = 64 << 10;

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

/// The stored form of an object, or `None` when it is stored as it is.
pub fn compress(data: &[u8], level: i32) -> Option<Vec<u8>> {
    let z = zstd::bulk::compress(data, level).ok()?;
    (z.len() + data.len() / 16 < data.len()).then_some(z)
}

/// The object of stored bytes, checked with the hash of the store. An id of
/// another hash is never right.
pub fn check(
    hasher: &dyn ObjectHasher,
    id: &ObjectId,
    loc: &Loc,
    stored: &[u8],
) -> Option<Vec<u8>> {
    if id.tag() != hasher.tag() {
        return None;
    }
    let data = match loc.kind {
        0 => stored.to_vec(),
        1 => zstd::bulk::decompress(stored, loc.raw as usize).ok()?,
        _ => return None,
    };
    (data.len() == loc.raw as usize && hasher.id(&data) == *id).then_some(data)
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
pub fn seal(data: &mut Vec<u8>, entries: &[(ObjectId, Loc)]) {
    let objects = data.len() as u32;
    let start = data.len();
    for (id, l) in entries {
        data.extend_from_slice(&id.0);
        for n in [l.off, l.stored, l.raw] {
            data.extend_from_slice(&n.to_le_bytes());
        }
        data.push(l.kind);
    }
    let hash = short_hash(&data[start..]);
    data.extend_from_slice(MAGIC);
    data.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    data.extend_from_slice(&objects.to_le_bytes());
    data.extend_from_slice(&hash);
}

/// Reads the table of a pack.
pub fn read_table(packs: &dyn SharedPacks, name: PackName) -> Result<Vec<(ObjectId, Loc)>> {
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
    let mut buf = read(len.min(FIRST_READ))?;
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
    if short_hash(table) != tail[16..] {
        return Err(bad());
    }
    let all: Vec<_> = (0..count).map(|i| loc_at(table, i * ENTRY)).collect();
    match all.iter().all(|(_, l)| l.end() <= u64::from(data)) {
        true => Ok(all),
        false => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_forms() {
        let same = vec![7u8; 5000];
        let z = compress(&same, 1).expect("it is smaller");
        let loc = Loc {
            pack: 1,
            off: 0,
            stored: z.len() as u32,
            raw: 5000,
            kind: 1,
        };
        assert_eq!(
            check(DEFAULT_HASHER, &object_id(&same), &loc, &z),
            Some(same)
        );
        assert_eq!(compress(b"short", 1), None);
        for (kind, stored) in [(0, &b"y"[..]), (1, b"no frame"), (2, b"x")] {
            let l = Loc {
                kind,
                raw: 1,
                ..loc
            };
            assert_eq!(check(DEFAULT_HASHER, &object_id(b"x"), &l, stored), None);
        }
    }
}
