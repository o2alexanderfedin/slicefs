//! The lower layer of this design: four small traits of its own, and one
//! implementation over the spaces of a world.
//!
//! | Trait | What it holds | Where |
//! |---|---|---|
//! | [`Packs`] | packs, by a number | the blob space |
//! | [`Roots`] | two small values with compare and swap | the ref space |
//! | [`Journal`] | the write log | the log space, always local |
//! | [`Scratch`] | files that can be lost: index runs, live sets, the journal owner | the local space |
//!
//! A pack is written once, in one call or in parts. Nobody writes a pack at
//! an offset that the caller picks.
//!
//! A call that gave Transient or TimedOut changed nothing and is made again.
//! A call that gave Ambiguous is made again only when that does no harm.

use lab_facade::{
    BlobSpace, CrashModel, ErrorKind, LocalSpace, LogSpace, Lsn, PutCond, RefSpace, Result, Space,
    StoreError, UploadId, Version, World,
};
use std::sync::Arc;

/// The name of a pack. The number is never used again.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct PackId {
    /// The epoch of the writer, then a count.
    pub num: u64,
    /// The bytes of a pack that one call wrote, or 0 for a pack in parts. A
    /// cut write shows fewer bytes, so it is found with no read.
    pub len: u64,
}

/// Packs by number.
pub trait Packs: Send + Sync {
    /// A pack is durable when its write returns.
    fn durable_on_return(&self) -> bool;
    /// The most bytes of one write.
    fn max_write(&self) -> u64;
    /// The least bytes of a part that is not the last one.
    fn min_part(&self) -> u64;
    /// The most parts of a pack.
    fn max_parts(&self) -> u32;
    /// Writes a pack. The same call again does no harm.
    fn write(&self, id: PackId, data: &[u8]) -> Result<()>;
    /// Starts a pack in parts. Nothing is visible before `finish`.
    fn begin(&self, id: PackId) -> Result<PartWriter>;
    /// Adds the next part.
    fn part(&self, w: &mut PartWriter, data: &[u8]) -> Result<()>;
    /// Makes the pack visible as a whole.
    fn finish(&self, w: &PartWriter) -> Result<()>;
    /// Drops the parts.
    fn abort(&self, w: &PartWriter) -> Result<()>;
    /// Drops the parts of every pack that is not finished.
    fn abort_all(&self) -> Result<()>;
    /// Fills the buffer from `off`, or gives fewer bytes at the end.
    fn read(&self, id: PackId, off: u64, buf: &mut [u8]) -> Result<usize>;
    /// Removes packs. One that is not there is no error.
    fn remove(&self, ids: &[PackId]) -> Result<()>;
    /// Gives packs and their lengths. The list can leave packs out and can
    /// give one twice.
    fn each(&self, f: &mut dyn FnMut(PackId, u64) -> Result<()>) -> Result<()>;
    /// After Ok all writes before it are durable.
    fn barrier(&self) -> Result<()>;
}

/// A pack that is written in parts.
pub struct PartWriter {
    id: PackId,
    upload: UploadId,
    parts: Vec<(u32, Version)>,
}

/// The two small values.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RootKey {
    /// The head, the epoch and the covered log position.
    Head,
    /// The packs that a GC removes.
    Doomed,
}

/// Small values with compare and swap.
pub trait Roots: Send + Sync {
    /// The value and its version.
    fn get(&self, key: RootKey) -> Result<Option<(Vec<u8>, Version)>>;
    /// Ambiguous goes to the caller, who reads again.
    fn swap(&self, key: RootKey, expected: Option<&Version>, new: &[u8]) -> Result<Version>;
    /// After Ok all swaps before it are durable.
    fn barrier(&self) -> Result<()>;
}

/// The write log of this host.
pub trait Journal: Send + Sync {
    /// Adds a record.
    fn append(&self, rec: &[u8]) -> Result<Lsn>;
    /// After Ok all records before it are durable.
    fn sync(&self) -> Result<()>;
    /// Gives the records from a position on.
    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()>;
    /// Drops the records below a position.
    fn drop_before(&self, l: Lsn) -> Result<()>;
}

/// Files of this host that nothing durable needs. No call makes them durable.
pub trait Scratch: Send + Sync {
    /// Makes an empty file. A taken name is AlreadyExists.
    fn create(&self, name: &str) -> Result<()>;
    /// Writes at an offset.
    fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()>;
    /// Fills the buffer, or gives Corrupt when the file is too short.
    fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()>;
    /// Removes a file.
    fn remove(&self, name: &str) -> Result<()>;
    /// All names.
    fn names(&self) -> Result<Vec<String>>;
}

/// The tries of one call.
const TRIES: usize = 3;

fn unchanged(k: ErrorKind) -> bool {
    matches!(k, ErrorKind::Transient | ErrorKind::TimedOut)
}

fn harmless(k: ErrorKind) -> bool {
    unchanged(k) || k == ErrorKind::Ambiguous
}

fn again<T>(when: fn(ErrorKind) -> bool, mut f: impl FnMut() -> Result<T>) -> Result<T> {
    for _ in 1..TRIES {
        match f() {
            Err(e) if when(e.kind) => {}
            r => return r,
        }
    }
    f()
}

/// The lower layer over the spaces of a world.
pub struct Spaces {
    world: Arc<dyn World>,
    durable: bool,
}

impl Spaces {
    /// Unsupported when a space is missing.
    pub fn new(world: &Arc<dyn World>) -> Result<Self> {
        if world.blobs().is_none()
            || world.refs().is_none()
            || world.log().is_none()
            || world.local().is_none()
        {
            return Err(StoreError::new(ErrorKind::Unsupported, "open"));
        }
        Ok(Spaces {
            world: world.clone(),
            durable: world.crash_model(Space::Blob) == CrashModel::AckDurable,
        })
    }

    fn blobs(&self) -> &dyn BlobSpace {
        self.world.blobs().expect("checked at open")
    }

    fn refs(&self) -> &dyn RefSpace {
        self.world.refs().expect("checked at open")
    }

    fn log(&self) -> &dyn LogSpace {
        self.world.log().expect("checked at open")
    }

    fn local(&self) -> &dyn LocalSpace {
        self.world.local().expect("checked at open")
    }
}

const PACKS: &str = "pack/";

fn pack_name(id: PackId) -> String {
    format!("{PACKS}{:016x}-{:x}", id.num, id.len)
}

fn parse_pack(name: &str) -> Option<PackId> {
    let (num, len) = name.strip_prefix(PACKS)?.split_once('-')?;
    Some(PackId {
        num: u64::from_str_radix(num, 16).ok()?,
        len: u64::from_str_radix(len, 16).ok()?,
    })
}

impl Packs for Spaces {
    fn durable_on_return(&self) -> bool {
        self.durable
    }

    fn max_write(&self) -> u64 {
        self.blobs().limits().max_put_bytes
    }

    fn min_part(&self) -> u64 {
        self.blobs().limits().min_part_bytes
    }

    fn max_parts(&self) -> u32 {
        self.blobs().limits().max_parts
    }

    fn write(&self, id: PackId, data: &[u8]) -> Result<()> {
        let name = pack_name(id);
        again(harmless, || self.blobs().put(&name, data, PutCond::Always))?;
        Ok(())
    }

    /// A lost answer leaves an upload that the next open as Writer drops.
    fn begin(&self, id: PackId) -> Result<PartWriter> {
        let name = pack_name(id);
        Ok(PartWriter {
            id,
            upload: again(harmless, || self.blobs().upload_begin(&name))?,
            parts: Vec::new(),
        })
    }

    fn part(&self, w: &mut PartWriter, data: &[u8]) -> Result<()> {
        let n = w.parts.len() as u32 + 1;
        let v = again(harmless, || self.blobs().upload_part(&w.upload, n, data))?;
        w.parts.push((n, v));
        Ok(())
    }

    fn finish(&self, w: &PartWriter) -> Result<()> {
        let blobs = self.blobs();
        let end = || blobs.upload_complete(&w.upload, &w.parts, PutCond::Always);
        match again(unchanged, end) {
            Err(e) if e.kind == ErrorKind::Ambiguous => {
                // The pack is there as a whole, or the upload still is.
                let name = pack_name(w.id);
                if again(unchanged, || blobs.head(&name))?.is_some() {
                    return Ok(());
                }
                again(unchanged, end).map(drop)
            }
            r => r.map(drop),
        }
    }

    fn abort(&self, w: &PartWriter) -> Result<()> {
        match again(harmless, || self.blobs().upload_abort(&w.upload)) {
            Err(e) if e.kind == ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }

    fn abort_all(&self) -> Result<()> {
        let blobs = self.blobs();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = again(unchanged, || blobs.uploads(after.as_deref(), 1000))?;
            for (key, u) in page.items {
                if !key.starts_with(PACKS) {
                    continue;
                }
                match again(harmless, || blobs.upload_abort(&u)) {
                    Err(e) if e.kind != ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
            match page.next {
                Some(t) => after = Some(t),
                None => return Ok(()),
            }
        }
    }

    fn read(&self, id: PackId, off: u64, buf: &mut [u8]) -> Result<usize> {
        let name = pack_name(id);
        again(unchanged, || self.blobs().get_range(&name, off, buf))
    }

    fn remove(&self, ids: &[PackId]) -> Result<()> {
        for part in ids.chunks(1000) {
            let names: Vec<String> = part.iter().map(|id| pack_name(*id)).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            again(harmless, || self.blobs().delete(&names))?;
        }
        Ok(())
    }

    fn each(&self, f: &mut dyn FnMut(PackId, u64) -> Result<()>) -> Result<()> {
        let blobs = self.blobs();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = again(unchanged, || blobs.list(PACKS, after.as_deref(), 1000))?;
            for (name, len) in page.items {
                if let Some(id) = parse_pack(&name) {
                    f(id, len)?;
                }
            }
            match page.next {
                Some(t) => after = Some(t),
                None => return Ok(()),
            }
        }
    }

    fn barrier(&self) -> Result<()> {
        if self.durable {
            return Ok(());
        }
        again(unchanged, || self.blobs().sync())
    }
}

fn ref_name(key: RootKey) -> &'static str {
    match key {
        RootKey::Head => "head",
        RootKey::Doomed => "doomed",
    }
}

impl Roots for Spaces {
    fn get(&self, key: RootKey) -> Result<Option<(Vec<u8>, Version)>> {
        again(unchanged, || self.refs().get(ref_name(key)))
    }

    fn swap(&self, key: RootKey, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        again(unchanged, || self.refs().cas(ref_name(key), expected, new))
    }

    fn barrier(&self) -> Result<()> {
        if self.durable {
            return Ok(());
        }
        again(unchanged, || self.refs().sync())
    }
}

impl Journal for Spaces {
    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        again(unchanged, || self.log().append(rec))
    }

    fn sync(&self) -> Result<()> {
        again(unchanged, || self.log().sync())
    }

    /// Only a read that gave no record yet is made again.
    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        for _ in 1..TRIES {
            let mut gave = false;
            let r = self.log().read(from, &mut |l, rec| {
                gave = true;
                f(l, rec)
            });
            match r {
                Err(e) if !gave && unchanged(e.kind) => {}
                r => return r,
            }
        }
        self.log().read(from, f)
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        again(unchanged, || self.log().drop_before(l))
    }
}

impl Scratch for Spaces {
    fn create(&self, name: &str) -> Result<()> {
        again(unchanged, || self.local().create(name))
    }

    fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        again(unchanged, || self.local().write_at(name, off, data))
    }

    fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()> {
        let n = again(unchanged, || self.local().read_at(name, off, buf))?;
        if n < buf.len() {
            return Err(StoreError::new(ErrorKind::Corrupt, "scratch.read"));
        }
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<()> {
        again(unchanged, || self.local().remove(name))
    }

    fn names(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = again(unchanged, || self.local().list("", after.as_deref(), 1000))?;
            out.extend(page.items);
            match page.next {
                Some(t) => after = Some(t),
                None => return Ok(out),
            }
        }
    }
}
