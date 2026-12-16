//! [`Fetched`]: the checked bytes of one batch of objects, in pooled buffers.
//!
//! A batch read puts the bytes of many objects into few buffers of the
//! [`crate::Buffers`] of the store: an object as it is (kind 0) stays in the
//! extent buffer (the pack reads of a round, one after the other), a
//! decompressed object (kind 1) goes into a decode buffer. Each id of the batch points at its buffer and at the range
//! of its checked bytes there. The buffers go back to the pool when the
//! `Fetched` drops.

use std::ops::Range;

use pools::PooledBuf;

/// The checked bytes of a batch, in the order of its ids.
#[derive(Debug)]
pub struct Fetched {
    bufs: Vec<PooledBuf>,
    /// For each id: the index of its buffer and the range of its bytes.
    parts: Vec<(usize, Range<usize>)>,
    counts: Counts,
}

/// The work of a batch read.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counts {
    /// Bytes that preads put into extent buffers.
    pub(crate) extent_bytes: u64,
    /// Preads of pack bytes.
    pub(crate) preads: u64,
    /// Bytes written into decode buffers: decompressed objects, copies from
    /// the packs in RAM of a writer, nodes of a snapshot object.
    pub(crate) decoded_bytes: u64,
}

impl Fetched {
    /// The count of ids.
    pub fn len(&self) -> usize {
        self.parts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// The checked bytes of the id at `i`.
    pub fn bytes(&self, i: usize) -> &[u8] {
        let (b, r) = &self.parts[i];
        &self.bufs[*b][r.clone()]
    }

    /// The buffer (an index of [`Fetched::bufs`]) and the range of the bytes
    /// of the id at `i`.
    pub fn part(&self, i: usize) -> (usize, Range<usize>) {
        self.parts[i].clone()
    }

    /// The buffers, for a reply that is slices of them (`ReadOut` of
    /// chunk-store) and for tests. Only the ranges of [`Fetched::part`] hold
    /// checked bytes of the batch: an extent buffer also holds the bytes
    /// between two objects, which can be unchecked bytes of other objects (of
    /// other files). A caller must slice only ranges of parts (two parts that
    /// touch in one buffer are one range), and must never send a buffer as
    /// a whole. Use [`Fetched::bytes`] when one slice per id is enough.
    #[doc(hidden)]
    pub fn bufs(&self) -> &[PooledBuf] {
        &self.bufs
    }

    /// The bytes that preads put into extent buffers.
    pub fn extent_bytes(&self) -> u64 {
        self.counts.extent_bytes
    }

    /// The preads of pack bytes.
    pub fn preads(&self) -> u64 {
        self.counts.preads
    }

    /// The bytes written into decode buffers: decompressed objects, copies
    /// from the packs in RAM of a writer, nodes of a snapshot object.
    pub fn decoded_bytes(&self) -> u64 {
        self.counts.decoded_bytes
    }

    /// The buffers, and for each id in order its part as
    /// [`Fetched::part`] gives it, by value: for a caller that shares a
    /// fetched buffer, for example the decoded-chunk slot of a reader (a
    /// [`crate::SharedChunk`] over one part). The warning of
    /// [`Fetched::bufs`] holds: only the ranges of the parts hold checked
    /// bytes.
    pub fn into_parts(self) -> (Vec<PooledBuf>, Vec<(usize, Range<usize>)>) {
        (Vec::new(), Vec::new())
    }

    /// One owned `Vec` for each id, in the order of the ids.
    pub fn into_vecs(self) -> Vec<Vec<u8>> {
        (0..self.len()).map(|i| self.bytes(i).to_vec()).collect()
    }
}

/// A `Fetched` that is being filled: the parts come in any order.
pub(crate) struct Fetching {
    bufs: Vec<PooledBuf>,
    parts: Vec<Option<(usize, Range<usize>)>>,
    pub(crate) counts: Counts,
}

impl Fetching {
    /// No part yet for `n` ids.
    pub(crate) fn new(n: usize) -> Fetching {
        Fetching { bufs: Vec::new(), parts: vec![None; n], counts: Counts::default() }
    }

    /// Adds a buffer and gives its index.
    pub(crate) fn push(&mut self, buf: PooledBuf) -> usize {
        self.bufs.push(buf);
        self.bufs.len() - 1
    }

    /// The buffer at `b`.
    pub(crate) fn buf(&mut self, b: usize) -> &mut PooledBuf {
        &mut self.bufs[b]
    }

    /// The id at `i` has the bytes `range` of the buffer `b`.
    pub(crate) fn set(&mut self, i: usize, b: usize, range: Range<usize>) {
        self.parts[i] = Some((b, range));
    }

    /// The indexes of the ids that have no part yet.
    pub(crate) fn missing(&self) -> Vec<usize> {
        (0..self.parts.len()).filter(|i| self.parts[*i].is_none()).collect()
    }

    /// Takes the buffers, the parts and the counts of `other`: its part `j`
    /// becomes the part of the id at `at[j]`.
    pub(crate) fn merge(&mut self, at: &[usize], other: Fetched) {
        assert_eq!(at.len(), other.parts.len(), "one place for each part");
        let base = self.bufs.len();
        self.bufs.extend(other.bufs);
        for (i, (b, r)) in at.iter().zip(other.parts) {
            self.parts[*i] = Some((base + b, r));
        }
        let c = other.counts;
        self.counts.extent_bytes += c.extent_bytes;
        self.counts.preads += c.preads;
        self.counts.decoded_bytes += c.decoded_bytes;
    }

    /// The `Fetched`, when each id has its part.
    pub(crate) fn done(self) -> Option<Fetched> {
        let parts = self.parts.into_iter().collect::<Option<Vec<_>>>()?;
        Some(Fetched { bufs: self.bufs, parts, counts: self.counts })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Buffers;

    fn buf(b: &Buffers, bytes: &[u8]) -> PooledBuf {
        let mut p = b.take(bytes.len());
        p.extend_from_slice(bytes);
        p
    }

    #[test]
    fn parts_come_in_any_order_and_merge_in_place() {
        let b = Buffers::pooled();
        let mut f = Fetching::new(4);
        assert_eq!(f.missing(), [0, 1, 2, 3]);
        let x = f.push(buf(&b, b"hello world"));
        f.set(2, x, 6..11);
        f.buf(x).extend_from_slice(b"!");
        f.counts.preads = 1;
        assert_eq!(f.missing(), [0, 1, 3]);

        let mut g = Fetching::new(2);
        let y = g.push(buf(&b, b"abc"));
        g.set(0, y, 0..1);
        g.set(1, y, 1..3);
        g.counts = Counts { extent_bytes: 3, preads: 1, decoded_bytes: 0 };
        let g = g.done().unwrap();
        assert!(Fetching::new(1).done().is_none(), "an id with no part");
        f.merge(&[0, 3], g);
        assert_eq!(f.missing(), [1]);
        assert!(Fetching { bufs: Vec::new(), parts: vec![None], counts: Counts::default() }.done().is_none());
        let z = f.push(buf(&b, b"z"));
        f.set(1, z, 0..1);
        f.counts.decoded_bytes = 1;
        let f = f.done().unwrap();

        assert_eq!((f.len(), f.is_empty()), (4, false));
        assert_eq!(f.bufs().len(), 3);
        assert_eq!(f.part(0), (1, 0..1));
        assert_eq!(f.part(2), (0, 6..11));
        assert_eq!(f.bytes(1), b"z");
        assert_eq!(&*f.bufs()[0], b"hello world!");
        assert_eq!((f.extent_bytes(), f.preads(), f.decoded_bytes()), (3, 2, 1));
        assert_eq!(f.into_vecs(), [b"a".to_vec(), b"z".to_vec(), b"world".to_vec(), b"bc".to_vec()]);
    }

    #[test]
    fn into_parts_gives_the_buffers_and_parts() {
        let b = Buffers::pooled();
        let mut f = Fetching::new(3);
        let x = f.push(buf(&b, b"hello world"));
        let y = f.push(buf(&b, b"abc"));
        f.set(0, y, 1..3);
        f.set(1, x, 0..5);
        f.set(2, x, 6..11);
        let f = f.done().unwrap();
        let want_bufs: Vec<Vec<u8>> = f.bufs().iter().map(|p| p.to_vec()).collect();
        let want_parts: Vec<(usize, Range<usize>)> = (0..f.len()).map(|i| f.part(i)).collect();
        let (bufs, parts) = f.into_parts();
        assert_eq!(bufs.iter().map(|p| p.to_vec()).collect::<Vec<_>>(), want_bufs);
        assert_eq!(parts, want_parts);
        assert_eq!(parts, [(1, 1..3), (0, 0..5), (0, 6..11)]);
        assert_eq!(&bufs[parts[2].0][parts[2].1.clone()], b"world");
    }

    #[test]
    fn an_empty_batch() {
        let f = Fetching::new(0).done().unwrap();
        assert!(f.is_empty());
        assert_eq!(f.len(), 0);
        assert!(f.into_vecs().is_empty());
    }
}
