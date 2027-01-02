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
pub mod hash_only;
#[cfg(test)]
mod hash_tests;
pub mod lock_stats;
pub mod read_out;
pub mod sync;

pub use crate::engine::{ChunkStore, Options};
pub use crate::hash_only::Keep;
pub use crate::read_out::ReadOut;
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

/// The error of a put or a flush whose wait for a free upload slot of a
/// pack ended after `limit` (`storage_engine::Error::Busy`). The wait of the engine
/// ends in one of two ways, and the text tells which:
///
/// - No pack upload of the store ended for the stall limit
///   (`Tuning::slot_stall`): "no pack upload of the store ended for 60 s
///   (the upload slots stay full)". The put may have waited longer: each
///   upload end starts the stall limit again.
/// - The caller tries again by itself (a park, or the final commit retry of
///   an unmount), and its hand-back (`storage_engine::HandBack`) ended the
///   wait: "the chunk store waited 10 s for a free upload slot of a pack".
///   The caller then parks the request or tries again. The error is mapped
///   on the thread of the call, so the hand-back scope of that thread tells
///   this exit. When the two limits are equal, the text is the one of the
///   hand-back: both start at the first wait turn, so the put waited that
///   long with no upload end.
///
/// The call can be tried again later. It also sets the busy mark of the
/// calling thread (see [`take_store_busy`]).
fn slot_busy(limit: Duration) -> Error {
    mark_store_busy();
    busy_error(limit, storage_engine::HandBack::current() != Some(limit))
}

/// The busy error of a store wait that ended after `limit`: a stall exit
/// (`stall`: no pack upload ended for the stall limit) or a hand-back exit.
/// It does not set the busy mark. [`slot_busy`] and [`test_busy_error`]
/// build the error here, so both give the same value.
fn busy_error(limit: Duration, stall: bool) -> Error {
    let secs = if limit.subsec_nanos() == 0 { format!("{} s", limit.as_secs()) } else { format!("{} ms", limit.as_millis()) };
    let msg = match stall {
        false => format!("the chunk store waited {secs} for a free upload slot of a pack"),
        true => format!("no pack upload of the store ended for {secs} (the upload slots stay full)"),
    };
    Error::Io(io::Error::new(io::ErrorKind::TimedOut, StoreWaitTimeout { msg, limit, stall }))
}

/// The busy error of a store wait that ended after `limit`, as a real busy
/// exit gives it: the same text, the limit and the exit kind (`stall`: no
/// pack upload ended for the stall limit; else a hand-back exit). It does
/// not set the busy mark of the thread: a test that needs the mark gets it
/// from a real busy exit.
///
/// For tests of the workspace only (Phase 71: the exit codes of the CLI).
/// Not a stable API.
#[doc(hidden)]
pub fn test_busy_error(limit: Duration, stall: bool) -> Error {
    busy_error(limit, stall)
}

/// The inner error of `slot_busy`: a caller tells it from a disk error,
/// which fails the store. It keeps the limit of the wait and the exit kind
/// (`stall`: no upload ended for the stall limit; else a hand-back exit).
#[derive(Debug)]
struct StoreWaitTimeout {
    msg: String,
    limit: Duration,
    stall: bool,
}

impl std::fmt::Display for StoreWaitTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for StoreWaitTimeout {}

/// True for an error of `slot_busy`.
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

/// The stall limit of a busy error ([`is_store_busy`]) whose wait ended
/// because no pack upload of the store ended for that limit. `None` for a
/// busy error of a hand-back exit (the store can have made progress during
/// that wait), and for any other error. `e` is looked at as in
/// [`is_store_busy`].
pub fn store_busy_limit(e: &(dyn std::error::Error + 'static)) -> Option<Duration> {
    if let Some(Error::Io(io)) = e.downcast_ref::<Error>() {
        return io.get_ref().and_then(|r| r.downcast_ref::<StoreWaitTimeout>()).filter(|w| w.stall).map(|w| w.limit);
    }
    // `io::Error::source` skips the wrapped error, so look at it directly.
    if let Some(e) = e.downcast_ref::<io::Error>() {
        return e.get_ref().and_then(|inner| store_busy_limit(inner));
    }
    None
}

thread_local! {
    /// The progress counts of the callers on this thread, the outer one
    /// first (see `with_progress`).
    static PROGRESS: std::cell::RefCell<Vec<Arc<std::sync::atomic::AtomicU64>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// A store call of this thread ended on a busy store (the timeout of a
    /// store wait, issue #170) since the mark was last cleared.
    static STORE_BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Set the busy mark of this thread. `slot_busy` does it, at the place where
/// a store wait ends; tests of the retry loops also call it. The mark is for
/// this thread only: an error that another thread kept does not carry it.
pub fn mark_store_busy() {
    STORE_BUSY.with(|b| b.set(true));
}

/// Clear the busy mark of this thread. A caller that can wait clears the mark
/// before its call, and takes it after an error ([`take_store_busy`]).
pub fn clear_store_busy() {
    STORE_BUSY.with(|b| b.set(false));
}

/// True if a store call of this thread ended on a busy store since the mark
/// was last cleared; clears the mark.
///
/// The mark lets a caller on the same thread tell "busy, try again" from a
/// real failure for an error of any type, also after the error became a
/// `String` (as in a commit). Each `slot_busy` on the thread sets the mark,
/// also when the code that got the error handled it and went on. An error of
/// this kind that was not marked before is now seen as busy by the retry
/// loops that exist. This is accepted: each retry loop keeps its own limits.
pub fn take_store_busy() -> bool {
    STORE_BUSY.with(|b| b.replace(false))
}

/// Run `f` with `count` as a progress count of this thread: each put and
/// each read of a [`ChunkStore`] on this thread adds 1 to it. Another thread
/// that waits for `f` can so tell a slow `f` (the count moves) from a stuck
/// one. A store wait does not always end within a fixed time. The wait of a
/// put for a free upload slot ends when a slot is free, when no upload of
/// the store ends for the stall limit (`Tuning::slot_stall`), or at the
/// hand-back of a caller that tries again by itself (a park, or the final
/// commit of an unmount).
///
/// Calls nest, and an outer count stays: a put or read in the inner call adds
/// 1 to each count of the thread. So the count of one write step and the
/// count of the request pool both see the same store work.
pub fn with_progress<R>(count: &Arc<std::sync::atomic::AtomicU64>, f: impl FnOnce() -> R) -> R {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            PROGRESS.with(|p| {
                p.borrow_mut().pop();
            });
        }
    }
    PROGRESS.with(|p| p.borrow_mut().push(Arc::clone(count)));
    let _restore = Restore;
    f()
}

/// Add 1 to each progress count of this thread.
pub(crate) fn note_progress() {
    PROGRESS.with(|p| {
        for c in p.borrow().iter() {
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

#[cfg(test)]
mod progress_tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn count() -> Arc<AtomicU64> {
        Arc::new(AtomicU64::new(0))
    }

    #[test]
    fn nested_with_progress_adds_to_both_counts() {
        let (a, b) = (count(), count());
        with_progress(&a, || {
            note_progress();
            with_progress(&b, note_progress);
            // The inner call has ended: only the outer count moves.
            note_progress();
        });
        assert_eq!(a.load(Ordering::Relaxed), 3, "the outer count sees all three notes");
        assert_eq!(b.load(Ordering::Relaxed), 1, "the inner count sees only its own note");
        note_progress();
        assert_eq!(a.load(Ordering::Relaxed), 3, "no count after the calls: nothing moves");
    }

    #[test]
    fn a_panic_in_with_progress_removes_its_count() {
        let (a, b) = (count(), count());
        with_progress(&a, || {
            let r = std::panic::catch_unwind(|| with_progress(&b, || panic!("planted")));
            assert!(r.is_err());
            note_progress();
        });
        assert_eq!(a.load(Ordering::Relaxed), 1);
        assert_eq!(b.load(Ordering::Relaxed), 0);
    }
}

#[cfg(test)]
mod store_busy_tests {
    use super::*;

    #[test]
    fn a_store_wait_timeout_sets_the_busy_mark_for_any_error_type() {
        clear_store_busy();
        let e = crate::engine::map_err(storage_engine::Error::Busy(Duration::from_secs(1)));
        // The type is gone, as in `MetaError::Corrupted(String)`.
        let text = format!("commit: node write failed: {e}");
        assert!(take_store_busy(), "the mark is set after a busy error: {text}");
        assert!(!take_store_busy(), "take clears the mark");

        let e = crate::engine::map_err(storage_engine::Error::LeaseLost);
        assert!(!take_store_busy(), "a lost lease is not busy: {e}");
        let e = crate::engine::map_err(storage_engine::Error::Stopped);
        assert!(!take_store_busy(), "a stopped call is not busy: {e}");
    }

    /// The busy error keeps the exit kind of its wait (owner answer Q1 of
    /// Phase 71): a stall exit gives its stall limit, a hand-back exit gives
    /// none (the store can have made progress during that wait). Both are
    /// busy, also inside an `io::Error::other` (as a commit wraps them).
    /// `test_busy_error` gives the same value and sets no busy mark.
    #[test]
    fn a_hand_back_busy_error_has_no_stall_limit() {
        use std::error::Error as _;
        clear_store_busy();
        let limit = Duration::from_secs(10);
        let hand_back = {
            let _scope = storage_engine::HandBack::enter(Some(limit));
            crate::engine::map_err(storage_engine::Error::Busy(limit))
        };
        let stall = crate::engine::map_err(storage_engine::Error::Busy(limit));
        assert!(take_store_busy(), "a real busy exit sets the mark");
        for (e, want) in [(&hand_back, None), (&stall, Some(limit))] {
            assert!(is_store_busy(e), "not busy: {e}");
            assert_eq!(store_busy_limit(e), want, "{e}");
            let wrapped = io::Error::other(Error::Io(io::Error::new(io::ErrorKind::TimedOut, e.source().unwrap().to_string())));
            assert_eq!(store_busy_limit(&wrapped), None, "a copy of the text is not the busy error: {e}");
        }
        assert_eq!(store_busy_limit(&io::Error::other(stall)), Some(limit), "the limit is found through io::Error::other");
        assert_eq!(store_busy_limit(&io::Error::other(hand_back)), None);
        let other = crate::engine::map_err(storage_engine::Error::LeaseLost);
        assert_eq!(store_busy_limit(&other), None, "a lost lease is not busy: {other}");
        // The test constructor gives the value of a real exit, with no mark.
        let made = test_busy_error(limit, true);
        assert!(!take_store_busy(), "test_busy_error set the busy mark");
        assert!(is_store_busy(&made));
        assert_eq!(store_busy_limit(&made), Some(limit));
        assert_eq!(made.to_string(), crate::engine::map_err(storage_engine::Error::Busy(limit)).to_string());
        let made = test_busy_error(limit, false);
        assert!(is_store_busy(&made));
        assert_eq!(store_busy_limit(&made), None);
        assert!(made.to_string().contains("the chunk store waited 10 s for a free upload slot of a pack"), "{made}");
        clear_store_busy();
    }

    /// D-07 of Phase 73.1: a call that the stop rule ended
    /// (`storage_engine::Error::Stopped`) maps to a plain I/O error that is
    /// not busy and sets no busy mark, also on a thread in a scope of the stop
    /// rule (`storage_engine::StopEnds`).
    #[test]
    fn stop731_a_stopped_call_in_a_scope_of_the_stop_rule_is_not_busy() {
        clear_store_busy();
        let e = {
            let _stop_ends = storage_engine::StopEnds::enter();
            crate::engine::map_err(storage_engine::Error::Stopped)
        };
        assert!(!take_store_busy(), "a stopped call set the busy mark: {e}");
        assert!(!is_store_busy(&e), "a stopped call is busy: {e}");
        assert_eq!(store_busy_limit(&e), None, "a stopped call has a busy limit: {e}");
        assert!(matches!(&e, Error::Io(_)), "a stopped call is not a plain I/O error: {e:?}");
    }

    #[test]
    fn the_busy_mark_is_per_thread_and_take_clears_it() {
        clear_store_busy();
        mark_store_busy();
        let other = std::thread::spawn(take_store_busy).join().unwrap();
        assert!(!other, "another thread does not see the mark");
        assert!(take_store_busy(), "this thread still has the mark");
        assert!(!take_store_busy(), "take cleared it");
        mark_store_busy();
        clear_store_busy();
        assert!(!take_store_busy(), "clear removes the mark");
    }
}
