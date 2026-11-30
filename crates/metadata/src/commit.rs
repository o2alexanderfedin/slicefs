//! The commit object: one immutable, content-addressed record per commit
//! that changed the tree (CMT-01).
//!
//! A commit names its tree root (a strong link: GC keeps the tree alive),
//! its parent commits (weak links: GC never follows them, so a pruned
//! parent is read as "pruned", never as damage, CMT-03), the time it was
//! made (Unix seconds), the node that made it and an optional message.
//!
//! Layout (all integers little endian):
//!
//! | field        | bytes                                             |
//! |--------------|---------------------------------------------------|
//! | prefix       | 18: `slicefs-commit-v1` and a zero byte           |
//! | version      | 1                                                 |
//! | tree         | `KEY_BYTES` (33)                                  |
//! | parent count | 1                                                 |
//! | parents      | 33 each                                           |
//! | time         | 8                                                 |
//! | node         | 16                                                |
//! | message len  | 4 (0: no message)                                 |
//! | message      | UTF-8                                             |
//!
//! The prefix separates commit bytes from every other object kind: a node
//! of another kind never decodes as a commit.

use slicefs_traits::key::{ObjectKey, KEY_BYTES};
use thiserror::Error;

use crate::store_io::{NodeRead, NodeWrite};

/// The first bytes of every commit object: the domain tag and a zero byte.
pub const COMMIT_PREFIX: &[u8; 18] = b"slicefs-commit-v1\0";

/// The layout version that follows the prefix.
pub const COMMIT_VERSION: u8 = 1;

/// Largest message, in bytes.
pub const MAX_MESSAGE: usize = 64 * 1024;

/// Bytes of an encoding with no parent and no message.
const FIXED: usize = COMMIT_PREFIX.len() + 1 + KEY_BYTES + 1 + 8 + 16 + 4;

/// A commit. `tree` is a strong link (GC keeps it); `parents` are weak
/// links (GC never follows them, CMT-03).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// Root record of the tree this commit holds.
    pub tree: ObjectKey,
    /// The commits this one follows (empty for a first commit).
    pub parents: Vec<ObjectKey>,
    /// Unix seconds.
    pub time: u64,
    /// The node that made the commit.
    pub node: [u8; 16],
    /// An optional message; an empty one is the same as none.
    pub message: Option<String>,
}

/// Errors of reading a commit object.
#[derive(Debug, Error)]
pub enum CommitError {
    /// The object is not in the store (or could not be read).
    #[error("commit object {key:?} is missing: {reason}")]
    Missing { key: ObjectKey, reason: String },
    /// The bytes are not a commit.
    #[error("not a commit object: {0}")]
    Bad(String),
}

impl Commit {
    /// The canonical bytes of this commit. An empty message is written as
    /// none. Panics if there are over 255 parents or the message is over
    /// [`MAX_MESSAGE`] (a caller bug: no commit path makes either).
    pub fn encode(&self) -> Vec<u8> {
        assert!(self.parents.len() <= u8::MAX as usize, "a commit has at most 255 parents");
        let msg = self.message.as_deref().unwrap_or("").as_bytes();
        assert!(msg.len() <= MAX_MESSAGE, "a commit message is at most MAX_MESSAGE bytes");
        let mut out = Vec::with_capacity(FIXED + self.parents.len() * KEY_BYTES + msg.len());
        out.extend_from_slice(COMMIT_PREFIX);
        out.push(COMMIT_VERSION);
        out.extend_from_slice(&self.tree.0);
        out.push(self.parents.len() as u8);
        for p in &self.parents {
            out.extend_from_slice(&p.0);
        }
        out.extend_from_slice(&self.time.to_le_bytes());
        out.extend_from_slice(&self.node);
        out.extend_from_slice(&(msg.len() as u32).to_le_bytes());
        out.extend_from_slice(msg);
        out
    }

    /// Parse the canonical bytes. Total: every length is checked against
    /// the rest of the input before a read, so it never panics and never
    /// allocates more than the input is long. A wrong prefix or version,
    /// a message over [`MAX_MESSAGE`], bad UTF-8 and trailing bytes are
    /// errors.
    pub fn decode(bytes: &[u8]) -> Result<Commit, CommitError> {
        let mut r = Cursor { bytes, at: 0 };
        if r.take(COMMIT_PREFIX.len())? != COMMIT_PREFIX {
            return Err(CommitError::Bad("wrong prefix".into()));
        }
        let version = r.take(1)?[0];
        if version != COMMIT_VERSION {
            return Err(CommitError::Bad(format!("version {version}")));
        }
        let tree = ObjectKey::read(r.take(KEY_BYTES)?, 0);
        let count = r.take(1)?[0] as usize;
        let mut parents = Vec::with_capacity(count.min(r.left() / KEY_BYTES));
        for _ in 0..count {
            parents.push(ObjectKey::read(r.take(KEY_BYTES)?, 0));
        }
        let time = u64::from_le_bytes(r.take(8)?.try_into().expect("8 bytes"));
        let node: [u8; 16] = r.take(16)?.try_into().expect("16 bytes");
        let len = u32::from_le_bytes(r.take(4)?.try_into().expect("4 bytes")) as usize;
        if len > MAX_MESSAGE {
            return Err(CommitError::Bad(format!("message of {len} bytes")));
        }
        let message = if len == 0 {
            None
        } else {
            let m = std::str::from_utf8(r.take(len)?).map_err(|_| CommitError::Bad("message is not UTF-8".into()))?;
            Some(m.to_owned())
        };
        if r.left() != 0 {
            return Err(CommitError::Bad("trailing bytes".into()));
        }
        Ok(Commit { tree, parents, time, node, message })
    }
}

/// Reads a slice front to back with checked lengths.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn left(&self) -> usize {
        self.bytes.len() - self.at
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], CommitError> {
        if n > self.left() {
            return Err(CommitError::Bad("cut short".into()));
        }
        let s = &self.bytes[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }
}

/// Store `c` as one node and give its key.
pub fn write_commit(w: &mut impl NodeWrite, c: &Commit) -> ObjectKey {
    w.put_node(&c.encode())
}

/// Read and decode the commit object `key`.
pub fn read_commit(r: &mut impl NodeRead, key: &ObjectKey) -> Result<Commit, CommitError> {
    let bytes = r.get_node(key).map_err(|e| CommitError::Missing { key: *key, reason: e.to_string() })?;
    Commit::decode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn sample(parents: usize, message: Option<&str>) -> Commit {
        Commit {
            tree: ObjectKey::example(1),
            parents: (0..parents as u32).map(|i| ObjectKey::example(10 + i)).collect(),
            time: 1_700_000_000,
            node: [7; 16],
            message: message.map(str::to_owned),
        }
    }

    #[test]
    fn round_trip_with_0_1_and_2_parents_and_a_message() {
        for parents in 0..=2 {
            for message in [None, Some("first"), Some("ünïcode ✓")] {
                let c = sample(parents, message);
                assert_eq!(Commit::decode(&c.encode()).unwrap(), c);
            }
        }
    }

    #[test]
    fn an_empty_message_is_none() {
        let c = sample(1, Some(""));
        assert_eq!(Commit::decode(&c.encode()).unwrap().message, None);
    }

    #[test]
    fn every_truncation_is_an_error() {
        let bytes = sample(2, Some("hello")).encode();
        for n in 0..bytes.len() {
            assert!(Commit::decode(&bytes[..n]).is_err(), "length {n}");
        }
    }

    #[test]
    fn wrong_prefix_version_trailing_and_utf8_are_errors() {
        let good = sample(1, Some("hi")).encode();
        let mut b = good.clone();
        b[0] ^= 1;
        assert!(Commit::decode(&b).is_err(), "prefix");
        let mut b = good.clone();
        b[COMMIT_PREFIX.len()] = COMMIT_VERSION + 1;
        assert!(Commit::decode(&b).is_err(), "version");
        let mut b = good.clone();
        b.push(0);
        assert!(Commit::decode(&b).is_err(), "trailing");
        let mut b = good;
        let n = b.len();
        b[n - 1] = 0xFF;
        assert!(Commit::decode(&b).is_err(), "utf-8");
    }

    #[test]
    fn a_message_over_the_cap_is_an_error() {
        let mut b = sample(0, None).encode();
        let n = b.len();
        b[n - 4..].copy_from_slice(&((MAX_MESSAGE as u32) + 1).to_le_bytes());
        assert!(Commit::decode(&b).is_err());
    }

    proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
            let _ = Commit::decode(&bytes);
        }

        #[test]
        fn random_bytes_after_the_prefix_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
            let mut v = COMMIT_PREFIX.to_vec();
            v.push(COMMIT_VERSION);
            v.extend_from_slice(&bytes);
            let _ = Commit::decode(&v);
        }
    }
}
