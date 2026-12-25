//! The storage layer: the traits of a shared store and of this host.
//!
//! | Trait | What it holds | Where |
//! |---|---|---|
//! | [`SharedPacks`] | packs, by writer and number | directory, memory or S3 |
//! | [`Values`] | small values with compare and swap | directory, memory or S3 |
//! | [`Journal`] | the write log | always on this host |
//! | [`Scratch`] | files that can be lost | always on this host |
//!
//! All calls block. A pack never changes after it is visible, and its name is
//! never used again.
//!
//! See `docs/design/storage-backends.md`.

#[cfg(feature = "conformance")]
pub mod conformance;
mod disk;
mod error;
mod journal;
mod local;
pub mod mem;
pub mod mem_shared;
mod scratch;
mod shared;
mod shared_dir;

pub use error::{ErrorKind, Result, StoreError};
pub use journal::{try_lock_brief, FileJournal, Gather, JournalClock, JournalWait, SystemJournalClock};
pub use local::{syncs_on_this_thread, FileSync};
pub use scratch::TempScratch;
pub use shared::{
    check_key, check_pack, check_snap, check_value, decode, encode, read_snap, swap_sure, Listed,
    PackKey, PackName, SharedPacks, SnapName, Space, Values, WriterId, MAX_KEY, MAX_SNAP, PACK_KEY,
};
pub use shared_dir::SharedDir;

/// The most bytes of a root value. Such a value is in RAM as a whole.
pub const MAX_ROOT: usize = 16 << 20;

/// The version of a root value. Only equality has a meaning. No two writes
/// have the same version, also when they write the same bytes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Version(pub Vec<u8>);

/// The position of a journal record. Later records have higher numbers.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Lsn(pub u64);

/// The write log of this host.
pub trait Journal: Send + Sync {
    /// Adds a record.
    fn append(&self, rec: &[u8]) -> Result<Lsn>;
    /// After Ok all records before it are durable. After a failure each later
    /// call that changes the journal fails.
    fn sync(&self) -> Result<()>;
    /// Gives the records from a position on, in order, until `f` gives false.
    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()>;
    /// Drops the records below a position. This is durable at once. No later
    /// append gives a position below it.
    fn drop_before(&self, l: Lsn) -> Result<()>;

    /// Opt in to retiring a fully covered log after durable publication.
    /// Other backends retain the normal sync-before-publish protocol.
    fn enable_checkpoints(&self) {}
    fn checkpoint_due(&self) -> bool { false }
    fn checkpoint_covers(&self, _end: Lsn) -> bool { false }

    /// Install a durable floor and owner note if there is no uncovered
    /// suffix. On recovery only advance a floor that is behind the head.
    fn retire_covered(&self, _end: Lsn, _note: &[u8], _recover: bool) -> Result<bool> {
        Ok(false)
    }
}

/// Files of this host that nothing durable needs. No call makes them durable,
/// and they are gone when the process ends.
pub trait Scratch: Send + Sync {
    /// Makes an empty file. A taken name is AlreadyExists.
    fn create(&self, name: &str) -> Result<()>;
    /// Writes at an offset.
    fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()>;
    /// Fills the buffer, or gives Corrupt when the file is too short.
    fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()>;
    /// Removes a file. One that is not there is no error.
    fn remove(&self, name: &str) -> Result<()>;
}
