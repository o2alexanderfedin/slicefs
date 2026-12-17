//! [`ReadOut`]: the reply of one READ of a file, in pooled buffers.
//!
//! A READ fetches its chunks in one batch ([`storage_engine::Fetched`]). A
//! chunk as it is (kind 0) stays in the extent buffer of its pack read, a
//! decompressed chunk (kind 1) in the decode buffer of the batch. The reply
//! is a list of slices of those buffers, and of the shared buffer of the
//! chunk in the slot of the reader ([`SharedChunk`]), in the order of the
//! bytes, so these bytes are not copied again. Each such buffer is shared
//! (an `Arc`): the slot of the reader can hold a buffer of this reply too.
//! Zero chunks and the bytes past [`MAX_SEGMENTS`] are copied into one own
//! buffer of the store pool. A buffer goes back to the pool when its last
//! holder drops.

use std::fmt;
use std::io::IoSlice;
use std::ops::Range;
use std::sync::Arc;

use storage_engine::{Buffers, Fetched, PooledBuf, SharedChunk};

/// The most segments of a [`ReadOut`]. A READ that would have more (a tree of
/// tiny chunks) copies its remaining bytes into the own buffer: `writev`
/// refuses more than `IOV_MAX` (1024) slices, and the FUSE channel does not
/// split a reply.
pub const MAX_SEGMENTS: usize = 64;

/// The buffer of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Src {
    /// A shared buffer (of the batch or of a slot chunk), by its index.
    Shared(usize),
    /// The own buffer.
    Own,
}

/// The checked bytes of the batch of one READ, in shared buffers: the
/// buffers of a [`Fetched`] taken by value, each in an `Arc`, so that a
/// chunk of the batch can go into the slot of the reader with no copy.
pub(crate) struct Batch {
    bufs: Vec<Arc<PooledBuf>>,
    /// For each id: the index of its buffer and the range of its bytes.
    parts: Vec<(usize, Range<usize>)>,
}

impl Batch {
    pub(crate) fn new(f: Fetched) -> Batch {
        let (bufs, parts) = f.into_parts();
        Batch { bufs: bufs.into_iter().map(Arc::new).collect(), parts }
    }

    /// The checked bytes of the id at `i` as a shared chunk: only its range
    /// of the buffer.
    pub(crate) fn chunk(&self, i: usize) -> SharedChunk {
        let (b, r) = &self.parts[i];
        SharedChunk::new(Arc::clone(&self.bufs[*b]), r.clone())
    }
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
    /// The buffers of the batch, then the buffers of the slot chunks.
    shared: Vec<Arc<PooledBuf>>,
    own: Own,
    segs: Vec<(Src, Range<usize>)>,
    len: usize,
    /// Spike #685: the cache entries of the chunks of this reply. They stay
    /// in the shared cache index while the reply lives.
    keep: Vec<storage_engine::ChunkHandle>,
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
    /// These bytes of the slot chunk at this index of the slot chunks of
    /// the READ.
    Slot(usize, Range<usize>),
    /// These bytes of the id at this index of the `Fetched`.
    Part(usize, Range<usize>),
}

impl ReadOut {
    /// A reply with no byte.
    pub(crate) fn empty() -> ReadOut {
        ReadOut { shared: Vec::new(), own: Own::None, segs: Vec::new(), len: 0, keep: Vec::new() }
    }

    /// A reply of the bytes `v`: one owned segment, for callers that compose
    /// bytes.
    pub fn from_vec(v: Vec<u8>) -> ReadOut {
        let len = v.len();
        let segs = if len == 0 { Vec::new() } else { vec![(Src::Own, 0..len)] };
        ReadOut { shared: Vec::new(), own: Own::Vec(v), segs, len, keep: Vec::new() }
    }

    /// Spike #685: keeps the cache entries `h` until this reply drops.
    pub(crate) fn keep(mut self, h: Vec<storage_engine::ChunkHandle>) -> ReadOut {
        self.keep = h;
        self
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

    fn slice(&self, s: Src, r: &Range<usize>) -> &[u8] {
        match s {
            Src::Shared(b) => &self.shared[b][r.clone()],
            Src::Own => &self.own.bytes()[r.clone()],
        }
    }

    /// The reply of `pieces`: a `Part` is a slice of its buffer in `batch`,
    /// a `Slot` piece a slice of the buffer of its chunk in `slots`, and a
    /// `Zero` piece is copied into the own buffer (taken from `buffers` with
    /// the size of the own bytes). Neighbouring slices of one buffer are one
    /// segment. From the piece that would start segment [`MAX_SEGMENTS`] on,
    /// every piece is copied into the own buffer.
    pub(crate) fn assemble(pieces: &[Piece], zero: &[u8], slots: &[SharedChunk], batch: Option<Batch>, buffers: &Buffers) -> ReadOut {
        let (mut shared, parts) = batch.map_or_else(|| (Vec::new(), Vec::new()), |b| (b.bufs, b.parts));
        // The shared buffer of each slot chunk: one index for one buffer.
        let slot_buf: Vec<usize> = slots
            .iter()
            .map(|c| match shared.iter().position(|b| Arc::ptr_eq(b, c.buf())) {
                Some(i) => i,
                None => {
                    shared.push(Arc::clone(c.buf()));
                    shared.len() - 1
                }
            })
            .collect();
        // The buffer and the bytes there of a piece that is not a zero run.
        let place = |p: &Piece| -> Option<(usize, Range<usize>)> {
            match p {
                Piece::Part(i, r) => {
                    let (b, at) = &parts[*i];
                    Some((*b, at.start + r.start..at.start + r.end))
                }
                Piece::Slot(j, r) => {
                    let at = slots[*j].range();
                    Some((slot_buf[*j], at.start + r.start..at.start + r.end))
                }
                Piece::Zero(_) => None,
            }
        };
        // Pass 1: which pieces are copied, and the own bytes.
        let mut copy = Vec::with_capacity(pieces.len());
        let (mut segs, mut own, mut cut) = (0usize, 0usize, false);
        // The last segment: its buffer, and its end in a shared buffer.
        let mut last: Option<(Src, usize)> = None;
        for p in pieces {
            let mut slice = if cut { None } else { place(p).map(|(b, r)| (Src::Shared(b), r)) };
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
                let bytes = match (p, place(p)) {
                    (Piece::Zero(r), _) => &zero[r.clone()],
                    (_, Some((b, r))) => &shared[b][r],
                    (_, None) => unreachable!("only a zero run has no place"),
                };
                let at = dst.len();
                dst.extend_from_slice(bytes);
                (Src::Own, at..at + bytes.len())
            } else {
                let (b, r) = place(p).expect("only parts and slot pieces are not copied");
                (Src::Shared(b), r)
            };
            out.push(src, r);
        }
        out.shared = shared;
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
        Piece::Zero(r) | Piece::Slot(_, r) | Piece::Part(_, r) => r.len(),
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
        assert!(r.shared.is_empty());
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

    /// A slot chunk over the bytes `range` of a new buffer of `b` that holds
    /// `bytes`.
    fn slot_chunk(b: &Buffers, bytes: &[u8], range: Range<usize>) -> SharedChunk {
        let mut buf = b.take(bytes.len());
        buf.extend_from_slice(bytes);
        SharedChunk::new(Arc::new(buf), range)
    }

    #[test]
    fn own_pieces_are_one_segment_and_the_buffer_is_pooled() {
        let buffers = Buffers::pooled();
        let zero = vec![0u8; 16];
        let pieces = [Piece::Zero(2..6), Piece::Zero(0..1)];
        let r = ReadOut::assemble(&pieces, &zero, &[], None, &buffers);
        assert_eq!(r.to_vec(), [0, 0, 0, 0, 0]);
        assert_eq!((r.segments(), r.own_len(), r.len()), (1, 5, 5));
        drop(r);
        assert_eq!(buffers.stats().pool.held, 1, "the own buffer went back to the pool");
    }

    /// A slot piece is a slice of the shared buffer of its chunk, inside the
    /// range of the chunk: no copy. Two slot chunks over one buffer are one
    /// shared buffer, and touching slices of it are one segment.
    #[test]
    fn slot_pieces_point_into_the_shared_buffer() {
        let buffers = Buffers::pooled();
        let zero = vec![0u8; 16];
        // The buffer holds other bytes around the chunk "cdefgh".
        let c = slot_chunk(&buffers, b"xxcdefghyy", 2..8);
        let d = SharedChunk::new(Arc::clone(c.buf()), 8..10);
        let pieces = [Piece::Slot(0, 1..3), Piece::Zero(0..2), Piece::Slot(0, 4..6), Piece::Slot(1, 0..2)];
        let r = ReadOut::assemble(&pieces, &zero, &[c.clone(), d], None, &buffers);
        assert_eq!(r.to_vec(), b"de\0\0ghyy");
        assert_eq!((r.segments(), r.own_len(), r.len(), r.shared.len()), (3, 2, 8, 1));
        let base = c.buf().as_ptr() as usize;
        let first = r.io_slices()[0].as_ptr() as usize;
        assert_eq!(first, base + 3, "the slice is in the shared buffer, at the chunk range");
        // The reply keeps the buffer alive after the slot drops its clone.
        let buf = Arc::clone(c.buf());
        drop(c);
        assert_eq!(Arc::strong_count(&buf), 2, "the reply and this test");
        drop(r);
        assert_eq!(Arc::strong_count(&buf), 1);
    }

    /// Past `MAX_SEGMENTS`, a slot piece is copied into the own buffer.
    #[test]
    fn slot_pieces_past_the_segment_cap_are_copied() {
        let buffers = Buffers::pooled();
        let zero = vec![0u8; 4];
        let c = slot_chunk(&buffers, b"abcdefgh", 0..8);
        // A zero run between slot pieces: each slot piece starts a segment.
        let mut pieces = Vec::new();
        for _ in 0..MAX_SEGMENTS {
            pieces.push(Piece::Slot(0, 0..1));
            pieces.push(Piece::Zero(0..1));
        }
        let r = ReadOut::assemble(&pieces, &zero, &[c], None, &buffers);
        assert!(r.segments() <= MAX_SEGMENTS, "{r:?}");
        assert_eq!(r.len(), 2 * MAX_SEGMENTS);
        assert_eq!(r.to_vec(), [b'a', 0].repeat(MAX_SEGMENTS));
        assert!(r.own_len() > MAX_SEGMENTS, "the slot pieces past the cap are copied: {r:?}");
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
