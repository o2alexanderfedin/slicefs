//! The value of the head ref. One compare and swap changes all of it: the
//! epoch, the published head, the position that the head covers in the log of
//! each host, the packs that a GC removes, and what is known to be durable.
//!
//! The list of doomed packs is what fences a GC. A pack goes only after its
//! number is in the durable head. A new writer reads the list at its open, so
//! it never uses a pack that an older writer is about to remove.

use crate::contract::{BlobId, PACK};
use lab_facade::{ErrorKind, HeadRecord, ObjId, Result, StoreError, Version};

const MAGIC: &[u8; 4] = b"sBh2";
const HASH: usize = 32;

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
    /// Each pack below this epoch and number was whole and synced, if it is
    /// there and not in `suspect`. So a shorter one is damaged.
    pub mark: (u32, u32),
    /// Packs that an earlier session left with no sync that is known. A sync
    /// of them can have failed, so they give no dedup hit.
    pub suspect: Vec<BlobId>,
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
        b.extend(self.mark.0.to_le_bytes());
        b.extend(self.mark.1.to_le_bytes());
        for list in [&self.suspect, &self.doomed] {
            b.extend((list.len() as u32).to_le_bytes());
            for id in list {
                b.extend(id.epoch.to_le_bytes());
                b.extend(id.seq.to_le_bytes());
            }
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
        v.mark = (f.u32()?, f.u32()?);
        for list in [&mut v.suspect, &mut v.doomed] {
            for _ in 0..f.u32()? {
                list.push(BlobId {
                    kind: PACK,
                    epoch: f.u32()?,
                    seq: f.u32()?,
                });
            }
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
                mark: (6, 3),
                suspect: vec![BlobId {
                    kind: PACK,
                    epoch: 5,
                    seq: 8,
                }],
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
}
