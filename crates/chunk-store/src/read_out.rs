//! [`ReadOut`]: the reply of one READ of a file, in pooled buffers.
//!
//! A READ fetches its chunks in one batch ([`storage_engine::Fetched`]). A
//! chunk as it is (kind 0) stays in the extent buffer of its pack read, a
//! decompressed chunk (kind 1) in the decode buffer of the batch. The reply
//! is a list of slices of those buffers, in the order of the bytes, so these
//! bytes are not copied again. Zero chunks, the chunk of the slot of the
//! reader, and the bytes past [`MAX_SEGMENTS`] are copied into one own
//! buffer of the store pool. The buffers go back to the pool when the
//! `ReadOut` drops.

use std::fmt;
use std::io::IoSlice;
use std::ops::Range;

use storage_engine::{Buffers, Fetched, PooledBuf};

/// The most segments of a [`ReadOut`]. A READ that would have more (a tree of
/// tiny chunks) copies its remaining bytes into the own buffer: `writev`
/// refuses more than `IOV_MAX` (1024) slices, and the FUSE channel does not
/// split a reply.
pub const MAX_SEGMENTS: usize = 64;

/// The buffer of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Src {
    /// A buffer of the `Fetched`, by its index.
    Fetched(usize),
    /// The own buffer.
    Own,
}

/// The own buffer of a reply.
enum Own {
    None,
    Pooled(PooledBuf),
    Vec(Vec<u8>),
}

impl Own {
    fn bytes(&self) -> &[u8] {
        match self {
            Own::None => &[],
            Own::Pooled(b) => b,
            Own::Vec(v) => v,
        }
    }
}

/// The bytes of one READ: slices of pooled buffers, in the order of the
/// bytes. Only checked bytes and bytes written for this READ are in a slice.
pub struct ReadOut {
    fetched: Option<Fetched>,
    own: Own,
    segs: Vec<(Src, Range<usize>)>,
    len: usize,
}

// A reply goes to another thread (the FUSE reply).
const _: fn() = || {
    fn is_send<T: Send>() {}
    is_send::<ReadOut>();
};

/// Only the sizes: the bytes are those of a file.
impl fmt::Debug for ReadOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadOut")
            .field("len", &self.len)
            .field("segments", &self.segs.len())
            .field("own", &self.own.bytes().len())
            .finish()
    }
}

/// A piece of a READ, in the order of the bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Piece {
    /// These bytes of the zero run of the store.
    Zero(Range<usize>),
    /// These bytes of the chunk in the slot of the reader.
    Slot(Range<usize>),
    /// These bytes of the id at this index of the `Fetched`.
    Part(usize, Range<usize>),
}

impl ReadOut {
    /// A reply with no byte.
    pub(crate) fn empty() -> ReadOut {
        ReadOut { fetched: None, own: Own::None, segs: Vec::new(), len: 0 }
    }

    /// A reply of the bytes `v`: one owned segment, for callers that compose
    /// bytes.
    pub fn from_vec(v: Vec<u8>) -> ReadOut {
        let len = v.len();
        let segs = if len == 0 { Vec::new() } else { vec![(Src::Own, 0..len)] };
        ReadOut { fetched: None, own: Own::Vec(v), segs, len }
    }

    /// The count of bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The count of slices: at most [`MAX_SEGMENTS`].
    pub fn segments(&self) -> usize {
        self.segs.len()
    }

    /// One slice for each segment, in the order of the bytes.
    pub fn io_slices(&self) -> Vec<IoSlice<'_>> {
        self.segs.iter().map(|(s, r)| IoSlice::new(self.slice(*s, r))).collect()
    }

    /// The bytes as one `Vec`.
    pub fn to_vec(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.len);
        self.append_to(&mut v);
        v
    }

    /// Appends the bytes to `out`.
    pub(crate) fn append_to(&self, out: &mut Vec<u8>) {
        for (s, r) in &self.segs {
            out.extend_from_slice(self.slice(*s, r));
        }
    }

    /// The bytes copied into the own buffer of this reply.
    pub(crate) fn own_len(&self) -> usize {
        self.own.bytes().len()
    }

    /// The batch of this reply.
    pub(crate) fn fetched(&self) -> Option<&Fetched> {
        self.fetched.as_ref()
    }

    fn slice(&self, s: Src, r: &Range<usize>) -> &[u8] {
        match s {
            Src::Fetched(b) => &self.fetched.as_ref().expect("a fetched segment has its batch").bufs()[b][r.clone()],
            Src::Own => &self.own.bytes()[r.clone()],
        }
    }

    /// The reply of `pieces`: a `Part` is a slice of its buffer in `fetched`,
    /// a `Zero` or `Slot` piece is copied into the own buffer (taken from
    /// `buffers` with the size of the own bytes). Neighbouring slices of one
    /// buffer are one segment. From the piece that would start segment
    /// [`MAX_SEGMENTS`] on, every piece is copied into the own buffer.
    pub(crate) fn assemble(pieces: &[Piece], zero: &[u8], slot: &[u8], fetched: Option<Fetched>, buffers: &Buffers) -> ReadOut {
        // Pass 1: which pieces are copied, and the own bytes.
        let mut copy = Vec::with_capacity(pieces.len());
        let (mut segs, mut own, mut cut) = (0usize, 0usize, false);
        // The last segment: its buffer, and its end in a fetched buffer.
        let mut last: Option<(Src, usize)> = None;
        for p in pieces {
            let mut slice = match p {
                Piece::Part(i, r) if !cut => {
                    let (b, at) = fetched.as_ref().expect("a part needs a batch").part(*i);
                    Some((Src::Fetched(b), at.start + r.start..at.start + r.end))
                }
                _ => None,
            };
            let touches = matches!((&slice, last), (Some((s, r)), Some((l, end))) if *s == l && r.start == end);
            if slice.is_some() && !touches && segs + 1 >= MAX_SEGMENTS {
                cut = true;
                slice = None;
            }
            let joins = match &slice {
                Some(_) => touches,
                None => matches!(last, Some((Src::Own, _))),
            };
            if !joins {
                segs += 1;
            }
            match slice {
                Some((s, r)) => last = Some((s, r.end)),
                None => {
                    own += piece_len(p);
                    last = Some((Src::Own, own));
                }
            }
            copy.push(matches!(last, Some((Src::Own, _))));
        }
        // Pass 2: fill the own buffer and make the segments.
        let mut buf = (own > 0).then(|| buffers.take(own));
        let mut out = ReadOut::empty();
        for (p, copied) in pieces.iter().zip(copy) {
            let (src, r) = if copied {
                let dst = buf.as_mut().expect("own bytes have a buffer");
                let bytes = match p {
                    Piece::Zero(r) => &zero[r.clone()],
                    Piece::Slot(r) => &slot[r.clone()],
                    Piece::Part(i, r) => {
                        let f = fetched.as_ref().expect("a part needs a batch");
                        let (b, at) = f.part(*i);
                        &f.bufs()[b][at.start + r.start..at.start + r.end]
                    }
                };
                let at = dst.len();
                dst.extend_from_slice(bytes);
                (Src::Own, at..at + bytes.len())
            } else {
                let Piece::Part(i, r) = p else { unreachable!("only parts are not copied") };
                let (b, at) = fetched.as_ref().expect("a part needs a batch").part(*i);
                (Src::Fetched(b), at.start + r.start..at.start + r.end)
            };
            out.push(src, r);
        }
        out.fetched = fetched;
        if let Some(b) = buf {
            out.own = Own::Pooled(b);
        }
        out
    }

    /// Adds the bytes `r` of `src`: one segment with the last one when they
    /// touch in the same buffer.
    fn push(&mut self, src: Src, r: Range<usize>) {
        if r.is_empty() {
            return;
        }
        self.len += r.len();
        if let Some((s, last)) = self.segs.last_mut() {
            if *s == src && last.end == r.start {
                last.end = r.end;
                return;
            }
        }
        self.segs.push((src, r));
    }
}

fn piece_len(p: &Piece) -> usize {
    match p {
        Piece::Zero(r) | Piece::Slot(r) | Piece::Part(_, r) => r.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_vec_is_one_segment() {
        let r = ReadOut::from_vec(b"hello".to_vec());
        assert_eq!((r.len(), r.is_empty(), r.segments(), r.own_len()), (5, false, 1, 5));
        assert_eq!(r.to_vec(), b"hello");
        assert_eq!(r.io_slices().len(), 1);
        assert!(r.fetched().is_none());
        let e = ReadOut::from_vec(Vec::new());
        assert_eq!((e.len(), e.is_empty(), e.segments()), (0, true, 0));
        assert!(ReadOut::empty().to_vec().is_empty());
    }

    #[test]
    fn debug_shows_sizes_not_bytes() {
        let r = ReadOut::from_vec(b"secret".to_vec());
        let d = format!("{r:?}");
        assert_eq!(d, "ReadOut { len: 6, segments: 1, own: 6 }");
    }

    #[test]
    fn own_pieces_are_one_segment_and_the_buffer_is_pooled() {
        let buffers = Buffers::pooled();
        let zero = vec![0u8; 16];
        let slot = b"abcdefgh".to_vec();
        let pieces = [Piece::Zero(2..6), Piece::Slot(1..3), Piece::Zero(0..1)];
        let r = ReadOut::assemble(&pieces, &zero, &slot, None, &buffers);
        assert_eq!(r.to_vec(), [0, 0, 0, 0, b'b', b'c', 0]);
        assert_eq!((r.segments(), r.own_len(), r.len()), (1, 7, 7));
        drop(r);
        assert_eq!(buffers.stats().pool.held, 1, "the own buffer went back to the pool");
    }

    #[test]
    fn many_own_pieces_are_one_segment() {
        // Each Zero is copied; with only own pieces there is one segment.
        let buffers = Buffers::pooled();
        let zero = vec![0u8; 4];
        let pieces: Vec<Piece> = (0..3 * MAX_SEGMENTS).map(|_| Piece::Zero(0..1)).collect();
        let r = ReadOut::assemble(&pieces, &zero, &[], None, &buffers);
        assert_eq!((r.segments(), r.len()), (1, 3 * MAX_SEGMENTS));
        let empty = ReadOut::assemble(&[], &zero, &[], None, &buffers);
        assert!(empty.is_empty());
    }
}
