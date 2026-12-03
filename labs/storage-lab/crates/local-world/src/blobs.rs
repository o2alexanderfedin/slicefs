//! The blob space and the ref space over the files of `values` and `uploads`.

use crate::LocalWorld;
use crate::disk::{copy, io_err, read_full};
use crate::page::LIST_PAGE;
use crate::uploads::MIN_PART;
use lab_facade::{
    BlobLimits, BlobSpace, ErrorKind, Page, PutCond, RefSpace, Result, StoreError, UploadId,
    Version, names,
};
use std::os::unix::fs::FileExt;

const MAX_PUT: u64 = 5 << 30;
const MAX_PARTS: u32 = 10_000;
/// The largest value of a ref.
const MAX_REF: u64 = 16 << 20;

fn no(op: &'static str, why: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Unsupported, op, why)
}

fn check_part(op: &'static str, number: u32, len: u64) -> Result<()> {
    if !(1..=MAX_PARTS).contains(&number) {
        return Err(no(op, "the part number is not in the limits"));
    }
    check_size(op, len)
}

fn check_size(op: &'static str, len: u64) -> Result<()> {
    if len > MAX_PUT {
        return Err(no(op, "too many bytes for one call"));
    }
    Ok(())
}

/// The limits of S3. A key of more than 1024 bytes gives Unsupported.
impl BlobSpace for LocalWorld {
    fn limits(&self) -> BlobLimits {
        BlobLimits {
            max_put_bytes: MAX_PUT,
            min_part_bytes: MIN_PART,
            max_parts: MAX_PARTS,
            list_page: LIST_PAGE,
        }
    }

    fn put(&self, key: &str, data: &[u8], cond: PutCond<'_>) -> Result<Version> {
        let op = "put";
        let name = match cond {
            PutCond::Always => names::REQ_PUT,
            _ => names::REQ_CAS,
        };
        self.meter.add(name, 1);
        check_size(op, data.len() as u64)?;
        let wrote = || self.wrote(data.len());
        self.shared.blobs.put(self.cx(), op, key, data, cond, wrote)
    }

    fn head(&self, key: &str) -> Result<Option<(u64, Version)>> {
        let op = "head";
        self.meter.add(names::REQ_HEAD, 1);
        let Some(open) = self.shared.blobs.open(op, key)? else {
            return Ok(None);
        };
        let v = self.shared.blobs.version_of(op, key, &open)?;
        Ok(Some((open.len, v)))
    }

    fn get_range(&self, key: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "get_range";
        self.meter.add(names::REQ_GET, 1);
        let open = self.shared.blobs.open(op, key)?;
        let open = open.ok_or(StoreError::new(ErrorKind::NotFound, op))?;
        let n = open.len.saturating_sub(off).min(buf.len() as u64) as usize;
        if n > 0 {
            let buf = &mut buf[..n];
            let got = read_full(&open.file, open.at + off, buf).map_err(io_err(op))?;
            if got < n {
                return Err(StoreError::with(ErrorKind::Io, op, "the file got shorter"));
            }
        }
        self.read(n);
        Ok(n)
    }

    /// The removal is durable when the call returns.
    fn delete(&self, keys: &[&str]) -> Result<()> {
        self.meter.add(names::REQ_DELETE, 1);
        self.shared.blobs.delete(self.cx(), "delete", keys)
    }

    fn list(
        &self,
        prefix: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<(String, u64)>> {
        self.meter.add(names::REQ_LIST, 1);
        self.shared.blobs.list("list", prefix, after, limit)
    }

    fn upload_begin(&self, key: &str) -> Result<UploadId> {
        self.meter.add(names::REQ_UPLOAD, 1);
        self.shared.uploads.begin(self.cx(), "upload_begin", key)
    }

    fn upload_part(&self, u: &UploadId, number: u32, data: &[u8]) -> Result<Version> {
        let op = "upload_part";
        self.meter.add(names::REQ_UPLOAD, 1);
        let len = data.len() as u64;
        check_part(op, number, len)?;
        let up = self.shared.uploads.get(op, u)?;
        let v = up.add(self.cx(), op, number, len, |f, at| f.write_all_at(data, at))?;
        self.wrote(data.len());
        Ok(v)
    }

    /// Copies the bytes on the host, with a small buffer. They do not count
    /// as payload of a write call.
    fn upload_copy_part(
        &self,
        u: &UploadId,
        number: u32,
        src: &str,
        off: u64,
        len: u64,
    ) -> Result<Version> {
        let op = "upload_copy_part";
        self.meter.add(names::REQ_UPLOAD, 1);
        check_part(op, number, len)?;
        let up = self.shared.uploads.get(op, u)?;
        let src = self.shared.blobs.open(op, src)?;
        let src = src.ok_or(StoreError::new(ErrorKind::NotFound, op))?;
        if off.checked_add(len).is_none_or(|end| end > src.len) {
            return Err(StoreError::with(ErrorKind::Io, op, "past the end"));
        }
        up.add(self.cx(), op, number, len, |f, at| {
            copy(&src.file, src.at + off, f, at, len)
        })
    }

    fn upload_complete(
        &self,
        u: &UploadId,
        parts: &[(u32, Version)],
        cond: PutCond<'_>,
    ) -> Result<Version> {
        self.meter.add(names::REQ_UPLOAD, 1);
        let s = &self.shared;
        s.uploads
            .complete(self.cx(), "upload_complete", u, parts, cond, &s.blobs)
    }

    fn upload_abort(&self, u: &UploadId) -> Result<()> {
        self.meter.add(names::REQ_UPLOAD, 1);
        self.shared.uploads.abort(self.cx(), "upload_abort", u)
    }

    fn uploads(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<(String, UploadId)>> {
        self.meter.add(names::REQ_UPLOAD, 1);
        self.shared.uploads.list("uploads", after, limit)
    }

    fn sync(&self) -> Result<()> {
        let op = "sync";
        self.meter.add(names::SYNCS, 1);
        let cx = self.cx();
        self.shared.blobs.synced.sync(cx).map_err(io_err(op))?;
        self.shared.uploads.sync(cx).map_err(io_err(op))
    }
}

/// A value of more than 16 MiB, or a key of more than 1024 bytes, gives
/// Unsupported.
impl RefSpace for LocalWorld {
    fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        let op = "get";
        self.meter.add(names::REQ_GET, 1);
        let Some(open) = self.shared.refs.open(op, key)? else {
            return Ok(None);
        };
        let v = self.shared.refs.version_of(op, key, &open)?;
        if open.len > MAX_REF {
            return Err(StoreError::with(ErrorKind::Corrupt, op, "too long"));
        }
        let mut data = vec![0; open.len as usize];
        open.file
            .read_exact_at(&mut data, open.at)
            .map_err(io_err(op))?;
        self.read(data.len());
        Ok(Some((data, v)))
    }

    fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        let op = "cas";
        self.meter.add(names::REQ_CAS, 1);
        if new.len() as u64 > MAX_REF {
            return Err(no(op, "the value is too long"));
        }
        let cond = match expected {
            None => PutCond::IfAbsent,
            Some(v) => PutCond::IfMatch(v),
        };
        let wrote = || self.wrote(new.len());
        self.shared
            .refs
            .put(self.cx(), op, key, new, cond, wrote)
            .map_err(|mut e| {
                if e.kind == ErrorKind::AlreadyExists {
                    e.kind = ErrorKind::CasConflict;
                }
                e
            })
    }

    fn sync(&self) -> Result<()> {
        self.meter.add(names::SYNCS, 1);
        let dir = &self.shared.refs.synced;
        dir.sync(self.cx()).map_err(io_err("sync"))
    }
}
