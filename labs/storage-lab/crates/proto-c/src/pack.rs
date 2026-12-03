//! The bytes of a pack: the stored objects one after the other, then a table
//! of them, then a tail.
//!
//! ```text
//! table: per object, id 33, offset u32, stored u32, raw u32, kind u8
//! tail:  magic 8, count u32, data length u32, hash of the table 16
//! ```
//!
//! An object is stored as it is, or as one zstd frame when that is smaller.

use crate::lower::{PackId, Packs};
use lab_facade::{ErrorKind, ObjId, Result, StoreError};

pub const ID: usize = 33;
/// The bytes of a table entry.
pub const ENTRY: usize = ID + 13;
const TAIL: usize = 32;
const MAGIC: &[u8; 8] = b"lab-c-p1";
/// The bytes that the first read of a table takes.
const FIRST_READ: u64 = 64 << 10;
/// Compression that the product uses for speed.
const ZSTD_LEVEL: i32 = 1;

/// Where an object is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Loc {
    pub pack: u64,
    pub off: u32,
    /// The stored bytes.
    pub stored: u32,
    /// The bytes of the object.
    pub raw: u32,
    /// 0: as it is. 1: one zstd frame.
    pub kind: u8,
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

pub fn id_at(b: &[u8], at: usize) -> ObjId {
    ObjId(b[at..at + ID].try_into().expect("33 bytes"))
}

/// The stored form of an object, or `None` when it is stored as it is.
pub fn compress(data: &[u8]) -> Option<Vec<u8>> {
    let z = zstd::bulk::compress(data, ZSTD_LEVEL).ok()?;
    (z.len() + data.len() / 16 < data.len()).then_some(z)
}

/// The object of stored bytes. It is not checked against an id.
pub fn expand(loc: &Loc, stored: &[u8]) -> Option<Vec<u8>> {
    match loc.kind {
        0 => Some(stored.to_vec()),
        1 => zstd::bulk::decompress(stored, loc.raw as usize).ok(),
        _ => None,
    }
}

/// The object of stored bytes, checked.
pub fn check(id: &ObjId, loc: &Loc, stored: &[u8]) -> Option<Vec<u8>> {
    let data = expand(loc, stored)?;
    (data.len() == loc.raw as usize && ObjId::of(&data) == *id).then_some(data)
}

fn put_loc(out: &mut Vec<u8>, id: &ObjId, l: &Loc) {
    out.extend_from_slice(&id.0);
    for n in [l.off, l.stored, l.raw] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.push(l.kind);
}

fn loc_at(b: &[u8], at: usize, pack: u64) -> (ObjId, Loc) {
    let n = at + ID;
    let loc = Loc {
        pack,
        off: u32_at(b, n),
        stored: u32_at(b, n + 4),
        raw: u32_at(b, n + 8),
        kind: b[n + 12],
    };
    (id_at(b, at), loc)
}

/// The table and the tail of a pack with `data` bytes of objects.
pub fn table(entries: &[(ObjId, Loc)], data: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(entries.len() * ENTRY + TAIL);
    for (id, l) in entries {
        put_loc(&mut out, id, l);
    }
    let hash = short_hash(&out);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data as u32).to_le_bytes());
    out.extend_from_slice(&hash);
    out
}

/// Reads the table of a pack of `len` bytes.
pub fn read_table(packs: &dyn Packs, id: PackId, len: u64) -> Result<Vec<(ObjId, Loc)>> {
    let bad = || corrupt("pack.table");
    let read = |n: u64| -> Result<Vec<u8>> {
        let mut buf = vec![0; n as usize];
        if packs.read(id, len - n, &mut buf)? < buf.len() {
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
    let want = (count * ENTRY + TAIL) as u64;
    if &tail[..8] != MAGIC || want + u64::from(u32_at(&tail, 12)) != len {
        return Err(bad());
    }
    if want > buf.len() as u64 {
        buf = read(want)?;
    }
    let table = &buf[buf.len() - want as usize..buf.len() - TAIL];
    if short_hash(table) != tail[16..] {
        return Err(bad());
    }
    Ok((0..count)
        .map(|i| loc_at(table, i * ENTRY, id.num))
        .collect())
}

/// A pack that grows in RAM.
pub struct OpenPack {
    pub num: u64,
    pub data: Vec<u8>,
    pub entries: Vec<(ObjId, Loc)>,
}

impl OpenPack {
    /// `data` is an old buffer. It is emptied and used again, so a pack does
    /// not grow through many sizes.
    pub fn new(num: u64, mut data: Vec<u8>, most: usize) -> Self {
        data.clear();
        data.reserve_exact(most);
        OpenPack {
            num,
            data,
            entries: Vec::new(),
        }
    }

    /// Adds stored bytes. The pack picks the place.
    pub fn append(&mut self, id: ObjId, stored: &[u8], raw: usize, kind: u8) -> Loc {
        let loc = Loc {
            pack: self.num,
            off: self.data.len() as u32,
            stored: stored.len() as u32,
            raw: raw as u32,
            kind,
        };
        self.data.extend_from_slice(stored);
        self.entries.push((id, loc));
        loc
    }

    /// The bytes of the whole pack with this many more.
    pub fn size_with(&self, stored: usize, entries: usize) -> usize {
        self.data.len() + stored + (self.entries.len() + entries) * ENTRY + TAIL
    }

    /// The whole pack. The objects stay where they are.
    pub fn seal(mut self) -> SealedPack {
        let objects = self.data.len() as u64;
        self.data.extend(table(&self.entries, objects));
        SealedPack {
            id: PackId {
                num: self.num,
                len: self.data.len() as u64,
            },
            data: self.data,
        }
    }
}

/// A pack that is ready to be written.
pub struct SealedPack {
    pub id: PackId,
    pub data: Vec<u8>,
}

/// The bytes of an object in the data of a pack.
pub fn slice<'a>(data: &'a [u8], loc: &Loc) -> &'a [u8] {
    &data[loc.off as usize..loc.off as usize + loc.stored as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_forms() {
        let same = vec![7u8; 5000];
        let z = compress(&same).expect("it is smaller");
        let loc = Loc {
            pack: 1,
            off: 0,
            stored: z.len() as u32,
            raw: 5000,
            kind: 1,
        };
        assert_eq!(check(&ObjId::of(&same), &loc, &z), Some(same));
        assert_eq!(compress(b"short"), None);
        assert_eq!(check(&ObjId::of(b"x"), &Loc { kind: 0, ..loc }, b"y"), None);
        assert_eq!(check(&ObjId::of(b"x"), &loc, b"no frame"), None);
    }
}
