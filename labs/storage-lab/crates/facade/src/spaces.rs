//! The spaces of a world. No trait has a default body, so no default can
//! read or hold a whole value.
//!
//! Steps: each changing call of a space (put, upload call, delete, cas,
//! append, write, sync, drop and so on) is one step, also when it fails.

use crate::error::Result;
use crate::types::{Lsn, Page, Version};

/// The spaces of a world.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Space {
    Blob,
    Ref,
    Log,
    Local,
    Device,
    Kv,
}

/// The condition of a put. A condition that does not hold changes nothing.
#[derive(Clone, Copy, Debug)]
pub enum PutCond<'a> {
    /// No condition.
    Always,
    /// The name must be free, else AlreadyExists.
    IfAbsent,
    /// The current version must be this one, else CasConflict (also when
    /// the name is free).
    IfMatch(&'a Version),
}

/// The limits of a blob space.
#[derive(Clone, Copy, Debug)]
pub struct BlobLimits {
    /// The largest single put.
    pub max_put_bytes: u64,
    /// The smallest part of an upload. The last part may be smaller.
    pub min_part_bytes: u64,
    /// The most parts of one upload.
    pub max_parts: u32,
    /// The most items of one list page.
    pub list_page: usize,
}

/// The name of an upload that is not complete.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UploadId(pub String);

/// Blobs by name, in the form that S3 has them.
pub trait BlobSpace: Send + Sync {
    /// The limits.
    fn limits(&self) -> BlobLimits;
    /// Writes a whole blob. Readers see all of it or none of it.
    fn put(&self, key: &str, data: &[u8], cond: PutCond<'_>) -> Result<Version>;
    /// The length and the version, or `None`.
    fn head(&self, key: &str) -> Result<Option<(u64, Version)>>;
    /// Reads from `off` and gives the number of bytes, which is less than
    /// the buffer only at the end. A missing blob is NotFound.
    fn get_range(&self, key: &str, off: u64, buf: &mut [u8]) -> Result<usize>;
    /// Removes blobs. A name that does not exist is no error.
    fn delete(&self, keys: &[&str]) -> Result<()>;
    /// Lists names and lengths in the order of the names. A token stays
    /// valid when the name that it stands for is removed.
    fn list(&self, prefix: &str, after: Option<&[u8]>, limit: usize)
    -> Result<Page<(String, u64)>>;
    /// Starts an upload. Nothing is visible before `upload_complete`.
    fn upload_begin(&self, key: &str) -> Result<UploadId>;
    /// Writes one part. Numbers start at 1.
    fn upload_part(&self, u: &UploadId, number: u32, data: &[u8]) -> Result<Version>;
    /// Writes one part as a copy of a range of a blob, with no host traffic.
    fn upload_copy_part(
        &self,
        u: &UploadId,
        number: u32,
        src: &str,
        off: u64,
        len: u64,
    ) -> Result<Version>;
    /// Makes the parts, in this order, one visible blob.
    fn upload_complete(
        &self,
        u: &UploadId,
        parts: &[(u32, Version)],
        cond: PutCond<'_>,
    ) -> Result<Version>;
    /// Drops an upload and its parts.
    fn upload_abort(&self, u: &UploadId) -> Result<()>;
    /// Lists the uploads that are not complete.
    fn uploads(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<(String, UploadId)>>;
    /// After Ok, every earlier change of the space survives a crash. Only the
    /// changes that an earlier failed sync did not save stay lost, also when a
    /// later sync works. Such a change is saved when it is written again.
    fn sync(&self) -> Result<()>;
}

/// Small values with compare and swap.
pub trait RefSpace: Send + Sync {
    /// The value and its version, or `None`.
    fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>>;
    /// Writes `new` when the current version is `expected` (`None`: the key
    /// is free). Else it gives CasConflict and changes nothing. A version is
    /// never used again for a different write.
    fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version>;
    /// After Ok, every earlier change of the space survives a crash. A change
    /// that a failed sync did not save stays lost, as for [`BlobSpace::sync`].
    fn sync(&self) -> Result<()>;
}

/// An append log.
pub trait LogSpace: Send + Sync {
    /// Adds a record at the end and gives its position.
    fn append(&self, rec: &[u8]) -> Result<Lsn>;
    /// After Ok, every earlier record survives a crash. A record that a failed
    /// sync did not save stays lost, also when a later sync works. It must be
    /// appended again.
    fn sync(&self) -> Result<()>;
    /// Gives the records from position `from` on, in order, until `f` gives
    /// false. `f` may call the space.
    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()>;
    /// Drops every record below `l`. No later append gives a position below
    /// `l`, also when the log ended before `l`. The change is durable at
    /// once. The position of a record that a crash lost can be given again
    /// when it is not below such an `l`.
    fn drop_before(&self, l: Lsn) -> Result<()>;
}

/// Files of one directory.
pub trait LocalSpace: Send + Sync {
    /// Makes an empty file. A taken name is AlreadyExists.
    fn create(&self, name: &str) -> Result<()>;
    /// Writes at an offset. The file grows when needed.
    fn write_at(&self, name: &str, off: u64, data: &[u8]) -> Result<()>;
    /// Reads from `off` and gives the number of bytes, which is less than
    /// the buffer only at the end.
    fn read_at(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<usize>;
    /// The length in bytes.
    fn len(&self, name: &str) -> Result<u64>;
    /// Cuts or grows the file.
    fn set_len(&self, name: &str, len: u64) -> Result<()>;
    /// After Ok, the bytes of the file survive a crash. The name of a new
    /// file needs `sync_dir`. Bytes that a failed sync did not save stay lost,
    /// as for [`BlobSpace::sync`].
    fn sync(&self, name: &str) -> Result<()>;
    /// Renames and replaces. Durable after `sync_dir`.
    fn rename(&self, from: &str, to: &str) -> Result<()>;
    /// Removes a file. Durable at once.
    fn remove(&self, name: &str) -> Result<()>;
    /// Frees a range. It reads as zeros and the length stays.
    fn punch(&self, name: &str, off: u64, len: u64) -> Result<()>;
    /// Lists names.
    fn list(&self, prefix: &str, after: Option<&[u8]>, limit: usize) -> Result<Page<String>>;
    /// After Ok, the names of new files and the renames survive a crash. A
    /// name that a failed sync did not save stays lost, as for
    /// [`BlobSpace::sync`].
    fn sync_dir(&self) -> Result<()>;
}
