//! The contract over the spaces of a world.
//!
//! Who checks the epoch:
//! - `RefStore::cas`: the version of the value, which holds the epoch.
//! - The session reads the head at the start of every changing call, but not
//!   of `log_append`. The log is a journal of the host (D2), so there the claim
//!   of the host is enough, and no request goes out. `contract::Scratch` has
//!   the claim.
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
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const HEAD: &str = "head";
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
    let tag = match writer {
        true => format!("{WRITER_FILES}{unique}-"),
        false => format!("{READER_FILES}{unique}-"),
    };
    let scratch: Arc<dyn Scratch> = match (world.local(), world.location()) {
        (Some(_), _) => Arc::new(LocalScratch {
            world: world.clone(),
            tag,
            next: AtomicU64::new(0),
        }),
        (None, Location::Dir(dir) | Location::S3 { local: dir, .. }) => Arc::new(DirScratch {
            world: world.clone(),
            dir,
            tag,
            next: AtomicU64::new(0),
        }),
        (None, Location::Memory) => return Err(no("the world has no place for scratch files")),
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

    fn abort_older(&self, ep: Epoch) -> Result<()> {
        self.call("call.blob_abort_older");
        let b = self.blobs()?;
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = b.uploads(after.as_deref(), ITEMS)?;
            for (key, up) in &page.items {
                if id_of(key).is_some_and(|id| u64::from(id.epoch) < ep.0) {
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
            match b.get_range(&key(r.id), r.off, &mut buf) {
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
            out.push(self.blobs()?.head(&key(*id))?.map(|(n, _)| n));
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
        let page = b.list(PACKS, after, b.limits().list_page.max(1))?;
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
        self.ref_space()?.get(HEAD)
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
/// The end of the name of a claim.
const CLAIM: &str = "claim";

fn short() -> StoreError {
    StoreError::with(ErrorKind::Corrupt, "scratch", "a scratch file is short")
}

/// Scratch files in the local space of the world.
struct LocalScratch {
    world: Arc<dyn World>,
    tag: String,
    next: AtomicU64,
}

impl LocalScratch {
    fn local(&self) -> Result<&dyn LocalSpace> {
        self.world.local().ok_or_else(|| gone("local"))
    }

    fn name(&self, file: u64) -> String {
        format!("{}{file}", self.tag)
    }
}

impl Scratch for LocalScratch {
    fn create(&self) -> Result<u64> {
        let file = self.next.fetch_add(1, Ordering::SeqCst);
        self.local()?.create(&self.name(file))?;
        Ok(file)
    }

    fn write(&self, file: u64, off: u64, data: &[u8]) -> Result<()> {
        self.local()?.write_at(&self.name(file), off, data)
    }

    fn read(&self, file: u64, off: u64, buf: &mut [u8]) -> Result<()> {
        let n = self.local()?.read_at(&self.name(file), off, buf)?;
        match n == buf.len() {
            true => Ok(()),
            false => Err(short()),
        }
    }

    fn remove(&self, file: u64) {
        if let Some(l) = self.world.local() {
            let _ = l.remove(&self.name(file));
        }
    }

    fn clean(&self) -> Result<()> {
        let l = self.local()?;
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = l.list(WRITER_FILES, after.as_deref(), ITEMS)?;
            for name in page.items.iter().filter(|n| !n.starts_with(&self.tag)) {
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

    fn claim(&self) -> Result<()> {
        self.local()?.create(&format!("{}{CLAIM}", self.tag))
    }

    fn claimed(&self) -> Result<bool> {
        match self.local()?.len(&format!("{}{CLAIM}", self.tag)) {
            Ok(_) => Ok(true),
            Err(e) if e.kind == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// Scratch files in a real directory, for a world with no local space. The
/// path stays inside this implementation (R3).
struct DirScratch {
    world: Arc<dyn World>,
    dir: PathBuf,
    tag: String,
    next: AtomicU64,
}

impl DirScratch {
    fn path(&self, file: u64) -> PathBuf {
        self.dir.join(format!("{}{file}", self.tag))
    }

    /// These bytes go around the spaces of the world.
    fn count(&self, name: &'static str, n: usize) {
        self.world.meter().add(name, n as u64);
        self.world.meter().max(names::MAX_CALL_BYTES, n as u64);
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
        let file = self.next.fetch_add(1, Ordering::SeqCst);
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
        f.read_exact_at(buf, off).map_err(|_| short())?;
        self.count(names::READ_BYTES, buf.len());
        Ok(())
    }

    fn remove(&self, file: u64) {
        let _ = fs::remove_file(self.path(file));
    }

    fn clean(&self) -> Result<()> {
        fs::create_dir_all(&self.dir).map_err(io)?;
        for e in fs::read_dir(&self.dir).map_err(io)? {
            let e = e.map_err(io)?;
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(WRITER_FILES) && !name.starts_with(&self.tag) {
                match fs::remove_file(e.path()) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    r => r.map_err(io)?,
                }
            }
        }
        Ok(())
    }

    fn claim(&self) -> Result<()> {
        fs::create_dir_all(&self.dir).map_err(io)?;
        let path = self.dir.join(format!("{}{CLAIM}", self.tag));
        fs::File::create_new(path).map_err(io)?;
        Ok(())
    }

    fn claimed(&self) -> Result<bool> {
        let path = self.dir.join(format!("{}{CLAIM}", self.tag));
        path.try_exists().map_err(io)
    }
}
