//! The value of the head ref. One compare and swap changes all of it: the
//! epoch, the published head, the log position that the head covers, and the
//! packs that a GC removes.
//!
//! The list of doomed packs is what fences a GC. A pack goes only after its
//! number is in the durable head. A new writer reads the list at its open, so
//! it never uses a pack that an older writer is about to remove.

use crate::contract::{BlobId, PACK};
use lab_facade::{ErrorKind, HeadRecord, ObjId, Result, StoreError, Version};

const MAGIC: &[u8; 4] = b"sBh1";
const HASH: usize = 32;

/// The value.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct HeadValue {
    /// The epoch of the writer.
    pub epoch: u64,
    /// Random bytes of the writer, so that a writer knows its own value.
    pub writer: [u8; 16],
    /// How often the published head changed.
    pub commits: u64,
    /// The first log position that the head does not cover.
    pub log_from: u64,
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
        b.extend(self.log_from.to_le_bytes());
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
            log_from: f.u64()?,
            ..Self::default()
        };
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
                log_from: 11,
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
