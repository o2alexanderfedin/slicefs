//! A world on an S3 server: blobs and refs are objects, and the log is a file
//! on the host.
//!
//! - There is one S3 client, the one of `s3-lane`. It does not retry.
//! - Each request that this world sends counts once in the [`Meter`], just
//!   before it goes out. So a request with a lost reply counts too. The
//!   creation of the bucket does not count.
//! - A changing request whose reply is lost gives Ambiguous.
//! - One call holds a copy of at most [`MAX_CALL`] bytes of its payload. A
//!   larger blob is an upload in parts.
//! - This world adds no latency. The bench does that around it.

mod backend;
mod blob;
mod error;
mod keys;
mod log;
mod refs;

pub use backend::s3_backend;

use keys::Keys;
use lab_facade::{
    BlobSpace, CrashModel, Device, DirMarks, ErrorKind, Faults, KvSpace, LocalSpace, Location,
    LogSpace, Marks, Meter, RefSpace, Result, S3Target, Space, StoreError, World, names,
};
use log::Log;
use s3_lane::{Endpoint, S3Lane};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

/// The most bytes of one put or one part.
pub const MAX_CALL: u64 = 64 << 20;

/// The region that the client of `s3-lane` signs with.
pub const REGION: &str = "us-east-1";

/// The world.
pub struct S3World {
    target: S3Target,
    local: PathBuf,
    lane: S3Lane,
    keys: Keys,
    log: Log,
    meter: Meter,
    marks: DirMarks,
    /// Random bytes of this world, for the refs.
    world_id: [u8; 16],
    /// The number of the next ref write.
    ref_writes: AtomicU64,
}

fn io(op: &'static str) -> impl Fn(std::io::Error) -> StoreError {
    move |e| StoreError::with(ErrorKind::Io, op, e)
}

impl S3World {
    /// Connects, and makes the bucket and the local directory when they are
    /// not there. It changes nothing that is stored, so the same arguments
    /// give the same store. Uploads that an earlier process left stay: the
    /// candidate lists them with `uploads` and drops them with
    /// `upload_abort`, because only it knows which ones are in use.
    pub fn new(target: S3Target, local: &Path) -> Result<Arc<S3World>> {
        let op = "s3_world";
        if target.region != REGION {
            return Err(StoreError::with(
                ErrorKind::Unsupported,
                op,
                "only the region us-east-1",
            ));
        }
        let keys = Keys::new(&target.prefix)?;
        let lane = S3Lane::connect(&Endpoint {
            url: target.endpoint.clone(),
            access_key: target.access_key.clone(),
            secret_key: target.secret_key.clone(),
            bucket: target.bucket.clone(),
        })
        .map_err(|e| StoreError::with(ErrorKind::Io, op, e))?;
        lane.ensure_bucket()
            .map_err(|e| StoreError::with(ErrorKind::Io, op, e))?;
        fs::create_dir_all(local).map_err(io(op))?;
        let mut world_id = [0; 16];
        fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut world_id))
            .map_err(io(op))?;
        Ok(Arc::new(S3World {
            log: Log::new(local),
            local: local.to_path_buf(),
            target,
            lane,
            keys,
            meter: Meter::default(),
            marks: DirMarks::new(&local.join("marks")),
            world_id,
            ref_writes: AtomicU64::new(0),
        }))
    }

    /// Counts one request.
    fn request(&self, name: &'static str) {
        self.meter.add(name, 1);
    }

    fn count_written(&self, n: usize) {
        self.meter.add(names::WRITE_BYTES, n as u64);
        self.meter.max(names::MAX_CALL_BYTES, n as u64);
    }

    fn count_read(&self, n: usize) {
        self.meter.add(names::READ_BYTES, n as u64);
        self.meter.max(names::MAX_CALL_BYTES, n as u64);
    }
}

impl World for S3World {
    fn location(&self) -> Location {
        Location::S3 {
            target: self.target.clone(),
            local: self.local.clone(),
        }
    }

    fn crash_model(&self, s: Space) -> CrashModel {
        match s {
            Space::Blob | Space::Ref => CrashModel::AckDurable,
            Space::Log | Space::Local | Space::Device | Space::Kv => CrashModel::DirtyWindow,
        }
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
        None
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

    /// Closes the log file and nothing else. The next log call opens it.
    fn crash(&self) {
        self.log.close();
    }
}
