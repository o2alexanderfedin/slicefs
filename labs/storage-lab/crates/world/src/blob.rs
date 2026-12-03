//! The blob space: conditional puts, pages, uploads.

use crate::extents::{Extents, end_of, past_end};
use crate::faults::Cond;
use crate::table::Table;
use crate::{FaultWorld, State, Value, version};
use lab_facade::{
    BlobLimits, BlobSpace, ErrorKind, Fault, Page, PutCond, Result, Space, StoreError, UploadId,
    Version, names,
};
use std::ops::Bound;
use std::sync::Arc;

const LIST_PAGE: usize = 1000;
const MAX_PUT: u64 = 5 << 30;
const MIN_PART: u64 = 5 << 20;
const MAX_PARTS: u32 = 10_000;

#[derive(Default)]
pub(crate) struct Blobs {
    pub table: Table<String, Value>,
    /// The uploads that are not complete: the key and the number.
    uploads: Table<(String, u64), ()>,
    /// The parts: the number of the upload and of the part.
    parts: Table<(u64, u32), Value>,
}

impl Blobs {
    pub fn crash(&mut self) {
        self.table.crash();
        self.uploads.crash();
        self.parts.crash();
    }

    /// The key and the number of an upload that is not complete.
    fn upload(&self, op: &'static str, u: &UploadId) -> Result<(String, u64)> {
        u.0.split_once('/')
            .and_then(|(n, key)| Some((key.to_string(), u64::from_str_radix(n, 16).ok()?)))
            .filter(|k| self.uploads.get(k).is_some())
            .ok_or(StoreError::new(ErrorKind::NotFound, op))
    }

    fn part_numbers(&self, upload: u64) -> Vec<u32> {
        self.parts
            .range(Bound::Included((upload, 0)))
            .take_while(|((u, _), _)| *u == upload)
            .map(|((_, n), _)| *n)
            .collect()
    }

    /// Checks the condition of a put.
    fn check(&self, op: &'static str, key: &str, cond: PutCond<'_>) -> Result<()> {
        let now = self.table.get(key);
        let kind = match cond {
            PutCond::Always => return Ok(()),
            PutCond::IfAbsent if now.is_none() => return Ok(()),
            PutCond::IfAbsent => ErrorKind::AlreadyExists,
            PutCond::IfMatch(v) if now.is_some_and(|b| version(b.version) == *v) => return Ok(()),
            PutCond::IfMatch(_) => ErrorKind::CasConflict,
        };
        Err(StoreError::new(kind, op))
    }
}

fn upload_id(key: &str, n: u64) -> UploadId {
    UploadId(format!("{n:016x}/{key}"))
}

fn no(op: &'static str, why: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Unsupported, op, why)
}

fn check_number(op: &'static str, number: u32) -> Result<()> {
    if (1..=MAX_PARTS).contains(&number) {
        Ok(())
    } else {
        Err(no(op, "the part number is not in the limits"))
    }
}

fn check_size(op: &'static str, len: u64) -> Result<()> {
    if len <= MAX_PUT {
        Ok(())
    } else {
        Err(no(op, "too many bytes for one call"))
    }
}

impl State {
    /// The most items of a page when the caller asks for `limit`.
    pub(crate) fn page(&self, limit: usize) -> usize {
        limit.clamp(1, self.list_page.unwrap_or(LIST_PAGE))
    }
}

impl FaultWorld {
    /// Keeps one part.
    fn set_part(
        &self,
        s: &mut State,
        op: &'static str,
        (upload, number): (u64, u32),
        data: Extents,
    ) -> Result<Version> {
        let v = s.new_version();
        let value = Value {
            data: Arc::new(data),
            version: v,
        };
        let parts = &mut s.blobs.parts;
        parts.set((upload, number), Some(value), self.at_once());
        s.lost(Space::Blob, op)?;
        Ok(version(v))
    }
}

impl BlobSpace for FaultWorld {
    fn limits(&self) -> BlobLimits {
        BlobLimits {
            max_put_bytes: MAX_PUT,
            min_part_bytes: MIN_PART,
            max_parts: MAX_PARTS,
            list_page: self.state().list_page.unwrap_or(LIST_PAGE),
        }
    }

    fn put(&self, key: &str, data: &[u8], cond: PutCond<'_>) -> Result<Version> {
        let op = "put";
        let mut s = self.step(Space::Blob, op)?;
        let name = match cond {
            PutCond::Always => names::REQ_PUT,
            _ => names::REQ_CAS,
        };
        self.meter.add(name, 1);
        check_size(op, data.len() as u64)?;
        s.fail(Space::Blob, op, Cond::of(cond))?;
        s.blobs.check(op, key, cond)?;
        let torn = !data.is_empty() && s.take(Space::Blob, op, Fault::TornWrite);
        if torn && self.at_once() {
            // A put on S3 is whole or absent.
            return Err(StoreError::new(ErrorKind::Transient, op));
        }
        self.wrote(data.len());
        let bytes = s.payload.keep(data);
        let shown = torn.then(|| Value {
            data: Arc::new(bytes.slice(0, s.rng.below(bytes.len()))),
            version: s.new_version(),
        });
        let v = s.new_version();
        let value = Value {
            data: Arc::new(bytes),
            version: v,
        };
        let table = &mut s.blobs.table;
        table.set(key.to_string(), Some(value), self.at_once());
        if let Some(t) = shown {
            table.set_durable(key, t);
        }
        s.lost(Space::Blob, op)?;
        Ok(version(v))
    }

    fn head(&self, key: &str) -> Result<Option<(u64, Version)>> {
        let mut s = self.look(Space::Blob, "head")?;
        self.meter.add(names::REQ_HEAD, 1);
        s.fail(Space::Blob, "head", Cond::None)?;
        let found = s.blobs.table.get(key);
        Ok(found.map(|b| (b.data.len(), version(b.version))))
    }

    fn get_range(&self, key: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "get_range";
        let mut s = self.look(Space::Blob, op)?;
        self.meter.add(names::REQ_GET, 1);
        s.fail(Space::Blob, op, Cond::None)?;
        let Some(b) = s.blobs.table.get(key) else {
            return Err(StoreError::new(ErrorKind::NotFound, op));
        };
        let n = s.payload.read(&b.data, off, buf);
        s.corrupt(Space::Blob, op, &mut buf[..n]);
        self.read(n);
        Ok(n)
    }

    fn delete(&self, keys: &[&str]) -> Result<()> {
        let op = "delete";
        let mut s = self.step(Space::Blob, op)?;
        self.meter.add(names::REQ_DELETE, 1);
        s.fail(Space::Blob, op, Cond::None)?;
        for k in keys {
            s.blobs.table.remove(*k);
        }
        s.lost(Space::Blob, op)
    }

    fn list(
        &self,
        prefix: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<(String, u64)>> {
        let op = "list";
        let mut s = self.look(Space::Blob, op)?;
        self.meter.add(names::REQ_LIST, 1);
        s.fail(Space::Blob, op, Cond::None)?;
        let limit = s.page(limit);
        // The token is the last name of the page before.
        let start = match after.map(String::from_utf8_lossy) {
            Some(t) if t.as_ref() >= prefix => Bound::Excluded(t.into_owned()),
            _ => Bound::Included(prefix.to_string()),
        };
        let mut found = s
            .blobs
            .table
            .range(start)
            .take_while(|(k, _)| k.starts_with(prefix));
        let mut items: Vec<(String, u64)> = found
            .by_ref()
            .take(limit)
            .map(|(k, b)| (k.clone(), b.data.len()))
            .collect();
        let more = found.next().is_some();
        drop(found);
        let mut last = items.last().filter(|_| more).map(|(k, _)| k.clone());
        if s.distort(Space::Blob, op, &mut items, limit) {
            last = items.last().map(|(k, _)| k.clone());
        }
        Ok(Page {
            items,
            next: last.map(String::into_bytes),
        })
    }

    fn upload_begin(&self, key: &str) -> Result<UploadId> {
        let op = "upload_begin";
        let mut s = self.step(Space::Blob, op)?;
        self.meter.add(names::REQ_UPLOAD, 1);
        s.fail(Space::Blob, op, Cond::None)?;
        let n = s.new_version();
        let uploads = &mut s.blobs.uploads;
        uploads.set((key.to_string(), n), Some(()), self.at_once());
        s.lost(Space::Blob, op)?;
        Ok(upload_id(key, n))
    }

    fn upload_part(&self, u: &UploadId, number: u32, data: &[u8]) -> Result<Version> {
        let op = "upload_part";
        let mut s = self.step(Space::Blob, op)?;
        self.meter.add(names::REQ_UPLOAD, 1);
        check_number(op, number)?;
        check_size(op, data.len() as u64)?;
        s.fail(Space::Blob, op, Cond::None)?;
        let (_, upload) = s.blobs.upload(op, u)?;
        self.wrote(data.len());
        let bytes = s.payload.keep(data);
        self.set_part(&mut s, op, (upload, number), bytes)
    }

    fn upload_copy_part(
        &self,
        u: &UploadId,
        number: u32,
        src: &str,
        off: u64,
        len: u64,
    ) -> Result<Version> {
        let op = "upload_copy_part";
        let mut s = self.step(Space::Blob, op)?;
        self.meter.add(names::REQ_UPLOAD, 1);
        check_number(op, number)?;
        check_size(op, len)?;
        let end = end_of(op, off, len)?;
        s.fail(Space::Blob, op, Cond::None)?;
        let (_, upload) = s.blobs.upload(op, u)?;
        let Some(b) = s.blobs.table.get(src) else {
            return Err(StoreError::new(ErrorKind::NotFound, op));
        };
        if end > b.data.len() {
            return Err(past_end(op));
        }
        let bytes = b.data.slice(off, len);
        self.set_part(&mut s, op, (upload, number), bytes)
    }

    fn upload_complete(
        &self,
        u: &UploadId,
        parts: &[(u32, Version)],
        cond: PutCond<'_>,
    ) -> Result<Version> {
        let op = "upload_complete";
        let mut s = self.step(Space::Blob, op)?;
        self.meter.add(names::REQ_UPLOAD, 1);
        s.fail(Space::Blob, op, Cond::of(cond))?;
        let (key, upload) = s.blobs.upload(op, u)?;
        if parts.is_empty() || !parts.is_sorted_by(|a, b| a.0 < b.0) {
            return Err(no(op, "there is no part, or the parts are not in order"));
        }
        let mut data = Extents::default();
        for (i, (number, v)) in parts.iter().enumerate() {
            let part = s
                .blobs
                .parts
                .get(&(upload, *number))
                .filter(|p| version(p.version) == *v)
                .ok_or(StoreError::new(ErrorKind::NotFound, op))?;
            if i + 1 < parts.len() && part.data.len() < MIN_PART {
                return Err(no(op, "a part that is not the last one is too small"));
            }
            data.append(&part.data);
        }
        s.blobs.check(op, &key, cond)?;
        let v = s.new_version();
        let value = Value {
            data: Arc::new(data),
            version: v,
        };
        // The blob comes and the upload goes as one change.
        let at_once = self.at_once();
        for n in s.blobs.part_numbers(upload) {
            s.blobs.parts.set((upload, n), None, at_once);
        }
        s.blobs.uploads.set((key.clone(), upload), None, at_once);
        s.blobs.table.set(key, Some(value), at_once);
        s.lost(Space::Blob, op)?;
        Ok(version(v))
    }

    fn upload_abort(&self, u: &UploadId) -> Result<()> {
        let op = "upload_abort";
        let mut s = self.step(Space::Blob, op)?;
        self.meter.add(names::REQ_UPLOAD, 1);
        s.fail(Space::Blob, op, Cond::None)?;
        let id = s.blobs.upload(op, u)?;
        for n in s.blobs.part_numbers(id.1) {
            s.blobs.parts.remove(&(id.1, n));
        }
        s.blobs.uploads.remove(&id);
        s.lost(Space::Blob, op)
    }

    fn uploads(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<(String, UploadId)>> {
        let op = "uploads";
        let mut s = self.look(Space::Blob, op)?;
        self.meter.add(names::REQ_UPLOAD, 1);
        s.fail(Space::Blob, op, Cond::None)?;
        // The token is the last upload of the page before.
        let start = match after {
            None => Bound::Unbounded,
            Some(t) => {
                let t = String::from_utf8_lossy(t);
                let (n, key) = t.split_once('/').ok_or(no(op, "not a token"))?;
                let n = u64::from_str_radix(n, 16).map_err(|_| no(op, "not a token"))?;
                Bound::Excluded((key.to_string(), n))
            }
        };
        let mut found = s.blobs.uploads.range(start);
        let items: Vec<(String, UploadId)> = found
            .by_ref()
            .take(s.page(limit))
            .map(|((key, n), ())| (key.clone(), upload_id(key, *n)))
            .collect();
        let more = found.next().is_some();
        let last = items.last().filter(|_| more);
        let next = last.map(|(_, u)| u.0.clone().into_bytes());
        Ok(Page { items, next })
    }

    fn sync(&self) -> Result<()> {
        let mut s = self.sync_step(Space::Blob, "sync")?;
        if s.take(Space::Blob, "sync", Fault::SyncFails) {
            s.blobs.table.sync_failed();
            s.blobs.uploads.sync_failed();
            s.blobs.parts.sync_failed();
            return Err(StoreError::new(ErrorKind::Io, "sync"));
        }
        s.blobs.table.sync();
        s.blobs.uploads.sync();
        s.blobs.parts.sync();
        Ok(())
    }
}
