//! Local files, always `DirtyWindow`, with the rules of the memory mock of
//! the product:
//! - A sync of a file saves the bytes since the last sync, and its length. A
//!   failed sync marks the bytes clean: a later sync does not save them.
//! - A new name and a rename are durable after `sync_dir`. A failed
//!   `sync_dir` marks them clean in the same way.
//! - A removal is durable at once, also of a file with a rename that is not
//!   durable.
//!
//! A punch and a new length are changes of bytes: a crash before a sync
//! undoes them. A torn write tells the caller Ok; a crash before the next
//! good sync shows a prefix of it.

use crate::extents::{Extents, end_of};
use crate::faults::Cond;
use crate::table::Table;
use crate::{FaultWorld, State};
use lab_facade::{ErrorKind, Fault, LocalSpace, Page, Result, Space, StoreError};
use std::ops::Bound;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Default)]
pub(crate) struct LocalFile {
    pub now: Extents,
    pub durable: Extents,
    /// The ranges that changed since the last sync.
    dirty: Vec<(u64, u64)>,
}

impl LocalFile {
    fn changed(&mut self, a: u64, b: u64) {
        match self.dirty.last_mut() {
            // Writes in order make one range.
            Some(last) if last.1 == a => last.1 = b,
            _ => self.dirty.push((a, b)),
        }
    }
}

type FileRef = Arc<Mutex<LocalFile>>;

#[derive(Default)]
pub(crate) struct Local {
    /// A file has one current name.
    pub names: Table<String, FileRef>,
}

impl Local {
    pub fn crash(&mut self) {
        self.names.crash();
        for (_, f) in self.names.range(Bound::Unbounded) {
            let mut f = f.lock().unwrap();
            f.now = f.durable.clone();
            f.dirty.clear();
        }
    }

    fn file(&self, op: &'static str, name: &str) -> Result<FileRef> {
        let found = self.names.get(name).cloned();
        found.ok_or(StoreError::new(ErrorKind::NotFound, op))
    }
}

impl FaultWorld {
    fn local_step(&self, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let mut s = self.step(Space::Local, op)?;
        s.fail(Space::Local, op, Cond::None)?;
        Ok(s)
    }

    fn local_look(&self, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let mut s = self.look(Space::Local, op)?;
        s.fail(Space::Local, op, Cond::None)?;
        Ok(s)
    }
}

impl LocalSpace for FaultWorld {
    fn create(&self, name: &str) -> Result<()> {
        let op = "create";
        let mut s = self.local_step(op)?;
        let files = &mut s.local.names;
        if files.get(name).is_some() {
            return Err(StoreError::new(ErrorKind::AlreadyExists, op));
        }
        files.set(name.to_string(), Some(FileRef::default()), false);
        Ok(())
    }

    fn write_at(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        let op = "write_at";
        let mut s = self.local_step(op)?;
        let file = s.local.file(op, name)?;
        let mut f = file.lock().unwrap();
        if data.is_empty() {
            return Ok(());
        }
        let end = end_of(op, off, data.len() as u64)?;
        s.grow(op, end.saturating_sub(f.now.len()))?;
        let torn = s.take(Space::Local, op, Fault::TornWrite);
        let bytes = s.payload.keep(data)?;
        self.wrote(data.len());
        f.now.write(off, &bytes);
        f.changed(off, end);
        if torn {
            let cut = s.rng.below(bytes.len());
            if cut > 0 {
                f.durable.write(off, &bytes.slice(0, cut));
            }
        }
        Ok(())
    }

    fn read_at(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "read_at";
        let mut s = self.local_look(op)?;
        let file = s.local.file(op, name)?;
        let n = s.payload.read(&file.lock().unwrap().now, off, buf)?;
        s.corrupt(Space::Local, op, &mut buf[..n]);
        self.read(n);
        Ok(n)
    }

    fn len(&self, name: &str) -> Result<u64> {
        let op = "len";
        let s = self.local_look(op)?;
        let file = s.local.file(op, name)?;
        let len = file.lock().unwrap().now.len();
        Ok(len)
    }

    fn set_len(&self, name: &str, len: u64) -> Result<()> {
        let op = "set_len";
        let mut s = self.local_step(op)?;
        let file = s.local.file(op, name)?;
        let mut f = file.lock().unwrap();
        let old = f.now.len();
        s.grow(op, len.saturating_sub(old))?;
        f.now.set_len(len);
        if len < old {
            // A later growth shows zeros here, and a sync must save them.
            f.changed(len, old);
        }
        Ok(())
    }

    fn sync(&self, name: &str) -> Result<()> {
        let op = "sync";
        let mut s = self.sync_step(Space::Local, op)?;
        let file = s.local.file(op, name)?;
        let mut f = file.lock().unwrap();
        let dirty = std::mem::take(&mut f.dirty);
        if s.take(Space::Local, op, Fault::SyncFails) {
            return Err(StoreError::new(ErrorKind::Io, op));
        }
        let LocalFile { now, durable, .. } = &mut *f;
        durable.set_len(now.len());
        for (a, b) in dirty {
            durable.copy(now, a, b);
        }
        Ok(())
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        let op = "rename";
        let mut s = self.local_step(op)?;
        let file = s.local.file(op, from)?;
        if from != to {
            let files = &mut s.local.names;
            files.set(from.to_string(), None, false);
            files.set(to.to_string(), Some(file), false);
        }
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<()> {
        let op = "remove";
        let mut s = self.local_step(op)?;
        let file = s.local.file(op, name)?;
        let files = &mut s.local.names;
        files.remove(name);
        files.drop_durable(|f| Arc::ptr_eq(f, &file));
        Ok(())
    }

    fn punch(&self, name: &str, off: u64, len: u64) -> Result<()> {
        let op = "punch";
        let s = self.local_step(op)?;
        let file = s.local.file(op, name)?;
        let mut f = file.lock().unwrap();
        let end = off.saturating_add(len).min(f.now.len());
        if off < end {
            f.now.clear(off, end);
            f.changed(off, end);
        }
        Ok(())
    }

    fn list(&self, prefix: &str, after: Option<&[u8]>, limit: usize) -> Result<Page<String>> {
        let s = self.local_look("list")?;
        let files = &s.local.names;
        let (items, more) = files.page(prefix, after, s.page(limit), |k, _| k.clone());
        let last = items.last().filter(|_| more);
        let next = last.map(|k| k.clone().into_bytes());
        Ok(Page { items, next })
    }

    fn sync_dir(&self) -> Result<()> {
        let op = "sync_dir";
        let mut s = self.sync_step(Space::Local, op)?;
        if s.take(Space::Local, op, Fault::SyncFails) {
            s.local.names.sync_failed();
            return Err(StoreError::new(ErrorKind::Io, op));
        }
        s.local.names.sync();
        Ok(())
    }
}
