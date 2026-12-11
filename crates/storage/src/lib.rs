//! The storage layer: four small traits and two backends.
//!
//! | Trait | What it holds | Where |
//! |---|---|---|
//! | [`Packs`] | packs, by a number | local directory, memory or S3 |
//! | [`Roots`] | small values with compare and swap | local directory, memory or S3 |
//! | [`Journal`] | the write log | always on this host |
//! | [`Scratch`] | files that can be lost | always on this host |
//!
//! All calls block. No call takes or gives a whole pack: a pack is written in
//! parts and read in ranges. A pack never changes after it is visible, and its
//! number is never used again.
//!
//! See `docs/design/storage-backends.md`.

#[cfg(feature = "conformance")]
pub mod conformance;
mod error;
mod journal;
mod local;
pub mod mem;
pub mod mem_shared;
mod retire;
mod scratch;
mod shared;
mod shared_dir;

pub use error::{ErrorKind, Result, StoreError};
pub use journal::{try_lock_brief, FileJournal};
pub use local::{FileSync, LocalPacks, LocalRoots};
pub use retire::RetireList;
pub use scratch::TempScratch;
pub use shared::{
    check_key, check_pack, check_value, decode, encode, swap_sure, Listed, PackName, SharedPacks,
    Space, Values, WriterId, MAX_KEY,
};
pub use shared_dir::SharedDir;

use std::path::Path;
use std::sync::Arc;

/// The most bytes of a root value. Such a value is in RAM as a whole.
pub const MAX_ROOT: usize = 16 << 20;

/// The name of a pack. The number is never used again.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct PackId {
    /// The epoch of the writer in the upper 32 bits, then a count.
    pub num: u64,
    /// The bytes of a pack that one call wrote, or 0 for a pack in parts. A
    /// cut write shows fewer bytes, so it is found with no read.
    pub len: u64,
}

impl PackId {
    /// The epoch of the writer.
    pub fn epoch(self) -> u64 {
        self.num >> 32
    }

    /// The name in a backend. Names sort by number.
    pub fn name(self) -> String {
        format!("{:016x}-{:x}", self.num, self.len)
    }

    /// The pack of a name, or `None` when [`PackId::name`] does not give it.
    pub fn parse(name: &str) -> Option<PackId> {
        let (num, len) = name.split_once('-')?;
        let id = PackId {
            num: u64::from_str_radix(num, 16).ok()?,
            len: u64::from_str_radix(len, 16).ok()?,
        };
        (id.name() == name).then_some(id)
    }
}

/// The version of a root value. Only equality has a meaning. No two writes
/// have the same version, also when they write the same bytes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Version(pub Vec<u8>);

/// The position of a journal record. Later records have higher numbers.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Lsn(pub u64);

/// The limits of a pack backend.
#[derive(Clone, Copy, Debug)]
pub struct PackLimits {
    /// The most bytes of one `write` or one `part`.
    pub max_write: u64,
    /// The least bytes of a part that is not the last one.
    pub min_part: u64,
    /// The most parts of a pack.
    pub max_parts: u32,
    /// A pack is durable when its `write` or `finish` returns.
    pub durable_on_return: bool,
}

/// A pack that is written in parts. Its memory does not depend on the size of
/// the parts.
pub struct PartWriter {
    /// The pack.
    pub id: PackId,
    /// The name of the upload in its backend.
    pub upload: String,
    /// What the backend gave for each part.
    pub tags: Vec<String>,
    /// The bytes of all parts.
    pub bytes: u64,
    /// The bytes of the last part.
    last: u64,
}

impl PartWriter {
    /// For a backend: a pack with no part. `Unsupported` for an id with a length.
    pub fn start(id: PackId, upload: String) -> Result<Self> {
        if id.len != 0 {
            let why = "a pack in parts has the length 0 in its id";
            return Err(StoreError::unsupported("begin", why));
        }
        Ok(PartWriter {
            id,
            upload,
            tags: Vec::new(),
            bytes: 0,
            last: u64::MAX,
        })
    }

    /// For a backend: the number of the next part, when it is in the limits.
    pub fn next(&self, l: &PackLimits, len: usize) -> Result<u32> {
        let number = self.tags.len() as u32 + 1;
        if len == 0 || len as u64 > l.max_write || number > l.max_parts || self.last < l.min_part {
            return Err(StoreError::unsupported("part", "outside the limits"));
        }
        Ok(number)
    }

    /// For a backend: the part is stored.
    pub fn stored(&mut self, tag: String, len: usize) {
        self.tags.push(tag);
        self.bytes += len as u64;
        self.last = len as u64;
    }

    /// For a backend: a pack needs a part.
    pub fn check_finish(&self) -> Result<()> {
        match self.tags.is_empty() {
            true => Err(StoreError::unsupported("finish", "no part")),
            false => Ok(()),
        }
    }
}

/// For a backend: checks a pack of one call.
pub fn check_write(l: &PackLimits, id: PackId, data: &[u8]) -> Result<()> {
    let len = data.len() as u64;
    if len == 0 || len != id.len || len > l.max_write {
        let why = "the length is 0, over the limit or not the one of the id";
        return Err(StoreError::unsupported("write", why));
    }
    Ok(())
}

/// Packs by number.
pub trait Packs: Send + Sync {
    /// The limits.
    fn limits(&self) -> PackLimits;
    /// Writes a pack. Readers see all of it or none of it. AlreadyExists when
    /// another write has the name; then nothing changed.
    fn write(&self, id: PackId, data: &[u8]) -> Result<()>;
    /// Starts a pack in parts. Nothing is visible before `finish`.
    fn begin(&self, id: PackId) -> Result<PartWriter>;
    /// Adds the next part. After an error the same part can be given again.
    /// NotFound when somebody removed the parts: then the pack starts again.
    fn part(&self, w: &mut PartWriter, data: &[u8]) -> Result<()>;
    /// Makes the pack visible as a whole. AlreadyExists as for `write`.
    /// NotFound when the parts are gone.
    fn finish(&self, w: &PartWriter) -> Result<()>;
    /// Drops the parts of this writer, after an error. Parts that are gone are
    /// no error. Nobody looks for parts that a killed process left.
    fn abort(&self, w: &PartWriter) -> Result<()>;
    /// Fills the buffer from `off`, or gives fewer bytes at the end.
    fn read(&self, id: PackId, off: u64, buf: &mut [u8]) -> Result<usize>;
    /// Removes packs. One that is not there is no error.
    fn remove(&self, ids: &[PackId]) -> Result<()>;
    /// Gives packs and their lengths, with one page in memory at a time. A
    /// pack that comes or goes during the call can be in it or not.
    fn each(&self, f: &mut dyn FnMut(PackId, u64) -> Result<()>) -> Result<()>;
    /// After Ok all writes before it are durable. After a failure each later
    /// barrier of this handle fails.
    fn barrier(&self) -> Result<()>;
}

/// The small values.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum RootKey {
    /// The head of the store.
    Head,
    /// The packs that a GC removes, see [`RetireList`].
    Retired,
    /// Changes when a sync failed. Only its version counts.
    Lost,
}

impl RootKey {
    /// The name in a backend.
    pub fn name(self) -> &'static str {
        match self {
            RootKey::Head => "head",
            RootKey::Retired => "retired",
            RootKey::Lost => "lost",
        }
    }
}

/// Small values with compare and swap.
pub trait Roots: Send + Sync {
    /// The value and its version, or `None`.
    fn get(&self, key: RootKey) -> Result<Option<(Vec<u8>, Version)>>;
    /// Writes `new` when the version is `expected` (`None`: there is no value)
    /// and gives the new version. CasConflict when it is another version.
    /// Ambiguous when the write may have happened and nobody can tell.
    fn swap(&self, key: RootKey, expected: Option<&Version>, new: &[u8]) -> Result<Version>;
    /// After Ok all swaps before it are durable. After a failure each later
    /// barrier of this handle fails.
    fn barrier(&self) -> Result<()>;
}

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

/// What a writer works with.
pub struct Backend {
    pub packs: Arc<dyn Packs>,
    pub roots: Arc<dyn Roots>,
    pub journal: Arc<dyn Journal>,
    pub scratch: Arc<dyn Scratch>,
}

/// Opens the parts of a writer. The journal and the scratch files are in the
/// directory `local` of this host.
pub fn open_writer(packs: Arc<dyn Packs>, roots: Arc<dyn Roots>, local: &Path) -> Result<Backend> {
    Ok(Backend {
        packs,
        roots,
        journal: Arc::new(FileJournal::open(local)?),
        scratch: Arc::new(TempScratch::new(local)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_names() {
        let id = PackId {
            num: (7 << 32) | 9,
            len: 0x1f,
        };
        assert_eq!(id.name(), "0000000700000009-1f");
        assert_eq!(PackId::parse(&id.name()), Some(id));
        assert_eq!(id.epoch(), 7);
        for wrong in ["", "7-9", "0000000700000009", "0000000700000009-1F", "x-y"] {
            assert_eq!(PackId::parse(wrong), None, "{wrong}");
        }
    }
}
