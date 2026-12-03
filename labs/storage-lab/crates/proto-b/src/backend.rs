//! The contract over the spaces of a world.
//!
//! Who checks the epoch:
//! - `RefStore::cas`: the version of the value, which holds the epoch.
//! - The session reads the head at the start of every changing call. In
//!   `log_append` it also looks at the position of the new record. `store.rs`
//!   says how.
//! - A blob key has the epoch of its writer, so a late `put` of an older
//!   writer takes no key of a newer one.
//! - A removal is fenced by the list of doomed packs in the head.

use crate::contract::{
    BlobId, BlobInfo, BlobStore, LogStore, PACK, Range, RefStore, Scratch, Stores, Upload,
};
use crate::offload::DeviceOffload;
use lab_facade::{
    BlobSpace, CrashModel, Epoch, ErrorKind, LocalSpace, Location, LogSpace, Lsn, Page, PutCond,
    RefSpace, Result, Space, StoreError, UploadId, Version, World, names,
};
use std::fs;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const HEAD: &str = "head";
/// The ref that changes when a sync failed.
const LOSSES: &str = "losses";
const PACKS: &str = "p/";
/// The items of one list or delete request.
const ITEMS: usize = 1000;

/// The backend of a world. `unique` is a part of the names of the scratch
/// files of this session.
pub fn stores(world: &Arc<dyn World>, writer: bool, unique: &str) -> Result<Stores> {
    let no = |what: &'static str| StoreError::with(ErrorKind::Unsupported, "open", what);
    world.blobs().ok_or_else(|| no("the world has no blobs"))?;
    world.refs().ok_or_else(|| no("the world has no refs"))?;
    world.log().ok_or_else(|| no("the world has no log"))?;
    let names = Names {
        unique: unique.into(),
        tag: match writer {
            true => OnceLock::new(),
            false => OnceLock::from(format!("{READER_FILES}{unique}-")),
        },
        next: AtomicU64::new(0),
    };
    let in_dir = |dir, names, own_dir| DirScratch {
        world: world.clone(),
        dir,
        names,
        own_dir,
    };
    let scratch: Arc<dyn Scratch> = match (world.local(), world.location()) {
        (Some(_), _) => Arc::new(LocalScratch {
            world: world.clone(),
            names,
        }),
        (None, Location::Dir(dir) | Location::S3 { local: dir, .. }) => {
            Arc::new(in_dir(dir, names, false))
        }
        (None, Location::Memory) => {
            let dir = std::env::temp_dir().join(format!("lab-proto-b-scratch-{unique}"));
            Arc::new(in_dir(dir, names, true))
        }
    };
    Ok(Stores {
        blobs: Box::new(OnWorld(world.clone())),
        refs: Box::new(OnWorld(world.clone())),
        log: Box::new(OnWorld(world.clone())),
        scratch,
        offload: Box::new(DeviceOffload::new(world)),
        count: {
            let world = world.clone();
            Box::new(move |name, n| world.meter().add(name, n))
        },
    })
}

struct OnWorld(Arc<dyn World>);

fn gone(op: &'static str) -> StoreError {
    StoreError::new(ErrorKind::Unsupported, op)
}

/// A read that a few more tries can make good.
fn again<T>(mut f: impl FnMut() -> Result<T>) -> Result<T> {
    for wait in [2, 10] {
        match f() {
            Err(e) if matches!(e.kind, ErrorKind::Transient | ErrorKind::TimedOut) => {
                std::thread::sleep(Duration::from_millis(wait));
            }
            r => return r,
        }
    }
    f()
}

impl OnWorld {
    fn blobs(&self) -> Result<&dyn BlobSpace> {
        self.0.blobs().ok_or_else(|| gone("blobs"))
    }

    fn ref_space(&self) -> Result<&dyn RefSpace> {
        self.0.refs().ok_or_else(|| gone("refs"))
    }

    fn log_space(&self) -> Result<&dyn LogSpace> {
        self.0.log().ok_or_else(|| gone("log"))
    }

    /// Counts a call of the contract.
    fn call(&self, name: &'static str) {
        self.0.meter().add(name, 1);
    }

    fn durable(&self, s: Space) -> bool {
        self.0.crash_model(s) == CrashModel::AckDurable
    }
}

fn key(id: BlobId) -> String {
    format!("{PACKS}{:08x}{:08x}", id.epoch, id.seq)
}

fn id_of(key: &str) -> Option<BlobId> {
    let hex = key.strip_prefix(PACKS).filter(|h| h.len() == 16)?;
    let (epoch, seq) = hex.split_at_checked(8)?;
    Some(BlobId {
        kind: PACK,
        epoch: u32::from_str_radix(epoch, 16).ok()?,
        seq: u32::from_str_radix(seq, 16).ok()?,
    })
}

impl BlobStore for OnWorld {
    fn info(&self) -> BlobInfo {
        let l = self.blobs().map(BlobSpace::limits);
        BlobInfo {
            max_put_bytes: l.as_ref().map_or(0, |l| l.max_put_bytes),
            min_part_bytes: l.as_ref().map_or(0, |l| l.min_part_bytes),
            max_parts: l.as_ref().map_or(0, |l| l.max_parts),
            durable_on_return: self.durable(Space::Blob),
        }
    }

    fn put(&self, _: Epoch, id: BlobId, data: &[u8]) -> Result<()> {
        self.call("call.blob_put");
        self.blobs()?.put(&key(id), data, PutCond::IfAbsent)?;
        Ok(())
    }

    fn begin(&self, _: Epoch, id: BlobId) -> Result<Upload> {
        self.call("call.blob_begin");
        let token = self.blobs()?.upload_begin(&key(id))?.0;
        Ok(Upload { id, token })
    }

    fn part(&self, _: Epoch, u: &Upload, number: u32, data: &[u8]) -> Result<Version> {
        self.call("call.blob_part");
        let up = UploadId(u.token.clone());
        self.blobs()?.upload_part(&up, number, data)
    }

    fn complete(&self, _: Epoch, u: &Upload, parts: &[(u32, Version)]) -> Result<()> {
        self.call("call.blob_complete");
        let up = UploadId(u.token.clone());
        self.blobs()?
            .upload_complete(&up, parts, PutCond::IfAbsent)?;
        Ok(())
    }

    fn abort(&self, _: Epoch, u: &Upload) -> Result<()> {
        self.call("call.blob_abort");
        self.blobs()?.upload_abort(&UploadId(u.token.clone()))
    }

    fn abort_older(&self, ep: Epoch, in_use: &dyn Fn(u32) -> bool) -> Result<()> {
        self.call("call.blob_abort_older");
        let b = self.blobs()?;
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = again(|| b.uploads(after.as_deref(), ITEMS))?;
            for (key, up) in &page.items {
                let old = |id: BlobId| match u64::from(id.epoch) {
                    e if e == ep.0 => !in_use(id.seq),
                    e => e < ep.0,
                };
                if id_of(key).is_some_and(old) {
                    match b.upload_abort(up) {
                        Err(e) if e.kind == ErrorKind::NotFound => {}
                        r => r?,
                    }
                }
            }
            match page.next {
                Some(t) => after = Some(t),
                None => return Ok(()),
            }
        }
    }

    fn read_ranges(
        &self,
        reqs: &[Range],
        sink: &mut dyn FnMut(usize, Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        self.call("call.blob_read_ranges");
        let b = self.blobs()?;
        let mut buf = Vec::new();
        for (i, r) in reqs.iter().enumerate() {
            buf.resize(r.len, 0);
            match again(|| b.get_range(&key(r.id), r.off, &mut buf)) {
                Ok(n) => sink(i, Some(&buf[..n]))?,
                Err(e) if e.kind == ErrorKind::NotFound => sink(i, None)?,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn lens(&self, ids: &[BlobId], out: &mut Vec<Option<u64>>) -> Result<()> {
        self.call("call.blob_lens");
        out.clear();
        for id in ids {
            let b = self.blobs()?;
            out.push(again(|| b.head(&key(*id)))?.map(|(n, _)| n));
        }
        Ok(())
    }

    fn delete_many(&self, _: Epoch, ids: &[BlobId]) -> Result<()> {
        self.call("call.blob_delete_many");
        for part in ids.chunks(ITEMS) {
            let keys: Vec<String> = part.iter().map(|id| key(*id)).collect();
            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            self.blobs()?.delete(&keys)?;
        }
        Ok(())
    }

    fn list(&self, after: Option<&[u8]>) -> Result<Page<(BlobId, u64)>> {
        self.call("call.blob_list");
        let b = self.blobs()?;
        let limit = b.limits().list_page.max(1);
        let page = again(|| b.list(PACKS, after, limit))?;
        let items = page.items.iter();
        Ok(Page {
            items: items.filter_map(|(k, n)| Some((id_of(k)?, *n))).collect(),
            next: page.next,
        })
    }

    fn barrier(&self, _: Epoch) -> Result<()> {
        self.call("call.blob_barrier");
        match self.durable(Space::Blob) {
            true => Ok(()),
            false => self.blobs()?.sync(),
        }
    }
}

impl RefStore for OnWorld {
    fn get(&self) -> Result<Option<(Vec<u8>, Version)>> {
        self.call("call.ref_get");
        let r = self.ref_space()?;
        again(|| r.get(HEAD))
    }

    fn cas(&self, _: Epoch, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        self.call("call.ref_cas");
        self.ref_space()?.cas(HEAD, expected, new)
    }

    fn barrier(&self, _: Epoch) -> Result<()> {
        self.call("call.ref_barrier");
        match self.durable(Space::Ref) {
            true => Ok(()),
            false => self.ref_space()?.sync(),
        }
    }

    fn note_loss(&self, ep: Epoch) -> Result<()> {
        self.call("call.ref_note_loss");
        let r = self.ref_space()?;
        let mut last = None;
        for _ in 0..8 {
            let now = again(|| r.get(LOSSES))?;
            match r.cas(LOSSES, now.as_ref().map(|n| &n.1), &ep.0.to_le_bytes()) {
                Ok(_) => return Ok(()),
                Err(e) => last = Some(e),
            }
        }
        last.map_or(Ok(()), Err)
    }

    fn losses(&self) -> Result<Option<Version>> {
        if self.durable(Space::Blob) && self.durable(Space::Ref) {
            return Ok(None);
        }
        self.call("call.ref_losses");
        let r = self.ref_space()?;
        Ok(again(|| r.get(LOSSES))?.map(|(_, v)| v))
    }
}

impl LogStore for OnWorld {
    fn append(&self, _: Epoch, rec: &[u8]) -> Result<Lsn> {
        self.call("call.log_append");
        self.log_space()?.append(rec)
    }

    fn barrier(&self, _: Epoch) -> Result<()> {
        self.call("call.log_barrier");
        self.log_space()?.sync()
    }

    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        self.call("call.log_read");
        self.log_space()?.read(from, f)
    }

    fn drop_before(&self, _: Epoch, l: Lsn) -> Result<()> {
        self.call("call.log_drop_before");
        self.log_space()?.drop_before(l)
    }
}

/// The scratch files of a Writer start with this, so that the next Writer can
/// remove them. It must not remove the files of a Reader.
const WRITER_FILES: &str = "b-scratch-w-";
const READER_FILES: &str = "b-scratch-r-";

fn short() -> StoreError {
    StoreError::with(ErrorKind::Corrupt, "scratch", "a scratch file is short")
}

/// The names of the scratch files of one session.
struct Names {
    unique: String,
    /// For a Writer it has the epoch, so it comes late.
    tag: OnceLock<String>,
    next: AtomicU64,
}

impl Names {
    fn writer(ep: u64) -> String {
        format!("{WRITER_FILES}{ep:016x}-")
    }

    fn start(&self, ep: Epoch) {
        let tag = format!("{}{}-", Names::writer(ep.0), self.unique);
        let _ = self.tag.set(tag);
    }

    /// True for a file of a writer of an earlier epoch.
    fn old(name: &str, ep: Epoch) -> bool {
        name.starts_with(WRITER_FILES) && name < Names::writer(ep.0).as_str()
    }

    fn take(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst)
    }

    fn name(&self, file: u64) -> String {
        let tag = self.tag.get().map_or("", String::as_str);
        format!("{tag}{file}")
    }
}

/// A file that another writer removed is not a missing object.
fn lost(e: StoreError) -> StoreError {
    match e.kind {
        ErrorKind::NotFound => StoreError::with(ErrorKind::Io, "scratch", e),
        _ => e,
    }
}

/// Scratch files in the local space of the world.
struct LocalScratch {
    world: Arc<dyn World>,
    names: Names,
}

impl LocalScratch {
    fn local(&self) -> Result<&dyn LocalSpace> {
        self.world.local().ok_or_else(|| gone("local"))
    }
}

impl Scratch for LocalScratch {
    fn create(&self) -> Result<u64> {
        let file = self.names.take();
        self.local()?.create(&self.names.name(file))?;
        Ok(file)
    }

    fn write(&self, file: u64, off: u64, data: &[u8]) -> Result<()> {
        let name = self.names.name(file);
        self.local()?.write_at(&name, off, data).map_err(lost)
    }

    fn read(&self, file: u64, off: u64, buf: &mut [u8]) -> Result<()> {
        let (l, name) = (self.local()?, self.names.name(file));
        let n = again(|| l.read_at(&name, off, buf)).map_err(lost)?;
        match n == buf.len() {
            true => Ok(()),
            false => Err(short()),
        }
    }

    fn remove(&self, file: u64) {
        if let Some(l) = self.world.local() {
            let _ = l.remove(&self.names.name(file));
        }
    }

    fn start(&self, ep: Epoch) -> Result<()> {
        self.names.start(ep);
        let l = self.local()?;
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = again(|| l.list(WRITER_FILES, after.as_deref(), ITEMS))?;
            for name in page.items.iter().filter(|n| Names::old(n, ep)) {
                match l.remove(name) {
                    Err(e) if e.kind == ErrorKind::NotFound => {}
                    r => r?,
                }
            }
            match page.next {
                Some(t) => after = Some(t),
                None => return Ok(()),
            }
        }
    }
}

/// Scratch files in a real directory, for a world with no local space. The
/// path stays inside this implementation (R3).
struct DirScratch {
    world: Arc<dyn World>,
    dir: PathBuf,
    names: Names,
    /// The directory is of this session only.
    own_dir: bool,
}

impl DirScratch {
    fn path(&self, file: u64) -> PathBuf {
        self.dir.join(self.names.name(file))
    }

    /// These bytes go around the spaces of the world.
    fn count(&self, name: &'static str, n: usize) {
        self.world.meter().add(name, n as u64);
        self.world.meter().max(names::MAX_CALL_BYTES, n as u64);
    }
}

impl Drop for DirScratch {
    fn drop(&mut self) {
        if self.own_dir {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

fn io(e: std::io::Error) -> StoreError {
    let kind = match e.kind() {
        std::io::ErrorKind::StorageFull => ErrorKind::NoSpace,
        _ => ErrorKind::Io,
    };
    StoreError::with(kind, "scratch", e)
}

impl Scratch for DirScratch {
    fn create(&self) -> Result<u64> {
        let file = self.names.take();
        fs::create_dir_all(&self.dir).map_err(io)?;
        fs::File::create_new(self.path(file)).map_err(io)?;
        Ok(file)
    }

    fn write(&self, file: u64, off: u64, data: &[u8]) -> Result<()> {
        let f = fs::OpenOptions::new().write(true).open(self.path(file));
        f.and_then(|f| f.write_all_at(data, off)).map_err(io)?;
        self.count(names::WRITE_BYTES, data.len());
        Ok(())
    }

    fn read(&self, file: u64, off: u64, buf: &mut [u8]) -> Result<()> {
        let f = fs::File::open(self.path(file)).map_err(io)?;
        f.read_exact_at(buf, off).map_err(|e| match e.kind() {
            std::io::ErrorKind::UnexpectedEof => short(),
            _ => io(e),
        })?;
        self.count(names::READ_BYTES, buf.len());
        Ok(())
    }

    fn remove(&self, file: u64) {
        let _ = fs::remove_file(self.path(file));
    }

    fn start(&self, ep: Epoch) -> Result<()> {
        self.names.start(ep);
        fs::create_dir_all(&self.dir).map_err(io)?;
        for e in fs::read_dir(&self.dir).map_err(io)? {
            let e = e.map_err(io)?;
            if Names::old(&e.file_name().to_string_lossy(), ep) {
                match fs::remove_file(e.path()) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    r => r.map_err(io)?,
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_of_lower_epochs_are_old() {
        let name = |ep| format!("{}abc-7", Names::writer(ep));
        for (ep, old) in [(0, true), (9, true), (10, false), (11, false), (256, false)] {
            assert_eq!(Names::old(&name(ep), Epoch(10)), old, "{ep}");
        }
        assert!(!Names::old(&format!("{READER_FILES}abc-7"), Epoch(10)));
    }
}
