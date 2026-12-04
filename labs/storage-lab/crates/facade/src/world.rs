//! What a candidate is opened on.

use crate::device::Device;
use crate::faults::Faults;
use crate::kv::KvSpace;
use crate::marks::Marks;
use crate::meter::Meter;
use crate::spaces::{BlobSpace, LocalSpace, LogSpace, RefSpace, Space};
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

/// What a crash does to a change that had no sync.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CrashModel {
    /// A change with no sync is lost (a local file system).
    DirtyWindow,
    /// A change is durable when its call returns (S3).
    AckDurable,
}

/// How a world in memory is built.
#[derive(Clone, Debug)]
pub struct WorldSpec {
    /// The crash model of the blob and the ref space. The log and the local
    /// space are always `DirtyWindow`.
    pub model: CrashModel,
    /// Payload bytes go to a temporary file, so a large stream needs no RAM.
    pub payload_on_disk: bool,
    /// The seed of each random choice of the world.
    pub seed: u64,
}

/// An S3 server, and how to reach it.
#[derive(Clone)]
pub struct S3Target {
    /// The URL of the server.
    pub endpoint: String,
    /// The bucket.
    pub bucket: String,
    /// The prefix of every key of this world.
    pub prefix: String,
    /// The region name.
    pub region: String,
    /// The access key.
    pub access_key: String,
    /// The secret key.
    pub secret_key: String,
    /// Extra time for each request.
    pub latency: Option<Duration>,
}

/// Debug output does not show the keys.
impl fmt::Debug for S3Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Target")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("prefix", &self.prefix)
            .field("region", &self.region)
            .field("latency", &self.latency)
            .finish_non_exhaustive()
    }
}

/// Where the storage of a world is.
#[derive(Clone, Debug)]
pub enum Location {
    /// In memory: only the spaces exist.
    Memory,
    /// A real directory.
    Dir(PathBuf),
    /// A real S3 target, and a directory for local data.
    S3 { target: S3Target, local: PathBuf },
}

/// The storage that a candidate gets.
///
/// The spaces are what the storage gives, not a contract: a design uses the
/// ones that it wants. A candidate may also use the real directory or the
/// real S3 target of [`World::location`] directly.
pub trait World: Send + Sync {
    /// Where the storage is.
    fn location(&self) -> Location;
    /// The crash model of one space.
    fn crash_model(&self, s: Space) -> CrashModel;
    /// Blobs by name, as S3 has them.
    fn blobs(&self) -> Option<&dyn BlobSpace>;
    /// Small values with compare and swap.
    fn refs(&self) -> Option<&dyn RefSpace>;
    /// An append log.
    fn log(&self) -> Option<&dyn LogSpace>;
    /// Local files.
    fn local(&self) -> Option<&dyn LocalSpace>;
    /// A device that runs programs.
    fn device(&self) -> Option<&dyn Device>;
    /// A key-value store with small keys.
    fn kv(&self) -> Option<&dyn KvSpace>;
    /// The fault switches. A world on real storage has none.
    fn faults(&self) -> Option<&dyn Faults>;
    /// The marks of the sessions of this host. They are no space: a call is no
    /// step and has no fault, and it syncs nothing.
    fn marks(&self) -> &dyn Marks;
    /// The counters.
    fn meter(&self) -> &Meter;
    /// Drops all that is not durable, in every space, in the device and in
    /// the key-value store, and lets calls work again after an injected
    /// crash. On real storage it does nothing: there the crash is the end of
    /// the process.
    fn crash(&self);
}
