//! A world on a real directory: blobs, refs, a log and local files on
//! `std::fs`, with no memory map. It is for correctness work and for runs of
//! candidates; it is no candidate.
//!
//! # Where the bytes are
//!
//! All files of the world are below `<dir>/spaces`. A candidate may use other
//! names in `<dir>`. The modules say how each space uses its files. Blobs and
//! refs are one file each, so a candidate with many small objects pays for
//! many files.
//!
//! # Threads, handles, processes
//!
//! All handles on one directory in one process share one state, so a create
//! if absent and a compare and swap are atomic over all of them. One process
//! has the directory at a time: the first handle takes the lock of
//! `<dir>/spaces/lock`, and an open in another process fails with Io until
//! the last handle is gone or the process ends. The lock is advisory: it
//! stops this crate only. It can have no effect on a network file system.
//!
//! # Durability
//!
//! Every space is `DirtyWindow`.
//!
//! - A blob and a ref are synced before they get their name. The name is
//!   durable after the `sync` of the space.
//! - A `delete` of blobs, an `upload_complete`, an `upload_abort`, a `remove`
//!   and a `drop_before` are durable when they return. This is more than the
//!   facade asks for `delete` and the uploads; it is what the fault world
//!   does for a removal.
//! - A sync that fails gives Io. The kernel can call the lost bytes clean, so
//!   a later sync of the same file or directory fails too, until the file is
//!   removed. This is stricter than the facade, which lets a later sync work:
//!   here a new write of the same bytes does not help. A log that failed takes
//!   no record. After such a failure the process keeps the shared state of the
//!   directory: a later open in this process does not forget the failure. A
//!   new process starts with what the disk has.
//! - A rename counts on a file system that makes it one atomic change.
//!
//! [`World::crash`] does nothing here, so a test in one process cannot see a
//! missing sync.
//!
//! # Faults
//!
//! [`World::faults`] is `None`, as the facade says for real storage; the
//! conformance suite takes a world with `Some` for a fault world.

mod backend;
mod blobs;
mod disk;
mod files;
mod log;
mod name;
mod page;
#[cfg(test)]
mod tests;
mod uploads;
mod values;

pub use backend::local_backend;
pub use disk::FS_SYNCS;

use disk::{Cx, Disk, io_err, make_dir};
use files::Files;
use lab_facade::{
    BlobSpace, CrashModel, Device, DirMarks, ErrorKind, Faults, KvSpace, LocalSpace, Location,
    LogSpace, Marks, Meter, RefSpace, Result, Space, StoreError, World, names,
};
use log::Log;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use uploads::Uploads;
use values::Values;

/// What the handles on one directory share.
struct Shared {
    disk: Disk,
    blobs: Values,
    refs: Values,
    uploads: Uploads,
    log: Log,
    files: Files,
    /// Open and locked.
    lock: File,
}

/// The state and the number of the handles of each directory. The key is the
/// device and the number of the lock file, which is open all the time.
type Opened = BTreeMap<(u64, u64), (Arc<Shared>, usize)>;

static OPENED: Mutex<Opened> = Mutex::new(BTreeMap::new());

/// A panic while it was held changed nothing.
fn opened() -> MutexGuard<'static, Opened> {
    OPENED.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn open(lock: File, root: &Path, sync: bool, meter: &Meter) -> Result<Self> {
        let op = "open";
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let why = "another process has the directory, or a sync of an open failed";
                return Err(StoreError::with(ErrorKind::Io, op, why));
            }
            Err(TryLockError::Error(e)) => return Err(io_err(op)(e)),
        }
        let io = io_err(op);
        let dirs = ["tmp", "blobs", "refs", "uploads", "log", "local"].map(|d| root.join(d));
        for d in &dirs {
            match fs::create_dir(d) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                r => r.map_err(&io)?,
            }
        }
        if sync {
            // Always: the process that made the names can have ended before
            // it synced them.
            let name = |d: &Path| File::open(d).and_then(|f| f.sync_all());
            name(root).map_err(&io)?;
            name(root.parent().unwrap_or(root)).map_err(&io)?;
        }
        let [tmp, blobs, refs, uploads, log, local] = dirs;
        let disk = Disk::new(tmp, sync).map_err(&io)?;
        let cx = Cx { disk: &disk, meter };
        let log = Log::open(cx, log).inspect_err(|_| {
            if disk.poisoned.load(Ordering::SeqCst) {
                // A second open could take the lost bytes for saved ones. So
                // this process keeps the lock until it ends.
                std::mem::forget(lock.try_clone());
            }
        })?;
        Ok(Shared {
            blobs: Values::new(blobs).map_err(&io)?,
            refs: Values::new(refs).map_err(&io)?,
            uploads: Uploads::new(uploads).map_err(&io)?,
            log,
            files: Files::new(local).map_err(&io)?,
            disk,
            lock,
        })
    }
}

/// A handle on the world. Each handle has its own counters.
pub struct LocalWorld {
    dir: PathBuf,
    key: (u64, u64),
    shared: Arc<Shared>,
    meter: Meter,
    marks: DirMarks,
}

impl LocalWorld {
    /// Opens the world of a directory, and makes it when it is not there. The
    /// first handle of a process drops temporary files, cuts a torn log tail
    /// and gives Corrupt when the log is damaged.
    pub fn open(dir: &Path) -> Result<Arc<LocalWorld>> {
        Self::open_as(dir, true)
    }

    /// As [`LocalWorld::open`], but nothing is synced and nothing is durable.
    /// It is for fast tests only, never for a measurement. All handles of a
    /// directory must be of one kind.
    pub fn open_unsynced(dir: &Path) -> Result<Arc<LocalWorld>> {
        Self::open_as(dir, false)
    }

    fn open_as(dir: &Path, sync: bool) -> Result<Arc<LocalWorld>> {
        let io = io_err("open");
        let root = dir.join("spaces");
        make_dir(&root, sync).map_err(&io)?;
        let meter = Meter::default();
        let mut opened = opened();
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("lock"))
            .map_err(&io)?;
        let meta = lock.metadata().map_err(&io)?;
        let key = (meta.dev(), meta.ino());
        let shared = match opened.get_mut(&key) {
            Some((shared, _)) if shared.disk.sync != sync => {
                let why = "the directory is open with the other kind of sync";
                return Err(StoreError::with(ErrorKind::Io, "open", why));
            }
            Some((shared, handles)) => {
                *handles += 1;
                shared.clone()
            }
            None => {
                let shared = Arc::new(Shared::open(lock, &root, sync, &meter)?);
                opened.insert(key, (shared.clone(), 1));
                shared
            }
        };
        Ok(Arc::new(LocalWorld {
            dir: dir.to_path_buf(),
            key,
            shared,
            meter,
            marks: DirMarks::new(&root.join("marks")),
        }))
    }

    fn cx(&self) -> Cx<'_> {
        Cx {
            disk: &self.shared.disk,
            meter: &self.meter,
        }
    }

    fn wrote(&self, n: usize) {
        self.meter.add(names::WRITE_BYTES, n as u64);
        self.meter.max(names::MAX_CALL_BYTES, n as u64);
    }

    fn read(&self, n: usize) {
        self.meter.add(names::READ_BYTES, n as u64);
        self.meter.max(names::MAX_CALL_BYTES, n as u64);
    }
}

impl Drop for LocalWorld {
    fn drop(&mut self) {
        let mut opened = opened();
        if let Some((_, handles)) = opened.get_mut(&self.key) {
            *handles -= 1;
            if *handles == 0 && !self.shared.disk.poisoned.load(Ordering::SeqCst) {
                opened.remove(&self.key);
                // Now, and not when the file closes: the next open must not
                // find the lock taken.
                let _ = self.shared.lock.unlock();
            }
        }
    }
}

impl World for LocalWorld {
    fn location(&self) -> Location {
        Location::Dir(self.dir.clone())
    }

    fn crash_model(&self, _: Space) -> CrashModel {
        CrashModel::DirtyWindow
    }

    fn blobs(&self) -> Option<&dyn BlobSpace> {
        Some(self)
    }

    fn refs(&self) -> Option<&dyn RefSpace> {
        Some(self)
    }

    fn log(&self) -> Option<&dyn LogSpace> {
        Some(self)
    }

    fn local(&self) -> Option<&dyn LocalSpace> {
        Some(self)
    }

    fn device(&self) -> Option<&dyn Device> {
        None
    }

    fn kv(&self) -> Option<&dyn KvSpace> {
        None
    }

    fn faults(&self) -> Option<&dyn Faults> {
        None
    }

    fn marks(&self) -> &dyn Marks {
        &self.marks
    }

    fn meter(&self) -> &Meter {
        &self.meter
    }

    fn crash(&self) {}
}
