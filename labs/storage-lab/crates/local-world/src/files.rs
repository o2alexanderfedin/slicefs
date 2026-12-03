//! Local files. A file holds only its own bytes, with no header.
//!
//! Open files stay open. So a write error that the kernel finds late is seen
//! by the next sync, and a sync that failed is never forgotten while the file
//! has its name. Up to [`KEPT`] files are open; after that a file with no
//! unsynced write is closed, or one is synced and closed.

use crate::LocalWorld;
use crate::disk::{Cx, Synced, io_err, missing, open_rw, punch_hole, read_full};
use crate::name::{key_of, last, plain_name};
use crate::page::{self, LIST_PAGE};
use crate::values::too_long;
use lab_facade::{ErrorKind, LocalSpace, Page, Result, StoreError, names};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// The files that stay open.
const KEPT: usize = 64;

type OpenFiles = HashMap<String, Arc<Synced>>;

pub(crate) struct Files {
    dir: PathBuf,
    synced: Synced,
    /// Held for each change of a name.
    open: Mutex<OpenFiles>,
}

fn not_found(op: &'static str) -> StoreError {
    StoreError::new(ErrorKind::NotFound, op)
}

/// Closes files until there is room. A file in use stays.
fn make_room(cx: Cx<'_>, open: &mut OpenFiles) {
    if open.len() < KEPT {
        return;
    }
    let free = |f: &Arc<Synced>| Arc::strong_count(f) == 1;
    let dirty = |f: &Arc<Synced>| f.dirty.load(Ordering::SeqCst);
    let clean = open.iter().find(|(_, f)| free(f) && !dirty(f));
    let name = match clean {
        Some((name, _)) => Some(name.clone()),
        // A file whose sync fails stays open and keeps the failure.
        None => open
            .iter()
            .find(|(_, f)| free(f) && f.sync(cx).is_ok())
            .map(|(name, _)| name.clone()),
    };
    if let Some(name) = name {
        open.remove(&name);
    }
}

/// Writes zeros. The range is in the file and small.
fn zeros(f: &File, from: u64, to: u64) -> io::Result<()> {
    f.write_all_at(&vec![0; (to - from) as usize], from)
}

impl Files {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        Ok(Files {
            synced: Synced::dir(&dir)?,
            dir,
            open: Mutex::new(HashMap::new()),
        })
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        Some(self.dir.join(plain_name(name)?))
    }

    /// An open file.
    fn file(&self, cx: Cx<'_>, op: &'static str, name: &str) -> Result<Arc<Synced>> {
        let path = self.path(name).ok_or_else(|| not_found(op))?;
        let mut open = self.open.lock().unwrap();
        if let Some(f) = open.get(name) {
            return Ok(f.clone());
        }
        let file = match open_rw(&path, false) {
            Err(e) if missing(&e) => return Err(not_found(op)),
            r => r.map_err(io_err(op))?,
        };
        make_room(cx, &mut open);
        let file = Arc::new(Synced::new(file));
        open.insert(name.to_string(), file.clone());
        Ok(file)
    }

    fn create(&self, cx: Cx<'_>, op: &'static str, name: &str) -> Result<()> {
        let path = self.path(name).ok_or_else(|| too_long(op))?;
        let mut open = self.open.lock().unwrap();
        let file = match open_rw(&path, true) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return Err(StoreError::new(ErrorKind::AlreadyExists, op));
            }
            r => r.map_err(io_err(op))?,
        };
        make_room(cx, &mut open);
        open.insert(name.to_string(), Arc::new(Synced::new(file)));
        Ok(())
    }

    fn rename(&self, op: &'static str, from: &str, to: &str) -> Result<()> {
        let old = self.path(from).ok_or_else(|| not_found(op))?;
        let new = self.path(to).ok_or_else(|| too_long(op))?;
        let mut open = self.open.lock().unwrap();
        match fs::rename(old, new) {
            Err(e) if missing(&e) => return Err(not_found(op)),
            r => r.map_err(io_err(op))?,
        }
        if from != to {
            open.remove(to);
            if let Some(f) = open.remove(from) {
                open.insert(to.to_string(), f);
            }
        }
        Ok(())
    }

    fn remove(&self, cx: Cx<'_>, op: &'static str, name: &str) -> Result<()> {
        let path = self.path(name).ok_or_else(|| not_found(op))?;
        {
            let mut open = self.open.lock().unwrap();
            match fs::remove_file(path) {
                Err(e) if missing(&e) => return Err(not_found(op)),
                r => r.map_err(io_err(op))?,
            }
            open.remove(name);
        }
        self.synced.sync(cx).map_err(io_err(op))
    }
}

/// Writes all bytes. NoSpace means that nothing changed, so it is only for a
/// failure before the first byte.
fn write_all(op: &'static str, f: &File, off: u64, data: &[u8]) -> Result<()> {
    let mut n = 0;
    while n < data.len() {
        match f.write_at(&data[n..], off + n as u64) {
            Ok(0) => return Err(StoreError::with(ErrorKind::Io, op, "wrote nothing")),
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if n == 0 => return Err(io_err(op)(e)),
            Err(e) => return Err(StoreError::with(ErrorKind::Io, op, e)),
        }
    }
    Ok(())
}

impl LocalSpace for LocalWorld {
    fn create(&self, name: &str) -> Result<()> {
        self.shared.files.create(self.cx(), "create", name)
    }

    fn write_at(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        let op = "write_at";
        let f = self.shared.files.file(self.cx(), op, name)?;
        if data.is_empty() {
            return Ok(());
        }
        if off
            .checked_add(data.len() as u64)
            .is_none_or(|e| e > i64::MAX as u64)
        {
            return Err(StoreError::with(ErrorKind::Io, op, "past the end"));
        }
        let _shared = f.shape.read().unwrap();
        let done = write_all(op, &f.file, off, data);
        // A part can be there after a failure too. The file has a user, so
        // nobody closes it between the write and this line.
        f.dirty.store(true, Ordering::SeqCst);
        done?;
        self.wrote(data.len());
        Ok(())
    }

    fn read_at(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "read_at";
        let f = self.shared.files.file(self.cx(), op, name)?;
        // The system takes no larger offset, and no file is so long.
        let n = match i64::try_from(off) {
            Ok(_) => read_full(&f.file, off, buf).map_err(io_err(op))?,
            Err(_) => 0,
        };
        self.read(n);
        Ok(n)
    }

    fn len(&self, name: &str) -> Result<u64> {
        let f = self.shared.files.file(self.cx(), "len", name)?;
        Ok(f.file.metadata().map_err(io_err("len"))?.len())
    }

    fn set_len(&self, name: &str, len: u64) -> Result<()> {
        let op = "set_len";
        let f = self.shared.files.file(self.cx(), op, name)?;
        let _alone = f.shape.write().unwrap();
        f.file.set_len(len).map_err(io_err(op))?;
        f.dirty.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn sync(&self, name: &str) -> Result<()> {
        let op = "sync";
        self.meter.add(names::SYNCS, 1);
        let f = self.shared.files.file(self.cx(), op, name)?;
        f.sync(self.cx()).map_err(io_err(op))
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.shared.files.rename("rename", from, to)
    }

    fn remove(&self, name: &str) -> Result<()> {
        self.shared.files.remove(self.cx(), "remove", name)
    }

    /// Frees the whole blocks of the range and writes zeros to the rest.
    /// Unsupported on a file system that cannot free a range.
    fn punch(&self, name: &str, off: u64, len: u64) -> Result<()> {
        let op = "punch";
        let f = self.shared.files.file(self.cx(), op, name)?;
        let _alone = f.shape.write().unwrap();
        let meta = f.file.metadata().map_err(io_err(op))?;
        let end = off.saturating_add(len).min(meta.len());
        if off >= end {
            return Ok(());
        }
        let block = meta.blksize().max(4096);
        let (a, b) = (off.next_multiple_of(block), end / block * block);
        f.dirty.store(true, Ordering::SeqCst);
        let fill = || {
            if a >= b {
                return zeros(&f.file, off, end);
            }
            zeros(&f.file, off, a)?;
            zeros(&f.file, b, end)
        };
        if a < b {
            punch_hole(&f.file, a, b - a).map_err(|e| match e.raw_os_error() {
                Some(c) if c == libc::ENOTSUP || c == libc::EOPNOTSUPP => {
                    StoreError::with(ErrorKind::Unsupported, op, e)
                }
                // The kind NoSpace says that nothing changed.
                _ => StoreError::with(ErrorKind::Io, op, e),
            })?;
        }
        fill().map_err(|e| StoreError::with(ErrorKind::Io, op, e))
    }

    /// Each page reads the names of the whole directory and keeps one page
    /// of them.
    fn list(&self, prefix: &str, after: Option<&[u8]>, limit: usize) -> Result<Page<String>> {
        let start = page::start(prefix, after);
        let item = |p: &Path| {
            let key = key_of(last(p));
            Ok(key.filter(|k| k.starts_with(prefix) && page::from(&start, k)))
        };
        let limit = limit.clamp(1, LIST_PAGE);
        let (found, more) =
            page::smallest(&self.shared.files.dir, limit, item).map_err(io_err("list"))?;
        Ok(page::page(found.into_iter().collect(), more, String::clone))
    }

    fn sync_dir(&self) -> Result<()> {
        self.meter.add(names::SYNCS, 1);
        let dir = &self.shared.files.synced;
        dir.sync(self.cx()).map_err(io_err("sync_dir"))
    }
}
