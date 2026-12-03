//! The value of the head ref. One compare and swap changes all of it: the
//! epoch, the published head, the position that the head covers in the log of
//! each host, the packs that a GC removes, and what is known to be durable.
//!
//! The list of doomed packs is what fences a GC. A pack goes only after its
//! number is in the durable head. A new writer reads the list at its open, so
//! it never uses a pack that an older writer is about to remove.

use crate::contract::{BlobId, PACK};
use lab_facade::{ErrorKind, HeadRecord, ObjId, Result, StoreError, Version};

const MAGIC: &[u8; 4] = b"sBh3";
const HASH: usize = 32;
/// The most epochs with a mark of their own.
const MARKS: usize = 256;

/// What the head covers of the log of one host.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct LogPos {
    /// The name of the log. It is in each record of the log.
    pub id: [u8; 16],
    /// The first position that the head does not cover.
    pub from: u64,
    /// The writer that set it. A later record of an older one came too late.
    pub epoch: u64,
}

/// The marks of one epoch: ranges of pack numbers, in order. The end is not a
/// part of a range.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Marks {
    pub epoch: u32,
    pub ranges: Vec<(u32, u32)>,
}

impl Marks {
    /// Adds a range and joins the ones that touch.
    fn add(&mut self, from: u32, to: u32) {
        if from >= to {
            return;
        }
        self.ranges.push((from, to));
        self.ranges.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::with_capacity(self.ranges.len());
        for (from, to) in self.ranges.drain(..) {
            match out.last_mut().filter(|l| from <= l.1) {
                Some(l) => l.1 = l.1.max(to),
                None => out.push((from, to)),
            }
        }
        self.ranges = out;
    }

    fn has(&self, seq: u32) -> bool {
        let n = self.ranges.partition_point(|r| r.0 <= seq);
        n > 0 && seq < self.ranges[n - 1].1
    }
}

/// The value.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct HeadValue {
    /// The epoch of the writer.
    pub epoch: u64,
    /// Random bytes of the writer, so that a writer knows its own value.
    pub writer: [u8; 16],
    /// How often the published head changed.
    pub commits: u64,
    /// The logs. One host never looks at the entry of another one.
    pub logs: Vec<LogPos>,
    /// How often a GC changed the list of doomed packs. A Reader that loads
    /// sees by this that packs went beside it.
    pub moves: u64,
    /// For each epoch the packs that were whole and synced, if they are there.
    /// So a shorter one is damaged.
    pub marks: Vec<Marks>,
    /// The epochs below this one have no marks any more.
    pub floor: u32,
    /// Packs that do not count any more and that will be removed.
    pub doomed: Vec<BlobId>,
    /// The published head.
    pub head: Option<HeadRecord>,
}

fn corrupt() -> StoreError {
    StoreError::with(ErrorKind::Corrupt, "head", "the head value is wrong")
}

/// Takes fields from the front of a slice.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or_else(corrupt)?;
        self.0 = b;
        Ok(a)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| corrupt())
    }

    fn u64(&mut self) -> Result<u64> {
        self.array().map(u64::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32> {
        self.array().map(u32::from_le_bytes)
    }
}

impl HeadValue {
    /// The bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        b.extend(self.epoch.to_le_bytes());
        b.extend(self.writer);
        b.extend(self.commits.to_le_bytes());
        b.extend((self.logs.len() as u32).to_le_bytes());
        for l in &self.logs {
            b.extend(l.id);
            b.extend(l.from.to_le_bytes());
            b.extend(l.epoch.to_le_bytes());
        }
        b.extend(self.floor.to_le_bytes());
        b.extend((self.marks.len() as u32).to_le_bytes());
        for m in &self.marks {
            b.extend(m.epoch.to_le_bytes());
            b.extend((m.ranges.len() as u32).to_le_bytes());
            for (from, to) in &m.ranges {
                b.extend(from.to_le_bytes());
                b.extend(to.to_le_bytes());
            }
        }
        b.extend(self.moves.to_le_bytes());
        b.extend((self.doomed.len() as u32).to_le_bytes());
        for id in &self.doomed {
            b.extend(id.epoch.to_le_bytes());
            b.extend(id.seq.to_le_bytes());
        }
        match &self.head {
            None => b.push(0),
            Some(h) => {
                b.push(1 + u8::from(h.root.is_some()));
                b.extend(h.number.to_le_bytes());
                if let Some(root) = &h.root {
                    b.extend(root.0);
                }
                b.extend(&h.payload);
            }
        }
        let hash = blake3::hash(&b);
        b.extend(hash.as_bytes());
        b
    }

    /// The value of the bytes.
    pub fn decode(b: &[u8]) -> Result<Self> {
        let at = b.len().checked_sub(HASH).ok_or_else(corrupt)?;
        let (body, hash) = b.split_at(at);
        if blake3::hash(body).as_bytes() != hash {
            return Err(corrupt());
        }
        let mut f = Fields(body);
        if f.take(4)? != MAGIC {
            return Err(corrupt());
        }
        let mut v = HeadValue {
            epoch: f.u64()?,
            writer: f.array()?,
            commits: f.u64()?,
            ..Self::default()
        };
        for _ in 0..f.u32()? {
            v.logs.push(LogPos {
                id: f.array()?,
                from: f.u64()?,
                epoch: f.u64()?,
            });
        }
        v.floor = f.u32()?;
        for _ in 0..f.u32()? {
            let mut m = Marks {
                epoch: f.u32()?,
                ranges: Vec::new(),
            };
            for _ in 0..f.u32()? {
                m.ranges.push((f.u32()?, f.u32()?));
            }
            v.marks.push(m);
        }
        v.moves = f.u64()?;
        for _ in 0..f.u32()? {
            v.doomed.push(BlobId {
                kind: PACK,
                epoch: f.u32()?,
                seq: f.u32()?,
            });
        }
        let kind = f.array::<1>()?[0];
        if kind > 0 {
            let number = f.u64()?;
            let root = match kind {
                2 => Some(ObjId(f.array()?)),
                _ => None,
            };
            let payload = f.0.to_vec();
            v.head = Some(HeadRecord {
                number,
                root,
                payload,
            });
        }
        Ok(v)
    }

    /// What the head covers of a log.
    pub fn log(&self, id: &[u8; 16]) -> LogPos {
        let found = self.logs.iter().find(|l| l.id == *id);
        found.copied().unwrap_or(LogPos {
            id: *id,
            ..LogPos::default()
        })
    }

    /// Covers the log up to a position.
    pub fn cover(&mut self, id: &[u8; 16], from: u64, epoch: u64) {
        let mut new = self.log(id);
        new.from = new.from.max(from);
        new.epoch = new.epoch.max(epoch);
        match self.logs.iter_mut().find(|l| l.id == *id) {
            Some(l) => *l = new,
            None => self.logs.push(new),
        }
    }

    /// True when the pack was synced, if it is there.
    pub fn synced(&self, id: BlobId) -> bool {
        let at = self.marks.binary_search_by_key(&id.epoch, |m| m.epoch);
        at.is_ok_and(|at| self.marks[at].has(id.seq))
    }

    /// True when a pack that is shorter can be a damaged one. With no marks
    /// any more nobody can say, so it counts as damaged.
    pub fn was_whole(&self, id: BlobId) -> bool {
        id.epoch < self.floor || self.synced(id)
    }

    /// The packs of this epoch in the range are synced.
    pub fn mark(&mut self, epoch: u32, (from, to): (u32, u32)) {
        if epoch < self.floor || from >= to {
            return;
        }
        let at = match self.marks.binary_search_by_key(&epoch, |m| m.epoch) {
            Ok(at) => at,
            Err(at) => {
                let ranges = Vec::new();
                self.marks.insert(at, Marks { epoch, ranges });
                at
            }
        };
        self.marks[at].add(from, to);
        while self.marks.len() > MARKS {
            self.floor = self.marks.remove(0).epoch + 1;
        }
    }

    /// The version that the caller of the facade sees. It is not the version
    /// of the ref: a GC changes the ref and must not make this one old.
    pub fn version(&self) -> Version {
        let mut v = self.epoch.to_le_bytes().to_vec();
        v.extend(self.commits.to_le_bytes());
        Version(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_comes_back_and_a_wrong_byte_is_found() {
        let root = ObjId::of(b"root");
        for head in [None, Some(None), Some(Some(root))] {
            let v = HeadValue {
                epoch: 7,
                writer: [3; 16],
                commits: 9,
                logs: vec![LogPos {
                    id: [4; 16],
                    from: 11,
                    epoch: 6,
                }],
                marks: vec![
                    Marks {
                        epoch: 5,
                        ranges: vec![(0, 9), (11, 12)],
                    },
                    Marks {
                        epoch: 6,
                        ranges: vec![(0, 3)],
                    },
                ],
                moves: 12,
                floor: 4,
                doomed: vec![BlobId {
                    kind: PACK,
                    epoch: 1,
                    seq: 2,
                }],
                head: head.map(|root| HeadRecord {
                    number: 5,
                    root,
                    payload: b"payload".to_vec(),
                }),
            };
            let b = v.encode();
            assert_eq!(HeadValue::decode(&b).unwrap(), v);
            for at in 0..b.len() {
                let mut wrong = b.clone();
                wrong[at] ^= 1;
                let e = HeadValue::decode(&wrong).unwrap_err();
                assert_eq!(e.kind, ErrorKind::Corrupt);
            }
        }
    }

    #[test]
    fn a_mark_holds_for_its_own_epoch_only() {
        let mut v = HeadValue::default();
        let pack = |epoch, seq| BlobId {
            kind: PACK,
            epoch,
            seq,
        };
        v.mark(4, (0, 1));
        v.mark(2, (6, 8));
        v.mark(2, (0, 5));
        v.mark(4, (0, 3));
        v.mark(4, (3, 3));
        assert!(v.synced(pack(2, 4)) && v.synced(pack(4, 2)) && v.synced(pack(2, 7)));
        // A late pack of an older writer, or one that a stream had not ended.
        assert!(!v.synced(pack(2, 5)) && !v.synced(pack(3, 0)) && !v.synced(pack(4, 3)));
        v.mark(2, (5, 6));
        assert_eq!(v.marks[0].ranges, [(0, 8)]);
        for epoch in 5..5 + MARKS as u32 {
            v.mark(epoch, (0, 1));
        }
        // No sync is known of them any more, but a cut one is not dropped.
        assert_eq!((v.marks.len(), v.floor), (MARKS, 5));
        assert!(!v.synced(pack(2, 4)) && v.was_whole(pack(2, 9)));
        assert!(v.synced(pack(5, 0)) && !v.was_whole(pack(5, 1)));
    }
}
