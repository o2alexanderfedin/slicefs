//! Bytes as a list of pieces. Two values can share a piece, so a copy of a
//! value (the current and the durable state, a part of an upload) copies no
//! payload. Stored bytes never change; a write puts a new piece over the old
//! ones.

use lab_facade::{ErrorKind, Result, StoreError};
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::Arc;

/// Where the bytes of a piece are.
#[derive(Clone)]
enum Src {
    Ram(Arc<[u8]>),
    /// The payload file.
    Disk,
}

/// `len` bytes at `at` of the value.
#[derive(Clone)]
struct Piece {
    at: u64,
    len: u64,
    src: Src,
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

    /// Adds the piece to the list, or to its last piece when the two are
    /// together in the payload file too. So a file that is written in order
    /// has few pieces.
    fn push_to(self, list: &mut Vec<Piece>) {
        if let Some(last) = list.last_mut()
            && matches!((&last.src, &self.src), (Src::Disk, Src::Disk))
            && last.end() == self.at
            && last.off + last.len == self.off
        {
            last.len += self.len;
        } else {
            list.push(self);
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

    /// Puts `new` in the place of `a` to `b`.
    fn replace(&mut self, a: u64, b: u64, new: impl Iterator<Item = Piece>) {
        if a >= b {
            return;
        }
        // The pieces that overlap, and the one before them.
        let from = self.pieces.partition_point(|p| p.end() <= a);
        let to = self.pieces.partition_point(|p| p.at < b);
        let before = from.saturating_sub(1);
        let mut list = Vec::new();
        if before < from {
            list.push(self.pieces[before].clone());
        }
        if let Some(p) = self.pieces[from..to].first()
            && p.at < a
        {
            list.push(p.clip(p.at, a));
        }
        new.for_each(|p| p.push_to(&mut list));
        if let Some(p) = self.pieces[from..to].last()
            && p.end() > b
        {
            p.clip(b, p.end()).push_to(&mut list);
        }
        self.pieces.splice(before..to, list);
    }

    /// Writes all of `data` at `at`. The value grows when needed.
    pub fn write(&mut self, at: u64, data: &Extents) {
        let new = data.pieces.iter().map(|p| Piece {
            at: at + p.at,
            ..p.clone()
        });
        self.replace(at, at + data.len, new);
        self.len = self.len.max(at + data.len);
    }

    /// Takes `a` to `b` of `from`, where `from` ends at the latest.
    pub fn copy(&mut self, from: &Extents, a: u64, b: u64) {
        let b = b.min(from.len);
        self.replace(a, b, from.range(a, b));
        self.len = self.len.max(b);
    }

    /// Makes `a` to `b` zeros. The length stays.
    pub fn clear(&mut self, a: u64, b: u64) {
        self.replace(a, b, std::iter::empty());
    }

    /// Cuts or grows.
    pub fn set_len(&mut self, len: u64) {
        self.clear(len, u64::MAX);
        self.len = len;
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

/// The payload bytes: in RAM, or in one temporary file that has no name and
/// is gone with the world. The file only grows; its space is not used again.
pub(crate) struct Payload {
    file: Option<File>,
    /// The length of the file.
    end: u64,
}

impl Payload {
    /// # Panics
    ///
    /// When the temporary file cannot be made.
    pub fn new(on_disk: bool) -> Payload {
        let file = on_disk.then(|| tempfile::tempfile().expect("a temporary file"));
        Payload { file, end: 0 }
    }

    /// Keeps bytes and gives them as a value.
    pub fn keep(&mut self, data: &[u8]) -> Result<Extents> {
        let len = data.len() as u64;
        let mut pieces = Vec::new();
        if len > 0 {
            let (src, off) = match &self.file {
                None => (Src::Ram(data.into()), 0),
                Some(f) => {
                    f.write_all_at(data, self.end).map_err(io)?;
                    self.end += len;
                    (Src::Disk, self.end - len)
                }
            };
            pieces.push(Piece {
                at: 0,
                len,
                src,
                off,
            });
        }
        Ok(Extents { pieces, len })
    }

    /// Reads from `off` and gives the number of bytes, which is less than
    /// the buffer only at the end.
    pub fn read(&self, e: &Extents, off: u64, buf: &mut [u8]) -> Result<usize> {
        let n = e.len.saturating_sub(off).min(buf.len() as u64) as usize;
        let buf = &mut buf[..n];
        buf.fill(0);
        for p in e.range(off, off + n as u64) {
            let to = &mut buf[(p.at - off) as usize..][..p.len as usize];
            match &p.src {
                Src::Ram(bytes) => {
                    to.copy_from_slice(&bytes[p.off as usize..][..p.len as usize]);
                }
                Src::Disk => {
                    let f = self.file.as_ref().expect("a payload file");
                    f.read_exact_at(to, p.off).map_err(io)?;
                }
            }
        }
        Ok(n)
    }

    /// The whole value. Only for refs and log records.
    pub fn read_small(&self, e: &Extents) -> Result<Vec<u8>> {
        let mut out = vec![0; e.len as usize];
        self.read(e, 0, &mut out)?;
        Ok(out)
    }

    /// The value with one byte flipped. Past its end nothing changes.
    pub fn flip(&mut self, e: &Extents, off: u64) -> Result<Extents> {
        let mut e = e.clone();
        let mut byte = [0];
        if self.read(&e, off, &mut byte)? == 1 {
            let byte = self.keep(&[byte[0] ^ 0xff])?;
            e.write(off, &byte);
        }
        Ok(e)
    }
}

/// The payload file does not work. This is never a fault of the world.
fn io(e: std::io::Error) -> StoreError {
    StoreError::with(ErrorKind::Io, "payload file", e)
}

/// The error of a range that is not in the value.
pub(crate) fn past_end(op: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Io, op, "past the end")
}

/// The end of a range, or an error when it does not fit in 64 bits.
pub(crate) fn end_of(op: &'static str, off: u64, len: u64) -> Result<u64> {
    off.checked_add(len).ok_or_else(|| past_end(op))
}
