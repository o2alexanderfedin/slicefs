//! A world with a fixed extra time for each request.
//!
//! A request is a blob or ref call that the meter counts as `req_*`. A sync
//! and a look at the limits are no requests: S3 has no such request. Log,
//! local, device, key-value and fault calls pass on with no wait.

use lab_facade::{
    BlobLimits, BlobSpace, CrashModel, Device, Faults, KvSpace, LocalSpace, Location, LogSpace,
    Marks, Meter, Page, PutCond, RefSpace, Result, Space, UploadId, Version, World,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// The world.
pub struct LatencyWorld {
    inner: Arc<dyn World>,
    latency: Duration,
    on: Arc<AtomicBool>,
    waits: AtomicU64,
}

impl LatencyWorld {
    /// Adds a latency to a world.
    pub fn new(inner: Arc<dyn World>, latency: Duration) -> Arc<LatencyWorld> {
        LatencyWorld::switched(inner, latency, Arc::new(AtomicBool::new(true)))
    }

    /// Adds a latency that holds only while the switch is on.
    pub fn switched(
        inner: Arc<dyn World>,
        latency: Duration,
        on: Arc<AtomicBool>,
    ) -> Arc<LatencyWorld> {
        Arc::new(LatencyWorld {
            inner,
            latency,
            on,
            waits: AtomicU64::new(0),
        })
    }

    /// How many calls waited.
    pub fn waits(&self) -> u64 {
        self.waits.load(Ordering::SeqCst)
    }

    fn wait(&self) {
        if !self.on.load(Ordering::SeqCst) {
            return;
        }
        self.waits.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(self.latency);
    }

    // Given out only when the inner world has the space.
    fn inner_blobs(&self) -> &dyn BlobSpace {
        self.inner.blobs().expect("the world has blobs")
    }

    fn inner_refs(&self) -> &dyn RefSpace {
        self.inner.refs().expect("the world has refs")
    }
}

impl World for LatencyWorld {
    /// A candidate that uses the S3 target directly gets the latency from
    /// the target.
    fn location(&self) -> Location {
        match self.inner.location() {
            Location::S3 { mut target, local } => {
                target.latency = Some(target.latency.unwrap_or_default() + self.latency);
                Location::S3 { target, local }
            }
            other => other,
        }
    }

    fn crash_model(&self, s: Space) -> CrashModel {
        self.inner.crash_model(s)
    }

    fn blobs(&self) -> Option<&dyn BlobSpace> {
        self.inner.blobs().map(|_| -> &dyn BlobSpace { self })
    }

    fn refs(&self) -> Option<&dyn RefSpace> {
        self.inner.refs().map(|_| -> &dyn RefSpace { self })
    }

    fn log(&self) -> Option<&dyn LogSpace> {
        self.inner.log()
    }

    fn local(&self) -> Option<&dyn LocalSpace> {
        self.inner.local()
    }

    fn device(&self) -> Option<&dyn Device> {
        self.inner.device()
    }

    fn kv(&self) -> Option<&dyn KvSpace> {
        self.inner.kv()
    }

    fn faults(&self) -> Option<&dyn Faults> {
        self.inner.faults()
    }

    fn marks(&self) -> &dyn Marks {
        self.inner.marks()
    }

    fn meter(&self) -> &Meter {
        self.inner.meter()
    }

    fn crash(&self) {
        self.inner.crash();
    }
}

impl BlobSpace for LatencyWorld {
    fn limits(&self) -> BlobLimits {
        self.inner_blobs().limits()
    }

    fn put(&self, key: &str, data: &[u8], cond: PutCond<'_>) -> Result<Version> {
        self.wait();
        self.inner_blobs().put(key, data, cond)
    }

    fn head(&self, key: &str) -> Result<Option<(u64, Version)>> {
        self.wait();
        self.inner_blobs().head(key)
    }

    fn get_range(&self, key: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        self.wait();
        self.inner_blobs().get_range(key, off, buf)
    }

    fn delete(&self, keys: &[&str]) -> Result<()> {
        self.wait();
        self.inner_blobs().delete(keys)
    }

    fn list(
        &self,
        prefix: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<(String, u64)>> {
        self.wait();
        self.inner_blobs().list(prefix, after, limit)
    }

    fn upload_begin(&self, key: &str) -> Result<UploadId> {
        self.wait();
        self.inner_blobs().upload_begin(key)
    }

    fn upload_part(&self, u: &UploadId, number: u32, data: &[u8]) -> Result<Version> {
        self.wait();
        self.inner_blobs().upload_part(u, number, data)
    }

    fn upload_copy_part(
        &self,
        u: &UploadId,
        number: u32,
        src: &str,
        off: u64,
        len: u64,
    ) -> Result<Version> {
        self.wait();
        self.inner_blobs()
            .upload_copy_part(u, number, src, off, len)
    }

    fn upload_complete(
        &self,
        u: &UploadId,
        parts: &[(u32, Version)],
        cond: PutCond<'_>,
    ) -> Result<Version> {
        self.wait();
        self.inner_blobs().upload_complete(u, parts, cond)
    }

    fn upload_abort(&self, u: &UploadId) -> Result<()> {
        self.wait();
        self.inner_blobs().upload_abort(u)
    }

    fn uploads(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<(String, UploadId)>> {
        self.wait();
        self.inner_blobs().uploads(after, limit)
    }

    fn sync(&self) -> Result<()> {
        self.inner_blobs().sync()
    }
}

impl RefSpace for LatencyWorld {
    fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        self.wait();
        self.inner_refs().get(key)
    }

    fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        self.wait();
        self.inner_refs().cas(key, expected, new)
    }

    fn sync(&self) -> Result<()> {
        self.inner_refs().sync()
    }
}
