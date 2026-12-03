//! The spaces with a second and a third try.
//!
//! A call that gave Transient or TimedOut changed nothing, so it is made
//! again. A call that gave Ambiguous is made again only when a second call
//! does no harm. There is no wait between the tries.

use lab_facade::{
    BlobLimits, BlobSpace, ErrorKind, LogSpace, Lsn, Page, PutCond, RefSpace, Result, UploadId,
    Version,
};

/// The calls for one task.
pub(crate) const TRIES: usize = 3;

/// A space with more tries.
pub(crate) struct Retry<'a, T: ?Sized>(pub &'a T);

fn nothing_changed(k: ErrorKind) -> bool {
    matches!(k, ErrorKind::Transient | ErrorKind::TimedOut)
}

fn or_unknown(k: ErrorKind) -> bool {
    nothing_changed(k) || k == ErrorKind::Ambiguous
}

/// Calls `f` until it gives another error, or Ok, or no try is left.
fn tries<T>(again: fn(ErrorKind) -> bool, mut f: impl FnMut() -> Result<T>) -> Result<T> {
    let mut n = 1;
    loop {
        match f() {
            Err(e) if n < TRIES && again(e.kind) => n += 1,
            r => return r,
        }
    }
}

impl<'a> BlobSpace for Retry<'a, dyn BlobSpace + 'a> {
    fn limits(&self) -> BlobLimits {
        self.0.limits()
    }

    /// A second put of the same bytes does no harm. With `IfAbsent` it can
    /// give AlreadyExists for its own first try.
    fn put(&self, key: &str, data: &[u8], cond: PutCond<'_>) -> Result<Version> {
        tries(or_unknown, || self.0.put(key, data, cond))
    }

    fn head(&self, key: &str) -> Result<Option<(u64, Version)>> {
        tries(nothing_changed, || self.0.head(key))
    }

    fn get_range(&self, key: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        tries(nothing_changed, || self.0.get_range(key, off, buf))
    }

    fn delete(&self, keys: &[&str]) -> Result<()> {
        tries(or_unknown, || self.0.delete(keys))
    }

    fn list(
        &self,
        prefix: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<(String, u64)>> {
        tries(nothing_changed, || self.0.list(prefix, after, limit))
    }

    /// A lost answer leaves an upload that the next open as Writer aborts.
    fn upload_begin(&self, key: &str) -> Result<UploadId> {
        tries(or_unknown, || self.0.upload_begin(key))
    }

    fn upload_part(&self, u: &UploadId, number: u32, data: &[u8]) -> Result<Version> {
        tries(or_unknown, || self.0.upload_part(u, number, data))
    }

    fn upload_copy_part(
        &self,
        u: &UploadId,
        number: u32,
        src: &str,
        off: u64,
        len: u64,
    ) -> Result<Version> {
        tries(or_unknown, || {
            self.0.upload_copy_part(u, number, src, off, len)
        })
    }

    fn upload_complete(
        &self,
        u: &UploadId,
        parts: &[(u32, Version)],
        cond: PutCond<'_>,
    ) -> Result<Version> {
        tries(nothing_changed, || self.0.upload_complete(u, parts, cond))
    }

    fn upload_abort(&self, u: &UploadId) -> Result<()> {
        tries(or_unknown, || self.0.upload_abort(u))
    }

    fn uploads(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<(String, UploadId)>> {
        tries(nothing_changed, || self.0.uploads(after, limit))
    }

    fn sync(&self) -> Result<()> {
        tries(nothing_changed, || self.0.sync())
    }
}

impl<'a> RefSpace for Retry<'a, dyn RefSpace + 'a> {
    fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        tries(nothing_changed, || self.0.get(key))
    }

    fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        tries(nothing_changed, || self.0.cas(key, expected, new))
    }

    fn sync(&self) -> Result<()> {
        tries(nothing_changed, || self.0.sync())
    }
}

impl<'a> LogSpace for Retry<'a, dyn LogSpace + 'a> {
    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        tries(nothing_changed, || self.0.append(rec))
    }

    fn sync(&self) -> Result<()> {
        tries(nothing_changed, || self.0.sync())
    }

    /// Only a read that gave no record yet is made again.
    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        let mut n = 1;
        loop {
            let mut gave = false;
            let r = self.0.read(from, &mut |l, rec| {
                gave = true;
                f(l, rec)
            });
            match r {
                Err(e) if n < TRIES && !gave && nothing_changed(e.kind) => n += 1,
                r => return r,
            }
        }
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        tries(nothing_changed, || self.0.drop_before(l))
    }
}
