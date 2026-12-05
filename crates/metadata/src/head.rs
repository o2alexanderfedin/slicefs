//! The head record of a store: the root of the commit of an engine branch.
//!
//! The head of a store was a `RootUpdate` record of a segment file. It is now
//! one engine object of the kind [`crate::kinds::K_HEAD`], and the commit of
//! the branch of a machine has it as its root (`ChunkStore::commit_branch`).
//! The record says which ref owns the store, which commit is the head commit,
//! which tree is the root of that commit, and the registry of the refs as a
//! checkpoint (`Registry::encode_checkpoint`).
//!
//! The collector follows [`head_refs`]: the commit, the tree root, and every
//! commit that a ref of the checkpoint names, so the objects of a ref are kept
//! as long as the head names the ref. (The refs move to engine names in a
//! later plan, and then the checkpoint leaves this record.)
//!
//! # Bytes
//!
//! | Field | Size |
//! |---|---|
//! | version (1) | 1 |
//! | owner ref id | 16 |
//! | 1 when a head commit is named, else 0 | 1 |
//! | head commit key (zeros when none) | `KEY_BYTES` |
//! | tree root key | `KEY_BYTES` |
//! | checkpoint length | 4 (LE) |
//! | checkpoint | length |

use crate::kinds::{K_COMMIT, K_ROOT};
use crate::registry::{RefId, Registry};
use chunk_store::ObjectId;
use slicefs_traits::key::{KEY_BYTES, ObjectKey};
use storage_engine::{Error, Result};

/// The version byte of the record.
pub const HEAD_VERSION: u8 = 1;

/// The bytes before the checkpoint.
const HEAD_FIXED: usize = 1 + 16 + 1 + KEY_BYTES + KEY_BYTES + 4;

/// The head of a store: the ref that owns it, its head commit and the tree
/// root of that commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub owner: RefId,
    pub commit: ObjectKey,
    pub root: ObjectKey,
}

/// The head of a store, as the root of one commit of its branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadRecord {
    /// The ref that owns the store (`RefId::NIL`: none).
    pub owner: RefId,
    /// The head commit object.
    pub commit: Option<ObjectKey>,
    /// The tree root of that commit.
    pub root: ObjectKey,
    /// The registry of the refs (`Registry::encode_checkpoint`).
    pub checkpoint: Vec<u8>,
}

fn corrupt(what: impl Into<String>) -> Error {
    Error::Corrupt(what.into())
}

impl HeadRecord {
    /// The bytes of the record.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEAD_FIXED + self.checkpoint.len());
        out.push(HEAD_VERSION);
        out.extend_from_slice(self.owner.as_bytes());
        out.push(u8::from(self.commit.is_some()));
        out.extend_from_slice(&self.commit.unwrap_or(ObjectKey::ZERO).0);
        out.extend_from_slice(&self.root.0);
        out.extend_from_slice(&(self.checkpoint.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.checkpoint);
        out
    }

    /// Reads a record. Total: any bytes give a record or `Corrupt`, and no
    /// allocation is sized by a number in the bytes that their length does not
    /// hold.
    pub fn decode(bytes: &[u8]) -> Result<HeadRecord> {
        if bytes.len() < HEAD_FIXED {
            return Err(corrupt(format!("a head record of {} bytes, the least is {HEAD_FIXED}", bytes.len())));
        }
        if bytes[0] != HEAD_VERSION {
            return Err(corrupt(format!("a head record of version {}", bytes[0])));
        }
        let owner = RefId(bytes[1..17].try_into().expect("16 bytes"));
        let commit = match bytes[17] {
            0 => None,
            1 => Some(ObjectKey::read(bytes, 18)),
            n => return Err(corrupt(format!("a head record with the commit flag {n}"))),
        };
        let root = ObjectKey::read(bytes, 18 + KEY_BYTES);
        let at = 18 + 2 * KEY_BYTES;
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes")) as usize;
        if bytes.len() - HEAD_FIXED != len {
            return Err(corrupt(format!("a head record that names {len} bytes of checkpoint and has {}", bytes.len() - HEAD_FIXED)));
        }
        Ok(HeadRecord { owner, commit, root, checkpoint: bytes[HEAD_FIXED..].to_vec() })
    }

    /// The head of the record, when it names a head commit.
    pub fn head(&self) -> Option<Head> {
        self.commit.map(|commit| Head { owner: self.owner, commit, root: self.root })
    }

    /// The registry of the checkpoint.
    pub fn registry(&self) -> std::result::Result<Registry, crate::registry::RegistryError> {
        Registry::decode_checkpoint(&self.checkpoint)
    }
}

/// The links of a head record (the `Refs` of kind `K_HEAD`): the head commit,
/// the tree root, and each commit that a ref of the checkpoint names. A commit
/// is listed once. Total, like [`HeadRecord::decode`].
pub fn head_refs(data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
    let head = HeadRecord::decode(data)?;
    let registry = head.registry().map_err(|e| corrupt(format!("a head record: {e}")))?;
    let mut out: Vec<(ObjectId, u8)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |key: ObjectKey, kind: u8| {
        if seen.insert((key.0, kind)) {
            out.push((ObjectId(key.0), kind));
        }
    };
    if let Some(commit) = head.commit {
        add(commit, K_COMMIT);
    }
    add(head.root, K_ROOT);
    for entry in registry.iter() {
        add(entry.target, K_COMMIT);
    }
    Ok(out)
}

/// Reads the head record that is the root of `commit` (a commit of a branch),
/// from the front `cs`. A commit of another kind is `Corrupt`.
pub fn read_head(cs: &chunk_store::ChunkStore, commit: &storage_engine::Commit) -> Result<HeadRecord> {
    if commit.kind != crate::kinds::K_HEAD {
        return Err(corrupt(format!("the head of the branch has the kind {}, not {}", commit.kind, crate::kinds::K_HEAD)));
    }
    let bytes = cs.read(&commit.root).map_err(|e| match e {
        chunk_store::Error::Corrupt(what) => corrupt(what),
        e => Error::Io(std::io::Error::other(e.to_string())),
    })?;
    HeadRecord::decode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{RefEntry, RefKind};

    fn registry_with(targets: &[u32]) -> Registry {
        let mut r = Registry::new();
        for (i, t) in targets.iter().enumerate() {
            r.apply_put(RefEntry {
                id: RefId::new_v7(1_000 + i as u64, [i as u8; 10]),
                kind: RefKind::Branch,
                target: ObjectKey::example(*t),
                created_at: 1,
                parent: None,
                props: Default::default(),
            });
        }
        r
    }

    fn record(targets: &[u32]) -> HeadRecord {
        HeadRecord {
            owner: RefId([5; 16]),
            commit: Some(ObjectKey::example(1)),
            root: ObjectKey::example(2),
            checkpoint: registry_with(targets).encode_checkpoint(),
        }
    }

    #[test]
    fn a_head_record_round_trips() {
        for targets in [&[][..], &[1], &[3, 4, 5]] {
            let r = record(targets);
            assert_eq!(HeadRecord::decode(&r.encode()).unwrap(), r);
        }
        let none = HeadRecord { commit: None, ..record(&[]) };
        assert_eq!(HeadRecord::decode(&none.encode()).unwrap(), none);
        assert_eq!(none.head(), None);
        assert_eq!(record(&[]).head(), Some(Head { owner: RefId([5; 16]), commit: ObjectKey::example(1), root: ObjectKey::example(2) }));
    }

    #[test]
    fn a_bad_head_record_is_corrupt() {
        let good = record(&[3]).encode();
        for n in 0..HEAD_FIXED {
            assert!(matches!(HeadRecord::decode(&good[..n]), Err(Error::Corrupt(_))), "short {n}");
        }
        assert!(HeadRecord::decode(&good[..good.len() - 1]).is_err(), "length mismatch");
        let mut long = good.clone();
        long.push(0);
        assert!(HeadRecord::decode(&long).is_err(), "trailing byte");
        let mut version = good.clone();
        version[0] = 9;
        assert!(HeadRecord::decode(&version).is_err());
        let mut flag = good.clone();
        flag[17] = 2;
        assert!(HeadRecord::decode(&flag).is_err());
        // A length that is far over the bytes does not allocate.
        let mut huge = good;
        huge[18 + 2 * KEY_BYTES..22 + 2 * KEY_BYTES].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(HeadRecord::decode(&huge).is_err());
    }

    #[test]
    fn the_links_are_the_commit_the_root_and_each_ref_target_once() {
        // Two refs name the same commit, and one names the head commit.
        let links = head_refs(&record(&[7, 7, 8, 1]).encode()).unwrap();
        let commit = |n| (ObjectId(ObjectKey::example(n).0), K_COMMIT);
        assert_eq!(links, vec![commit(1), (ObjectId(ObjectKey::example(2).0), K_ROOT), commit(7), commit(8)]);
        // A record with no head commit has no link to one.
        let none = HeadRecord { commit: None, ..record(&[]) };
        assert_eq!(head_refs(&none.encode()).unwrap(), vec![(ObjectId(ObjectKey::example(2).0), K_ROOT)]);
    }

    #[test]
    fn the_links_of_any_bytes_are_ok_or_corrupt() {
        let good = record(&[3, 4]).encode();
        for at in 0..good.len() {
            for v in [0u8, 1, 0xff] {
                let mut b = good.clone();
                b[at] = v;
                match head_refs(&b) {
                    Ok(_) | Err(Error::Corrupt(_)) => {}
                    Err(e) => panic!("byte {at} = {v}: {e}"),
                }
            }
        }
        // A checkpoint that does not decode is corrupt, not a panic.
        let bad = HeadRecord { checkpoint: vec![1, 2, 3], ..record(&[]) };
        assert!(matches!(head_refs(&bad.encode()), Err(Error::Corrupt(_))));
    }
}
