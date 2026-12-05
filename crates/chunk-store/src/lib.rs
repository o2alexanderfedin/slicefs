//! Content-addressed chunk store. [`ChunkStore`] is the store of SliceFS: a
//! front over the storage engine (`engine.rs`), with objects named by a tagged
//! hash (BLAKE3-256 or SHA-256) and zstd per object. Every call site of SliceFS
//! uses it.
//!
//! The crate has the front (`engine`), the file layer over it (`file`: a
//! stream of bytes cut into chunks and a tree of manifests), the lock shim
//! with its rank check (`sync`) and the lock timing recorder (`lock_stats`).
//! The hashers, the chunk profile and the external sort are in `object-core`
//! and are re-exported here.
//!
//! The old store of this crate (append-only pack files with an LSM index, GC
//! sweep, punch and compaction) is gone; see `docs/design/chunk-store.md`.

use std::io;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

pub mod engine;
pub mod file;
#[cfg(test)]
mod hash_tests;
pub mod lock_stats;
pub mod sync;

pub use crate::engine::{ChunkStore, Options};
pub use crate::hash::{hasher_by_name, hasher_by_tag, hasher_names, hashers, Blake3_256, ObjectHasher, DEFAULT_HASHER};
pub use object_core::{chunk_ranges, ChunkProfile, ObjectId, CHUNK_AVG, CHUNK_MAX, CHUNK_MIN, DIGEST_LEN, ID_LEN};
pub use object_core::{extsort, hash};

/// Errors of the chunk store.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("chunk store I/O: {0}")]
    Io(#[from] io::Error),
    #[error("object too large for one record: {0} bytes")]
    TooLarge(usize),
    #[error("object not in the store: {0:?}")]
    Missing(ObjectId),
    #[error("damaged data: {0}")]
    Corrupt(String),
    #[error("object {0:?} uses a hash tag that this SliceFS does not know (a damaged or newer store)")]
    UnknownHash(ObjectId),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The error of a wait that reached `limit` (the `slot_wait` of the engine:
/// a put waited for a free upload slot of a pack). The call can be tried
/// again later.
fn timed_out(what: &str, limit: Duration) -> Error {
    let secs = if limit.subsec_nanos() == 0 { format!("{} s", limit.as_secs()) } else { format!("{} ms", limit.as_millis()) };
    let msg = format!("the chunk store waited {secs} for {what}");
    Error::Io(io::Error::new(io::ErrorKind::TimedOut, StoreWaitTimeout(msg)))
}

/// The inner error of `timed_out`: a caller tells it from a disk error,
/// which fails the store.
#[derive(Debug)]
struct StoreWaitTimeout(String);

impl std::fmt::Display for StoreWaitTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreWaitTimeout {}

/// True for an error of `timed_out`.
fn is_store_wait(e: &Error) -> bool {
    matches!(e, Error::Io(e) if e.get_ref().is_some_and(|r| r.is::<StoreWaitTimeout>()))
}

/// True if `e` is the timeout of a store wait (a put that waited too long for
/// a free upload slot): the store is busy, nothing was lost, the store is not
/// failed, and the same call can be tried again later. `e` is a [`Error`], or
/// any error that wraps one as its source (for example the
/// `io::Error::other(e)` that the CLI makes). It is not true for another
/// error of kind `TimedOut` (a disk or a WAL wait), nor for a failed store.
pub fn is_store_busy(e: &(dyn std::error::Error + 'static)) -> bool {
    if let Some(e) = e.downcast_ref::<Error>() {
        return is_store_wait(e);
    }
    // `io::Error::source` skips the wrapped error, so look at it directly.
    if let Some(e) = e.downcast_ref::<io::Error>() {
        return e.get_ref().is_some_and(|inner| is_store_busy(inner));
    }
    false
}

thread_local! {
    /// The progress count of the caller on this thread (see `with_progress`).
    static PROGRESS: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicU64>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `f` with `count` as the progress count of this thread: each put and
/// each read of a [`ChunkStore`] on this thread adds 1 to it. Another thread
/// that waits for `f` can so tell a slow `f` (the count moves) from a stuck
/// one. Every store wait ends within the `slot_wait` of the engine.
pub fn with_progress<R>(count: &Arc<std::sync::atomic::AtomicU64>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<std::sync::atomic::AtomicU64>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let old = self.0.take();
            PROGRESS.with(|p| *p.borrow_mut() = old);
        }
    }
    let _restore = Restore(PROGRESS.with(|p| p.borrow_mut().replace(Arc::clone(count))));
    f()
}

/// Add 1 to the progress count of this thread, if it has one.
pub(crate) fn note_progress() {
    PROGRESS.with(|p| {
        if let Some(c) = &*p.borrow() {
            c.fetch_add(1, Ordering::Relaxed);
        }
    });
}

/// Whether a GC runs (see [`ChunkStore::gc_state`]). The front has no GC that
/// runs: the collector of the engine (`storage_engine::collect`) is safe with
/// many machines and needs no state here. The type stays for `metadata`,
/// which checks it before it publishes a ref.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GcState {
    /// A GC is running. Always false on the front.
    pub active: bool,
    /// How many GCs began on this open store. Always 0 on the front.
    pub begun: u64,
}

/// When true, each sync of a mount daemon prints one line to stderr: the wall
/// time (epoch seconds), the bytes it made durable and its duration (#108:
/// match slow writes to their cause). Only the mount daemon turns it on
/// (`run_mount`); an offline command that replays a write log leaves it off.
pub static LOG_SYNCS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Print one `[pack]` line to stderr when [`LOG_SYNCS`] is on.
pub(crate) fn log(what: &str) {
    if LOG_SYNCS.load(Ordering::Relaxed) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        eprintln!("[t={}.{:03}][pack] {what}", now.as_secs(), now.subsec_millis());
    }
}
