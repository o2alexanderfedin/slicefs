//! Metadata trait definitions and types for SliceFS.
//!
//! Defines MetadataStore trait, InodeMeta struct, InodeId type alias,
//! DirEntry, and MetaError. These are the foundational data types used
//! throughout the metadata engine (Phase 2+).

use crate::key::ObjectKey;
use std::time::Duration;
use thiserror::Error;

/// Inode number type. Inode 1 is the FUSE root directory.
pub type InodeId = u64;

/// Typed error enum for metadata operations.
///
/// The enum is `#[non_exhaustive]`: a later release can add a variant. A
/// `match` outside this crate needs a wildcard arm.
#[derive(Error, Debug)]
#[non_exhaustive]
pub enum MetaError {
    /// No inode found with the given number.
    #[error("inode not found: {0}")]
    NotFound(InodeId),

    /// An inode with the given number already exists.
    #[error("inode already exists: {0}")]
    AlreadyExists(InodeId),

    /// The specified inode is not a directory.
    #[error("not a directory: {0}")]
    NotADirectory(InodeId),

    /// The specified inode is a directory (where a non-directory was expected).
    #[error("is a directory: {0}")]
    IsADirectory(InodeId),

    /// The directory is not empty (e.g., on rmdir).
    #[error("directory not empty: {0}")]
    NotEmpty(InodeId),

    /// A directory entry name is invalid (e.g., contains NUL).
    #[error("invalid name: {0}")]
    InvalidName(String),

    /// A directory entry name is longer than NAME_MAX (255 bytes).
    #[error("name too long: {0} bytes")]
    NameTooLong(usize),

    /// On-disk data is corrupted or cannot be deserialized.
    #[error("corrupted data: {0}")]
    Corrupted(String),

    /// An underlying I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// The store is busy: a store wait ended before the store was free
    /// (owner answer Q1 of Phase 71, issue #422). A busy store is a
    /// temporary state, not an I/O fault and not damage. Nothing was lost,
    /// and the same call can be tried again later.
    ///
    /// `stall` is the stall limit when the store made no progress for it
    /// (no pack upload ended). It is `None` when the wait ended for another
    /// reason (the hand-back of a caller with a park): the store can have
    /// made progress during that wait. `source` is the store error, if it is
    /// known.
    ///
    /// Build it with [`MetaError::busy`] or [`MetaError::busy_unknown`]. The
    /// variant is `#[non_exhaustive]`: match it as `MetaError::Busy { .. }`.
    #[error("{}", busy_text(*stall))]
    #[non_exhaustive]
    Busy {
        /// The stall limit, when the store made no progress for it.
        stall: Option<Duration>,
        /// The store error, if it is known.
        #[source]
        source: Option<std::io::Error>,
    },
}

impl MetaError {
    /// The busy error ([`MetaError::Busy`]) with the stall limit `stall`
    /// (`None`: the wait did not end at a stall) and the store error
    /// `source`.
    pub fn busy(stall: Option<Duration>, source: Option<std::io::Error>) -> Self {
        MetaError::Busy { stall, source }
    }

    /// The busy error when only the busy mark of the thread tells it: no
    /// stall limit and no store error are known.
    pub fn busy_unknown() -> Self {
        Self::busy(None, None)
    }
}

/// The text of [`MetaError::Busy`].
fn busy_text(stall: Option<Duration>) -> String {
    match stall {
        Some(limit) => format!(
            "the store is busy: it made no progress for {} (no pack upload ended); try the call again",
            limit_text(limit)
        ),
        None => "the store is busy; try the call again".to_string(),
    }
}

/// A limit as whole seconds ("60 s"), else as milliseconds ("150 ms").
fn limit_text(limit: Duration) -> String {
    if limit.subsec_nanos() == 0 {
        format!("{} s", limit.as_secs())
    } else {
        format!("{} ms", limit.as_millis())
    }
}

/// A single directory entry returned by `list_directory`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// Entry name (not a path — just the filename component).
    pub name: String,
    /// Inode number for this entry.
    pub ino: InodeId,
}

/// Inode metadata. Represents the POSIX inode fields stored per file or directory.
///
/// This struct is intentionally kept as plain data — no I/O, no storage logic.
/// Serialization lives in `crates/metadata/src/inode.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InodeMeta {
    /// Inode number.
    pub ino: u64,
    /// File mode (type bits + permission bits, as in `stat(2)`).
    pub mode: u32,
    /// Owner user ID.
    pub uid: u32,
    /// Owner group ID.
    pub gid: u32,
    /// Hard link count.
    pub nlinks: u32,
    /// File size in bytes.
    pub size: u64,
    /// Last modification time — seconds since Unix epoch.
    pub mtime_sec: i64,
    /// Last modification time — nanosecond fraction.
    pub mtime_nsec: u32,
    /// Last metadata change time — seconds since Unix epoch.
    pub ctime_sec: i64,
    /// Last metadata change time — nanosecond fraction.
    pub ctime_nsec: u32,
    /// Device number for character and block device nodes (`st_rdev`); 0 otherwise.
    pub rdev: u32,
    /// Last access time — seconds since Unix epoch (set by utimensat; reads do not update it).
    pub atime_sec: i64,
    /// Last access time — nanosecond fraction.
    pub atime_nsec: u32,
}

impl InodeMeta {
    /// Create a new directory inode with sensible defaults.
    ///
    /// Sets `nlinks = 2` (the `.` and `..` hard-link convention for directories),
    /// `size = 0`, and all timestamps to 0.
    pub fn new_directory(ino: InodeId, uid: u32, gid: u32, mode: u32) -> Self {
        Self {
            ino,
            mode,
            uid,
            gid,
            nlinks: 2,
            size: 0,
            mtime_sec: 0,
            mtime_nsec: 0,
            ctime_sec: 0,
            ctime_nsec: 0,
            rdev: 0, atime_sec: 0, atime_nsec: 0,
        }
    }

    /// Create a new regular file inode with sensible defaults.
    ///
    /// Sets `nlinks = 1`, `size = 0`, and all timestamps to 0.
    pub fn new_file(ino: InodeId, uid: u32, gid: u32, mode: u32) -> Self {
        Self {
            ino,
            mode,
            uid,
            gid,
            nlinks: 1,
            size: 0,
            mtime_sec: 0,
            mtime_nsec: 0,
            ctime_sec: 0,
            ctime_nsec: 0,
            rdev: 0, atime_sec: 0, atime_nsec: 0,
        }
    }
}

/// Core metadata operations for the SliceFS inode store.
///
/// All methods take `&self` (not `&mut self`) so implementations can use
/// interior mutability (`Mutex`, `RwLock`) and be shared behind `Arc<dyn MetadataStore>`.
///
/// The store keeps its nodes in the chunk store. `commit()` flushes in-memory state
/// and returns the root ObjectKey that uniquely identifies the filesystem snapshot.
pub trait MetadataStore: Send + Sync {
    /// Assign a new inode number and store `meta`. Returns the assigned `InodeId`.
    fn create_inode(&self, meta: &InodeMeta) -> Result<InodeId, MetaError>;

    /// Store `meta` as inode `ino` (the replay of a logged create). Returns
    /// `AlreadyExists` if `ino` is taken. New numbers are above `ino` afterwards.
    fn create_inode_at(&self, ino: InodeId, meta: &InodeMeta) -> Result<InodeId, MetaError>;

    /// Retrieve the metadata for an existing inode.
    fn get_inode(&self, ino: InodeId) -> Result<InodeMeta, MetaError>;

    /// Update the metadata of an existing inode (must have the same `ino`).
    fn update_inode(&self, meta: &InodeMeta) -> Result<(), MetaError>;

    /// Delete an inode record. Idempotent: deleting a non-existent inode is an error.
    fn delete_inode(&self, ino: InodeId) -> Result<(), MetaError>;

    /// Create a directory inode under `parent_ino` with the given `name`.
    ///
    /// Stores `meta` as the new directory's inode, adds `.` (pointing to itself)
    /// and `..` (pointing to `parent_ino`) entries.
    fn create_directory(
        &self,
        parent_ino: InodeId,
        name: &str,
        meta: &InodeMeta,
    ) -> Result<InodeId, MetaError>;

    /// `create_directory` with inode number `ino` (the replay of a logged
    /// create). `AlreadyExists` if `ino` is taken; on any error nothing is
    /// added. New numbers are above `ino` afterwards.
    fn create_directory_at(
        &self,
        parent_ino: InodeId,
        name: &str,
        ino: InodeId,
        meta: &InodeMeta,
    ) -> Result<InodeId, MetaError>;

    /// Return all entries in the directory identified by `ino`.
    fn list_directory(&self, ino: InodeId) -> Result<Vec<DirEntry>, MetaError>;

    /// Look up a directory entry by name in directory `parent_ino`.
    fn lookup(&self, parent_ino: InodeId, name: &str) -> Result<InodeId, MetaError>;

    /// Add a hard link entry `name -> ino` in directory `parent_ino`.
    fn link(&self, parent_ino: InodeId, name: &str, ino: InodeId) -> Result<(), MetaError>;

    /// Remove the directory entry named `name` from directory `parent_ino`.
    fn unlink(&self, parent_ino: InodeId, name: &str) -> Result<(), MetaError>;

    /// Store the ordered list of block keys (manifest) for file inode `ino`.
    fn set_manifest(&self, ino: InodeId, blocks: &[ObjectKey]) -> Result<(), MetaError>;

    /// Retrieve the manifest (ordered block keys) for file inode `ino`.
    fn get_manifest(&self, ino: InodeId) -> Result<Vec<ObjectKey>, MetaError>;

    /// Set an extended attribute `name` to `value` on inode `ino`.
    fn set_xattr(&self, ino: InodeId, name: &str, value: &[u8]) -> Result<(), MetaError>;

    /// Get the value of extended attribute `name` on inode `ino`.
    fn get_xattr(&self, ino: InodeId, name: &str) -> Result<Vec<u8>, MetaError>;

    /// List the names of all extended attributes on inode `ino`.
    fn list_xattrs(&self, ino: InodeId) -> Result<Vec<String>, MetaError>;

    /// Remove extended attribute `name` from inode `ino`.
    fn remove_xattr(&self, ino: InodeId, name: &str) -> Result<(), MetaError>;

    /// Return the root inode number (always 1 for FUSE root).
    fn root_ino(&self) -> InodeId;

    /// Persist the current in-memory state to the Dictionary and return the root digest.
    ///
    /// Callers use the returned `ObjectKey` as the filesystem snapshot identifier.
    fn commit(&self) -> Result<ObjectKey, MetaError>;
}

#[cfg(test)]
mod busy_tests {
    use super::*;
    use std::error::Error as _;

    /// The text of a stall exit names the limit and says that the store made
    /// no progress; the text of a busy error with no stall limit makes no
    /// claim about progress. Both say that the call can be tried again.
    #[test]
    fn the_busy_text_names_the_stall_limit_only_when_it_is_known() {
        let stall = MetaError::busy(Some(Duration::from_secs(60)), None).to_string();
        assert!(stall.contains("made no progress for 60 s"), "{stall}");
        assert!(stall.contains("try the call again"), "{stall}");
        let short = MetaError::busy(Some(Duration::from_millis(150)), None).to_string();
        assert!(short.contains("made no progress for 150 ms"), "{short}");
        let unknown = MetaError::busy_unknown().to_string();
        assert_eq!(unknown, "the store is busy; try the call again");
        assert!(matches!(MetaError::busy_unknown(), MetaError::Busy { stall: None, .. }));
    }

    /// The store error is the source of the busy error.
    #[test]
    fn the_busy_error_gives_its_store_error_as_the_source() {
        let e = MetaError::busy(None, Some(std::io::Error::other("held")));
        assert_eq!(e.source().map(|s| s.to_string()).as_deref(), Some("held"));
        assert!(MetaError::busy_unknown().source().is_none());
    }
}
