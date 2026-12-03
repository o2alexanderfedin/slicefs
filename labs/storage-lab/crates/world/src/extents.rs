//! Bytes as a list of pieces. Two values can share a piece, so a copy of a
//! value (the current and the durable state, a part of an upload) copies no
//! payload. Stored bytes never change; a write puts a new piece over the old
//! ones.

use lab_facade::{ErrorKind, Result, StoreError};
use std::sync::Arc;

/// `len` bytes at `at` of the value.
#[derive(Clone)]
struct Piece {
    at: u64,
    len: u64,
    src: Arc<[u8]>,
    /// Where the bytes start in `src`.
    off: u64,
}

impl Piece {
    fn end(&self) -> u64 {
        self.at + self.len
    }

    /// The part from `a` to `b` of the value. It must overlap.
    fn clip(&self, a: u64, b: u64) -> Piece {
        let at = self.at.max(a);
        Piece {
            at,
            len: self.end().min(b) - at,
            src: self.src.clone(),
            off: self.off + (at - self.at),
        }
    }
}

/// The bytes of a value. A range with no piece reads as zeros.
#[derive(Clone, Default)]
pub(crate) struct Extents {
    /// In order, with no overlap and no empty piece.
    pieces: Vec<Piece>,
    len: u64,
}

impl Extents {
    pub fn len(&self) -> u64 {
        self.len
    }

    /// The pieces that overlap with `a` to `b`, cut to that range.
    fn range(&self, a: u64, b: u64) -> impl Iterator<Item = Piece> {
        let from = self.pieces.partition_point(|p| p.end() <= a);
        self.pieces[from..]
            .iter()
            .take_while(move |p| p.at < b)
            .map(move |p| p.clip(a, b))
    }

    /// Adds all of `more` at the end.
    pub fn append(&mut self, more: &Extents) {
        let at = self.len;
        self.pieces.extend(more.pieces.iter().map(|p| Piece {
            at: at + p.at,
            ..p.clone()
        }));
        self.len += more.len;
    }

    /// The `len` bytes from `off` on, as a value. The range must be inside.
    pub fn slice(&self, off: u64, len: u64) -> Extents {
        let pieces = self.range(off, off + len).map(|p| Piece {
            at: p.at - off,
            ..p
        });
        Extents {
            pieces: pieces.collect(),
            len,
        }
    }
}

/// Where the payload bytes are.
#[derive(Default)]
pub(crate) struct Payload;

impl Payload {
    /// Keeps bytes and gives them as a value.
    pub fn keep(&mut self, data: &[u8]) -> Extents {
        let len = data.len() as u64;
        let mut e = Extents {
            pieces: Vec::new(),
            len,
        };
        if len > 0 {
            e.pieces.push(Piece {
                at: 0,
                len,
                src: data.into(),
                off: 0,
            });
        }
        e
    }

    /// Reads from `off` and gives the number of bytes, which is less than
    /// the buffer only at the end.
    pub fn read(&self, e: &Extents, off: u64, buf: &mut [u8]) -> usize {
        let n = e.len.saturating_sub(off).min(buf.len() as u64) as usize;
        let buf = &mut buf[..n];
        buf.fill(0);
        for p in e.range(off, off + n as u64) {
            let (to, from) = ((p.at - off) as usize, p.off as usize);
            let len = p.len as usize;
            buf[to..to + len].copy_from_slice(&p.src[from..from + len]);
        }
        n
    }

    /// The whole value. Only for refs and log records.
    pub fn read_small(&self, e: &Extents) -> Vec<u8> {
        let mut out = vec![0; e.len as usize];
        self.read(e, 0, &mut out);
        out
    }
}

/// The error of a range that is not in the value.
pub(crate) fn past_end(op: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Io, op, "past the end")
}

/// The end of a range, or an error when it does not fit in 64 bits.
pub(crate) fn end_of(op: &'static str, off: u64, len: u64) -> Result<u64> {
    off.checked_add(len).ok_or_else(|| past_end(op))
}
