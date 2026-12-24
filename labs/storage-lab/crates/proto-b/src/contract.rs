//! The contract of design B: immutable blobs, a ref store with compare and
//! swap, and a log store. Scratch space is apart, because it is always local.
//!
//! - Data calls take batches (R1). A call is a whole request and a whole
//!   answer. An upload is a value that the caller keeps, not an open handle
//!   (R2). No call takes a path, a mapping or a host lock (R3).
//! - Changing calls carry an [`Epoch`] (R4). `backend.rs` says which call
//!   checks what.
//! - A change can be seen when its call returns. It is durable after
//!   `barrier` (R5).
//! - A blob has a number, not a name (R8). Limits come from `info` (R10).

use lab_facade::{Epoch, Lsn, ObjId, Page, Result, Verdict, Version};

/// Receives a batch position and the bytes, if found.
pub type ReadSink<'a> = dyn FnMut(usize, Option<&[u8]>) -> Result<()> + 'a;
use std::sync::Arc;

/// The kind of a pack blob.
pub const PACK: u8 = 1;

/// The key of a blob, 9 bytes. With a part number it has 13 bytes, so it fits
/// a key of 16 bytes. The epoch is the one of the writer that made the blob,
/// so two writers never make the same key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct BlobId {
    /// What the blob is.
    pub kind: u8,
    /// The epoch of the writer.
    pub epoch: u32,
    /// The number of the blob in that epoch.
    pub seq: u32,
}

/// A range of a blob.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    /// The blob.
    pub id: BlobId,
    /// The first byte.
    pub off: u64,
    /// The number of bytes.
    pub len: usize,
}

/// An upload that is not complete.
#[derive(Clone, Debug)]
pub struct Upload {
    /// The blob that it will be.
    pub id: BlobId,
    /// The token of the store.
    pub token: String,
}

/// The limits of a blob store.
#[derive(Clone, Copy, Debug)]
pub struct BlobInfo {
    /// The largest `put`.
    pub max_put_bytes: u64,
    /// The smallest part that is not the last one.
    pub min_part_bytes: u64,
    /// The most parts of an upload.
    pub max_parts: u32,
    /// A change is durable when its call returns.
    pub durable_on_return: bool,
}

/// Immutable blobs.
pub trait BlobStore: Send + Sync {
    /// The limits.
    fn info(&self) -> BlobInfo;
    /// Writes a whole blob. A taken key gives AlreadyExists.
    fn put(&self, ep: Epoch, id: BlobId, data: &[u8]) -> Result<()>;
    /// Starts an upload. Nothing can be seen before `complete`.
    fn begin(&self, ep: Epoch, id: BlobId) -> Result<Upload>;
    /// Writes one part. Numbers start at 1.
    fn part(&self, ep: Epoch, u: &Upload, number: u32, data: &[u8]) -> Result<Version>;
    /// Makes the parts one blob, all or nothing. A taken key gives
    /// AlreadyExists.
    fn complete(&self, ep: Epoch, u: &Upload, parts: &[(u32, Version)]) -> Result<()>;
    /// Drops an upload.
    fn abort(&self, ep: Epoch, u: &Upload) -> Result<()>;
    /// Drops every upload of an earlier epoch, and those of this epoch whose
    /// number is not in use.
    fn abort_older(&self, ep: Epoch, in_use: &dyn Fn(u32) -> bool) -> Result<()>;
    /// Reads ranges. `sink` gets each index once: the bytes (fewer at the end
    /// of the blob), or `None` when the blob does not exist.
    fn read_ranges(
        &self,
        reqs: &[Range],
        sink: &mut ReadSink<'_>,
    ) -> Result<()>;
    /// The length of each blob, or `None`.
    fn lens(&self, ids: &[BlobId], out: &mut Vec<Option<u64>>) -> Result<()>;
    /// Removes blobs. A key that does not exist is no error.
    fn delete_many(&self, ep: Epoch, ids: &[BlobId]) -> Result<()>;
    /// Lists packs and their lengths, in any order. A list beside writes can
    /// miss or repeat some.
    fn list(&self, after: Option<&[u8]>) -> Result<Page<(BlobId, u64)>>;
    /// After Ok every earlier change survives a crash.
    fn barrier(&self, ep: Epoch) -> Result<()>;
}

/// One small value with compare and swap: the head of the store.
pub trait RefStore: Send + Sync {
    /// The value and its version.
    fn get(&self) -> Result<Option<(Vec<u8>, Version)>>;
    /// Writes when the version is `expected`, else CasConflict.
    fn cas(&self, ep: Epoch, expected: Option<&Version>, new: &[u8]) -> Result<Version>;
    /// After Ok every earlier change survives a crash.
    fn barrier(&self, ep: Epoch) -> Result<()>;
    /// Notes for all sessions that a barrier of the blobs or of the ref
    /// failed. The note need not survive a crash.
    fn note_loss(&self, ep: Epoch) -> Result<()>;
    /// Changes with each note. `None` where no barrier can fail.
    fn losses(&self) -> Result<Option<Version>>;
}

/// The write log. It is a journal of the host (D2).
pub trait LogStore: Send + Sync {
    /// Adds a record. The store picks the position (R6).
    fn append(&self, ep: Epoch, rec: &[u8]) -> Result<Lsn>;
    /// After Ok every earlier record survives a crash.
    fn barrier(&self, ep: Epoch) -> Result<()>;
    /// Gives the records from `from` on, until `f` gives false.
    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()>;
    /// Drops the records below `l`, durable at once. No later record gets a
    /// position below `l`.
    fn drop_before(&self, ep: Epoch, l: Lsn) -> Result<()>;
}

/// Scratch files: derived data that a crash may lose. Always local (D8).
pub trait Scratch: Send + Sync {
    /// Makes a new empty file.
    fn create(&self) -> Result<u64>;
    /// Writes at an offset.
    fn write(&self, file: u64, off: u64, data: &[u8]) -> Result<()>;
    /// Fills `buf`, or gives Corrupt when the file is shorter. A file that is
    /// gone gives Io.
    fn read(&self, file: u64, off: u64, buf: &mut [u8]) -> Result<()>;
    /// Removes a file. A file that stays only costs space.
    fn remove(&self, file: u64);
    /// The epoch of a Writer is known. It comes before the first file. Removes
    /// the files of writers of earlier epochs, and only those.
    fn start(&self, ep: Epoch) -> Result<()>;
}

/// Work that a device can do. `None` means that the device gave no result, so
/// the host does the work (R9). The host checks what a device says (D6).
pub trait Offload: Send + Sync {
    /// The device can check hashes.
    fn can_verify(&self) -> bool;
    /// Checks objects (id and bytes) and gives what the device said.
    fn verify(&self, items: &[(ObjId, &[u8])]) -> Option<Vec<Verdict>>;
}

/// All parts of a backend.
pub struct Stores {
    /// Blobs.
    pub blobs: Box<dyn BlobStore>,
    /// The head.
    pub refs: Box<dyn RefStore>,
    /// The write log.
    pub log: Box<dyn LogStore>,
    /// Scratch files.
    pub scratch: Arc<dyn Scratch>,
    /// The device.
    pub offload: Box<dyn Offload>,
    /// Adds to a counter.
    pub count: Box<dyn Fn(&'static str, u64) + Send + Sync>,
}
