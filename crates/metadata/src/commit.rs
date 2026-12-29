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
//! | view kind    | 1, version 2 only ([`VIEW_TAR_V1`])               |
//! | view root    | 33, version 2 only                                |
//!
//! Version 1 is a commit with no view; version 2 is a commit with a view (D-2
//! of Phase 49): the fields of version 1, then the view. A commit with no
//! view is always written as version 1, so its bytes did not change when
//! views came.
//!
//! The prefix separates commit bytes from every other object kind: a node
//! of another kind never decodes as a commit.

use slicefs_traits::key::{ObjectKey, KEY_BYTES};
use thiserror::Error;

use crate::store_io::{NodeRead, NodeWrite};

/// The first bytes of every commit object: the domain tag and a zero byte.
pub const COMMIT_PREFIX: &[u8; 18] = b"slicefs-commit-v1\0";

/// The layout version that follows the prefix: a commit with no view.
pub const COMMIT_VERSION: u8 = 1;

/// The layout version of a commit with a view (D-2 of Phase 49): the fields
/// of version 1, then the view kind and the view root.
pub const COMMIT_VERSION_VIEW: u8 = 2;

/// The view kind of a tar view: an SFM1 manifest whose bytes are a tar
/// archive of the tree (D-1 of Phase 49).
pub const VIEW_TAR_V1: u8 = 1;

/// Largest message, in bytes.
pub const MAX_MESSAGE: usize = 64 * 1024;

/// Bytes of an encoding with no parent and no message.
const FIXED: usize = COMMIT_PREFIX.len() + 1 + KEY_BYTES + 1 + 8 + 16 + 4;

/// Bytes of the view fields of version 2: the kind and the root.
const VIEW_BYTES: usize = 1 + KEY_BYTES;

/// Bytes of the largest commit: 255 parents, a message of [`MAX_MESSAGE`] and
/// a view. `read_commit` refuses a larger object before it reads it.
pub const MAX_COMMIT_BYTES: usize = FIXED + u8::MAX as usize * KEY_BYTES + MAX_MESSAGE + VIEW_BYTES;

/// A view of the tree of a commit: one more content of the commit, stored as
/// an SFM1 manifest (`chunk_store::file`). The root is a strong link: the
/// collector, the closure walk, scrub and rehash follow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    /// What the bytes of the view are ([`VIEW_TAR_V1`]).
    pub kind: u8,
    /// The root node of the SFM1 manifest of the view.
    pub root: ObjectKey,
}

/// A commit. `tree` and the root of `view` are strong links (GC keeps them);
/// `parents` are weak links (GC never follows them, CMT-03).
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
    /// An optional view of the tree (a tar view). A commit with no view is
    /// written as version 1, with the same bytes as before views.
    pub view: Option<View>,
}

/// Errors of reading a commit object.
#[derive(Debug, Error)]
pub enum CommitError {
    /// An object of the commit value is not in the store: its top node, or
    /// the chunk that the node names. A GC frees the objects of a dead value
    /// one by one (a dead record that holds no whole block of a punched gap
    /// stays), so a parent that no ref holds can lose its chunk and keep its
    /// top node. For such a parent this is "pruned" (CMT-03), not damage.
    #[error("commit object {key:?} is missing: {reason}")]
    Missing { key: ObjectKey, reason: String },
    /// The objects are in the store, but they do not read: damaged data, a
    /// hash that this SliceFS does not know, or an I/O error.
    #[error("commit object {key:?} does not read: {reason}")]
    Unreadable { key: ObjectKey, reason: String },
    /// The bytes are not a commit.
    #[error("not a commit object: {0}")]
    Bad(String),
}

impl CommitError {
    /// The error of a chunk store read of the commit `key`: `Missing` when
    /// an object is not in the store, else `Unreadable`.
    fn of_store(key: &ObjectKey, e: chunk_store::Error) -> Self {
        match e {
            e @ chunk_store::Error::Missing(_) => CommitError::Missing { key: *key, reason: e.to_string() },
            e => CommitError::Unreadable { key: *key, reason: e.to_string() },
        }
    }
}

impl Commit {
    /// The canonical bytes of this commit. An empty message is written as
    /// none. Panics if there are over 255 parents or the message is over
    /// [`MAX_MESSAGE`] (a caller bug: no commit path makes either).
    pub fn encode(&self) -> Vec<u8> {
        assert!(self.parents.len() <= u8::MAX as usize, "a commit has at most 255 parents");
        let msg = self.message.as_deref().unwrap_or("").as_bytes();
        assert!(msg.len() <= MAX_MESSAGE, "a commit message is at most MAX_MESSAGE bytes");
        let mut out = Vec::with_capacity(FIXED + self.parents.len() * KEY_BYTES + msg.len() + VIEW_BYTES);
        out.extend_from_slice(COMMIT_PREFIX);
        out.push(if self.view.is_some() { COMMIT_VERSION_VIEW } else { COMMIT_VERSION });
        out.extend_from_slice(&self.tree.0);
        out.push(self.parents.len() as u8);
        for p in &self.parents {
            out.extend_from_slice(&p.0);
        }
        out.extend_from_slice(&self.time.to_le_bytes());
        out.extend_from_slice(&self.node);
        out.extend_from_slice(&(msg.len() as u32).to_le_bytes());
        out.extend_from_slice(msg);
        if let Some(v) = &self.view {
            out.push(v.kind);
            out.extend_from_slice(&v.root.0);
        }
        out
    }

    /// Parse the canonical bytes. Total: every length is checked against
    /// the rest of the input before a read, so it never panics and never
    /// allocates more than the input is long. A wrong prefix or version,
    /// a message over [`MAX_MESSAGE`], bad UTF-8, a view kind that is not
    /// known and trailing bytes are errors.
    pub fn decode(bytes: &[u8]) -> Result<Commit, CommitError> {
        let c = Self::decode_borrowed(bytes)?;
        Ok(Commit {
            tree: c.tree,
            parents: c.parents.chunks_exact(KEY_BYTES).map(|p| ObjectKey::read(p, 0)).collect(),
            time: c.time,
            node: c.node,
            message: c.message.map(str::to_owned),
            view: c.view,
        })
    }

    /// The same full validation for a caller that only needs the strong
    /// references. Parent history and the message stay in the input buffer.
    pub(crate) fn decode_borrowed(bytes: &[u8]) -> Result<BorrowedCommit<'_>, CommitError> {
        let mut r = Cursor { bytes, at: 0 };
        if r.take(COMMIT_PREFIX.len())? != COMMIT_PREFIX {
            return Err(CommitError::Bad("wrong prefix".into()));
        }
        let version = r.take(1)?[0];
        if version != COMMIT_VERSION && version != COMMIT_VERSION_VIEW {
            return Err(CommitError::Bad(format!("version {version}")));
        }
        let tree = ObjectKey::read(r.take(KEY_BYTES)?, 0);
        let count = r.take(1)?[0] as usize;
        let parents = r.take(count * KEY_BYTES)?;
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
            Some(m)
        };
        let view = if version == COMMIT_VERSION_VIEW {
            // A kind that this release does not know is no reason to drop
            // the link: the commit does not decode, and a collector stops.
            let kind = r.take(1)?[0];
            if kind != VIEW_TAR_V1 {
                return Err(CommitError::Bad(format!("view kind {kind}")));
            }
            Some(View { kind, root: ObjectKey::read(r.take(KEY_BYTES)?, 0) })
        } else {
            None
        };
        if r.left() != 0 {
            return Err(CommitError::Bad("trailing bytes".into()));
        }
        Ok(BorrowedCommit { tree, parents, time, node, message, view })
    }
}

pub(crate) struct BorrowedCommit<'a> {
    pub(crate) tree: ObjectKey,
    parents: &'a [u8],
    time: u64,
    node: [u8; 16],
    message: Option<&'a str>,
    pub(crate) view: Option<View>,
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

/// Store `c` as one object of kind `K_COMMIT` and give its key. The engine
/// links the tree of the commit (a root record that is in the store) and not
/// its parents.
pub fn write_commit(w: &mut impl NodeWrite, c: &Commit) -> ObjectKey {
    w.put_kind(crate::kinds::K_COMMIT, &c.encode())
}

/// Read and decode the commit object `key` (one engine object). An object
/// over [`MAX_COMMIT_BYTES`] is not a commit. An object that is not in the
/// store is [`CommitError::Missing`]; any other store error is
/// [`CommitError::Unreadable`]. The object is read whole: it is at most
/// `Tuning::max_object` bytes.
pub fn read_commit(r: &mut impl NodeRead, key: &ObjectKey) -> Result<Commit, CommitError> {
    let bytes = r.get_object(key).map_err(|e| CommitError::of_store(key, e))?;
    if bytes.len() > MAX_COMMIT_BYTES {
        return Err(CommitError::Bad(format!("an object of {} bytes, over the commit limit of {MAX_COMMIT_BYTES}", bytes.len())));
    }
    Commit::decode(&bytes)
}

/// The head of a branch: the commit object that is the root of its last
/// engine commit, and the root record of the tree of that commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub commit: ObjectKey,
    pub root: ObjectKey,
}

/// Reads the head of a branch from its engine commit `engine`, whose root is a
/// commit object (kind `K_COMMIT`) of the front `cs`. A root of another kind
/// (the head record of an older release, kind 11) is `Corrupt`.
pub fn read_head(cs: &chunk_store::ChunkStore, engine: &storage_engine::Commit) -> storage_engine::Result<Head> {
    if engine.kind != crate::kinds::K_COMMIT {
        return Err(storage_engine::Error::Corrupt(format!(
            "the head of the branch has the kind {}, not {}",
            engine.kind,
            crate::kinds::K_COMMIT
        )));
    }
    let commit = ObjectKey(engine.root.0);
    let bytes = crate::store_io::get_object(cs, &commit)
        .map_err(|e| storage_engine::Error::Corrupt(format!("the head commit of the branch cannot be read: {e}")))?;
    let c = Commit::decode(&bytes).map_err(|e| storage_engine::Error::Corrupt(format!("the head commit of the branch does not decode: {e}")))?;
    Ok(Head { commit, root: c.tree })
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
            view: None,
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
        b[COMMIT_PREFIX.len()] = COMMIT_VERSION_VIEW + 1;
        assert!(matches!(Commit::decode(&b), Err(CommitError::Bad(m)) if m.contains("version")), "version");
        let mut b = good.clone();
        b.push(0);
        assert!(Commit::decode(&b).is_err(), "trailing");
        let mut b = good;
        let n = b.len();
        b[n - 1] = 0xFF;
        assert!(Commit::decode(&b).is_err(), "utf-8");
    }

    /// A chunk store with `values` in it (each a plain object), and a reader over it.
    fn store_with(values: &[&[u8]]) -> (tempfile::TempDir, crate::store_io::NodeReader, Vec<ObjectKey>) {
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let cs = Arc::new(chunk_store::ChunkStore::open(dir.path(), crate::refs::options()).unwrap());
        let keys = values.iter().map(|v| crate::store_io::to_key(cs.put(v).unwrap())).collect();
        (dir, crate::store_io::NodeReader(cs), keys)
    }

    /// The largest commit (with a view) reads back; an object over the
    /// commit size is refused for its size (review WR-05).
    #[test]
    fn read_commit_refuses_an_object_over_the_commit_size() {
        let largest = Commit {
            parents: (0..255).map(ObjectKey::example).collect(),
            message: Some("m".repeat(MAX_MESSAGE)),
            view: Some(View { kind: VIEW_TAR_V1, root: ObjectKey::example(9) }),
            ..sample(0, None)
        };
        let bytes = largest.encode();
        assert_eq!(bytes.len(), MAX_COMMIT_BYTES);
        let mut padded = bytes.clone();
        padded.resize(4 * MAX_COMMIT_BYTES, 0);
        let (_dir, mut io, keys) = store_with(&[&bytes, &padded]);
        assert_eq!(read_commit(&mut io, &keys[0]).unwrap(), largest);
        let e = read_commit(&mut io, &keys[1]).unwrap_err();
        assert!(matches!(&e, CommitError::Bad(m) if m.contains(&padded.len().to_string())), "{e}");
    }

    /// An object that is not in the store is `Missing`. A key with a hash tag
    /// that is not known is `Unreadable`. An object that is there and is not a
    /// commit (the root of a file value) is `Bad`.
    #[test]
    fn read_commit_tells_a_missing_object_from_damage() {
        let (_other, other, _) = store_with(&[]);
        let absent = crate::store_io::to_key(other.chunk_store().put(&sample(2, None).encode()).unwrap());
        let (_dir, mut io, _) = store_with(&[]);
        let value = crate::store_io::put_value(io.chunk_store(), b"not a commit").unwrap();
        let e = read_commit(&mut io, &absent).unwrap_err();
        assert!(matches!(&e, CommitError::Missing { key, .. } if *key == absent), "{e}");
        assert!(e.to_string().contains("is missing"), "{e}");
        let e = read_commit(&mut io, &ObjectKey::example(77)).unwrap_err();
        assert!(matches!(&e, CommitError::Unreadable { .. }), "a hash tag that is not known: {e}");
        assert!(e.to_string().contains("does not read"), "{e}");
        let e = read_commit(&mut io, &value).unwrap_err();
        assert!(matches!(&e, CommitError::Bad(_)), "{e}");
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
        fn random_bytes_after_the_prefix_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512), view in any::<bool>()) {
            let mut v = COMMIT_PREFIX.to_vec();
            v.push(if view { COMMIT_VERSION_VIEW } else { COMMIT_VERSION });
            v.extend_from_slice(&bytes);
            let _ = Commit::decode(&v);
        }
    }
}
