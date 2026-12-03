//! Records in append files: objects in packs, log records in segments.
//!
//! A frame is a check of 16 bytes, the length of the rest, and the rest. The
//! check covers the length and the rest. So a frame that was cut, or that is
//! not there, never looks like a whole one.

use crate::files::{FileKey, FileStore, ReadReq};
use lab_facade::{ErrorKind, ObjId, Result, StoreError};
use std::cell::RefCell;
use zstd::bulk::Compressor;

/// The most bytes of one object.
pub const MAX_OBJECT: usize = 1 << 20;
/// The most bytes of one log record.
pub const MAX_LOG: usize = 4 << 20;
/// The most bytes of the body of a frame.
const MAX_BODY: usize = MAX_LOG + 64;

const CHECK: usize = 16;
const FRAME: usize = CHECK + 4;
/// Flag, length and id.
const OBJECT: usize = 1 + 4 + 33;

fn check(body_len: [u8; 4], body: &[u8]) -> [u8; CHECK] {
    let mut h = blake3::Hasher::new();
    h.update(&body_len);
    h.update(body);
    let mut out = [0; CHECK];
    out.copy_from_slice(&h.finalize().as_bytes()[..CHECK]);
    out
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    let mut b = [0; 4];
    b.copy_from_slice(&d[at..at + 4]);
    u32::from_le_bytes(b)
}

/// Adds a frame to `out`.
pub fn frame(parts: &[&[u8]], out: &mut Vec<u8>) {
    let start = out.len();
    let len = parts.iter().map(|p| p.len()).sum::<usize>() as u32;
    out.extend_from_slice(&[0; CHECK]);
    out.extend_from_slice(&len.to_le_bytes());
    for p in parts {
        out.extend_from_slice(p);
    }
    let sum = check(len.to_le_bytes(), &out[start + FRAME..]);
    out[start..start + CHECK].copy_from_slice(&sum);
}

/// What is at the start of some bytes.
enum Parsed<'a> {
    Frame(&'a [u8]),
    /// It needs this many bytes to tell.
    More(usize),
    Wrong,
}

fn parse(d: &[u8]) -> Parsed<'_> {
    if d.len() < FRAME {
        return Parsed::More(FRAME);
    }
    let len = u32_at(d, CHECK) as usize;
    if len == 0 || len > MAX_BODY {
        return Parsed::Wrong;
    }
    let Some(body) = d.get(FRAME..FRAME + len) else {
        return Parsed::More(FRAME + len);
    };
    let mut want = [0; 4];
    want.copy_from_slice(&d[CHECK..FRAME]);
    if check(want, body) == d[..CHECK] {
        Parsed::Frame(body)
    } else {
        Parsed::Wrong
    }
}

/// The bytes that a scan reads at once.
const WINDOW: u64 = 1 << 20;
/// How often a place with no whole frame is read before that is believed.
const READS: usize = 3;

/// Gets the offset, the length and the body of a frame.
pub type FrameSink<'a> = dyn FnMut(u64, u32, &[u8]) -> Result<()> + 'a;

/// Gives the frames of a file in order, with their offset and length, and
/// stops at the first one that is not whole. A read that gives different
/// bytes each time is Corrupt: it says nothing about the file.
pub fn scan(fs: &dyn FileStore, key: FileKey, f: &mut FrameSink<'_>) -> Result<()> {
    let Some(len) = fs.len(key)? else {
        return Ok(());
    };
    let mut pos = 0;
    let mut want = WINDOW;
    let mut bad: Vec<blake3::Hash> = Vec::new();
    while pos < len {
        let n = want.min(len - pos);
        let (mut there, mut at, mut need) = (false, 0, 0);
        fs.read_ranges(
            &[ReadReq {
                key,
                off: pos,
                len: n as u32,
            }],
            &mut |_, d| {
                let Some(d) = d else {
                    return Ok(());
                };
                there = true;
                (at, need) = frames(d, pos, f)?;
                let retry = need > n && pos + need <= len && bad.is_empty();
                if at == 0 && !retry {
                    bad.push(blake3::hash(d));
                }
                Ok(())
            },
        )?;
        if !there {
            // The file was removed or cut.
            return Ok(());
        }
        if at > 0 {
            pos += at as u64;
            bad.clear();
            want = WINDOW.max(need);
        } else if bad.is_empty() {
            want = need;
        } else if bad.len() == READS {
            // No whole frame here: a torn end, or a wrong read.
            if bad.windows(2).any(|w| w[0] != w[1]) {
                return Err(StoreError::new(ErrorKind::Corrupt, "scan"));
            }
            return Ok(());
        } else {
            want = WINDOW.max(n);
        }
    }
    Ok(())
}

/// Gives the whole frames at the start of `d`, which is at `pos` of the file.
/// Gives their bytes, and the bytes that the next one needs (0: it is wrong).
fn frames(d: &[u8], pos: u64, f: &mut FrameSink<'_>) -> Result<(usize, u64)> {
    let mut at = 0;
    while at < d.len() {
        match parse(&d[at..]) {
            Parsed::Frame(body) => {
                let whole = FRAME + body.len();
                f(pos + at as u64, whole as u32, body)?;
                at += whole;
            }
            Parsed::More(n) => return Ok((at, n as u64)),
            Parsed::Wrong => return Ok((at, 0)),
        }
    }
    Ok((at, 0))
}

const RAW: u8 = 0;
const ZSTD: u8 = 1;
/// The zstd level.
const LEVEL: i32 = 3;

thread_local! {
    /// A compressor needs much memory, so each thread uses its own again.
    static ZIP: RefCell<Option<Compressor<'static>>> =
        RefCell::new(Compressor::new(LEVEL).ok());
}

/// The most bytes that a record has more than its object.
pub const OVERHEAD: usize = FRAME + OBJECT;

/// Adds the record of an object to `out` and gives its length.
pub fn object(id: &ObjId, data: &[u8], out: &mut Vec<u8>) -> u32 {
    let small = ZIP.with_borrow_mut(|z| z.as_mut()?.compress(data).ok());
    let small = small.filter(|s| s.len() < data.len());
    let (flag, body) = match &small {
        Some(s) => (ZSTD, s.as_slice()),
        None => (RAW, data),
    };
    let start = out.len();
    let raw = (data.len() as u32).to_le_bytes();
    frame(&[&[flag], &raw, &id.0, body], out);
    (out.len() - start) as u32
}

/// The id and the length of the object in the body of a frame.
pub fn object_head(body: &[u8]) -> Option<(ObjId, u32)> {
    if body.len() < OBJECT {
        return None;
    }
    let mut id = [0; 33];
    id.copy_from_slice(&body[5..OBJECT]);
    Some((ObjId(id), u32_at(body, 1)))
}

/// The object in a record, when the bytes match the id.
pub fn open_object(id: &ObjId, record: &[u8]) -> Option<Vec<u8>> {
    let body = record.get(FRAME..)?;
    let (stored, raw) = object_head(body)?;
    let data = &body[OBJECT..];
    if stored != *id || raw as usize > MAX_OBJECT {
        return None;
    }
    let data = match body[0] {
        RAW => data.to_vec(),
        ZSTD => zstd::bulk::decompress(data, raw as usize).ok()?,
        _ => return None,
    };
    (data.len() == raw as usize && ObjId::of(&data) == *id).then_some(data)
}
