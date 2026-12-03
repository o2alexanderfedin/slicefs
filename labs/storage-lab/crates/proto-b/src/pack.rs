//! The format of a pack blob: header, records, table, trailer.
//!
//! - Header (32 bytes): magic, the length of the whole blob, a hash of both. A
//!   pack that is sent as an upload does not know its length at the start, so
//!   it has the length 0. An upload becomes visible whole or not at all.
//! - A record is the stored bytes of one object: raw, or one zstd frame.
//! - Table: one entry per record, in the order of the ids.
//! - Trailer (48 bytes): the number of entries, the offset of the table, and a
//!   hash of both and of the table.
//!
//! A cut `put` (a crash before the barrier) leaves a first part of a pack. The
//! length in the header shows that for certain. A wrong byte in a read cannot
//! look like it, because the header has a hash. So a cut pack is dropped, and
//! wrong bytes give Corrupt.

use crate::contract::{BlobId, BlobStore, PACK, Range};
use lab_facade::{ErrorKind, ObjId, Result, StoreError};

const MAGIC: &[u8; 4] = b"sBp1";
/// The bytes before the first record.
pub const HEADER: usize = 32;
const TRAILER: usize = 48;
const ID: usize = 33;
/// The bytes of a table entry: the id, then the location.
pub const ENTRY: usize = ID + 21;
/// The first read of a pack takes this many bytes of its end.
const TAIL: usize = 64 << 10;
/// The most entries of one pack, so that a table is bounded.
pub const MAX_ENTRIES: usize = 1 << 16;

/// A record is the bytes of the object.
const RAW: u8 = 0;
/// A record is one zstd frame.
const ZSTD: u8 = 1;
/// In the index only: the id is not there.
const TOMB: u8 = 255;

/// Where an object is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Loc {
    pub pack: BlobId,
    pub off: u32,
    /// The stored bytes.
    pub len: u32,
    /// The bytes of the object.
    pub raw: u32,
    pub form: u8,
}

impl Loc {
    pub fn end(&self) -> u32 {
        self.off.saturating_add(self.len)
    }
}

/// An id and its location as bytes. `None` is a tombstone.
pub fn entry(id: &ObjId, loc: Option<&Loc>) -> [u8; ENTRY] {
    let mut e = [0; ENTRY];
    e[..ID].copy_from_slice(&id.0);
    e[ENTRY - 1] = TOMB;
    if let Some(l) = loc {
        let numbers = [l.pack.epoch, l.pack.seq, l.off, l.len, l.raw];
        for (to, n) in e[ID..].chunks_mut(4).zip(numbers) {
            to.copy_from_slice(&n.to_le_bytes());
        }
        e[ENTRY - 1] = l.form;
    }
    e
}

/// The other way. `e` has [`ENTRY`] bytes.
pub fn entry_of(e: &[u8]) -> (ObjId, Option<Loc>) {
    let mut id = [0; ID];
    id.copy_from_slice(&e[..ID]);
    let n = |i: usize| u32::from_le_bytes(std::array::from_fn(|k| e[ID + 4 * i + k]));
    let loc = (e[ENTRY - 1] != TOMB).then(|| Loc {
        pack: BlobId {
            kind: PACK,
            epoch: n(0),
            seq: n(1),
        },
        off: n(2),
        len: n(3),
        raw: n(4),
        form: e[ENTRY - 1],
    });
    (ObjId(id), loc)
}

/// The header of a pack of this length; 0 for an upload.
pub fn header(len: u64) -> [u8; HEADER] {
    let mut h = [0; HEADER];
    h[..4].copy_from_slice(MAGIC);
    h[4..12].copy_from_slice(&len.to_le_bytes());
    let hash = blake3::hash(&h[..12]);
    h[12..].copy_from_slice(&hash.as_bytes()[..HEADER - 12]);
    h
}

/// Adds the table and the trailer to `out`. The table starts at `at` in the
/// blob.
pub fn finish(out: &mut Vec<u8>, at: u64, entries: &mut [(ObjId, Loc)]) {
    entries.sort_by_key(|e| e.0);
    let from = out.len();
    for (id, loc) in entries.iter() {
        out.extend(entry(id, Some(loc)));
    }
    let mut t = (entries.len() as u64).to_le_bytes().to_vec();
    t.extend(at.to_le_bytes());
    let mut hash = blake3::Hasher::new();
    hash.update(&out[from..]).update(&t);
    out.extend(t);
    out.extend(hash.finalize().as_bytes());
}

/// What is at a pack key.
#[derive(Debug)]
pub enum Found {
    /// The entries, in the order of the ids.
    Table(Vec<(ObjId, Loc)>),
    /// Only a first part of a pack.
    Cut,
    /// Nothing.
    Missing,
}

fn corrupt(what: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Corrupt, "pack", what)
}

/// One range, or `None` when the blob is missing.
fn read(blobs: &dyn BlobStore, id: BlobId, off: u64, len: usize) -> Result<Option<Vec<u8>>> {
    let mut got = None;
    blobs.read_ranges(&[Range { id, off, len }], &mut |_, d| {
        got = d.map(<[u8]>::to_vec);
        Ok(())
    })?;
    Ok(got)
}

/// What the end of a blob says.
enum Parsed {
    Table(Vec<(ObjId, Loc)>),
    /// The table has more bytes than were read: read this many.
    Need(usize),
    Wrong,
}

fn parse(id: BlobId, len: u64, tail: &[u8]) -> Parsed {
    let Some(at) = tail.len().checked_sub(TRAILER) else {
        return Parsed::Wrong;
    };
    let (before, trailer) = tail.split_at(at);
    let n = |i: usize| u64::from_le_bytes(std::array::from_fn(|k| trailer[i * 8 + k]));
    let (count, table_at) = (n(0), n(1));
    if count > MAX_ENTRIES as u64 || table_at < HEADER as u64 {
        return Parsed::Wrong;
    }
    let bytes = count as usize * ENTRY;
    if table_at.checked_add((bytes + TRAILER) as u64) != Some(len) {
        return Parsed::Wrong;
    }
    let Some(from) = before.len().checked_sub(bytes) else {
        return Parsed::Need(bytes + TRAILER);
    };
    let table = &before[from..];
    let mut hash = blake3::Hasher::new();
    hash.update(table).update(&trailer[..16]);
    if hash.finalize().as_bytes()[..] != trailer[16..] {
        return Parsed::Wrong;
    }
    let mut out = Vec::with_capacity(count as usize);
    for e in table.as_chunks::<ENTRY>().0 {
        match entry_of(e) {
            (oid, Some(loc)) if loc.pack == id && u64::from(loc.end()) <= table_at => {
                out.push((oid, loc));
            }
            _ => return Parsed::Wrong,
        }
    }
    Parsed::Table(out)
}

/// Reads the table of a pack of this length. One wrong read is read again.
pub fn table(blobs: &dyn BlobStore, id: BlobId, len: u64) -> Result<Found> {
    match table_once(blobs, id, len) {
        Err(e) if e.kind == ErrorKind::Corrupt => table_once(blobs, id, len),
        r => r,
    }
}

fn table_once(blobs: &dyn BlobStore, id: BlobId, len: u64) -> Result<Found> {
    let mut want = TAIL;
    loop {
        let take = (want as u64).min(len) as usize;
        let Some(tail) = read(blobs, id, len - take as u64, take)? else {
            return Ok(Found::Missing);
        };
        match parse(id, len, &tail) {
            Parsed::Table(t) => return Ok(Found::Table(t)),
            Parsed::Need(n) if want < n => want = n,
            _ => break,
        }
    }
    // Is it a first part of a pack, or are the bytes wrong?
    if len < HEADER as u64 {
        return Ok(Found::Cut);
    }
    let Some(h) = read(blobs, id, 0, HEADER)? else {
        return Ok(Found::Missing);
    };
    let Some(whole) = h.get(4..12).and_then(|b| b.try_into().ok()) else {
        return Err(corrupt("header"));
    };
    let whole = u64::from_le_bytes(whole);
    if h != header(whole) {
        return Err(corrupt("header"));
    }
    if len < whole {
        return Ok(Found::Cut);
    }
    Err(corrupt("table"))
}

/// The stored form of an object.
pub fn encode(data: &[u8]) -> (u8, Vec<u8>) {
    match zstd::bulk::compress(data, 1) {
        Ok(z) if z.len() < data.len() => (ZSTD, z),
        _ => (RAW, data.to_vec()),
    }
}

/// The bytes of an object. The caller checks the hash.
pub fn unpack(loc: &Loc, stored: &[u8]) -> Option<Vec<u8>> {
    if stored.len() != loc.len as usize {
        return None;
    }
    let data = match loc.form {
        RAW => stored.to_vec(),
        ZSTD => zstd::bulk::decompress(stored, loc.raw as usize).ok()?,
        _ => return None,
    };
    (data.len() == loc.raw as usize).then_some(data)
}
