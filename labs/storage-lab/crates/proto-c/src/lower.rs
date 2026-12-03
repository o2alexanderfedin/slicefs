//! The lower layer of this design: four small traits of its own, and one
//! implementation over the spaces of a world.
//!
//! | Trait | What it holds | Where |
//! |---|---|---|
//! | [`Packs`] | packs, by a number | the blob space |
//! | [`Roots`] | two small values with compare and swap | the ref space |
//! | [`Journal`] | the write log | the log space, always local |
//! | [`Scratch`] | files that can be lost: index runs, live sets, pins | the local space, or temporary files |
//!
//! A pack is written once, in one call or in parts. Nobody writes a pack at
//! an offset that the caller picks.
//!
//! A failed sync loses the changes of all sessions, and only the caller sees
//! the error. So it leaves a note, and each sync looks for a new note after it
//! gave Ok. The note of a failed sync of the log is in the log.
//!
//! A call that gave Transient or TimedOut changed nothing and is made again.
//! A call that gave Ambiguous is made again only when that does no harm.

use lab_facade::{
    BlobSpace, CrashModel, ErrorKind, LocalSpace, Location, LogSpace, Lsn, PutCond, RefSpace,
    Result, Space, StoreError, UploadId, Version, World,
};
use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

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
    /// Drops the parts of every pack of an older epoch that is not finished.
    fn abort_below(&self, epoch: u64) -> Result<()>;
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
    /// Changes when a sync of blobs or refs failed. Only its version counts.
    Lost,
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
}

/// The tries of one call.
const TRIES: usize = 3;

pub fn unchanged(k: ErrorKind) -> bool {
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
    refs_durable: bool,
    /// The note that was there before this session did anything.
    note: Option<Version>,
}

/// The `op` of the error after a failed sync of another session.
pub const OTHER_SYNC: &str = "sync of another session";

/// The bytes that another session wrote or that this one wrote can be lost.
pub fn other_sync() -> StoreError {
    StoreError::with(ErrorKind::Io, OTHER_SYNC, "it failed; open again")
}

impl Spaces {
    /// Unsupported when a space is missing.
    pub fn new(world: &Arc<dyn World>) -> Result<Self> {
        if world.blobs().is_none() || world.refs().is_none() || world.log().is_none() {
            return Err(StoreError::new(ErrorKind::Unsupported, "open"));
        }
        let durable = |s| world.crash_model(s) == CrashModel::AckDurable;
        let mut s = Spaces {
            world: world.clone(),
            durable: durable(Space::Blob),
            refs_durable: durable(Space::Ref),
            note: None,
        };
        s.note = s.last_note()?;
        Ok(s)
    }

    fn last_note(&self) -> Result<Option<Version>> {
        Ok(Roots::get(self, RootKey::Lost)?.map(|(_, v)| v))
    }

    /// Ends a sync. After Ok nobody has lost what this session wrote.
    fn synced(&self, r: Result<()>) -> Result<()> {
        match r {
            Ok(()) if self.last_note()? != self.note => Err(other_sync()),
            Err(e) if !unchanged(e.kind) => {
                // This session is broken in any case.
                let _ = self.leave_note();
                Err(e)
            }
            r => r,
        }
    }

    fn leave_note(&self) -> Result<()> {
        let old = self.last_note()?;
        for _ in 0..TRIES {
            // After an error a note can be there all the same.
            if self.swap(RootKey::Lost, old.as_ref(), b"lost").is_ok() || self.last_note()? != old {
                break;
            }
        }
        Ok(())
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

    fn abort_below(&self, epoch: u64) -> Result<()> {
        let blobs = self.blobs();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = again(unchanged, || blobs.uploads(after.as_deref(), 1000))?;
            for (key, u) in page.items {
                // A newer Writer needs its own parts.
                if parse_pack(&key).is_none_or(|id| id.num >> 32 >= epoch) {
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
        self.synced(again(unchanged, || self.blobs().sync()))
    }
}

fn ref_name(key: RootKey) -> &'static str {
    match key {
        RootKey::Head => "head",
        RootKey::Doomed => "doomed",
        RootKey::Lost => "lost",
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
        if self.refs_durable {
            return Ok(());
        }
        self.synced(again(unchanged, || self.refs().sync()))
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

/// The scratch files of a session. A Writer uses the local space. A Reader
/// changes nothing, and a world can have no local space: then it is
/// temporary files with no name.
pub fn scratch(world: &Arc<dyn World>, epoch: u64, reader: bool) -> Result<Arc<dyn Scratch>> {
    if world.local().is_none() || reader {
        return Ok(Arc::new(TempScratch::new(world)));
    }
    let s = LocalScratch {
        world: world.clone(),
        epoch,
    };
    s.clean()?;
    Ok(Arc::new(s))
}

/// Files of the local space. Each name starts with the epoch, so a session
/// touches no file of a newer one.
struct LocalScratch {
    world: Arc<dyn World>,
    epoch: u64,
}

impl LocalScratch {
    fn local(&self) -> &dyn LocalSpace {
        self.world.local().expect("checked at open")
    }

    fn name(&self, name: &str) -> String {
        format!("s{:016x}-{name}", self.epoch)
    }

    /// Removes the files of older epochs.
    fn clean(&self) -> Result<()> {
        let mut after: Option<Vec<u8>> = None;
        let mut old = Vec::new();
        loop {
            let page = again(unchanged, || self.local().list("s", after.as_deref(), 1000))?;
            for name in page.items {
                let epoch = name
                    .get(1..17)
                    .and_then(|e| u64::from_str_radix(e, 16).ok());
                if epoch.is_some_and(|e| e < self.epoch) {
                    old.push(name);
                }
            }
            match page.next {
                Some(t) => after = Some(t),
                None => break,
            }
        }
        for name in old {
            match again(unchanged, || self.local().remove(&name)) {
                // The session that made it removed it.
                Err(e) if e.kind == ErrorKind::NotFound => {}
                r => r?,
            }
        }
        Ok(())
    }
}

impl Scratch for LocalScratch {
    fn create(&self, name: &str) -> Result<()> {
        again(unchanged, || self.local().create(&self.name(name)))
    }

    fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        let name = self.name(name);
        again(unchanged, || self.local().write_at(&name, off, data))
    }

    fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()> {
        let name = self.name(name);
        let n = again(unchanged, || self.local().read_at(&name, off, buf))?;
        if n < buf.len() {
            return Err(StoreError::new(ErrorKind::Corrupt, "scratch.read"));
        }
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<()> {
        again(unchanged, || self.local().remove(&self.name(name)))
    }
}

/// Temporary files. A file has no name after it is open, so nothing stays
/// after the process.
pub struct TempScratch {
    dir: PathBuf,
    files: Mutex<HashMap<String, Arc<File>>>,
}

/// Makes file names that differ inside a process.
static TEMP: AtomicU64 = AtomicU64::new(0);

impl TempScratch {
    pub fn new(world: &Arc<dyn World>) -> Self {
        let dir = match world.location() {
            Location::S3 { local, .. } => local,
            // The system folder for such files can be in RAM.
            Location::Dir(dir) => dir,
            Location::Memory => std::env::temp_dir(),
        };
        TempScratch {
            dir,
            files: Mutex::default(),
        }
    }

    fn file(&self, name: &str) -> Result<Arc<File>> {
        let files = self.files.lock().unwrap();
        let f = files.get(name).cloned();
        f.ok_or_else(|| StoreError::new(ErrorKind::NotFound, "scratch"))
    }
}

fn io(e: std::io::Error) -> StoreError {
    let kind = match e.kind() {
        std::io::ErrorKind::StorageFull => ErrorKind::NoSpace,
        _ => ErrorKind::Io,
    };
    StoreError::with(kind, "scratch", e)
}

impl Scratch for TempScratch {
    fn create(&self, name: &str) -> Result<()> {
        std::fs::create_dir_all(&self.dir).map_err(io)?;
        let mut files = self.files.lock().unwrap();
        if files.contains_key(name) {
            return Err(StoreError::new(ErrorKind::AlreadyExists, "scratch.create"));
        }
        let (path, file) = loop {
            let n = TEMP.fetch_add(1, Ordering::Relaxed);
            let path = self.dir.join(format!(".lab-c-{}-{n}", std::process::id()));
            let mut how = File::options();
            match how.read(true).write(true).create_new(true).open(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                r => break (path, r.map_err(io)?),
            }
        };
        std::fs::remove_file(path).map_err(io)?;
        files.insert(name.to_string(), Arc::new(file));
        Ok(())
    }

    fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        self.file(name)?.write_all_at(data, off).map_err(io)
    }

    fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()> {
        self.file(name)?.read_exact_at(buf, off).map_err(io)
    }

    fn remove(&self, name: &str) -> Result<()> {
        self.files.lock().unwrap().remove(name);
        Ok(())
    }
}
