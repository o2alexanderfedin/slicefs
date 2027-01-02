//! `SliceFsFilesystem` — FUSE adapter for SliceFS.
//!
//! Implements `fuser::Filesystem` using `DictMetadataStore` for inode/directory/manifest
//! lookups and the chunk store for file content reads.
//!
//! Write callbacks (create, write, release, setattr) are fully implemented in Phase 4.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::{ControlFlow, Deref, DerefMut};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chunk_store::lock_stats::Site;
use chunk_store::sync::SyncWait;
use chunk_store::sync::{self, raw, Rank};
use chunk_store::ReadOut;
use crate::util::ts;

use slicefs_traits::key::ObjectKey;
use crate::content::{self, Content, Stream};
use crate::request::{Patience, Verdict, NO_PART};
use crate::step_policy::{After, StepDecision, StepPolicy, STEP_FALLBACK_AFTER_DEFAULT, STEP_TRIES};
use crate::follow::{Following, View};
use crate::locks::{NamespaceLocks, NsGuard};
use crate::overlay::{next_gen, Overlay};
use fuser::{Errno, FileAttr, FileType, INodeNo};
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use metadata::wal::Lsn;
use slicefs_traits::metadata::{InodeMeta, MetaError, MetadataStore};

// POSIX inode type bits
const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;
const S_IFIFO: u32 = 0o010_000;
const S_IFSOCK: u32 = 0o140_000;
const S_IFCHR: u32 = 0o020_000;
const S_IFBLK: u32 = 0o060_000;

/// Largest file size SliceFS accepts (1 TiB). Larger truncate/write requests
/// fail with EFBIG. This is the size limit of a file; no write or truncate
/// allocates memory by file size or offset (an out-of-order write goes to an
/// overlay, see `crate::overlay`).
pub const MAX_FILE_SIZE: u64 = 1 << 40;

/// The end of a write of `len` bytes at `offset`: `Some(end)` when
/// `offset + len` fits in u64 and is at most [`MAX_FILE_SIZE`], else `None`
/// (EFBIG). Kani proves it exact on all inputs (`mod proofs`).
pub(crate) fn write_end(offset: u64, len: usize) -> Option<u64> {
    offset.checked_add(len as u64).filter(|&end| end <= MAX_FILE_SIZE)
}

/// Most bytes of out-of-order writes a streaming handle holds while it waits
/// for a gap to close. Beyond it the handle switches to an overlay.
pub const REORDER_WINDOW: usize = 64 << 20;

/// The log callback of a namespace function (D-08): the function calls it
/// with the op of its record in the lock hold of its apply, once the apply
/// succeeded. A handler appends the record there (`log_append`) and writes
/// it out after the call, before the reply; a `test_*` wrapper passes
/// `&mut |_| {}`.
pub(crate) type LogOp<'a> = &'a mut dyn FnMut(crate::oplog::Op);

/// The file type of a directory entry type byte (the Linux `DT_*`
/// number); `None` for 0 or an unknown byte.
fn dt_file_type(kind: u8) -> Option<FileType> {
    Some(match kind {
        1 => FileType::NamedPipe,
        2 => FileType::CharDevice,
        4 => FileType::Directory,
        6 => FileType::BlockDevice,
        8 => FileType::RegularFile,
        10 => FileType::Symlink,
        12 => FileType::Socket,
        _ => return None,
    })
}

/// The `create_inode` of a create: at the logged inode number in replay
/// (`Some`), else the next free one.
fn new_inode(meta: &DictMetadataStore, at: Option<u64>, m: &InodeMeta) -> Result<u64, MetaError> {
    match at {
        Some(ino) => meta.create_inode_at(ino, m),
        None => meta.create_inode(m),
    }
}

/// The new content of a splice over an overlay: reads go through
/// `Overlay::view` (base bytes below `visible`, zeros, extents on top), so a
/// read holds only the requested range.
struct OverlaySource<'a> {
    cs: &'a chunk_store::ChunkStore,
    ov: &'a Overlay,
    reader: Option<content::Reader>,
    /// Base bytes asked so far (for tests).
    base_bytes: u64,
}

impl<'a> OverlaySource<'a> {
    fn new(cs: &'a chunk_store::ChunkStore, ov: &'a Overlay) -> std::io::Result<Self> {
        let reader = match &ov.base {
            Some(k) => Some(content::Reader::open(cs, k)?),
            None => None,
        };
        Ok(OverlaySource { cs, ov, reader, base_bytes: 0 })
    }
}

impl chunk_store::file::SpliceSource for OverlaySource<'_> {
    fn read(&mut self, offset: u64, len: usize) -> chunk_store::Result<Vec<u8>> {
        let (cs, reader, counted) = (self.cs, &mut self.reader, &mut self.base_bytes);
        self.ov.view(offset, len as u64).read(|o, n| {
            *counted += n as u64;
            match reader.as_mut() {
                Some(r) => r.read(cs, o, n),
                None => Ok(Vec::new()),
            }
        }).map_err(chunk_store::Error::Io)
    }
}

/// Largest data size of one `Write` record that a commit logs again (well
/// below the record limit of 16 MiB of the write log, `MAX_RECORD` in
/// `storage::journal`). Each piece is copied, logged and dropped before the
/// next one is made.
const RELOG_PIECE: u64 = 1 << 20;

/// Dirty limit of one open file: when the RAM of its overlay (extent
/// capacity plus `EXTENT_OVERHEAD` per extent) passes it, the write that
/// passed it stores a part of the overlay as a new root (a rebase step of
/// about `REBASE_STEP` bytes, #108) before it returns. So an overlay that
/// stays busy holds about the limit; release stores the rest.
/// An extent grows by at most 1/8 of its length (`overlay::GROW_DIV`), not by
/// doubling, so the capacity stays near the dirty bytes. The real
/// peak of one handle is max(REORDER_WINDOW, hard cap) + one write + the
/// rebase work space (the copy of one step, at most `FINAL_STEP`, and the
/// stream state): a switch moves up to `REORDER_WINDOW` of pending writes
/// into the overlay, and the write that switched then steps it down to the
/// hard cap (`hard_cap`: the limit + limit / 8 + 2 x `REBASE_STEP`), one
/// step of at most `FINAL_STEP` per hold.
/// Measured (#98, Docker, release build): VmHWM 114 MiB (1 GiB) and 161 MiB (4 GiB), cap 256 MiB;
/// slowest write 5870 ms (1 GiB) and 7253 ms (4 GiB). Both are above 2000 ms,
/// so 16 MiB was also run: 7778 ms and 5726 ms (VmHWM 97 and 146 MiB). The
/// slowest write of the run was 7778 ms against 7253 ms, so the value stays
/// 32 MiB.
pub const DIRTY_LIMIT: usize = 32 << 20;

/// Bytes of overlay cost one rebase step frees: this, or the cost its write
/// added if that is more (#108). A write past the dirty limit rebases only this much,
/// so no single write pays for the rebase of the whole overlay.
pub const REBASE_STEP: usize = 1 << 20;

/// Most overlay cost one step of the last release stores (D-03, Claude's
/// discretion): the release goes in steps of this size and never copies the
/// whole overlay at once (#98).
pub const FINAL_STEP: usize = 8 << 20;

/// Budget of dirty bytes of all open files together (#105, Phase 20). At
/// half of it the flusher (`crate::flusher`) steps quiet files; a writer
/// that finds the total at or above it waits in `throttle_write`, before it
/// takes any lock, and after the wait it steps only its own file. Each file
/// also keeps its own `DIRTY_LIMIT`. The default is the same value as
/// `REORDER_WINDOW`, so one stream can still use its whole window. With a
/// smaller `--dirty-budget`, a stream with pending writes can become an
/// overlay when the total reaches the budget (one way).
pub const DIRTY_BUDGET: usize = 64 << 20;

/// The least value of `--dirty-budget` and `--dirty-limit` (Phase 20 A3):
/// four rebase steps. A later release can lower it with no break for a
/// user; a higher value would refuse values that work today.
pub const MIN_DIRTY_BYTES: usize = 4 * REBASE_STEP;

/// Most dirty cost one flusher step frees (Phase 20, Claude's discretion):
/// larger than `REBASE_STEP` (less fixed cost per install), smaller than
/// `FINAL_STEP` (a commit cut waits for the longest shared gate hold). The
/// RSS cap rule of plan 20-01 (`CAP_MIB`, the "W 4" term) uses this value:
/// do not change it without a new cap derivation.
pub const FLUSH_STEP: usize = 4 << 20;

/// Most time a writer over the budget waits for the flusher; then it
/// writes and pays with a step of its own file, so the memory bound does
/// not depend on this value. 200 ms is the per-call pause cap of Linux
/// `balance_dirty_pages` (`MAX_PAUSE`); ZFS caps one write delay at 100 ms.
/// (Phase 20 used 5 s; one dispatch thread made a long wait stop the whole
/// mount.)
const THROTTLE_WAIT: Duration = Duration::from_millis(200);

/// One slice of a throttle wait: the writer looks at the total again after
/// each slice, because a release or a writer's own step also lowers the
/// total, with no notify.
const THROTTLE_SLICE: Duration = Duration::from_millis(50);

/// Time between two flusher passes when nothing wakes the flusher.
const FLUSH_PASS: Duration = Duration::from_millis(100);

/// The back-off of a cell after its first failed flusher step; it doubles
/// with each failure in a row up to `FLUSH_RETRY_MAX` (Claude's
/// discretion: one pass interval).
const FLUSH_RETRY_MIN: Duration = FLUSH_PASS;

/// The longest back-off of a cell after failed flusher steps.
const FLUSH_RETRY_MAX: Duration = Duration::from_secs(30);

/// The flusher stores the dirty data of a file with no write for this time
/// (Phase 20 CONTEXT default of `--dirty-idle`).
const DIRTY_IDLE: Duration = Duration::from_secs(5);

/// The flusher stores the dirty data of a file whose oldest dirty data is
/// this old (Phase 20 CONTEXT default of `--dirty-expire`).
const DIRTY_EXPIRE: Duration = Duration::from_secs(30);

/// A file with a write in this window is hot: below the budget the flusher
/// does not step it (plan 20-05 choice: three pass intervals, "a few
/// hundred ms" of A10).
const HOT_WINDOW: Duration = Duration::from_millis(300);

/// The dirty-data values of a mount (`--dirty-budget`, `--dirty-limit`,
/// `--dirty-idle`, `--dirty-expire`). `Default` gives the values of the
/// constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyConfig {
    /// Most dirty bytes of all open files (`DIRTY_BUDGET`).
    pub budget: usize,
    /// Most dirty bytes of one file (`DIRTY_LIMIT`).
    pub limit: usize,
    /// The idle time of a file, in seconds (`DIRTY_IDLE`).
    pub idle_secs: u64,
    /// The maximum age of dirty data, in seconds (`DIRTY_EXPIRE`).
    pub expire_secs: u64,
}

impl Default for DirtyConfig {
    fn default() -> Self {
        DirtyConfig {
            budget: DIRTY_BUDGET,
            limit: DIRTY_LIMIT,
            idle_secs: DIRTY_IDLE.as_secs(),
            expire_secs: DIRTY_EXPIRE.as_secs(),
        }
    }
}

impl DirtyConfig {
    /// Refuse the values that the mount options refuse: a byte value below
    /// `MIN_DIRTY_BYTES`, a limit above the budget, and a time of 0 s or of
    /// more ms than a u64 holds. A caller that makes the struct directly
    /// gets the same checks as the command line.
    pub fn check(&self) -> Result<(), String> {
        for (name, bytes) in [("--dirty-budget", self.budget), ("--dirty-limit", self.limit)] {
            if bytes < MIN_DIRTY_BYTES {
                return Err(format!(
                    "{name} {bytes} is below the minimum of {}M ({MIN_DIRTY_BYTES} bytes)",
                    MIN_DIRTY_BYTES >> 20
                ));
            }
        }
        if self.limit > self.budget {
            return Err(format!(
                "--dirty-limit {} is above --dirty-budget {} (bytes); the limit of one file must not be above the budget of all files",
                self.limit, self.budget
            ));
        }
        for (name, secs) in [("--dirty-idle", self.idle_secs), ("--dirty-expire", self.expire_secs)] {
            if secs == 0 || secs > u64::MAX / 1000 {
                return Err(format!("{name} {secs} is not in 1-{} seconds", u64::MAX / 1000));
            }
        }
        Ok(())
    }
}

/// The dropped steps in a row of one call, and what the policy of the file
/// system says about them (#655). One `Tries` lives for one call, so the
/// fallback is per call and the next call starts optimistic (D-07). It
/// counts `steps_dropped` and `step_fallbacks`, and `step_tries` when the
/// call gives up with EIO.
struct Tries<'a> {
    policy: &'a dyn StepPolicy,
    counters: &'a storage_engine::BusyCounters,
    in_a_row: usize,
}

impl<'a> Tries<'a> {
    fn new(policy: &'a dyn StepPolicy, counters: &'a storage_engine::BusyCounters) -> Self {
        Tries { policy, counters, in_a_row: 0 }
    }

    /// What the policy says about the next step, for the drops in a row now.
    fn decide(&self) -> StepDecision {
        self.policy.decide(self.in_a_row)
    }

    /// An unlocked step was dropped.
    fn dropped(&mut self) {
        self.counters.steps_dropped.fetch_add(1, Ordering::Relaxed);
        self.in_a_row += 1;
    }

    /// A step published: the count of drops in a row starts again.
    fn published(&mut self) {
        self.in_a_row = 0;
    }

    /// A locked fallback step is about to run. Keep the scope for the I/O of
    /// the step: a stop of the store ends its wait for a free upload slot at
    /// the next turn (`storage_engine::StopEnds`, plan 72-10), so the other
    /// requests of the file do not wait for the whole stall limit.
    fn fell_back(&self) -> storage_engine::StopEnds {
        self.counters.step_fallbacks.fetch_add(1, Ordering::Relaxed);
        storage_engine::StopEnds::enter()
    }

    /// The call ends with EIO because of its dropped steps.
    fn gave_up(&self) {
        self.counters.step_tries.fetch_add(1, Ordering::Relaxed);
    }
}

/// How a stream step runs (`stream_step_in`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum StepMode {
    /// With the cell unlocked, as the one step in flight: it can be dropped.
    Unlocked,
    /// With the cell locked, for the settle of `test_destroy`: no hook.
    Settle,
    /// With the cell locked, as the fallback of a write (#655): the push hook
    /// runs after the I/O, the drop hook does not.
    Fallback,
}

/// The result of a locked fallback step. Nothing can drop such a step: it
/// holds the cell lock across its I/O, and every mover of the state it
/// checks needs that lock. So `Ok(false)` is a bug: it gives EIO with a note
/// (a debug build panics), and never makes the caller try again in a loop.
fn locked_step_done(r: Result<bool, i32>, notes: &mut Vec<String>, what: &str) -> Result<(), i32> {
    match r {
        Ok(true) => Ok(()),
        Err(e) => Err(e),
        Ok(false) => {
            notes.push(format!("[{}][FUSE] a locked {what} step was dropped, which must not happen", ts()));
            debug_assert!(false, "a locked {what} step was dropped");
            Err(libc::EIO)
        }
    }
}

#[cfg(test)]
mod locked_step_tests {
    use super::locked_step_done;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    #[test]
    fn a_published_locked_step_is_ok_and_a_store_error_is_passed_on() {
        let mut notes = Vec::new();
        assert_eq!(locked_step_done(Ok(true), &mut notes, "stream"), Ok(()));
        assert_eq!(locked_step_done(Err(libc::ENOSPC), &mut notes, "stream"), Err(libc::ENOSPC));
        assert!(notes.is_empty(), "no note for a normal result");
    }

    /// A locked step that returns `Ok(false)` is a bug. It gives EIO with a
    /// note (a debug build panics at its `debug_assert!` first), and the
    /// caller never goes on with its loop.
    #[test]
    fn a_dropped_locked_step_is_an_error_never_a_retry() {
        let mut notes = Vec::new();
        let r = catch_unwind(AssertUnwindSafe(|| locked_step_done(Ok(false), &mut notes, "stream")));
        if cfg!(debug_assertions) {
            assert!(r.is_err(), "a debug build panics at the bug");
        } else {
            assert_eq!(r.unwrap(), Err(libc::EIO), "a release build gives EIO");
        }
        assert_eq!(notes.len(), 1, "one note names the bug");
        assert!(notes[0].contains("a locked stream step was dropped"), "{notes:?}");
    }
}

#[cfg(test)]
mod meta_read_err_tests {
    use super::{clear_store_busy, meta_read_err, take_store_busy, MetaError};

    /// A read error of the committed state that is `MetaError::Busy` (Phase
    /// 71) is EIO and sets the busy mark of the thread, as `manifest_err`
    /// does. So a caller that can wait tries again and does not take the
    /// busy store for a real failure. Another error sets no mark.
    #[test]
    fn a_busy_read_error_is_eio_and_sets_the_busy_mark() {
        clear_store_busy();
        assert_eq!(meta_read_err(MetaError::busy_unknown()), libc::EIO);
        assert!(take_store_busy(), "a busy read error must set the busy mark of the thread");
        clear_store_busy();
        assert_eq!(meta_read_err(MetaError::Io(std::io::Error::other("a disk error"))), libc::EIO);
        assert!(!take_store_busy(), "a disk error is not a busy store");
    }
}

/// Unlocked attempts of the rebase step of a write over the dirty limit. If
/// all are dropped the write returns (its bytes are in the overlay, under
/// the hard cap); the next write, the release or a budget step tries again
/// (D-02 "retries later").
const REBASE_TRIES: usize = 2;

/// Most `..` steps of the ancestor walk of a cross-directory rename
/// (`check_not_ancestor`). A guard against a damaged store with a `..`
/// cycle, not a depth limit of real trees.
const MAX_ANCESTOR_STEPS: u32 = 1 << 20;

/// Forced drops in a row (a test hook) after which a finalize stops
/// consulting the drop hook for the rest of that finalize, so a test
/// release ends too. With no write handle nothing else drops a finalize
/// step (see `finalize_steps`).
const FINAL_TRIES: usize = 8;

/// The RAM an open file holds in written bytes that are not in a stored
/// root: the overlay cost, or the pending out-of-order writes of a stream.
fn dirty_cost(s: &OpenFileState) -> usize {
    match &s.write_mode {
        WriteMode::Overlay(ov) => ov.cost(),
        WriteMode::Streaming { pending, .. } => pending.values().map(Vec::len).sum(),
    }
}

thread_local! {
    /// Bytes the last splice of this thread cut again (for tests; D-10:
    /// per thread, so writers on other threads do not change it).
    static LAST_REBASE_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Bytes the rebase steps of this thread's last write cut again (for tests).
    static WRITE_REBASE_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Base bytes the rebase steps of this thread's last write read (for tests).
    static WRITE_BASE_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Most bytes one unlocked rebase step of this thread's last write
    /// copied in its Phase A hold (for tests).
    static WRITE_MAX_COPY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Note that the store call that gave `e` ended on a busy store. The source
/// (`chunk_store::slot_busy`) already sets the busy mark on the thread that
/// waited; this wrapper also marks a busy error that keeps its type. The
/// caller still maps `e` to EIO, as every other store error. A caller that
/// can wait (the retry of a write request, the flusher) clears the mark
/// before its call and asks `take_store_busy` after an error, and tells "the
/// store was busy, try again" from a real failure. No errno is added.
fn note_store_busy(e: &(dyn std::error::Error + 'static)) {
    if chunk_store::is_store_busy(e) {
        chunk_store::mark_store_busy();
    }
}

/// The errno of a failed `prepare_manifest` (the put of a manifest page):
/// EIO, as for a failed content put. A busy store sets the busy mark of this
/// thread (the chunk-store mark), so the caller that can wait tries again, as
/// after a busy content put (#830). The caller installs no digest.
fn manifest_err(e: MetaError) -> i32 {
    eprintln!("[{}][FUSE] manifest store error: {e}", ts());
    match &e {
        // A busy page put (owner answer Q1 of Phase 71): the busy mark of
        // this thread, so the caller that can wait tries again.
        MetaError::Busy { .. } => chunk_store::mark_store_busy(),
        MetaError::Io(e) => note_store_busy(e),
        _ => {}
    }
    libc::EIO
}

/// The errno of a failed read of the committed state of a file (its inode or
/// its manifest) in a write step (CR-01 of the Phase 72 review): a read error
/// is an errno, never "size 0" or "no content", which would make the write
/// overwrite or lose the committed bytes. A busy store sets the busy mark of
/// this thread, as `manifest_err` does. The caller maps `NotFound` first.
fn meta_read_err(e: MetaError) -> i32 {
    eprintln!("[{}][FUSE] metadata read error: {e}", ts());
    match &e {
        // The typed busy error of Phase 71 (`store_io::busy_or`).
        MetaError::Busy { .. } => chunk_store::mark_store_busy(),
        MetaError::Io(io) => note_store_busy(io),
        _ => {}
    }
    meta_error_to_errno(&e)
}

/// Set the busy mark of this thread, as a busy store call does (tests of
/// the retry loops). See `chunk_store::mark_store_busy`.
#[cfg(test)]
pub(crate) fn mark_store_busy_for_test() {
    chunk_store::mark_store_busy();
}

/// Clear the busy mark of this thread. See `chunk_store::clear_store_busy`.
pub(crate) fn clear_store_busy() {
    chunk_store::clear_store_busy();
}

/// True if a store call of this thread ended on a busy store since the last
/// `clear_store_busy`; clears the mark. See `chunk_store::take_store_busy`.
pub(crate) fn take_store_busy() -> bool {
    chunk_store::take_store_busy()
}

/// Add `n` to a thread-local counter.
fn add_to(counter: &'static std::thread::LocalKey<std::cell::Cell<u64>>, n: u64) {
    counter.with(|c| c.set(c.get() + n));
}

/// A function the tests run inside a rebase (see `test_set_rebase_hook`).
pub type RebaseHook = Arc<dyn Fn() + Send + Sync>;

/// A function the tests run on the bytes of each read through the per-inode
/// reader (see `test_set_read_bytes_hook`): argument 1 is the inode,
/// argument 2 the bytes, which it may change. On an open write handle these
/// bytes are a part of the reply, before the pending writes go on top.
pub type ReadBytesHook = Arc<dyn Fn(u64, &mut Vec<u8>) + Send + Sync>;

/// A point where a test can park a request (see `test_set_pause_hook`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pause {
    /// A size change of a closed file has claimed the inode: its transient
    /// cell is locked and in the cell map, the stripe is released.
    SizeClaimed,
    /// A size change found the stripe of its inode held by another request,
    /// before it waits for that stripe. It holds no lock.
    SizeStripeWait,
    /// A create, mkdir, mknod or symlink (`new_entry`) found a stripe of
    /// the parent or of the new inode held by another request, before it
    /// waits for the stripes. It holds no lock.
    EntryStripeWait,
    /// A setattr of other fields (or another `with_inode_locked` call)
    /// holds the stripe and has read the cell map, before it locks a cell.
    FieldsStriped,
    /// A commit (`commit_timer`) is past its first shutdown check and holds
    /// the head lock, before it waits for the exclusive gate.
    CommitGateWait,
    /// A commit has made its cut and released the exclusive gate, before it
    /// writes the nodes; it holds the head lock and the commit lock.
    CommitGateReleased,
    /// The final unit of `shutdown` made the final commit and shut down the
    /// WAL, before it closes the chunk store; it holds the gate shared.
    FinalCommitMade,
}

/// A function the tests run at a `Pause` point (see `test_set_pause_hook`).
pub type PauseHook = Arc<dyn Fn(Pause) + Send + Sync>;

/// Write mode for an open file handle.
///
/// Streaming mode is the default for sequential writes (O(log N) memory).
/// Overlay mode is a one-way fallback for non-sequential writes: the stored
/// content (a root that the manifest names) plus the extents written since
/// then. Its memory follows the written bytes, not the file size. A handle in
/// Overlay mode goes back to Streaming only through a truncate to 0.
enum WriteMode {
    Streaming {
        state: Stream,
        next_expected_offset: u64,
        /// Writes that arrived ahead of `next_expected_offset` (writes can
        /// arrive in parallel). Non-overlapping; drained into `state` when
        /// the gap closes. Bounded by `REORDER_WINDOW` bytes.
        pending: BTreeMap<u64, Vec<u8>>,
    },
    Overlay(Overlay),
}

/// Open write state of one inode (in its `FileCell`, shared by all its
/// write handles).
///
/// Created at the first `open()` with `O_WRONLY` or `O_RDWR`.
/// Ended at the last write-handle `release()`. Writes are streamed incrementally into FastCDC
/// chunks and a manifest tree (`content::Stream`) — O(log N) memory regardless
/// of file size — unless a non-sequential write triggers fallback to
/// Overlay mode (memory follows the written bytes, not the file size).
///
/// Lifecycle:
/// - Created with `WriteMode::Streaming` and `byte_count = 0`.
/// - Sequential writes: `state.push_bytes()` called on each write, `byte_count` incremented.
/// - Non-sequential write: one-way transition to `WriteMode::Overlay`.
/// - `cas_committed` set to `true` after fsync/flush commits to CAS.
/// - `cas_committed` set to `false` when new writes arrive (dirty again).
/// - `last_committed_root` tracks the most recently committed ObjectKey
///   (the root that the manifest names).
struct OpenFileState {
    ino: u64,
    /// Write mode — Streaming (sequential, O(log N)) or Overlay (non-sequential).
    write_mode: WriteMode,
    /// Total bytes written. Tracks inode size (for an overlay: its `size`).
    byte_count: u64,
    /// True if the manifest was committed to CAS by a prior flush/fsync and the
    /// state has not been dirtied by subsequent writes.
    cas_committed: bool,
    /// The most recently committed ObjectKey root: the root that the
    /// manifest names. An install is skipped when the new root is this one.
    last_committed_root: Option<ObjectKey>,
    /// Size set by setattr while streaming (macOS cp extends the file before
    /// writing it). Bytes between the stream end and this size are zeros;
    /// they are added at fsync/release instead of materializing the file.
    min_size: u64,
    /// Time of the last change to the content through this state. The flush
    /// stamps it as the file's mtime, so a flush at fsync, release or commit
    /// (or at the end of a replay) does not move mtime to its own time.
    modified: Option<(i64, u32)>,
    /// Generation of the stream (D-02): a new value (from the process-wide
    /// counter of `overlay::next_gen`) at each change of the stream, its
    /// pending writes, `min_size` or `byte_count`, and at the switch to an
    /// overlay. A truncate to 0 makes a new state, so it gets a new value
    /// too. A stream step publishes only if it is unchanged. (An overlay
    /// keeps its own generation.)
    generation: u64,
}

impl OpenFileState {
    /// A fresh stream: nothing written yet.
    fn new(ino: u64) -> Self {
        OpenFileState {
            ino,
            write_mode: WriteMode::Streaming { state: Stream::default(), next_expected_offset: 0, pending: BTreeMap::new() },
            byte_count: 0,
            cas_committed: false,
            last_committed_root: None,
            min_size: 0,
            modified: None,
            generation: next_gen(),
        }
    }
}

/// Phase A of a rebase step (see `SliceFsFilesystem::rebase_unlocked`).
struct StepPlan {
    /// The overlay generation the step starts from.
    generation: u64,
    /// Logical size of the overlay (and of the new root).
    size: u64,
    /// The stored pieces, as `(start, len)` heads of extents.
    pieces: Vec<(u64, usize)>,
    free: usize,
    cost_before: usize,
}

/// How `SliceFsFilesystem::flush_cell` runs its I/O phase.
#[derive(Clone, Copy)]
enum FlushIo {
    /// In the cell hold: only where no request runs (the commit cut under
    /// the exclusive gate, destroy).
    Locked,
    /// With the cell unlocked and no step token (fsync, flush).
    Unlocked,
    /// With the cell unlocked as the cell's step (`CellGuard::run_step`):
    /// the last release. The caller makes sure no step is in flight.
    Step,
}

/// The fields of the debug line of a switch to an overlay: made in the
/// write's cell hold, printed by `write_logged` after it.
struct SwitchNote {
    ino: u64,
    offset: u64,
    expected: u64,
    pending: usize,
    fresh: bool,
    overlap: bool,
}

/// The open write state of one inode, shared by every handle of it (D-03).
/// Requests lock it in place; no request takes the state out.
struct FileCell {
    ino: u64,
    /// The cell of a closed-file size change (`FileCell::transient`): it
    /// only orders an open or another size change after the splice. Readers
    /// never lock it.
    transient: bool,
    state: sync::Mutex<CellState>,
    /// `dirty_cost` of the state when its guard last synced (see
    /// `CellGuard`); `SliceFsFilesystem::dirty_total` is the sum.
    dirty: AtomicUsize,
    /// True if the state was a stream when its guard last synced (the
    /// flusher reads it with no cell lock, to step overlays first).
    stream: AtomicBool,
    /// The flusher clock (`FlushCtl::now_ms`) at the last applied write; 0
    /// for none. `write_in_cell` stores it after the apply.
    last_write: AtomicU64,
    /// The flusher clock when the dirty cost went from 0 to above 0; 0 when
    /// the cell is clean. The age of the dirty data starts again only when
    /// the cell is clean (the Linux `dirtied_when` rule; `sync_dirty`).
    dirty_since: AtomicU64,
    /// Failed flusher steps in a row; 0 after a step that freed.
    flush_fails: AtomicU32,
    /// The flusher clock before which the flusher does not try the cell
    /// again after a failed step; 0 for none.
    flush_retry_at: AtomicU64,
}

impl FileCell {
    /// A cell whose lock is timed (`lock-stats`) on `clock`, the clock of
    /// the store.
    fn new(ino: u64, clock: &Arc<dyn storage_engine::Clock>) -> Self {
        Self::make(ino, false, clock)
    }

    /// The cell of a size change of a closed file (case B of
    /// `setattr_size_logged`).
    fn transient(ino: u64, clock: &Arc<dyn storage_engine::Clock>) -> Self {
        Self::make(ino, true, clock)
    }

    fn make(ino: u64, transient: bool, clock: &Arc<dyn storage_engine::Clock>) -> Self {
        let state = CellState {
            file: OpenFileState::new(ino),
            write_handles: 0,
            retired: false,
            stepping: None,
            cap_writers: 0,
            last_published_gen: 0,
        };
        FileCell {
            ino,
            transient,
            state: sync::Mutex::new_keyed(Rank::Cell, ino, state).timed(Site::FileCell, clock),
            dirty: AtomicUsize::new(0),
            stream: AtomicBool::new(true),
            last_write: AtomicU64::new(0),
            dirty_since: AtomicU64::new(0),
            flush_fails: AtomicU32::new(0),
            flush_retry_at: AtomicU64::new(0),
        }
    }
}

struct CellState {
    file: OpenFileState,
    /// Open write handles of the inode.
    write_handles: usize,
    /// Set at the last write-handle release, under the lock and before the
    /// cell leaves the map. A holder of an old `Arc` that finds it set must
    /// look the inode up again (or, if it only reads, use the manifest).
    retired: bool,
    /// The step token: set while one I/O step of this cell (a stream push,
    /// a gap fill, the first-write content check, the switch to an overlay,
    /// a rebase step) runs with the cell unlocked (D-02); at most one at a
    /// time. Stream writers wait for it with the cell unlocked
    /// (`CellGuard::wait_step`); a writer over the limit skips its rebase
    /// step. Readers and flushes never take it or wait for it. A fallback
    /// step (`stream_step_fallback`, #655) takes no token: it holds the cell
    /// lock across its I/O, so readers, fsync, the flusher step and the
    /// release of the same file wait on the cell lock for that step. The
    /// read-only locked twins (the append size read, the content check) do
    /// not publish, so one locked turn of a write can hold the cell across
    /// two metadata reads and one step (IN-04 of the Phase 72 review). A
    /// setattr or xattr change of the file waits for the cell with no stripe
    /// held (`with_inode_locked`, WR-01). This is the accepted cost of the
    /// fallback (D-01), and it comes only after K dropped steps in a row.
    stepping: Option<StepToken>,
    /// Writers of the cell at the hard cap (`CellGuard::enter_cap`). While
    /// it is not 0, no ordinary rebase step starts (`rebase_cell`), and an
    /// overlay writer waits for the step in flight before it applies
    /// (`write_in_cell`), so the step of a writer at the cap publishes
    /// (CR-01): a write that adds no cost (an overwrite) is not stopped by
    /// the cap, and without this it would drop every step at the cap.
    cap_writers: usize,
    /// The stream generation of the last flush snapshot that was installed,
    /// or a newer value after another install of the manifest (a switch to
    /// an overlay, a truncate to 0): a flush of an older snapshot is not
    /// installed (RESEARCH Pitfall 5).
    last_published_gen: u64,
}

/// The step token of a cell (`CellState::stepping`): it ends (`done`) when
/// the step ends, and its progress count moves with each store put or read
/// of the step's I/O (`chunk_store::with_progress`, WR-05).
#[derive(Clone, Default)]
struct StepToken {
    done: SyncWait,
    progress: Arc<AtomicU64>,
}

/// Ends the step token of `run_step` when it is dropped. On a panic in the
/// step's I/O it also clears the token from the cell (WR-06), so waiters
/// and later steps do not wait for a step that never ends.
struct StepEnd<'a> {
    cell: &'a FileCell,
    token: &'a StepToken,
}

impl Drop for StepEnd<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // The panic came from the I/O phase: the cell is unlocked.
            let mut state = self.cell.state.lock();
            if state.stepping.as_ref().is_some_and(|t| Arc::ptr_eq(&t.progress, &self.token.progress)) {
                state.stepping = None;
            }
        }
        self.token.done.done();
    }
}

/// A locked cell. When it is dropped (and at `sync_dirty`), it moves
/// `FileCell::dirty` and the global dirty total by the change of the cell's
/// `dirty_cost`, with the cell lock still held.
struct CellGuard<'a> {
    total: &'a AtomicUsize,
    /// For the flusher clock of `sync_dirty`.
    ctl: &'a FlushCtl,
    cell: &'a FileCell,
    /// `None` only inside `unlocked`.
    state: Option<sync::MutexGuard<'a, CellState>>,
    /// Debug lines made in the hold; printed when the guard is dropped,
    /// after the cell lock is released (a stderr write can stall).
    notes: Vec<String>,
    /// Set by a finalize after `FINAL_TRIES` forced drops in a row: the
    /// steps of this guard no longer consult the drop hook.
    no_drop_hook: bool,
    /// This writer is counted in `CellState::cap_writers`.
    at_cap: bool,
    /// The content store of the file system: its progress count and its
    /// stop flag feed `wait_step`.
    content: &'a Content,
    /// The stall limit of the file system (`mount.stall_limit`).
    stall_limit: Duration,
}

impl CellGuard<'_> {
    /// Run `f` with the cell unlocked (the dirty cost is synced first), then
    /// lock it again. The state can change meanwhile, and the cell can be
    /// retired: the caller checks again.
    fn unlocked<R>(&mut self, f: impl FnOnce() -> R) -> R {
        self.sync_dirty();
        self.state = None;
        let r = f();
        self.state = Some(self.cell.state.lock());
        r
    }

    /// Run `io` as the one step in flight of the cell: set a fresh token,
    /// run `io` with the cell unlocked (its store work moves the token's
    /// progress count), lock again, then clear the token and wake its
    /// waiters. `io` returns its error as a value; a panic in it clears
    /// the token too (`StepEnd`, WR-06). The caller makes sure no token is
    /// set, and checks `retired`, the mode and the generation after it.
    fn run_step<R>(&mut self, io: impl FnOnce() -> R) -> R {
        debug_assert!(self.stepping.is_none(), "one step in flight per cell");
        let token = StepToken::default();
        self.stepping = Some(token.clone());
        let _end = StepEnd { cell: self.cell, token: &token };
        let r = self.unlocked(|| chunk_store::with_progress(&token.progress, io));
        self.stepping = None;
        r
    }

    /// Wait, with the cell unlocked, until no step of the cell is in flight
    /// (WR-05, WAIT-01). The wait goes on while the store or the step makes
    /// progress: its key is the identity and the progress count of the step
    /// token and the progress count of the store (`request::Patience`); a
    /// new step token (another holder) is a change too. It ends with EIO
    /// only after `stall_limit` with no change of the key (counts
    /// `step_wait`), at the request deadline (counts `request_deadline`; the
    /// deadline wins a tie), or at once when the stop flag of the store is
    /// set (counts nothing). Store progress that came while no wait of the
    /// request ran moves the deadline when the wait starts
    /// (`Patience::start`, review CR-01); a new step token alone is the
    /// start of the next wait, not progress, and does not move it. The
    /// caller checks `retired` and the mode again after it.
    fn wait_step(&mut self) -> Result<(), i32> {
        if self.stepping.is_none() {
            return Ok(());
        }
        // The clock of the request deadline, else the clock of the file
        // system (in a mount they are the same).
        let clock = crate::request::deadline().map_or_else(|| Arc::clone(&self.ctl.clock), |d| Arc::clone(d.clock()));
        // A test sees this request in the wait (`test_step_waiters`).
        let ctl = self.ctl;
        let _waiting = Waiting::enter(&ctl.step_waiters);
        let stop = self.content.stop_flag();
        let mut p = Patience::start(self.content, self.stall_limit, crate::request::deadline());
        while let Some(token) = self.stepping.clone() {
            let part = || (Arc::as_ptr(&token.progress) as usize, token.progress.load(Ordering::Relaxed));
            // The part is read in the snapshot of the check (#853).
            match p.check_with(part) {
                Verdict::Wait => {}
                Verdict::Stopped => return Err(libc::EIO),
                Verdict::Deadline => {
                    ctl.busy_sources.request_deadline.fetch_add(1, Ordering::Relaxed);
                    return Err(libc::EIO);
                }
                Verdict::Stalled => {
                    ctl.busy_sources.step_wait.fetch_add(1, Ordering::Relaxed);
                    return Err(libc::EIO);
                }
            }
            // The step ended, the time is up, or the key changed or the stop
            // flag was set: the next turn sees which. A change of the store
            // count alone (the step token is still) also ticks the pool
            // watchdog in `check` (review WR-01, owner choice): a holder that
            // waits for the uploads of other work does not move its token,
            // and a tick only on the token would abort such a wait after
            // `SUBMIT_WAIT`. The cost: a stuck holder is not seen by the
            // watchdog while the store moves for other work
            // (docs/design/request-handling.md).
            let left = p.left();
            self.unlocked(|| token.done.wait_on_until(&*clock, left, &|| stop.is_set() || p.changed(part())));
        }
        Ok(())
    }

    /// Count this writer as one at the hard cap (once) until `leave_cap`
    /// or the drop of the guard.
    fn enter_cap(&mut self) {
        if !self.at_cap {
            self.at_cap = true;
            self.cap_writers += 1;
        }
    }

    /// The writer is no longer at the hard cap.
    fn leave_cap(&mut self) {
        if self.at_cap {
            self.at_cap = false;
            self.cap_writers -= 1;
        }
    }

    fn sync_dirty(&self) {
        let Some(state) = &self.state else { return };
        let cost = if state.retired { 0 } else { dirty_cost(&state.file) };
        self.cell.stream.store(matches!(state.file.write_mode, WriteMode::Streaming { .. }), Ordering::Relaxed);
        let old = self.cell.dirty.swap(cost, Ordering::Relaxed);
        if old == 0 && cost > 0 {
            self.cell.dirty_since.store(self.ctl.now_ms(), Ordering::Relaxed);
        } else if cost == 0 {
            self.cell.dirty_since.store(0, Ordering::Relaxed);
        }
        match dirty_move(old, cost) {
            DirtyMove::Add(d) => {
                self.total.fetch_add(d, Ordering::Relaxed);
            }
            DirtyMove::Sub(d) => {
                self.total.fetch_sub(d, Ordering::Relaxed);
            }
        }
    }
}

/// The change of the shared dirty total when the cost of one cell goes
/// from `old` to `cost`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirtyMove {
    Add(usize),
    Sub(usize),
}

/// The move of the shared total for a cell cost `old` -> `cost` (no wrap:
/// the difference of the two). Kani proves that the total stays the sum of
/// the costs (`mod proofs`).
fn dirty_move(old: usize, cost: usize) -> DirtyMove {
    if cost >= old {
        DirtyMove::Add(cost - old)
    } else {
        DirtyMove::Sub(old - cost)
    }
}

/// The hard cap of a dirty `limit` (see `hard_cap`), saturating, so at
/// least `limit` (Kani proof in `mod proofs`).
fn hard_cap_of(limit: usize) -> usize {
    limit.saturating_add(limit / crate::overlay::GROW_DIV).saturating_add(2 * REBASE_STEP)
}

impl Deref for CellGuard<'_> {
    type Target = CellState;
    fn deref(&self) -> &CellState {
        self.state.as_ref().expect("cell locked")
    }
}

impl DerefMut for CellGuard<'_> {
    fn deref_mut(&mut self) -> &mut CellState {
        self.state.as_mut().expect("cell locked")
    }
}

impl Drop for CellGuard<'_> {
    fn drop(&mut self) {
        if self.at_cap {
            if self.state.is_none() {
                // A panic in an unlocked phase: lock again to uncount.
                self.state = Some(self.cell.state.lock());
            }
            self.leave_cap();
        }
        self.sync_dirty();
        self.state = None;
        for line in self.notes.drain(..) {
            eprintln!("{line}");
        }
    }
}

/// Shards of the cell map (Claude's discretion).
const CELL_SHARDS: usize = 16;

/// `ino -> Arc<FileCell>` in `CELL_SHARDS` shards. A shard lock is held only
/// to find, add or remove an `Arc`, never while a cell is locked by the
/// same caller, except to remove a retired cell (cell rank, then shard rank).
/// The locks of the map and of its cells are timed (`lock-stats`) on
/// `clock`, the clock of the store.
struct CellMap {
    shards: [sync::Mutex<HashMap<u64, Arc<FileCell>>>; CELL_SHARDS],
    clock: Arc<dyn storage_engine::Clock>,
}

impl CellMap {
    fn new(clock: &Arc<dyn storage_engine::Clock>) -> Self {
        CellMap {
            shards: std::array::from_fn(|_| sync::Mutex::new(Rank::Short, HashMap::new()).timed(Site::CellMap, clock)),
            clock: Arc::clone(clock),
        }
    }

    fn shard(&self, ino: u64) -> &sync::Mutex<HashMap<u64, Arc<FileCell>>> {
        &self.shards[(ino % CELL_SHARDS as u64) as usize]
    }

    fn get(&self, ino: u64) -> Option<Arc<FileCell>> {
        self.shard(ino).lock().get(&ino).cloned()
    }

    fn get_or_insert(&self, ino: u64) -> Arc<FileCell> {
        Arc::clone(self.shard(ino).lock().entry(ino).or_insert_with(|| Arc::new(FileCell::new(ino, &self.clock))))
    }

    /// Add `cell` if the map has no cell of its inode; false if it has one.
    fn insert_new(&self, cell: &Arc<FileCell>) -> bool {
        let mut m = self.shard(cell.ino).lock();
        if m.contains_key(&cell.ino) {
            return false;
        }
        m.insert(cell.ino, Arc::clone(cell));
        true
    }

    /// Remove `cell` (only if the map still holds this very cell).
    fn remove(&self, cell: &Arc<FileCell>) {
        let mut m = self.shard(cell.ino).lock();
        if m.get(&cell.ino).is_some_and(|c| Arc::ptr_eq(c, cell)) {
            m.remove(&cell.ino);
        }
    }

    /// Every cell, collected shard by shard (one shard lock at a time).
    fn all(&self) -> Vec<Arc<FileCell>> {
        self.shards.iter().flat_map(|sh| sh.lock().values().cloned().collect::<Vec<_>>()).collect()
    }
}

/// The answer of `SliceFsFilesystem::throttle_write` to a write: with
/// `pay`, the write pays for the budget with steps of its own file
/// (`pay_budget`, the Phase 19 path); without it, it does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admit {
    pub pay: bool,
}

/// The flags of the flush control block, under its lock.
#[derive(Default)]
pub(crate) struct FlushFlags {
    /// The flusher must end (set once, never cleared).
    pub(crate) stop: bool,
    /// A write found the total at or above half the budget: the flusher
    /// makes a pass now, not at the end of its pass interval (see
    /// `FlushCtl::empty_pass` for when a write does not kick).
    pub(crate) kicked: bool,
    /// Test hook: the flusher makes no pass.
    pub(crate) paused: bool,
    /// The number of the last pass that began (`flush_pass`).
    pub(crate) pass_begun: u64,
    /// The number of the last pass that came to its normal end.
    pub(crate) pass_done: u64,
    /// The clock track of the flusher loop, while it runs (`Clock::track`;
    /// `None` on a clock that does not track). A kick marks it as running
    /// (`FlushFlags::kick`).
    pub(crate) track: Option<std::sync::Weak<dyn storage_engine::LoopTrack>>,
    /// The pass `pass_done` could not free memory: it published no step,
    /// and a step failed or its last pick found no candidate with the
    /// total at or above the budget. A throttled writer then does not wait
    /// for the limit (`throttle_write`).
    pub(crate) pass_stuck: bool,
}

impl FlushFlags {
    /// Ask the flusher for a pass now; the caller notifies `FlushCtl::wake`
    /// after it. It also tells the clock that the flusher runs now (as the
    /// retry thread does in `has_work`): else a clock that a test moves
    /// sees the flusher as "waits for its timed pass" until the woken thread
    /// runs, and an `advance` does not wait for the pass of the kick. Under
    /// the flags lock: the flusher marks its wait under this lock too, so
    /// the mark of the kick comes after the mark of the wait.
    pub(crate) fn kick(&mut self) {
        self.kicked = true;
        if let Some(t) = self.track.as_ref().and_then(std::sync::Weak::upgrade) {
            t.runs();
        }
    }
}

/// The flush control block (Phase 20): the flusher thread and throttled
/// writers meet here. It is in its own `Arc`, so a flusher thread can wait
/// on it with no `Arc` of the file system.
pub(crate) struct FlushCtl {
    /// `Rank::Short`; never held across another lock.
    pub(crate) flags: sync::Mutex<FlushFlags>,
    /// The flusher waits on it between passes.
    pub(crate) wake: sync::Condvar,
    /// Throttled writers wait on it; the flusher notifies it after each step.
    pub(crate) freed: sync::Condvar,
    /// True while a flusher loop runs. With no flusher, a writer over the
    /// budget does not wait (it pays at once).
    pub(crate) running: raw::atomic::AtomicBool,
    /// The wait limit of a throttled writer, in ms (`THROTTLE_WAIT`).
    pub(crate) throttle_wait_ms: raw::atomic::AtomicU64,
    /// The pass interval of the flusher, in ms (`FLUSH_PASS`).
    pub(crate) pass_ms: raw::atomic::AtomicU64,
    /// The idle time of a file, in ms (`DIRTY_IDLE`).
    pub(crate) idle_ms: AtomicU64,
    /// The maximum age of dirty data, in ms (`DIRTY_EXPIRE`).
    pub(crate) expire_ms: AtomicU64,
    /// The hot window, in ms (`HOT_WINDOW`).
    pub(crate) hot_ms: AtomicU64,
    /// The clock of the file system (`SliceFsFilesystem::clock`): the
    /// flusher clock (`now_ms`) and the flusher wait read it.
    pub(crate) clock: Arc<dyn storage_engine::Clock>,
    /// The last pass published no step, and its last pick found no
    /// candidate with the total at or above half the budget. While it is
    /// true, a write below the budget does not kick the flusher: with one
    /// hot file, each write would else cause one more empty pass. A step
    /// that was skipped, dropped or failed does not count: the cell was
    /// busy (it is hot now) or is in its back-off, and only time makes it
    /// a candidate again (the timed pass). A pass below
    /// half the budget leaves it false, so the first write that finds the
    /// total at half kicks. The next pass sets it again: a timed pass, or
    /// a pass kicked at the budget. Only `end_pass` stores it, under the
    /// flags lock; a write reads it with no lock first and again under that
    /// lock before it kicks (`kick_for`).
    pub(crate) empty_pass: raw::atomic::AtomicBool,
    /// Writers in a throttle wait now.
    pub(crate) throttled_now: raw::atomic::AtomicUsize,
    /// Requests that wait now for a step in flight of another request
    /// (`CellGuard::wait_step`).
    pub(crate) step_waiters: raw::atomic::AtomicUsize,
    /// Requests that wait now for a cell lock that another request holds
    /// (`lock_cell`).
    pub(crate) cell_waiters: raw::atomic::AtomicUsize,
    pub(crate) passes: AtomicU64,
    pub(crate) steps: AtomicU64,
    pub(crate) published: AtomicU64,
    pub(crate) drops: AtomicU64,
    pub(crate) skips: AtomicU64,
    pub(crate) errors: AtomicU64,
    pub(crate) busy: AtomicU64,
    /// The busy-source counters of the `App` (not `busy`: that is the
    /// flusher busy steps).
    pub(crate) busy_sources: Arc<storage_engine::BusyCounters>,
    pub(crate) throttled: AtomicU64,
    pub(crate) timeouts: AtomicU64,
    pub(crate) stop_exits: AtomicU64,
    pub(crate) no_room_exits: AtomicU64,
    pub(crate) max_wait_ms: AtomicU64,
    /// Overlay save steps (`rebase_unlocked`) that published, from any
    /// thread, and the dirty cost they freed ([Stats]).
    pub(crate) save_steps: AtomicU64,
    pub(crate) freed_bytes: AtomicU64,
    /// The flusher clock when the flusher loop last started (0: never).
    pub(crate) started_ms: AtomicU64,
}

impl FlushCtl {
    fn new(clock: Arc<dyn storage_engine::Clock>, busy_sources: Arc<storage_engine::BusyCounters>) -> Self {
        FlushCtl {
            flags: sync::Mutex::new(Rank::Short, FlushFlags::default()),
            wake: sync::Condvar::new(),
            freed: sync::Condvar::new(),
            running: raw::atomic::AtomicBool::new(false),
            throttle_wait_ms: raw::atomic::AtomicU64::new(THROTTLE_WAIT.as_millis() as u64),
            pass_ms: raw::atomic::AtomicU64::new(FLUSH_PASS.as_millis() as u64),
            idle_ms: AtomicU64::new(DIRTY_IDLE.as_millis() as u64),
            expire_ms: AtomicU64::new(DIRTY_EXPIRE.as_millis() as u64),
            hot_ms: AtomicU64::new(HOT_WINDOW.as_millis() as u64),
            clock,
            empty_pass: raw::atomic::AtomicBool::new(false),
            throttled_now: raw::atomic::AtomicUsize::new(0),
            step_waiters: raw::atomic::AtomicUsize::new(0),
            cell_waiters: raw::atomic::AtomicUsize::new(0),
            passes: AtomicU64::new(0),
            steps: AtomicU64::new(0),
            published: AtomicU64::new(0),
            drops: AtomicU64::new(0),
            skips: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            busy: AtomicU64::new(0),
            busy_sources,
            throttled: AtomicU64::new(0),
            timeouts: AtomicU64::new(0),
            stop_exits: AtomicU64::new(0),
            no_room_exits: AtomicU64::new(0),
            max_wait_ms: AtomicU64::new(0),
            save_steps: AtomicU64::new(0),
            freed_bytes: AtomicU64::new(0),
            started_ms: AtomicU64::new(0),
        }
    }

    /// The flusher clock: ms of the clock of the file system plus 1, so it
    /// is always at least 1 (0 means "none" in the cell times). With the
    /// system clock it starts at the store open; the cell times are only
    /// compared with each other. A test moves it with the clock of the
    /// file system (a `ManualClock`).
    pub(crate) fn now_ms(&self) -> u64 {
        self.clock.now().as_millis() as u64 + 1
    }

    /// Wake throttled writers after the total fell. The lock is taken and
    /// released first: a writer checks the total under it, so it either saw
    /// the new total or waits already and gets the notify.
    pub(crate) fn notify_freed(&self) {
        drop(self.flags.lock());
        self.freed.notify_all();
    }

    /// The kick of a write that found the shared total `total` with the
    /// budget `budget` (`SliceFsFilesystem::throttle_write`): wake the
    /// flusher for a pass now at or above the budget, and at or above half
    /// the budget unless `empty_pass` is set. Takes no lock when no flusher
    /// runs or when the write does not kick. Two rules stop a kick that
    /// comes late from causing one more empty pass (issue #437). Below the
    /// budget it reads `empty_pass` again under the flags lock, where
    /// `end_pass` stores it: a write that read it before an empty pass
    /// ended must not set `kicked` after the flusher took the kick of its
    /// next pass. And it notifies with the lock still held: the flusher
    /// takes a kick under this lock, and it makes a pass after each wakeup,
    /// so a notify after the unlock could wake it again for a kick it took
    /// already.
    pub(crate) fn kick_for(&self, total: usize, budget: usize) {
        let at_budget = total >= budget;
        let quiet = || !at_budget && self.empty_pass.load(Ordering::Relaxed);
        if total < budget / 2 || quiet() || !self.running.load(Ordering::Acquire) {
            return;
        }
        let mut f = self.flags.lock();
        if quiet() {
            return;
        }
        f.kick();
        self.wake.notify_all();
    }

    /// The end of flusher pass `seq` (`flusher::flush_pass`): under the
    /// flags lock, store `empty` in `empty_pass` (`kick_for` reads it again
    /// under this lock) and, if no later pass ended first, `stuck` in
    /// `pass_stuck`. Then wake the throttled writers: a throttled writer
    /// checks `pass_stuck` under the flags lock.
    pub(crate) fn end_pass(&self, seq: u64, empty: bool, stuck: bool) {
        {
            let mut f = self.flags.lock();
            self.empty_pass.store(empty, Ordering::Relaxed);
            if seq > f.pass_done {
                (f.pass_done, f.pass_stuck) = (seq, stuck);
            }
        }
        self.freed.notify_all();
    }

    /// Ask the flusher loop to end and wake every throttled writer (the
    /// stop step of `SliceFsFilesystem::stop_flusher`; the M2 model calls
    /// it). The stop is set under the flags lock: a writer checks it under
    /// that lock, so it sees it or waits already and gets the notify.
    pub(crate) fn request_stop(&self) {
        self.flags.lock().stop = true;
        self.wake.notify_all();
        self.freed.notify_all();
    }
}

/// The counters of the flusher and the throttle (a copy, for tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlusherStats {
    /// Flusher passes.
    pub passes: u64,
    /// Flusher steps tried (skipped ones too).
    pub steps: u64,
    /// Steps that lowered the cost of their file.
    pub published: u64,
    /// Steps that ran and freed nothing (a dropped result).
    pub drops: u64,
    /// Steps not started: the cell had a step in flight, a writer at the
    /// hard cap, or was retired.
    pub skips: u64,
    /// Steps that failed.
    pub errors: u64,
    /// Steps that met a busy chunk store and were left for a later pass (not
    /// failures).
    pub busy: u64,
    /// Writes that waited in the throttle.
    pub throttled: u64,
    /// Throttle waits that reached the wait limit.
    pub timeouts: u64,
    /// Throttle waits that ended because the flusher stopped or ended.
    pub stop_exits: u64,
    /// Throttle waits that ended because a flusher pass could not free
    /// memory (`FlushFlags::pass_stuck`).
    pub no_room_exits: u64,
    /// The longest throttle wait, in ms.
    pub max_wait_ms: u64,
    /// Overlay save steps that published (flusher and request threads).
    pub save_steps: u64,
    /// The dirty cost that those steps freed, in bytes.
    pub freed_bytes: u64,
}

/// A dirty cell that the flusher can step (see `flush_targets`).
pub(crate) struct FlushTarget {
    cell: Arc<FileCell>,
}

impl FlushTarget {
    pub(crate) fn ino(&self) -> u64 {
        self.cell.ino
    }

    /// The dirty cost of the cell when its guard last synced.
    pub(crate) fn dirty(&self) -> usize {
        self.cell.dirty.load(Ordering::Relaxed)
    }

    /// True if the cell was a stream when its guard last synced.
    pub(crate) fn is_stream(&self) -> bool {
        self.cell.stream.load(Ordering::Relaxed)
    }

    /// The flusher clock at the last applied write (0: none).
    pub(crate) fn last_write(&self) -> u64 {
        self.cell.last_write.load(Ordering::Relaxed)
    }

    /// The flusher clock when the cell became dirty (0: clean).
    pub(crate) fn dirty_since(&self) -> u64 {
        self.cell.dirty_since.load(Ordering::Relaxed)
    }

    /// True if the cell is in its back-off after a failed step at `now`.
    pub(crate) fn backed_off(&self, now: u64) -> bool {
        now < self.cell.flush_retry_at.load(Ordering::Relaxed)
    }

    /// Record a failed step at `now`: the next try comes after a back-off
    /// of `FLUSH_RETRY_MIN`, doubled for each earlier failure in a row, at
    /// most `FLUSH_RETRY_MAX`. Returns the back-off in ms.
    pub(crate) fn note_failed(&self, now: u64) -> u64 {
        let n = self.cell.flush_fails.fetch_add(1, Ordering::Relaxed).min(16);
        let ms = ((FLUSH_RETRY_MIN.as_millis() as u64) << n).min(FLUSH_RETRY_MAX.as_millis() as u64);
        self.cell.flush_retry_at.store(now.saturating_add(ms), Ordering::Relaxed);
        ms
    }

    /// Record a step that freed: the back-off ends.
    pub(crate) fn note_freed(&self) {
        self.cell.flush_fails.store(0, Ordering::Relaxed);
        self.cell.flush_retry_at.store(0, Ordering::Relaxed);
    }
}

/// The result of one flusher step (`SliceFsFilesystem::flush_step`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FlushStep {
    /// Not started (a step in flight, a writer at the cap, retired).
    Skipped,
    /// Ran and lowered the cost of the file by this many bytes.
    Freed(usize),
    /// Ran and freed nothing (a dropped result).
    Nothing,
    /// The chunk store was busy (a store wait ended in a busy error, issue
    /// #170): nothing was published, nothing failed; the cell goes in a
    /// back-off and is tried again later.
    Busy,
    /// The step met the stop of the store in a wait of the stop rule
    /// (`storage_engine::StopEnds`, Phase 73.1 D-07): after a stop signal an
    /// upload wait of the flusher thread ends at its next turn. Nothing was
    /// published and nothing failed: the data stays dirty for the final
    /// commit. It starts no back-off, adds to no count and prints no line.
    Stopped,
    /// Failed with this errno (nothing was published).
    Failed(i32),
}

/// Counts one waiter for the exclusive commit gate while it lives
/// (`hold_exclusive`: taken just before the wait, dropped when the gate is
/// held).
pub(crate) struct ExclusiveWait<'a>(&'a raw::atomic::AtomicUsize);

impl<'a> ExclusiveWait<'a> {
    fn enter(n: &'a raw::atomic::AtomicUsize) -> Self {
        n.fetch_add(1, Ordering::Relaxed);
        ExclusiveWait(n)
    }
}

impl Drop for ExclusiveWait<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Counts a request in a wait (`FlushCtl::step_waiters`,
/// `FlushCtl::cell_waiters`) until it is dropped (every exit of the wait).
struct Waiting<'a>(&'a raw::atomic::AtomicUsize);

impl<'a> Waiting<'a> {
    fn enter(n: &'a raw::atomic::AtomicUsize) -> Self {
        n.fetch_add(1, Ordering::Relaxed);
        Waiting(n)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Lowers `FlushCtl::throttled_now` when dropped (every exit of a wait).
struct ThrottledNow<'a>(&'a raw::atomic::AtomicUsize);

impl<'a> ThrottledNow<'a> {
    fn enter(n: &'a raw::atomic::AtomicUsize) -> Self {
        n.fetch_add(1, Ordering::Relaxed);
        ThrottledNow(n)
    }
}

impl Drop for ThrottledNow<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// An open file handle: its inode and its mode.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Handle {
    pub(crate) ino: u64,
    /// Opened for writing (`O_WRONLY` or `O_RDWR`).
    pub(crate) write: bool,
    /// Opened (or created) with `O_APPEND`: each write goes to the end of
    /// file taken under the cell lock (D-12).
    pub(crate) append: bool,
}

/// A handle that `SliceFsFilesystem::release_detach` took from the table:
/// its inode, and whether it was a write handle (then the second step of
/// the release, `finalize_released`, is due for the inode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Detached {
    pub(crate) ino: u64,
    pub(crate) write: bool,
}

/// What a test sees of a live cell (`SliceFsFilesystem::test_cell_of`).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellView {
    pub(crate) write_handles: usize,
    /// The cell holds bytes that are not stored (not `is_clean`).
    pub(crate) dirty: bool,
}

/// The per-inode reader of `SliceFsFilesystem::readers`, its seed and the
/// decoded-chunk slot of the inode. The seed is a fork of the reader, taken
/// after its last READ. A READ that finds the reader busy forks the seed (the
/// root, the cursor path and the node cache of that READ) when its key is
/// the root of the READ, so its node loads stay cached and it never waits.
/// The two locks are never held at once. Every reader of the inode (the
/// reader, a reader opened again for a new content, the seed, its forks and
/// a reader opened on the busy path) uses `slot`, so a chunk larger than the
/// READ that one READ fetched and checked is a hit for the next READ, also
/// for a READ in flight at the same time; the slot needs no reader lock.
struct InodeReader {
    reader: sync::Mutex<content::Reader>,
    seed: sync::Mutex<Option<content::Reader>>,
    slot: Arc<storage_engine::SlotOwner>,
}

impl InodeReader {
    /// An entry for `reader`, opened with `slot`, with a fork of it as the
    /// seed.
    fn new(reader: content::Reader, slot: Arc<storage_engine::SlotOwner>) -> Self {
        let seed = reader.fork();
        InodeReader { reader: sync::Mutex::new(Rank::Short, reader), seed: sync::Mutex::new(Rank::Short, Some(seed)), slot }
    }
}

/// Every open handle (read-only too), with the open count of each inode, so
/// the "is it open" check at unlink and close is O(1).
#[derive(Default)]
struct HandleTable {
    by_fh: HashMap<u64, Handle>,
    /// Open handles per inode (no entry: none).
    open_count: HashMap<u64, u32>,
    /// Inodes whose last link was removed while handles were still open.
    orphans: HashSet<u64>,
    /// The view of each open file handle of a following mount (plan 41-24): the
    /// commit that the handle was opened on. The handle reads that commit
    /// until it is closed, whatever the mount shows now; and the inode of the
    /// handle, so that the slot of an inode goes at the last handle of that
    /// inode on that view. Empty for a mount that does not follow.
    views: HashMap<u64, (Arc<View>, u64)>,
    /// The same for each open directory handle of a following mount.
    dir_views: HashMap<u64, Arc<View>>,
}

/// The visit of one directory entry by a readdir scan: the child ino, its
/// file type, the name bytes (D-4: UTF-8 or not) and the offset of the
/// next entry. `Break` stops the scan (a full reply buffer).
pub type DirVisit<'a> = dyn FnMut(u64, FileType, &[u8], u64) -> ControlFlow<()> + 'a;

/// The resume cursor of an open directory handle: the offset and the name
/// of each entry of its last readdir reply (bounded by the reply size). The
/// kernel asks for the next reply at the offset of the last entry it used,
/// which is in this page also when it did not use the whole reply.
struct DirCursor {
    ino: u64,
    /// The offset and the name bytes of each entry (D-4: a name need not
    /// be UTF-8).
    page: Vec<(u64, Vec<u8>)>,
}

/// A commit after its generation switch (`SliceFsFilesystem::commit_cut_begin`),
/// to be finished with the commit gate released (#108).
pub struct CommitCut<'a> {
    prepared: metadata::store::PreparedCommit<'a>,
}

/// The state of the requests of a mount (the `ctl/` server of the store
/// process, `crate::store_host`), from [`SliceFsFilesystem::ctl_state`]. A later
/// version can add a state, so a `match` outside this crate needs a `_` arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CtlState {
    /// The request thread serves `ctl/` requests.
    Running,
    /// The stop is set: no new request of this root is claimed. The one
    /// request in flight can still finish.
    Stopping,
    /// [`SliceFsFilesystem::stop_ctl`] ended: no request of this root runs.
    Stopped,
}

/// FUSE filesystem adapter backed by a [`DictMetadataStore`].
///
/// `meta` provides all inode/directory/manifest metadata.
/// `io` is the shared `StoreIo` used for file content reads/writes via
/// `get_node` / `put_node`. It is the same `Arc<Mutex<StoreIo>>`
/// held by `meta`, accessed via `meta.io().clone()`.
///
/// `cells` holds the open write state of each inode; `next_fh` allocates unique handles.
/// `store_path` is the on-disk store root used by `destroy()` to persist state.
///
/// Raw bytes flow directly into the Merkle tree; the chunk store compresses
/// each object (zstd) after its ID is computed.
/// ObjectKey is computed on raw bytes, enabling content-addressed deduplication.
/// What an unmount that leaves the write log for the next mount says about
/// the lease of the branch (#846 review IN-05).
pub const LEASE_STAYS: &str = "the lease of the branch stays, as after a crash: the next mount on this machine with the same journal folder (--local-dir) takes the branch at once and replays the log; a mount with another journal folder waits until the lease expires";

pub struct SliceFsFilesystem {
    pub(crate) meta: Arc<DictMetadataStore>,
    pub(crate) io: Arc<Mutex<StoreIo>>,
    /// One cell per inode with open write handles; every handle of the
    /// inode uses it (POSIX: every handle writes the same file).
    cells: CellMap,
    /// Sum of `FileCell::dirty` of all cells (see `pay_budget`).
    dirty_total: AtomicUsize,
    /// File content store (`<store>/packs/`).
    pub(crate) content: Content,
    /// A content reader per inode (keeps its node cache) with its seed and
    /// the decoded-chunk slot of the inode, see [`InodeReader`]; the map lock
    /// is held only to find or add one. A reader whose key no longer matches
    /// the file content is replaced on use. The map keeps at most 64 entries
    /// (a new inode empties a full map): the global slot cap bounds the
    /// slots, but not the node caches, so this clear stays for them, and it
    /// frees the slots of the entries too (review IN-01 of plan 55-07; the
    /// CONTEXT text "replacing the 64-entry clear" is about the slots only).
    /// The bytes of all slots are bounded by the slot cap of the store
    /// buffers, not by the map: the slot of an entry is freed when the last
    /// `Arc` of its owner drops (the map is emptied, a deleted inode is
    /// reclaimed), and at the last release of the inode. The old entries
    /// drop after the map unlock.
    readers: sync::Mutex<HashMap<u64, Arc<InodeReader>>>,
    // Per view. Only successful, single-key manifest pages are retained.
    manifest_roots: sync::Mutex<HashMap<ObjectKey, ObjectKey>>,
    /// `content::Reader::open` calls of the read paths of `read_root_with`
    /// (for tests: a READ that finds the per-inode reader busy forks its seed
    /// and opens none).
    cold_reader_opens: AtomicU64,
    /// Every open handle (read-only too), the open count of each inode and
    /// the orphans: keeps an unlinked inode alive until its last handle closes.
    handles: sync::Mutex<HandleTable>,
    /// The resume cursor of each open directory handle that has had a
    /// readdir reply (see `readdir_handle`); `releasedir` drops it. Never
    /// held across a store call.
    dir_cursors: sync::Mutex<HashMap<u64, DirCursor>>,
    /// Namespace stripes and the rename mutex (D-04): the namespace changes
    /// of one inode, its open and last-close decisions, setattr and xattr.
    ns: NamespaceLocks,
    next_fh: AtomicU64,
    pub(crate) store_path: Option<PathBuf>,
    /// The read-only daemon mode of a mount of a store with an unknown
    /// ro_compat flag: `destroy` writes nothing (see `test_destroy`), and each
    /// handler that changes the store gives EROFS (see `handlers.rs`).
    read_only: bool,
    /// Only set on a local, writable, per-operation mount at startup.
    pub(crate) checkpoint_log: Option<std::sync::Weak<storage_engine::BranchLog>>,
    /// Shared by FUSE callbacks, exclusive for a timed commit (see `commit_gate()`).
    commit_gate: Arc<raw::RwLock<()>>,
    /// The wake of the requests that wait for `commit_gate`: the end of each
    /// exclusive hold of the gate calls it (#839; see `GateWake`).
    gate_wake: GateWake,
    /// True while the write log is replayed: requests are not logged again.
    replaying: std::sync::atomic::AtomicBool,
    /// Dirty limit of one overlay (`DIRTY_LIMIT`; tests set it lower).
    dirty_limit: AtomicUsize,
    /// Dirty budget of all open files (`DIRTY_BUDGET`; tests set it lower).
    dirty_budget: AtomicUsize,
    /// Step of the last release (`FINAL_STEP`; tests set it lower).
    final_step: AtomicUsize,
    /// Rebases done so far (for tests).
    rebase_count: AtomicU64,
    /// `Write` payload bytes the last commit logged again (for tests).
    last_relog_bytes: AtomicU64,
    /// The time (ns of the clock of the mount) that the last commit of
    /// `commit_timer` held the gate exclusively, also when its cut failed
    /// (for tests).
    last_gate_hold: AtomicU64,
    /// Run inside each rebase, after the new root is finished and before it
    /// is installed, with the cell unlocked unless the step holds it (for
    /// tests: online GC during a rebase, a parked rebase). A size change of
    /// a closed file runs it after its splice, with its transient cell
    /// locked.
    rebase_hook: sync::Mutex<Option<RebaseHook>>,
    /// Run inside each read through the per-inode reader, with it locked
    /// (for tests: a reader parked in the middle of a read).
    read_hook: sync::Mutex<Option<RebaseHook>>,
    /// Run on the bytes of each read through the per-inode reader (on an open
    /// write handle, a part of the reply before the pending writes go on
    /// top), with no lock of this file system held (for tests: a broken read
    /// path).
    read_bytes_hook: sync::Mutex<Option<ReadBytesHook>>,
    /// True while `read_bytes_hook` holds a hook: `read_root` locks the
    /// hook only when this flag is set, so a read with no hook takes no lock.
    read_bytes_hook_on: AtomicBool,
    /// Run in the I/O phase of each stream step (a push, a settle, the end
    /// of a flush snapshot), with the cell unlocked (for tests: a parked
    /// streaming write or fsync).
    push_hook: sync::Mutex<Option<RebaseHook>>,
    /// Run in each mkdir, create and mknod after the new entry is linked
    /// and before its record is appended, with its stripes held (for
    /// tests: a parked mkdir or create).
    mkdir_hook: sync::Mutex<Option<RebaseHook>>,
    /// Run at each `Pause` point (for tests: a request parked at a known
    /// step of a race).
    pause_hook: sync::Mutex<Option<PauseHook>>,
    /// Test hooks (see `test_drop_steps`, `test_drop_every`): results of
    /// unlocked steps to drop, and the step count they use.
    drop_steps: AtomicUsize,
    drop_every: AtomicUsize,
    steps_seen: AtomicUsize,
    /// Test hook (see `test_fail_steps`): rebase steps to fail with EIO.
    fail_steps: AtomicUsize,
    /// The stall limit of the waits of this file system, in ms
    /// (`mount.stall_limit`; see `with_stall_limit`).
    stall_limit_ms: AtomicU64,
    /// The `mount.unmount_limit` of the store process, in ms; `u64::MAX`: not
    /// set (no bound). After a stop it bounds the waits of the final commit
    /// when it is below the stall limit (see `stop_bound`; Route A of Phase
    /// 73.1: `run_mount` and the joins of the store process set it).
    unmount_limit_ms: AtomicU64,
    /// Write attempts that ended on a busy store and were tried again (for
    /// the S7 line and tests).
    store_busy_retries: AtomicU64,
    /// The flush control block (Phase 20; see `FlushCtl`).
    flush_ctl: Arc<FlushCtl>,
    /// Set at the start of `shutdown()`, never cleared: a timed commit
    /// that gets the gate later does no commit (`commit_timer::timed_commit`).
    shut_down: AtomicBool,
    /// The result of the final commit of the last `shutdown()` (WR-01): true
    /// only when `test_destroy` committed. The stop of a temp mount reads it
    /// as the clean-unmount flag.
    final_commit_ok: AtomicBool,
    /// Why the last `shutdown()` did not end clean: the words for the user
    /// (what the unmount kept and what it lost, #846) and the busy kind of
    /// the record (Plan 71-09). `None` after a clean shutdown and before one.
    /// `Rank::Short`.
    final_failure: sync::Mutex<Option<FinalFailure>>,
    /// Threads that wait for the exclusive commit gate now (a test hook;
    /// see `ExclusiveWait`).
    gate_xwaiters: raw::atomic::AtomicUsize,
    /// The flusher thread of a mount (`start_flusher`); `stop_flusher`
    /// takes it and joins it. `Rank::Short`.
    flusher_thread: sync::Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The request lock of this root in the store process
    /// (`crate::store_host`): the request thread holds it while it runs a
    /// request on this root, and `stop_ctl` closes it. Not set: no request
    /// thread serves this file system. No ranked lock.
    ctl_gate: std::sync::OnceLock<Arc<crate::store_host::RootGate>>,
    /// Test hook (see `test_set_request_hook`). `Rank::Short`.
    request_hook: sync::Mutex<Option<RebaseHook>>,
    /// The head lock (see `hold_head`). `Rank::Head`, before the gate.
    head_lock: sync::Mutex<()>,
    /// The views of a read-only mount that follows a branch (plan 41-24).
    /// The read requests go to the current view, or to the view of their
    /// handle; this file system keeps no data of its own then.
    follow: Option<Arc<Following>>,
    /// True for a mount of one fixed commit (a tag or a pin, OBJ-05): its
    /// tree never changes, so the kernel may keep its entries, attributes,
    /// pages and directory listings ([`FIXED_TTL`], `FOPEN_KEEP_CACHE`,
    /// `FOPEN_CACHE_DIR`).
    fixed: bool,
    /// What a write does after dropped steps in a row (#655). Set once, before
    /// the mount (`set_step_policy`); the hot path reads it with no lock.
    step_policy: Arc<dyn StepPolicy>,
}

/// Where the bytes of a store are, for `statfs`: the one place that knows how
/// much room the store has. A store in a directory has the room of the disk that
/// holds the directory. A store on S3 has a fixed large size, because a bucket
/// has no free space to read.
pub enum StoreSpace<'a> {
    /// A store in the directory.
    Dir(&'a std::path::Path),
    /// A store on S3: [`S3_SPACE_BYTES`] in all, and all of it free.
    S3,
}

/// The size that `statfs` reports for a store on S3 (1 PiB, total and free), so
/// that a tool that looks at the free space does not stop.
pub const S3_SPACE_BYTES: u64 = 1 << 50;

impl<'a> StoreSpace<'a> {
    /// The space of the store at `path`: an `s3://` store is [`StoreSpace::S3`],
    /// any other path a directory.
    pub fn of(path: &'a std::path::Path) -> StoreSpace<'a> {
        if crate::store_spec::StoreSpec::is_s3(path) {
            StoreSpace::S3
        } else {
            StoreSpace::Dir(path)
        }
    }

    /// `(blocks, bfree, bavail, bsize)`, or `None` when the system does not say
    /// (the caller then reports no space).
    pub fn space(&self) -> Option<(u64, u64, u64, u32)> {
        match self {
            StoreSpace::Dir(path) => crate::backend::dir::space(path),
            StoreSpace::S3 => {
                const BSIZE: u32 = 4096;
                let blocks = S3_SPACE_BYTES / u64::from(BSIZE);
                Some((blocks, blocks, blocks, BSIZE))
            }
        }
    }
}

impl SliceFsFilesystem {
    /// Construct a new filesystem.
    ///
    /// `meta` provides metadata. `io` is the shared `StoreIo` for content reads/writes
    /// (obtain via `meta.io().clone()` after constructing `DictMetadataStore`).
    /// `store_path` is the on-disk store root; when `Some`, `destroy()` persists
    /// state after the FUSE session ends.
    ///
    /// Raw bytes flow directly into the Merkle tree (the chunk store compresses
    /// each object).
    ///
    /// The stall limit of its waits is `STALL_LIMIT_DEFAULT` (60 s): for
    /// tests and tools with no config. A file system of a mount, of a
    /// write-log recovery or of a follow view is made with
    /// [`SliceFsFilesystem::with_stall_limit`] and `mount.stall_limit` of the
    /// config.
    pub fn new(
        meta: DictMetadataStore,
        io: Arc<Mutex<StoreIo>>,
        store_path: Option<PathBuf>,
    ) -> Self {
        Self::with_stall_limit(meta, io, store_path, crate::config::STALL_LIMIT_DEFAULT)
    }

    /// [`SliceFsFilesystem::new`] with the stall limit of its waits:
    /// `mount.stall_limit` of the config, which the composition root gives
    /// (`HostPlaces::stall_limit`). A wait for the store ends with an error
    /// only after this time with no progress of the store. The limit is an
    /// argument (review WR-05), so a builder of a file system for a mount
    /// cannot forget it: the mount, the recovery of a write log and a follow
    /// view make their file system with this.
    pub fn with_stall_limit(
        meta: DictMetadataStore,
        io: Arc<Mutex<StoreIo>>,
        store_path: Option<PathBuf>,
        stall_limit: Duration,
    ) -> Self {
        // Metadata nodes and file content share one chunk store.
        let content = Arc::clone(io.lock().unwrap().store());
        let cs = Arc::clone(&content);
        meta.set_pre_root_sync(Arc::new(move || cs.sync().map_err(std::io::Error::other)));
        let clock = content.clock();
        let busy_sources = content.busy_counters();
        Self {
            meta: Arc::new(meta),
            io,
            content,
            cells: CellMap::new(&clock),
            dirty_total: AtomicUsize::new(0),
            readers: sync::Mutex::new(Rank::Short, HashMap::new()).timed(Site::Readers, &clock),
            manifest_roots: sync::Mutex::new(Rank::Short, HashMap::new()),
            cold_reader_opens: AtomicU64::new(0),
            handles: sync::Mutex::new(Rank::Short, HandleTable::default()).timed(Site::Handles, &clock),
            dir_cursors: sync::Mutex::new(Rank::Short, HashMap::new()),
            ns: NamespaceLocks::with_clock(&clock),
            next_fh: AtomicU64::new(0),
            store_path,
            read_only: false,
            checkpoint_log: None,
            commit_gate: Arc::new(raw::RwLock::new(())),
            gate_wake: GateWake::default(),
            replaying: std::sync::atomic::AtomicBool::new(false),
            dirty_limit: AtomicUsize::new(DIRTY_LIMIT),
            dirty_budget: AtomicUsize::new(DIRTY_BUDGET),
            final_step: AtomicUsize::new(FINAL_STEP),
            rebase_count: AtomicU64::new(0),
            last_relog_bytes: AtomicU64::new(0),
            last_gate_hold: AtomicU64::new(0),
            rebase_hook: sync::Mutex::new(Rank::Short, None),
            read_hook: sync::Mutex::new(Rank::Short, None),
            read_bytes_hook: sync::Mutex::new(Rank::Short, None),
            read_bytes_hook_on: AtomicBool::new(false),
            push_hook: sync::Mutex::new(Rank::Short, None),
            mkdir_hook: sync::Mutex::new(Rank::Short, None),
            pause_hook: sync::Mutex::new(Rank::Short, None),
            drop_steps: AtomicUsize::new(0),
            drop_every: AtomicUsize::new(0),
            steps_seen: AtomicUsize::new(0),
            fail_steps: AtomicUsize::new(0),
            stall_limit_ms: AtomicU64::new(stall_limit.as_millis() as u64),
            unmount_limit_ms: AtomicU64::new(u64::MAX),
            store_busy_retries: AtomicU64::new(0),
            flush_ctl: Arc::new(FlushCtl::new(clock, busy_sources)),
            shut_down: AtomicBool::new(false),
            final_commit_ok: AtomicBool::new(false),
            final_failure: sync::Mutex::new(Rank::Short, None),
            gate_xwaiters: raw::atomic::AtomicUsize::new(0),
            flusher_thread: sync::Mutex::new(Rank::Short, None),
            ctl_gate: std::sync::OnceLock::new(),
            request_hook: sync::Mutex::new(Rank::Short, None),
            head_lock: sync::Mutex::new(Rank::Head, ()),
            follow: None,
            fixed: false,
            step_policy: Arc::new(After(STEP_FALLBACK_AFTER_DEFAULT)),
        }
    }

    /// Test hook: set the dirty limit of each overlay to `bytes`.
    pub fn test_set_dirty_limit(&self, bytes: usize) {
        self.dirty_limit.store(bytes, Ordering::Relaxed);
    }

    /// Test hook: set the dirty budget of all open files to `bytes`.
    pub fn test_set_dirty_budget(&self, bytes: usize) {
        self.dirty_budget.store(bytes, Ordering::Relaxed);
    }

    /// Set the dirty-data values of the mount options (Phase 20). The mount
    /// calls it before the write-log replay, so the replay uses them too.
    /// It does not check `cfg`: `DirtyConfig::check` does.
    pub fn set_dirty_config(&self, cfg: &DirtyConfig) {
        self.dirty_budget.store(cfg.budget, Ordering::Relaxed);
        self.dirty_limit.store(cfg.limit, Ordering::Relaxed);
        self.flush_ctl.idle_ms.store(cfg.idle_secs.saturating_mul(1000), Ordering::Relaxed);
        self.flush_ctl.expire_ms.store(cfg.expire_secs.saturating_mul(1000), Ordering::Relaxed);
    }

    /// Test hook: set the stall limit to `limit` (any value, also zero).
    pub fn test_set_stall_limit(&self, limit: Duration) {
        self.stall_limit_ms.store(limit.as_millis() as u64, Ordering::Relaxed);
    }

    /// The stall limit of the waits of this file system (see
    /// `with_stall_limit`; `new` gives `STALL_LIMIT_DEFAULT`).
    pub fn stall_limit(&self) -> Duration {
        Duration::from_millis(self.stall_limit_ms.load(Ordering::Relaxed))
    }

    /// Set the unmount limit (`mount.unmount_limit`) of this file system
    /// (D-01 of Phase 73.1). A limit of `u64::MAX` ms or more is no bound.
    pub(crate) fn set_unmount_limit(&self, limit: Duration) {
        self.unmount_limit_ms.store(u64::try_from(limit.as_millis()).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// The unmount limit of this file system; `None` when it is not set (a
    /// file system that `mount::start` made, or `new`).
    pub(crate) fn unmount_limit(&self) -> Option<Duration> {
        let ms = self.unmount_limit_ms.load(Ordering::Relaxed);
        (ms != u64::MAX).then(|| Duration::from_millis(ms))
    }

    /// The bound of the waits of the final commit after a stop (D-01, D-04 of
    /// Phase 73.1): the unmount limit, only when the stop flag of the store is
    /// set and the limit is set and below the stall limit. Else `None`: an
    /// equal or larger limit, or no stop, keeps the stall exit (a bound equal
    /// to the stall limit would give a stall exit the hand-back text).
    pub(crate) fn stop_bound(&self) -> Option<Duration> {
        if !self.stop_flag().is_set() {
            return None;
        }
        self.unmount_limit().filter(|u| *u < self.stall_limit())
    }

    /// The limit of the final commit (D-05 of Phase 73.1): [`Self::stop_bound`]
    /// after a stop, else the stall limit. The retry of the final commit and
    /// the destroy lines use it.
    pub(crate) fn final_limit(&self) -> Duration {
        self.stop_bound().unwrap_or_else(|| self.stall_limit())
    }

    /// Test hook: the dirty-data values now in use.
    pub fn test_dirty_config(&self) -> DirtyConfig {
        DirtyConfig {
            budget: self.dirty_budget.load(Ordering::Relaxed),
            limit: self.dirty_limit.load(Ordering::Relaxed),
            idle_secs: self.flush_ctl.idle_ms.load(Ordering::Relaxed) / 1000,
            expire_secs: self.flush_ctl.expire_ms.load(Ordering::Relaxed) / 1000,
        }
    }

    /// Test hook: set the step of the last release to `bytes`.
    pub fn test_set_final_step(&self, bytes: usize) {
        self.final_step.store(bytes, Ordering::Relaxed);
    }

    /// Count one write attempt that ended on a busy store and is tried again.
    pub(crate) fn count_store_busy_retry(&self) {
        self.store_busy_retries.fetch_add(1, Ordering::Relaxed);
    }

    /// Write attempts so far that ended on a busy store and were tried again.
    pub fn store_busy_retries(&self) -> u64 {
        self.store_busy_retries.load(Ordering::Relaxed)
    }

    /// Test hook: the number of rebases so far.
    pub fn test_rebase_count(&self) -> u64 {
        self.rebase_count.load(Ordering::Relaxed)
    }

    /// Test hook: the bytes the last splice of this thread cut again with FastCDC (a rebase,
    /// or a size change with no open handle): `SpliceStats::rechunked`.
    pub fn test_last_rebase_bytes(&self) -> u64 {
        LAST_REBASE_BYTES.with(std::cell::Cell::get)
    }

    /// Test hook: the bytes that the rebase work of this thread's last write cut again
    /// with FastCDC (0 if it ran no rebase).
    pub fn test_last_write_rebase_bytes(&self) -> u64 {
        WRITE_REBASE_BYTES.with(std::cell::Cell::get)
    }

    /// Test hook: the most bytes that one rebase step of this thread's last
    /// write copied with the cell locked (its Phase A).
    pub fn test_last_write_max_copy(&self) -> u64 {
        WRITE_MAX_COPY.with(std::cell::Cell::get)
    }

    /// Test hook: the base bytes that the rebase work of this thread's last write read.
    pub fn test_last_write_base_bytes(&self) -> u64 {
        WRITE_BASE_BYTES.with(std::cell::Cell::get)
    }

    /// Test hook: the dirty bytes of all open files (overlay costs and the
    /// pending out-of-order writes of streams).
    pub fn test_dirty_total(&self) -> usize {
        self.dirty_total.load(Ordering::Relaxed)
    }

    /// Test hook: the dirty cost of `ino` as its cell last synced it (0 if
    /// it has no open write state).
    pub fn test_dirty_cost(&self, ino: u64) -> usize {
        self.cells.get(ino).map_or(0, |c| c.dirty.load(Ordering::Relaxed))
    }

    /// Test hook: the `Write` payload bytes the last commit logged again.
    pub fn test_last_relog_bytes(&self) -> u64 {
        self.last_relog_bytes.load(Ordering::Relaxed)
    }

    /// Note the exclusive gate hold of a commit of `commit_timer`.
    pub(crate) fn note_gate_hold(&self, hold: Duration) {
        self.last_gate_hold.store(u64::try_from(hold.as_nanos()).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// Test hook: the time on the clock of the mount that the last commit of
    /// `commit_timer` held the gate exclusively (each try of a retried
    /// commit, also a try whose cut failed).
    #[doc(hidden)]
    pub fn test_last_gate_hold(&self) -> Duration {
        Duration::from_nanos(self.last_gate_hold.load(Ordering::Relaxed))
    }

    /// Test hook: run `hook` inside each rebase, after the new root is
    /// finished and before it is installed, and after the splice of a size
    /// change of a closed file (`None`: no hook).
    pub fn test_set_rebase_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.rebase_hook.lock() = hook;
    }

    /// Test hook: run `hook` inside each read through the per-inode reader,
    /// with that reader locked (`None`: no hook).
    pub fn test_set_read_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.read_hook.lock() = hook;
    }

    /// Test hook: run `hook` on the bytes of each read through the per-inode
    /// reader, on each of its paths (`None`: no hook). On an open write
    /// handle the bytes are a part of the reply, before the pending writes go
    /// on top. The fixture
    /// check of `crates/slicefs/tests/store_v11_fixture.rs` uses it to show
    /// that a broken read fails. On a read-only branch mount the reads run on
    /// the file system of the current view, so the hook goes there too; a
    /// later view of a following mount does not get it.
    #[doc(hidden)]
    pub fn test_set_read_bytes_hook(&self, hook: Option<ReadBytesHook>) {
        *self.read_bytes_hook.lock() = hook.clone();
        self.read_bytes_hook_on.store(hook.is_some(), Ordering::Release);
        if let Some(view) = self.served() {
            view.fs().test_set_read_bytes_hook(hook);
        }
    }

    /// Test hook: run `hook` in the I/O phase of each stream step (a push,
    /// a settle of pending writes, the end of a flush snapshot), with the
    /// cell unlocked (`None`: no hook). In a locked fallback step of a write
    /// (`stream_step_fallback`, #655) the hook runs with the cell locked.
    pub fn test_set_push_hook(&self, hook: Option<RebaseHook>) {
        *self.push_hook.lock() = hook;
    }

    /// Test hook: run `hook` in each mkdir, create and mknod after the new
    /// entry is linked and before its record is appended, with its stripes
    /// held (`None`: no hook).
    pub fn test_set_mkdir_hook(&self, hook: Option<RebaseHook>) {
        *self.mkdir_hook.lock() = hook;
    }

    /// Test hook: run `hook` at each `Pause` point, with the locks that the
    /// point names held (`None`: no hook).
    pub fn test_set_pause_hook(&self, hook: Option<PauseHook>) {
        *self.pause_hook.lock() = hook;
    }

    /// Run the pause hook at `at`, with no hook lock held during the call.
    pub(crate) fn pause(&self, at: Pause) {
        let hook = self.pause_hook.lock().clone();
        if let Some(hook) = hook {
            hook(at);
        }
    }

    /// Test hook: drop the results of the next `n` unlocked steps (stream
    /// steps, overlay switches, rebase steps) as if the file had changed in
    /// their I/O phase. Flushes are not dropped.
    pub fn test_drop_steps(&self, n: usize) {
        self.drop_steps.store(n, Ordering::Relaxed);
    }

    /// Test hook: drop the result of every `k`-th unlocked step (0: off).
    pub fn test_drop_every(&self, k: usize) {
        self.steps_seen.store(0, Ordering::Relaxed);
        self.drop_every.store(k, Ordering::Relaxed);
    }

    /// Test hook: the next `n` rebase steps fail with EIO after their I/O
    /// phase, as a store error does (nothing is published): the unlocked
    /// steps, and the locked steps of the destroy work (`rebase_step`).
    pub fn test_fail_steps(&self, n: usize) {
        self.fail_steps.store(n, Ordering::Relaxed);
    }

    /// Test hook: pause (`true`) or resume the flusher. A paused flusher
    /// makes no pass; a resumed one makes a pass at once. The resume is a
    /// kick: a flusher that is not in its wait at the notify sees it at its
    /// next wait, and does not wait for its timed pass (on a manual clock
    /// that pass does not come).
    pub fn test_pause_flusher(&self, paused: bool) {
        let mut f = self.flush_ctl.flags.lock();
        f.paused = paused;
        if !paused {
            f.kick();
        }
        self.flush_ctl.wake.notify_all();
    }

    /// Test hook: set the wait limit of a throttled writer (`THROTTLE_WAIT`).
    pub fn test_set_throttle_wait(&self, ms: u64) {
        self.flush_ctl.throttle_wait_ms.store(ms, Ordering::Relaxed);
    }

    /// Test hook: set the pass interval of the flusher (`FLUSH_PASS`).
    pub fn test_set_flush_pass(&self, ms: u64) {
        self.flush_ctl.pass_ms.store(ms, Ordering::Relaxed);
    }

    /// Test hook: set the idle time of a file (`DIRTY_IDLE`).
    pub fn test_set_dirty_idle(&self, ms: u64) {
        self.flush_ctl.idle_ms.store(ms, Ordering::Relaxed);
    }

    /// Test hook: set the maximum age of dirty data (`DIRTY_EXPIRE`).
    pub fn test_set_dirty_expire(&self, ms: u64) {
        self.flush_ctl.expire_ms.store(ms, Ordering::Relaxed);
    }

    /// Test hook: set the hot window (`HOT_WINDOW`).
    pub fn test_set_hot_window(&self, ms: u64) {
        self.flush_ctl.hot_ms.store(ms, Ordering::Relaxed);
    }

    /// Test hook: the writers in a throttle wait now.
    pub fn test_throttled_now(&self) -> usize {
        self.flush_ctl.throttled_now.load(Ordering::Relaxed)
    }

    /// Test hook: the requests that wait now for a step in flight of another
    /// request (with the cell released).
    pub fn test_step_waiters(&self) -> usize {
        self.flush_ctl.step_waiters.load(Ordering::Relaxed)
    }

    /// Test hook: the requests that wait now for a cell lock that another
    /// request holds.
    pub fn test_cell_waiters(&self) -> usize {
        self.flush_ctl.cell_waiters.load(Ordering::Relaxed)
    }

    /// Test hook: true while a flusher loop runs.
    pub fn test_flusher_running(&self) -> bool {
        self.flush_ctl.running.load(Ordering::Acquire)
    }

    /// Test hook: true when a stop of the flusher was asked.
    pub fn test_flusher_stopping(&self) -> bool {
        self.flush_ctl.flags.lock().stop
    }

    /// Hold the head lock (review WR-02 of Phase 35). Take it before the
    /// gate, and with no other lock held. Each commit that moves the head of
    /// a mount holds it to its end: the commit of the commit timer
    /// (`commit_timer`) and `root commit` on the mount. The request thread (`ctl`) also holds it from the read
    /// of a target of the mounted ref to the write of a ref at that target
    /// (`root commit --snapshot`, `root clone`, `pin add --ref`). So no
    /// commit moves the head between the read and the write: the target
    /// stays the head or the target of a ref, and `put_ref` writes the ref
    /// with no verify of the state, also while a GC runs. The final commit
    /// of `shutdown` does not take it: the request thread ends before it.
    pub fn hold_head(&self) -> sync::MutexGuard<'_, ()> {
        self.head_lock.lock()
    }

    /// Test hook: run `hook` on the request thread of a mount (`ctl`) after
    /// a request read the target of a ref and before it writes a ref at that
    /// target (`None`: no hook).
    pub fn test_set_request_hook(&self, hook: Option<RebaseHook>) {
        *self.request_hook.lock() = hook;
    }

    /// Run the hook of `test_set_request_hook`, if any, with no lock of
    /// the hook held.
    pub(crate) fn run_request_hook(&self) {
        let hook = self.request_hook.lock().clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Test hook: commits (or GC starts) that wait for the exclusive gate now.
    pub fn test_gate_exclusive_waiters(&self) -> usize {
        self.gate_xwaiters.load(Ordering::Relaxed)
    }

    /// Test hook: the counters of the flusher and the throttle.
    pub fn test_flusher_stats(&self) -> FlusherStats {
        let c = &*self.flush_ctl;
        let v = |a: &AtomicU64| a.load(Ordering::Relaxed);
        FlusherStats {
            passes: v(&c.passes),
            steps: v(&c.steps),
            published: v(&c.published),
            drops: v(&c.drops),
            skips: v(&c.skips),
            errors: v(&c.errors),
            busy: v(&c.busy),
            throttled: v(&c.throttled),
            timeouts: v(&c.timeouts),
            stop_exits: v(&c.stop_exits),
            no_room_exits: v(&c.no_room_exits),
            max_wait_ms: v(&c.max_wait_ms),
            save_steps: v(&c.save_steps),
            freed_bytes: v(&c.freed_bytes),
        }
    }

    /// The `steps:` line of the unmount ([Stats]): save steps, steps per
    /// second since the flusher started, freed bytes per step, and at the end
    /// the dropped steps and the fallback steps of the write path
    /// (`steps_dropped`, `step_fallbacks`). Readers copy the rest of the line
    /// after `steps: save_steps=`, so new fields go at the end.
    pub fn steps_line(&self) -> String {
        let c = &*self.flush_ctl;
        let busy = c.busy_sources.snapshot();
        let (n, freed) = (c.save_steps.load(Ordering::Relaxed), c.freed_bytes.load(Ordering::Relaxed));
        let start = c.started_ms.load(Ordering::Relaxed);
        let secs = if start == 0 { 0.0 } else { c.now_ms().saturating_sub(start) as f64 / 1000.0 };
        let per_s = if secs > 0.0 { n as f64 / secs } else { 0.0 };
        format!("steps: save_steps={n} steps_per_s={per_s:.2} freed_per_step={} freed_bytes={freed} steps_dropped={} step_fallbacks={}", freed.checked_div(n).unwrap_or(0), busy.steps_dropped, busy.step_fallbacks)
    }

    /// The `pools:` line of the unmount: the counters of the zstd context
    /// pools, of the read buffers and of the decoded-chunk slots of the
    /// store, on one line (the slot part is the last one). A following
    /// mount has no data of its own (a placeholder store): its reads go to
    /// the views, and every view opens its store through the same `App`, so
    /// the line of the current view has the counters of all of them.
    pub fn pools_line(&self) -> String {
        if let Some(follow) = &self.follow {
            return follow.current().fs().pools_line();
        }
        let (codecs, buffers) = {
            let io = self.io.lock().unwrap_or_else(|e| e.into_inner());
            let store = io.store();
            (store.codecs(), store.buffers())
        };
        let extra = if storage_engine::tasks::enabled() {
            format!(" {}", storage_engine::tasks::stats())
        } else {
            String::new()
        };
        format!("pools: {} buffers {}{} slots {}", codecs.stats(), buffers.stats(), extra, buffers.slots().stats())
    }

    /// True if a test hook fails this rebase step (see `test_fail_steps`).
    fn forced_fail(&self) -> bool {
        self.fail_steps.try_update(Ordering::Relaxed, Ordering::Relaxed, |d| d.checked_sub(1)).is_ok()
    }

    /// Phase C of an unlocked step: true if a test hook drops its result.
    /// With `hook_off` (a finalize after `FINAL_TRIES` drops) the hook is
    /// not consulted.
    fn forced_drop(&self, hook_off: bool) -> bool {
        if hook_off {
            return false;
        }
        let k = self.drop_every.load(Ordering::Relaxed);
        let n = self.steps_seen.fetch_add(1, Ordering::Relaxed) + 1;
        if k > 0 && n.is_multiple_of(k) {
            return true;
        }
        self.drop_steps.try_update(Ordering::Relaxed, Ordering::Relaxed, |d| d.checked_sub(1)).is_ok()
    }

    /// The count of dropped steps in a row of one call (see `Tries`).
    fn tries(&self) -> Tries<'_> {
        Tries::new(&*self.step_policy, &self.flush_ctl.busy_sources)
    }

    /// Run the push hook, if one is set.
    fn run_push_hook(&self) {
        let hook = self.push_hook.lock().clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Set the read-only daemon mode (a mount of a store with an unknown
    /// ro_compat flag): `destroy` commits nothing. Set once, before the mount.
    pub fn set_read_only(&mut self, on: bool) {
        self.read_only = on;
    }

    /// Set the rule for dropped steps (#655): the mount gives it from the
    /// `App` (`write.step_fallback`), and a test gives a fake. Set once,
    /// before the mount. A file system that has no call to this keeps the
    /// default: `After(STEP_FALLBACK_AFTER_DEFAULT)`.
    pub fn set_step_policy(&mut self, policy: Arc<dyn StepPolicy>) {
        self.step_policy = policy;
    }

    /// True in the read-only daemon mode (see `set_read_only`).
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Makes this file system the entry of a following mount (plan 41-24): the
    /// read requests go to the views of `follow`. Set once, before the mount.
    /// The file system has no data of its own then (see
    /// [`crate::follow::placeholder`]).
    pub fn set_follow(&mut self, follow: Arc<Following>) {
        self.follow = Some(follow);
    }

    /// The views of a following mount (`None`: a mount that does not follow).
    pub fn following(&self) -> Option<&Arc<Following>> {
        self.follow.as_ref()
    }

    /// True when the mount polls for new commits (a following mount with an
    /// interval that is not zero). A file of such a mount is opened with
    /// direct I/O: the kernel keeps no pages of a file, because the pages
    /// belong to the inode and not to the handle, and a handle must read the
    /// commit that it was opened on.
    pub fn is_following(&self) -> bool {
        self.follow.as_ref().is_some_and(|f| !f.interval().is_zero())
    }

    /// Makes this file system the entry of a mount of one fixed commit (a tag
    /// or a pin, OBJ-05). Set once, before the mount, and only for a mount
    /// whose commit cannot move: the kernel then keeps what it read.
    pub fn set_fixed(&mut self) {
        self.fixed = true;
    }

    /// True for a mount of one fixed commit (see [`Self::set_fixed`]).
    pub fn is_fixed(&self) -> bool {
        self.fixed
    }

    /// The time that the kernel may keep an entry or an attribute: [`TTL`],
    /// for a following mount at most its poll interval, so a new commit
    /// shows within one interval and one TTL, and [`FIXED_TTL`] for a mount
    /// of one fixed commit.
    pub fn ttl(&self) -> Duration {
        match &self.follow {
            Some(f) if !f.interval().is_zero() => TTL.min(f.interval()),
            _ if self.fixed => FIXED_TTL,
            _ => TTL,
        }
    }

    /// The flags of the reply to an open of a file. A following mount reads
    /// with direct I/O: the pages of a file belong to its inode, and a handle
    /// must not read the pages that a newer open of another commit made. A
    /// mount of one fixed commit keeps the pages of a file over opens
    /// (`FOPEN_KEEP_CACHE`). A read-only branch with polling disabled also
    /// holds one view until unmount. Its directory and attribute TTLs stay short.
    pub fn open_flags(&self) -> fuser::FopenFlags {
        if self.is_following() {
            fuser::FopenFlags::FOPEN_DIRECT_IO
        } else if self.fixed || (self.read_only && self.follow.is_some()) {
            fuser::FopenFlags::FOPEN_KEEP_CACHE
        } else {
            fuser::FopenFlags::empty()
        }
    }

    /// The flags of the reply to an open of a directory: a mount of one fixed
    /// commit lets the kernel keep the listing (`FOPEN_CACHE_DIR`) and keeps
    /// it over opens (`FOPEN_KEEP_CACHE`). Every other mount: no flag.
    pub fn opendir_flags(&self) -> fuser::FopenFlags {
        if self.fixed && !self.is_following() {
            fuser::FopenFlags::FOPEN_KEEP_CACHE | fuser::FopenFlags::FOPEN_CACHE_DIR
        } else {
            fuser::FopenFlags::empty()
        }
    }

    /// The current view of a following mount (`None`: a mount that does not
    /// follow, which serves its own tree).
    fn served(&self) -> Option<Arc<View>> {
        self.follow.as_ref().map(|f| f.current())
    }

    /// The view that the handle `fh` was opened on, else the current one.
    fn served_by(&self, fh: u64, dir: bool) -> Option<Arc<View>> {
        let f = self.follow.as_ref()?;
        let bound = {
            let t = self.handles.lock();
            if dir { t.dir_views.get(&fh).cloned() } else { t.views.get(&fh).map(|(v, _)| Arc::clone(v)) }
        };
        Some(bound.unwrap_or_else(|| f.current()))
    }

    /// The errno that a change of the file system gets before it is made, or
    /// `None` when changes are allowed. EROFS in the read-only mode. EIO when
    /// the lease of the branch was lost (another writer took it): the front is
    /// failed, so no change can be committed, and a change that only reaches
    /// the write log must not look done. Reads go on.
    pub fn refuses_changes(&self) -> Option<i32> {
        if self.read_only {
            Some(libc::EROFS)
        } else if self.content().is_failed() {
            Some(libc::EIO)
        } else {
            None
        }
    }

    /// Every FUSE callback holds this gate shared; the commit timer holds it
    /// exclusively, so a timed commit never sees half of an operation.
    /// Append a request to the write log (#20), unless the log is being replayed.
    pub(crate) fn log_record(&self, rec: crate::oplog::Record) {
        let lsn = self.log_append(rec);
        self.log_write_out(lsn);
    }

    /// First half of `log_record` (D-08): encode the record and put it in
    /// the write log's memory queue. A request calls it under the locks of
    /// its apply. `None` while the log is replayed, with no write log, or
    /// when the append failed.
    pub(crate) fn log_append(&self, rec: crate::oplog::Record) -> Option<Lsn> {
        if self.replaying.load(Ordering::Relaxed) {
            return None;
        }
        self.meta.log_append(rec.encode())
    }

    /// Second half of `log_record`: write the records up to `lsn` out. A
    /// request calls it after its apply locks are released and before it
    /// replies (still inside the shared commit gate).
    pub(crate) fn log_write_out(&self, lsn: Option<Lsn>) {
        self.meta.log_write_out(lsn);
    }

    /// Turn off logging until the returned guard is dropped (replay).
    pub(crate) fn replay_guard(&self) -> ReplayGuard<'_> {
        self.replaying.store(true, Ordering::Relaxed);
        ReplayGuard(&self.replaying)
    }

    /// The inode of an open write handle (`None` for a read-only or unknown
    /// handle).
    pub(crate) fn ino_of_fh(&self, fh: u64) -> Option<u64> {
        self.handle(fh).filter(|h| h.write).map(|h| h.ino)
    }

    /// The open handle `fh`, if any.
    pub(crate) fn handle(&self, fh: u64) -> Option<Handle> {
        self.handles.lock().by_fh.get(&fh).copied()
    }

    fn lock_cell<'a>(&'a self, cell: &'a FileCell) -> CellGuard<'a> {
        // A cell that another request holds is a wait: a test sees it
        // (`test_cell_waiters`).
        let state = cell.state.try_lock().unwrap_or_else(|| {
            let _waiting = Waiting::enter(&self.flush_ctl.cell_waiters);
            cell.state.lock()
        });
        self.cell_guard(cell, state)
    }

    /// `lock_cell` with no wait: `None` if another thread holds the cell.
    fn try_lock_cell<'a>(&'a self, cell: &'a FileCell) -> Option<CellGuard<'a>> {
        cell.state.try_lock().map(|state| self.cell_guard(cell, state))
    }

    /// The guard of the held cell lock `state` of `cell`.
    fn cell_guard<'a>(&'a self, cell: &'a FileCell, state: sync::MutexGuard<'a, CellState>) -> CellGuard<'a> {
        CellGuard {
            total: &self.dirty_total,
            ctl: &self.flush_ctl,
            cell,
            state: Some(state),
            notes: Vec::new(),
            no_drop_hook: false,
            at_cap: false,
            content: &self.content,
            stall_limit: self.stall_limit(),
        }
    }

    /// Run `f` on the open write state of `ino` under its cell lock; `None`
    /// if `ino` has none (no cell, a retired one, or the transient cell of
    /// a closed-file size change, which is not locked here).
    fn with_cell<R>(&self, ino: u64, f: impl FnOnce(&mut OpenFileState) -> R) -> Option<R> {
        let cell = self.cells.get(ino).filter(|c| !c.transient)?;
        let mut g = self.lock_cell(&cell);
        if g.retired {
            return None;
        }
        Some(f(&mut g.file))
    }

    /// Count a new write handle of `ino` in its cell (made if needed). With
    /// `trunc`, the file is truncated to 0 under the same cell lock, and
    /// with `time` its `Truncate` record is appended in that hold (D-08).
    fn open_write(&self, ino: u64, trunc: bool, time: Option<(i64, u32)>) -> Result<Option<Lsn>, i32> {
        loop {
            let cell = self.cells.get_or_insert(ino);
            let mut g = self.lock_cell(&cell);
            if g.retired {
                // The last release retired it before we locked it: it has
                // left the map, so the next lookup gives a live cell.
                continue;
            }
            g.write_handles += 1;
            if !trunc {
                return Ok(None);
            }
            // The truncate waits for a step in flight with the cell
            // released and no stripe held (WR-02): the caller counted the
            // handle under the stripe and released it.
            match self.setattr_size_open(&mut g, 0) {
                Ok(true) => {}
                // Retired while it waited (only destroy can do that: this
                // handle is counted): look the inode up again.
                Ok(false) => continue,
                Err(e) => {
                    let _ = self.leave(&cell, &mut g);
                    return Err(e);
                }
            }
            let rec = |time| crate::oplog::Record { time, op: crate::oplog::Op::Truncate { ino: cell.ino } };
            return Ok(time.and_then(|t| self.log_append(rec(t))));
        }
    }

    /// One write handle of the cell ends. The last one finalizes the content
    /// in steps and then retires the cell (see `finalize`).
    fn leave(&self, cell: &Arc<FileCell>, g: &mut CellGuard<'_>) -> Result<(), i32> {
        g.write_handles = g.write_handles.saturating_sub(1);
        if g.write_handles > 0 {
            return Ok(());
        }
        self.finalize(cell, g).0
    }

    /// The last write handle of the cell `g` is gone (D-03): store its
    /// content in bounded steps by the protocol of D-02, each with the I/O
    /// unlocked under the step token (pending writes one stream step each,
    /// an overlay in rebase steps of at most `final_step` bytes, a stream
    /// by a flush; see `finalize_steps`). When the content is clean, retire
    /// the cell and remove it from the map in the same cell-lock hold (cell
    /// rank, then shard rank; RESEARCH Pitfall 4). If a write handle is
    /// opened meanwhile, stop: the cell lives on, and its next last release
    /// finalizes. After an error the cell is retired only if its state is
    /// clean (WR-04): a dirty one stays in the map with no write handle, so
    /// no unstored byte is lost. Reads still see it, a commit cut flushes it
    /// or logs it again, and the next open and last release (or destroy)
    /// store it; an unlink of the last link drops it (`reclaim_inode`).
    /// The flag is true when this call retired the cell: not when another
    /// finalize or `reclaim_inode` retired it while a step of this call ran
    /// with the cell unlocked.
    fn finalize(&self, cell: &Arc<FileCell>, g: &mut CellGuard<'_>) -> (Result<(), i32>, bool) {
        let r = self.finalize_steps(g);
        g.no_drop_hook = false;
        if g.retired || g.write_handles > 0 || (r.is_err() && !Self::is_clean(&g.file)) {
            return (r, false);
        }
        g.retired = true;
        self.cells.remove(cell);
        (r, true)
    }

    /// The steps of `finalize`; returns when the content is clean, the cell
    /// is retired, or a write handle is open again. Each pass runs one step
    /// with the I/O unlocked under the step token (`CellGuard::run_step`),
    /// never one with the cell locked:
    /// - pending writes: one stream step;
    /// - a dirty overlay: one rebase step of at most `final_step`;
    /// - a dirty stream: the flush (`FlushIo::Step`), so no size change
    ///   makes its snapshot stale; if a newer snapshot came first, the next
    ///   pass sees the result;
    /// - nothing written: the empty-file rule (`empty_rule`).
    ///
    /// A finalize needs no give-up state. With no write handle only a
    /// forced drop (a test hook) can drop a step: a size change waits for
    /// the token first, and the flush runs under it. After `FINAL_TRIES`
    /// forced drops in a row this finalize stops consulting the hook.
    fn finalize_steps(&self, g: &mut CellGuard<'_>) -> Result<(), i32> {
        enum Next { Settle, Rebase, Flush, Empty, Clean }
        let step = self.final_step.load(Ordering::Relaxed).max(1);
        // Dropped steps in a row.
        let mut drops = 0usize;
        loop {
            if g.retired || g.write_handles > 0 {
                return Ok(());
            }
            if g.stepping.is_some() {
                // A step of a write that is still in flight, or of a size
                // change: wait for it with the cell unlocked, then look again.
                g.wait_step()?;
                continue;
            }
            if drops >= FINAL_TRIES {
                g.no_drop_hook = true;
            }
            let s = &g.file;
            let next = match &s.write_mode {
                WriteMode::Streaming { pending, .. } if !pending.is_empty() => Next::Settle,
                WriteMode::Overlay(ov) if !ov.is_clean() => Next::Rebase,
                WriteMode::Overlay(_) => Next::Clean,
                WriteMode::Streaming { .. } if s.byte_count == 0 => Next::Empty,
                WriteMode::Streaming { .. } if s.cas_committed && s.last_committed_root.is_some() => Next::Clean,
                WriteMode::Streaming { .. } => Next::Flush,
            };
            let published = match next {
                Next::Settle => {
                    let WriteMode::Streaming { pending, .. } = &g.file.write_mode else { continue };
                    let Some((&o, v)) = pending.first_key_value() else { continue };
                    let v = v.clone();
                    self.stream_step(g, o, &v, Some(o))?
                }
                Next::Rebase => self.rebase_unlocked(g, step)?,
                Next::Flush => {
                    // Not installed: an fsync installed a newer snapshot
                    // first; the next pass sees the stream clean or dirty.
                    self.flush_cell(g, FlushIo::Step)?;
                    true
                }
                Next::Empty => {
                    if self.empty_rule(g)? {
                        return Ok(());
                    }
                    // The state changed in the step: look again.
                    continue;
                }
                Next::Clean => return Ok(()),
            };
            if published {
                drops = 0;
            } else {
                drops += 1;
            }
        }
    }

    /// True if `s` holds no byte that is not in its stored content: a clean
    /// overlay, or a stream with no pending write that is empty or whose
    /// last flush is current.
    fn is_clean(s: &OpenFileState) -> bool {
        match &s.write_mode {
            WriteMode::Overlay(ov) => ov.is_clean(),
            WriteMode::Streaming { pending, .. } => {
                pending.is_empty() && (s.byte_count == 0 || (s.cas_committed && s.last_committed_root.is_some()))
            }
        }
    }

    /// True when an open file has bytes that its last stamp did not take: a
    /// cell that is not retired and not clean ([`Self::is_clean`]: a stream
    /// with pending writes or with writes since its last flush, or an
    /// overlay with extents). A write through an open handle does not move
    /// the change counter of the store (research F3), so `root commit` on a
    /// mount reads this with `has_uncommitted_changes`. It locks each cell in
    /// turn and holds no other lock.
    pub fn has_open_writes(&self) -> bool {
        self.cells.all().iter().any(|cell| {
            let g = self.lock_cell(cell);
            !g.retired && !Self::is_clean(&g.file)
        })
    }

    /// The empty-file rule of `finalize`: no bytes were written through the
    /// cell `g`. Only set an empty manifest if this is a genuinely new file
    /// (no existing manifest): FUSE-T on macOS may open existing files with
    /// O_RDWR even for read-only access (issue #15). The manifest read and
    /// the store put of the empty manifest node run as the cell's step with
    /// the cell unlocked; the hold only installs the digest, and only if the
    /// state did not change (the manifest of an open inode changes only
    /// under its cell lock, with a new generation or a new
    /// `last_committed_root`). `Ok(false)`: it changed, the caller looks
    /// again. The caller makes sure no step is in flight.
    fn empty_rule(&self, g: &mut CellGuard<'_>) -> Result<bool, i32> {
        if g.file.cas_committed {
            return Ok(true);
        }
        let (ino, generation, committed) = (g.file.ino, g.file.generation, g.file.last_committed_root);
        let digest = g.run_step(|| -> Result<Option<ObjectKey>, i32> {
            // A read error is its errno, never "no manifest" (CR-01 of the
            // Phase 72 review): an empty manifest would replace the content.
            if self.has_manifest(ino)? {
                return Ok(None);
            }
            self.meta.prepare_manifest(&[]).map(Some).map_err(manifest_err)
        })?;
        if g.retired {
            return Ok(true);
        }
        if g.file.generation != generation || g.file.last_committed_root != committed {
            return Ok(false);
        }
        if let Some(d) = digest {
            self.meta.set_manifest_digest(ino, d).map_err(|_| libc::EIO)?;
        }
        Ok(true)
    }

    /// `finalize` for `test_destroy` only: no request runs at destroy, so
    /// the steps keep the cell locked (the settle, rebase steps of at most
    /// `final_step`, a locked flush, the empty-file rule). The cell is
    /// retired only when the steps stored its content. After an error it
    /// stays dirty in the map (as WR-04 of `finalize`): its bytes are then
    /// only in RAM and in the write log (#846). Never on a request path.
    fn finalize_locked(&self, cell: &Arc<FileCell>, g: &mut CellGuard<'_>) -> Result<(), i32> {
        self.destroy_steps(g)?;
        g.retired = true;
        self.cells.remove(cell);
        Ok(())
    }

    /// The steps of `finalize_locked`, all in the cell hold.
    fn destroy_steps(&self, g: &mut CellGuard<'_>) -> Result<(), i32> {
        let (ino, step) = (g.file.ino, self.final_step.load(Ordering::Relaxed).max(1));
        self.settle_locked(g)?;
        while matches!(&g.file.write_mode, WriteMode::Overlay(ov) if !ov.is_clean()) {
            if let Some(line) = self.rebase_step(ino, &mut g.file, step)? {
                g.notes.push(line);
            }
        }
        if matches!(g.file.write_mode, WriteMode::Streaming { .. }) && g.file.byte_count == 0 {
            // The empty-file rule (see `empty_rule`), in the hold.
            if !g.file.cas_committed && !self.has_manifest(ino)? {
                self.meta.set_manifest(ino, &[]).map_err(manifest_err)?;
            }
            return Ok(());
        }
        self.flush_cell(g, FlushIo::Locked).map(|_| ())
    }

    pub fn commit_gate(&self) -> Arc<raw::RwLock<()>> {
        Arc::clone(&self.commit_gate)
    }

    /// Hold the commit gate shared (one request) with a `Rank::Gate` entry
    /// on this thread's rank stack for the same span (D-16). The entry goes
    /// on first, so a second gate hold on one thread panics in a debug build
    /// instead of waiting behind a queued commit. Every request and the
    /// harness take the gate through this, never `commit_gate().read()`.
    pub fn gate_shared(&self) -> GateGuard<'_> {
        hold_shared(&self.commit_gate)
    }

    /// `gate_shared` for a request job (Phase 69, WAIT-02). A request waits
    /// for the gate while the store makes progress (`request::Patience`: the
    /// progress count of the store; each change extends the deadline of the
    /// request). It ends with `Err(EIO)`, and the job is not run, after
    /// `stall_limit` with no progress or at the deadline of the request (each
    /// counts `gate_deadline`; the deadline wins a tie), or when the stop
    /// flag of the store is set (counts nothing). Between two asks the
    /// request sleeps (`GateWake::wait`, #839) until one of these events:
    /// an exclusive hold of the gate ends (the gate can be free now), the
    /// store makes progress, the stop flag is set, or the stall limit or the
    /// deadline comes. It has no pause of its own: on a clock that a test
    /// moves, one wait costs a few clock stops for each event, not one stop
    /// for each pause. Progress and the stop flag are read at least once a
    /// second (`chunk_store::sync::WAKE`). A gate that is free at the first
    /// ask costs no `Patience`. A request with no deadline (`release`,
    /// `releasedir` under `request::without_deadline`, SC5, D-08) runs the
    /// same turn with a `Patience` that has no deadline: its wait ends only
    /// after `stall_limit` with no progress (counts `gate_deadline`) or at
    /// the stop flag (counts nothing). The caller of such a wait decides
    /// what an end means for its handle (`fuse_callbacks::release_request_parked`,
    /// `releasedir_request`). The FUSE `serve` takes the gate through this.
    pub(crate) fn gate_shared_bounded(&self) -> Result<GateGuard<'_>, i32> {
        // `None` for a request with no deadline: the stall limit and the
        // stop flag still end the wait.
        let deadline = crate::request::deadline();
        let mut wait: Option<Patience> = None;
        // The track of this wait on a clock that a test moves (made at the
        // first sleep, kept until the wait ends).
        let mut track = None;
        let mut verdict = Verdict::Wait;
        let got = {
            let mut turn = |seen: u64| {
                let p = wait.get_or_insert_with(|| Patience::start(self.content(), self.stall_limit(), deadline.clone()));
                // Store-wide progress keeps the wait and ticks the pool
                // watchdog (review WR-01): the holder of the gate is a
                // commit, and the commit waits for the uploads of the store.
                verdict = p.check(NO_PART);
                if verdict != Verdict::Wait {
                    return false;
                }
                let p = &*p;
                // Until an exclusive hold ends after `seen`, the store makes
                // progress, the stop flag is set, or the stall limit or the
                // deadline comes (`left`): the next turn sees which.
                self.gate_wake.wait(seen, &**p.clock(), p.left(), &|| p.stopped() || p.changed(NO_PART), &mut track);
                true
            };
            hold_shared_until(&self.commit_gate, &self.gate_wake, Some(&mut turn))
        };
        match got {
            Some(guard) => Ok(guard),
            None => {
                if verdict != Verdict::Stopped {
                    self.flush_ctl.busy_sources.gate_deadline.fetch_add(1, Ordering::Relaxed);
                }
                Err(libc::EIO)
            }
        }
    }

    /// Hold the commit gate exclusively (a commit, the start of a GC), with
    /// its `Rank::Gate` entry (see `gate_shared`). The end of the hold wakes
    /// the requests that wait for the gate (`GateWake`, #839). Every
    /// exclusive hold of the gate goes through this: a hold of
    /// `commit_gate().write()` would wake no waiter.
    pub fn gate_exclusive(&self) -> GateGuard<'_> {
        hold_exclusive(&self.commit_gate, &self.gate_xwaiters, &self.gate_wake)
    }

    /// Access the metadata store (used by the mount command after unmount).
    pub fn meta(&self) -> &Arc<DictMetadataStore> {
        &self.meta
    }

    /// Access the shared Io backend (metadata objects).
    pub fn io(&self) -> &Arc<Mutex<StoreIo>> {
        &self.io
    }

    /// The file content store.
    pub fn content(&self) -> &Content {
        &self.content
    }

    /// The clock of the mount: the clock of the content store (for a store
    /// that an `App` opened, the clock of the `App`). The request deadline,
    /// the busy retries and the pauses of the gate wait read it.
    pub fn clock(&self) -> Arc<dyn storage_engine::Clock> {
        self.content.clock()
    }

    /// The busy-source counters of this file system: those of the `App` that
    /// opened its store. For `stats`, tests and the S7 harness.
    pub fn busy_counters(&self) -> Arc<storage_engine::BusyCounters> {
        Arc::clone(&self.flush_ctl.busy_sources)
    }

    /// The stop flag of the store of this mount. The process part is shared by
    /// every store of the `App`; it is set at the first stop signal. The own
    /// part belongs to this mount; it is set at the entry of `destroy`. Each
    /// wait on `Stall` (Phases 69-72) reads it.
    pub fn stop_flag(&self) -> storage_engine::StopFlag {
        self.content.stop_flag()
    }

    /// All bytes of the content `key` (for tests and tools).
    pub fn read_content(&self, key: &ObjectKey) -> Option<Vec<u8>> {
        content::get_all(&self.content, key)
    }
}

/// The wait of a writer over the budget (the wait part of
/// `SliceFsFilesystem::throttle_write`, with `now` for its `dirty_now`):
/// it counts the wait, kicks the flusher under the flags lock, and waits
/// on `freed` in slices of `THROTTLE_SLICE` until the total from `now` is
/// below the budget (returns false: no pay), the flusher stopped or ended,
/// a pass that began in the wait could not free memory, or the wait limit
/// passed (returns true: the writer pays). A free function, so the dirty
/// budget model (`loom_tests`) runs it with a model total.
pub(crate) fn throttle_wait(ctl: &FlushCtl, now: impl Fn() -> (usize, usize)) -> bool {
    // The start is read before the writer shows in `throttled_now`: a test
    // that moves the clock when it sees the writer does not move the limit.
    let start = ctl.clock.now();
    let deadline = start.saturating_add(Duration::from_millis(ctl.throttle_wait_ms.load(Ordering::Relaxed)));
    ctl.throttled.fetch_add(1, Ordering::Relaxed);
    let _now = ThrottledNow::enter(&ctl.throttled_now);
    // The whole wait in one scope (see `SliceScope`).
    let scope = storage_engine::SliceScope::new(&*ctl.clock);
    let mut flags = ctl.flags.lock();
    // Only a pass with a higher number began after this point.
    let seen = flags.pass_begun;
    flags.kick();
    ctl.wake.notify_all();
    let pay = loop {
        // Under the flags lock: the flusher lowers the total before it
        // takes this lock to notify, so no wakeup is lost.
        let (total, budget) = now();
        if total < budget {
            break false;
        }
        if flags.stop || !ctl.running.load(Ordering::Acquire) {
            ctl.stop_exits.fetch_add(1, Ordering::Relaxed);
            break true;
        }
        if flags.pass_done > seen && flags.pass_stuck {
            ctl.no_room_exits.fetch_add(1, Ordering::Relaxed);
            break true;
        }
        let left = deadline.saturating_sub(ctl.clock.now());
        if left.is_zero() {
            ctl.timeouts.fetch_add(1, Ordering::Relaxed);
            break true;
        }
        ctl.freed.wait_for(&mut flags, scope.slice(left).min(THROTTLE_SLICE));
    };
    drop(flags);
    drop(scope);
    ctl.max_wait_ms.fetch_max(ctl.clock.now().saturating_sub(start).as_millis() as u64, Ordering::Relaxed);
    pay
}

/// Hold `gate` shared with its `Rank::Gate` entry (the body of
/// `SliceFsFilesystem::gate_shared`). The entry goes on first. A free
/// function, so the commit gate model (`loom_tests`) runs it on a gate of
/// its own.
pub(crate) fn hold_shared(gate: &raw::RwLock<()>) -> GateGuard<'_> {
    let rank = sync::rank::enter(Rank::Gate);
    let hold = GateHold::Shared { _g: gate.read().unwrap_or_else(|e| e.into_inner()) };
    GateGuard { _hold: hold, _rank: rank }
}

/// One ask for `gate` shared, with no wait (a poisoned gate is held too).
fn try_shared(gate: &raw::RwLock<()>) -> Option<raw::RwLockReadGuard<'_, ()>> {
    match gate.try_read() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// `hold_shared` that can give up: `None` when `turn` gives up before the
/// gate is free (the `Rank::Gate` entry is removed again). With `None` as the
/// turn it is `hold_shared`. While the gate is not free, the reader calls
/// `turn(seen)` before it asks again. `seen` is the count of ended exclusive
/// holds (`GateWake::ends`) that the reader read before the ask that failed:
/// the turn sleeps until the count is not `seen` any more (or another event
/// of its own) and returns `false` to give up. The count is read before the
/// ask, so an exclusive hold that ends after the ask always changes it, and
/// no wake is lost (#839). A gate that is free at the first ask costs no turn
/// and no read of the count. A free function, so the gate models
/// (`loom_tests`) run it on a gate of their own, with a turn of their own.
pub(crate) fn hold_shared_until<'a>(gate: &'a raw::RwLock<()>, wake: &GateWake, turn: Option<&mut dyn FnMut(u64) -> bool>) -> Option<GateGuard<'a>> {
    let Some(turn) = turn else {
        return Some(hold_shared(gate));
    };
    let rank = sync::rank::enter(Rank::Gate);
    if let Some(g) = try_shared(gate) {
        return Some(GateGuard { _hold: GateHold::Shared { _g: g }, _rank: rank });
    }
    loop {
        let seen = wake.ends();
        if let Some(g) = try_shared(gate) {
            return Some(GateGuard { _hold: GateHold::Shared { _g: g }, _rank: rank });
        }
        if !turn(seen) {
            drop(rank);
            return None;
        }
    }
}

/// Hold `gate` exclusively with its `Rank::Gate` entry, counted in
/// `xwaiters` while it waits (the body of
/// `SliceFsFilesystem::gate_exclusive`; see `hold_shared`). The end of the
/// hold calls `wake.end()`, after the gate is free.
pub(crate) fn hold_exclusive<'a>(gate: &'a raw::RwLock<()>, xwaiters: &'a raw::atomic::AtomicUsize, wake: &'a GateWake) -> GateGuard<'a> {
    let rank = sync::rank::enter(Rank::Gate);
    let waiting = ExclusiveWait::enter(xwaiters);
    let hold = GateHold::Exclusive { _g: gate.write().unwrap_or_else(|e| e.into_inner()), _end: GateEnd(wake) };
    drop(waiting);
    GateGuard { _hold: hold, _rank: rank }
}

/// The commit gate held, shared or exclusive (each guard is kept only for
/// its drop). The gate is a std `RwLock`; under `--cfg loom` it is the loom
/// one (`sync::raw`). The fields of a variant drop in their order: an
/// exclusive hold frees the gate first, then wakes the waiters (`GateEnd`).
enum GateHold<'a> {
    Shared { _g: raw::RwLockReadGuard<'a, ()> },
    Exclusive { _g: raw::RwLockWriteGuard<'a, ()>, _end: GateEnd<'a> },
}

/// The end of an exclusive hold of the commit gate: its drop calls
/// `GateWake::end`. In `GateHold::Exclusive` it comes after the lock guard,
/// so the gate is free when the waiters wake.
struct GateEnd<'a>(&'a GateWake);

impl Drop for GateEnd<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// The wake of the requests that wait for the commit gate (#839). A request
/// waits for the gate when an exclusive hold (a commit, the start of a GC)
/// has it, or when a writer waits for it: a std `RwLock` then lets no new
/// reader in. In both cases an exclusive hold ends before the gate is free
/// for the request, and the end of each exclusive hold counts here and wakes
/// the waiters. A waiter reads the count before it asks for the gate
/// (`ends`), and sleeps until the count is not that value (`wait`): an end
/// after the ask is never lost.
///
/// The locks are std (`raw`) and have no rank: the end runs in the drop of a
/// gate guard, under any lock of the thread. The order of the locks: the
/// count, then the list of tracks, then the lock of the clock.
pub(crate) struct GateWake {
    /// The count of ended exclusive holds, and the condvar of the waiters.
    /// In an `Arc`: the clock wake of a waiter (`LoopTrack::on_due`) keeps it.
    pair: Arc<(raw::Mutex<u64>, raw::Condvar)>,
    /// The tracks of the waiters now, on a clock that a test moves (none on
    /// the system clock). A std mutex: it is not in a loom model (a loom
    /// run has no track).
    tracks: Mutex<Vec<std::sync::Weak<dyn storage_engine::LoopTrack>>>,
}

impl Default for GateWake {
    fn default() -> Self {
        GateWake { pair: Arc::new((raw::Mutex::new(0), raw::Condvar::new())), tracks: Mutex::new(Vec::new()) }
    }
}

impl GateWake {
    fn lock(&self) -> raw::MutexGuard<'_, u64> {
        self.pair.0.lock().unwrap_or_else(raw::PoisonError::into_inner)
    }

    /// The count of ended exclusive holds. A waiter reads it before it asks
    /// for the gate and gives it to `wait`.
    pub(crate) fn ends(&self) -> u64 {
        *self.lock()
    }

    /// An exclusive hold of the gate has ended (call it after the gate is
    /// free): count it, tell a clock that a test moves that each waiter runs
    /// now, and wake the waiters. The tracks are told before the notify, as
    /// in `RetryPark` (`space_freed`): else the clock sees a waiter as one
    /// that waits for its deadline, and can move on to that deadline before
    /// the woken waiter asks for the gate.
    pub(crate) fn end(&self) {
        let mut ends = self.lock();
        *ends = ends.wrapping_add(1);
        let tracks = self.tracks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for t in tracks.iter().filter_map(std::sync::Weak::upgrade) {
            t.runs();
        }
        drop(tracks);
        drop(ends);
        self.pair.1.notify_all();
    }

    /// Sleep until the count of ended exclusive holds is not `seen`, `cancel`
    /// says stop, or `limit` of `clock` has passed. `cancel` runs with the
    /// lock of the count held: it reads only atomics (the stop flag, the
    /// progress count of the store). One slice blocks at most
    /// `chunk_store::sync::WAKE` of real time, so `cancel` is read at least
    /// once a second on the system clock, and once a `TICK` on a clock that
    /// a test moves, with no move of the clock. On a clock that a test moves
    /// the wait is a tracked loop that waits for `limit` (`track`: made at
    /// the first sleep of a wait and kept for the next ones of the same
    /// wait), with a clock wake: when the clock reaches the end of the
    /// sleep, it wakes this wait at once. So the sleep costs one clock stop
    /// at most, and none when an event ends it first.
    pub(crate) fn wait(
        &self,
        seen: u64,
        clock: &dyn storage_engine::Clock,
        limit: Duration,
        cancel: &dyn Fn() -> bool,
        track: &mut Option<Arc<dyn storage_engine::LoopTrack>>,
    ) {
        // The whole sleep in one scope.
        let scope = storage_engine::SliceScope::new(clock);
        let until = clock.now().saturating_add(limit);
        let mut ends = self.lock();
        if track.is_none() {
            *track = self.track(clock);
        }
        loop {
            if *ends != seen || cancel() {
                return;
            }
            let left = until.saturating_sub(clock.now());
            if left.is_zero() {
                return;
            }
            if let Some(t) = track.as_deref() {
                t.waits(Some(until));
            }
            ends = self.pair.1.wait_timeout(ends, scope.slice(left).min(chunk_store::sync::WAKE)).unwrap_or_else(raw::PoisonError::into_inner).0;
            if let Some(t) = track.as_deref() {
                t.runs();
            }
        }
    }

    /// A track on `clock` for a waiter, if the clock tracks loops (a clock
    /// that a test moves). It is listed for `end`, and its clock wake
    /// notifies the waiters under the lock of the count. The caller holds
    /// that lock.
    fn track(&self, clock: &dyn storage_engine::Clock) -> Option<Arc<dyn storage_engine::LoopTrack>> {
        let t: Arc<dyn storage_engine::LoopTrack> = clock.track("a wait for the commit gate").map(Arc::from)?;
        let pair = Arc::clone(&self.pair);
        t.on_due(Arc::new(move || {
            let _ends = pair.0.lock().unwrap_or_else(raw::PoisonError::into_inner);
            pair.1.notify_all();
        }));
        let mut tracks = self.tracks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        tracks.retain(|w| w.strong_count() > 0);
        tracks.push(Arc::downgrade(&t));
        Some(t)
    }
}

/// A hold of the commit gate and its rank-1 entry (D-16, D-18: the gate
/// stays a std `RwLock`). The gate is released first, then the entry.
pub struct GateGuard<'a> {
    _hold: GateHold<'a>,
    _rank: sync::rank::Marker,
}

/// The log line of a finished commit, after the time prefix:
/// `[commit-cut] finish_ms=<ms> commit=<hash> parent=<hash>`. `commit` is
/// the head commit after the commit; `parent` is the first parent of the
/// commit object that the commit wrote, or `-` when it wrote none. The crash
/// test reads these links (`crash_load refs-check --mount-log`): a parent
/// that a GC freed is not in the store, but its link is in the log.
pub(crate) fn commit_cut_line(finish_ms: u128, o: &metadata::store::CommitOutcome) -> String {
    let parent = o.parent.map_or_else(|| "-".to_owned(), |p| p.to_hex());
    format!("[commit-cut] finish_ms={finish_ms} commit={} parent={parent}", o.commit.to_hex())
}

/// Convert a `SystemTime` to `(seconds, nanoseconds)` since the epoch.
/// Times before 1970 give negative seconds with a non-negative nanosecond part.
pub fn system_time_to_pair(t: SystemTime) -> (i64, u32) {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_secs() as i64, d.subsec_nanos()),
        Err(e) => {
            let d = e.duration();
            if d.subsec_nanos() == 0 {
                (-(d.as_secs() as i64), 0)
            } else {
                (-(d.as_secs() as i64) - 1, 1_000_000_000 - d.subsec_nanos())
            }
        }
    }
}

/// Inverse of [`system_time_to_pair`].
pub fn pair_to_system_time(sec: i64, nsec: u32) -> SystemTime {
    if sec >= 0 {
        UNIX_EPOCH + Duration::new(sec as u64, nsec)
    } else {
        UNIX_EPOCH - Duration::new(sec.unsigned_abs(), 0) + Duration::new(0, nsec)
    }
}

/// Current time as `(seconds, nanoseconds)`.
/// Now, or the frozen time of the current logged request (see `oplog::Clock`).
fn now_pair() -> (i64, u32) {
    crate::oplog::frozen_now().unwrap_or_else(|| system_time_to_pair(SystemTime::now()))
}

/// The real current time (not frozen).
pub(crate) fn system_now() -> (i64, u32) {
    system_time_to_pair(SystemTime::now())
}

/// Logging is back on when this is dropped (see `SliceFsFilesystem::replay_guard`).
pub(crate) struct ReplayGuard<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for ReplayGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Convert an [`InodeMeta`] to a fuser [`FileAttr`].
///
/// Uses the `mode` field's type bits to determine `FileType`.
/// `atime` is the stored access time (set by utimensat; reads do not update it).
pub fn inode_to_file_attr(meta: &InodeMeta) -> FileAttr {
    let kind = match meta.mode & S_IFMT {
        S_IFDIR => FileType::Directory,
        S_IFLNK => FileType::Symlink,
        S_IFIFO => FileType::NamedPipe,
        S_IFSOCK => FileType::Socket,
        S_IFCHR => FileType::CharDevice,
        S_IFBLK => FileType::BlockDevice,
        _ => FileType::RegularFile,
    };

    let perm = (meta.mode & 0o7777) as u16;
    let blocks = meta.size.div_ceil(512);

    let mtime = pair_to_system_time(meta.mtime_sec, meta.mtime_nsec);
    let ctime = pair_to_system_time(meta.ctime_sec, meta.ctime_nsec);
    let atime = pair_to_system_time(meta.atime_sec, meta.atime_nsec);

    FileAttr {
        ino: INodeNo(meta.ino),
        size: meta.size,
        blocks,
        atime,
        mtime,
        ctime,
        crtime: UNIX_EPOCH,
        kind,
        perm,
        nlink: meta.nlinks,
        uid: meta.uid,
        gid: meta.gid,
        rdev: meta.rdev,
        blksize: 4096,
        flags: 0,
    }
}

/// Map a [`MetaError`] to a fuser [`Errno`].
pub fn meta_error_to_fuse_errno(e: &MetaError) -> Errno {
    match e {
        MetaError::NotFound(_) => Errno::ENOENT,
        MetaError::AlreadyExists(_) => Errno::EEXIST,
        MetaError::NotADirectory(_) => Errno::ENOTDIR,
        MetaError::IsADirectory(_) => Errno::EISDIR,
        MetaError::NotEmpty(_) => Errno::ENOTEMPTY,
        MetaError::InvalidName(_) => Errno::EINVAL,
        MetaError::NameTooLong(_) => Errno::ENAMETOOLONG,
        MetaError::Corrupted(_) => Errno::EIO,
        MetaError::Io(_) => Errno::EIO,
        // A1 of Phase 71: no errno means "busy"; EAGAIN is wrong for a
        // blocking write(2). The caller tells busy by the type, not by the
        // errno.
        MetaError::Busy { .. } => Errno::EIO,
        // `MetaError` is non-exhaustive. Each variant has its own arm
        // above; a test of every variant checks that none comes here.
        e => {
            debug_assert!(false, "a MetaError variant with no arm: {e:?}");
            Errno::EIO
        }
    }
}

/// Map a [`MetaError`] to a POSIX errno integer (for tests using `libc` constants).
pub fn meta_error_to_errno(e: &MetaError) -> i32 {
    use libc;
    match e {
        MetaError::NotFound(_) => libc::ENOENT,
        MetaError::AlreadyExists(_) => libc::EEXIST,
        MetaError::NotADirectory(_) => libc::ENOTDIR,
        MetaError::IsADirectory(_) => libc::EISDIR,
        MetaError::NotEmpty(_) => libc::ENOTEMPTY,
        MetaError::InvalidName(_) => libc::EINVAL,
        MetaError::NameTooLong(_) => libc::ENAMETOOLONG,
        MetaError::Corrupted(_) => libc::EIO,
        MetaError::Io(_) => libc::EIO,
        // A1 of Phase 71: see `meta_error_to_fuse_errno`. Never ENOENT: the
        // replay and the FUSE open take ENOENT as a gone inode.
        MetaError::Busy { .. } => libc::EIO,
        // See `meta_error_to_fuse_errno`.
        e => {
            debug_assert!(false, "a MetaError variant with no arm: {e:?}");
            libc::EIO
        }
    }
}

/// The xattr name that macOS reads by position (the resource fork).
pub const RESOURCE_FORK: &str = "com.apple.ResourceFork";

/// The reply of `getxattr_reply` / `listxattr_reply`: a length (the
/// request size was 0) or the bytes.
#[derive(Debug, PartialEq, Eq)]
pub enum XattrReply {
    Size(u32),
    Data(Vec<u8>),
}

/// The errno of a getxattr store error: an absent name is ENODATA (the
/// callback sends ENOATTR on macOS); the rest as `xattr_errno`.
fn getxattr_errno(e: &MetaError) -> i32 {
    match e {
        MetaError::NotFound(_) => libc::ENODATA,
        e => xattr_errno(e),
    }
}

/// The errno of an xattr store error of getxattr, setxattr or removexattr:
/// a name above 255 bytes is ERANGE on all three (the Linux errno; the
/// kernel checks the length before FUSE, so this is the rare case); the
/// rest as `meta_error_to_errno`.
fn xattr_errno(e: &MetaError) -> i32 {
    match e {
        MetaError::NameTooLong(_) => libc::ERANGE,
        e => meta_error_to_errno(e),
    }
}

/// TTL for all fuser replies (1 second is appropriate for a write-capable snapshot).
pub(crate) const TTL: Duration = Duration::from_secs(1);

/// TTL of the entries and attributes of a mount of one fixed commit (a tag or
/// a pin, OBJ-05): its tree never changes. 365 days, not `Duration::MAX`: how
/// FUSE-T acts on a much larger value is not known; for a mount, 365 days is
/// no expiry.
pub const FIXED_TTL: Duration = Duration::from_secs(365 * 24 * 60 * 60);

// ── Test helpers ──────────────────────────────────────────────────────────────
//
// These methods expose the create/write/release/setattr pipeline without going
// through FUSE request/reply machinery, enabling unit and integration testing
// on macOS where a FUSE mount is not available.

impl SliceFsFilesystem {
    /// Allocate a unique, non-zero handle for an opened directory.
    ///
    /// A directory handle keeps the resume cursor of its readdir replies
    /// (`readdir_handle`; `releasedir` drops it). FUSE-T's SMB backend
    /// treats handle 0 as invalid: with `fh=0` from opendir, `mkdir` on an
    /// SMB mount fails with EIO. Share the file-handle counter so every
    /// handle is unique.
    #[doc(hidden)]
    pub fn alloc_dir_handle(&self) -> u64 {
        let fh = self.next_fh.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(v) = self.served() {
            self.handles.lock().dir_views.insert(fh, v);
        }
        fh
    }

    /// Allocate a file handle and record it as open on `ino` (for writing
    /// if `write`, at the end of file if `append`).
    fn open_handle(&self, ino: u64, write: bool, append: bool) -> u64 {
        let fh = self.next_fh.fetch_add(1, Ordering::Relaxed) + 1;
        let mut t = self.handles.lock();
        t.by_fh.insert(fh, Handle { ino, write, append });
        *t.open_count.entry(ino).or_insert(0) += 1;
        fh
    }

    /// Count `ino` as open with no handle (the count half of `open_handle`):
    /// an unlink then keeps the inode as an orphan until `uncount`, as for
    /// an open handle. The caller holds `stripe(ino)` (IN-01 order).
    fn pin_inode(&self, ino: u64) {
        *self.handles.lock().open_count.entry(ino).or_insert(0) += 1;
    }

    /// Remove `fh` from the handle table (its inode stays counted as open
    /// until `uncount`). Exactly one caller gets a handle back.
    fn take_handle(&self, fh: u64) -> Option<Handle> {
        self.handles.lock().by_fh.remove(&fh)
    }

    /// One handle of `ino` is gone. If it was the last one of an orphaned
    /// inode, reclaim the inode. Locks `stripe(ino)`, so the last-close and
    /// the last-unlink decisions of one inode cannot interleave.
    fn uncount(&self, ino: u64) {
        let _ns = self.ns.lock(&[ino]);
        let (last, reclaim) = {
            let mut t = self.handles.lock();
            let n = t.open_count.get_mut(&ino).expect("an open handle is counted");
            *n -= 1;
            let last = *n == 0;
            let reclaim = last && {
                t.open_count.remove(&ino);
                t.orphans.remove(&ino)
            };
            (last, reclaim)
        };
        // The store work runs after the table lock is released. The last
        // close frees the decoded-chunk slot of the inode (idle trim).
        if last {
            self.drop_slot(ino);
        }
        if reclaim {
            self.reclaim_inode(ino);
        }
    }

    /// Frees the decoded-chunk slot of `ino`, if its readers entry has one.
    /// The map lock is held only to clone the entry; the reader and seed
    /// locks are not taken, so this never waits for a READ in flight, and
    /// such a READ keeps the bytes that it uses through its own clones.
    fn drop_slot(&self, ino: u64) {
        let entry = self.readers.lock().get(&ino).cloned();
        if let Some(entry) = entry {
            entry.slot.clear();
        }
    }

    /// Delete a non-directory inode that has no links left, in memory only
    /// (IN-01), so its caller can hold its stripes. A cell left with no
    /// write handle by a failed last release (WR-04) goes too: its bytes
    /// belong to a deleted inode. Its content is garbage for the GC once no
    /// root reaches it.
    fn reclaim_inode(&self, ino: u64) {
        if let Some(cell) = self.cells.get(ino).filter(|c| !c.transient) {
            let mut g = self.lock_cell(&cell);
            if !g.retired && g.write_handles == 0 {
                g.retired = true;
                self.cells.remove(&cell);
            }
        }
        // The entry drops after the unlock: its slot frees buffers.
        let gone = self.readers.lock().remove(&ino);
        drop(gone);
        match self.meta.delete_inode(ino) {
            Ok(()) | Err(MetaError::NotFound(_)) => {}
            Err(e) => eprintln!("[{}][FUSE] reclaim of inode {ino}: {e}", ts()),
        }
    }

    /// The last link of a non-directory inode was removed: reclaim it now, or
    /// keep it as an orphan (nlink 0) while handles are still open. The
    /// caller holds `stripe(ino)` (open and last close take it too).
    fn drop_last_link(&self, inode: InodeMeta) -> Result<(), i32> {
        let ino = inode.ino;
        if self.handles.lock().open_count.contains_key(&ino) {
            self.meta.modify_inode(ino, |m| m.nlinks = 0).map_err(|e| meta_error_to_errno(&e))?;
            // The last handle may have closed meanwhile: then reclaim here.
            let mut t = self.handles.lock();
            if t.open_count.contains_key(&ino) {
                t.orphans.insert(ino);
                return Ok(());
            }
        }
        self.reclaim_inode(ino);
        Ok(())
    }

    /// End a clone of a streaming state as a stored root, first appending
    /// zeros from `streamed` up to `min_size` (an extension set by setattr).
    fn end_padded(&self, mut st: Stream, streamed: u64, min_size: u64) -> Result<ObjectKey, i32> {
        let cs = &*self.content;
        st.push_zeros(cs, min_size.saturating_sub(streamed))
            .and_then(|_| st.finish(cs))
            .map_err(|e| {
                eprintln!("[{}][FUSE] content store error: {e}", ts());
                note_store_busy(&e);
                libc::EIO
            })
    }

    /// `Ok(true)` if the committed file has bytes (so a fresh stream would
    /// lose them). A read error of the inode or the manifest is its errno
    /// (CR-01 of the Phase 72 review): taken as "no content", it made a fresh
    /// stream (or an empty base) replace the committed bytes, and the request
    /// returned success.
    fn has_content(&self, ino: u64) -> Result<bool, i32> {
        Ok(self.committed_size(ino)? > 0 && self.has_manifest(ino)?)
    }

    /// The committed size of `ino` (0 if there is no such inode). A read error
    /// is its errno (CR-01 of the Phase 72 review).
    fn committed_size(&self, ino: u64) -> Result<u64, i32> {
        match self.meta.get_inode(ino) {
            Ok(m) => Ok(m.size),
            Err(MetaError::NotFound(_)) => Ok(0),
            Err(e) => Err(meta_read_err(e)),
        }
    }

    /// `Ok(true)` if `ino` has a manifest with blocks (`Ok(false)` if it has
    /// none). A read error is its errno (CR-01 of the Phase 72 review).
    fn has_manifest(&self, ino: u64) -> Result<bool, i32> {
        match self.meta.get_manifest(ino) {
            Ok(m) => Ok(!m.is_empty()),
            Err(MetaError::NotFound(_)) => Ok(false),
            Err(e) => Err(meta_read_err(e)),
        }
    }

    /// Switch the stream of the locked cell `g` to an overlay (D-02). Phase
    /// A clones the stream and reads its generation. Phase B (with the cell
    /// unlocked; with the cell held in the fallback form) ends the clone as the base (no zero padding),
    /// or takes the committed content if nothing was streamed, and stores
    /// the manifest node. Phase C installs the base in the manifest at once
    /// (online GC keeps it, and replay starts from it) only if the stream
    /// did not change, and moves the pending writes into the extents. The
    /// caller then applies the write that caused the switch. No file
    /// content is read.
    ///
    /// `Ok(true)`: switched (or not a stream); `Ok(false)`: dropped (the
    /// stream changed, or the cell was retired meanwhile).
    ///
    /// Phase B runs as the cell's step (`CellGuard::run_step`), or with the
    /// cell held as a fallback step (`to_overlay_fallback`): the caller
    /// makes sure no step is in flight.
    fn to_overlay(&self, g: &mut CellGuard<'_>) -> Result<bool, i32> {
        self.to_overlay_in(g, StepMode::Unlocked)
    }

    /// `to_overlay` as the pessimistic fallback of a write (#655, D-01):
    /// Phase B runs with the cell locked. It takes no step token, does not
    /// consult the drop hook, and cannot be dropped (nothing else can change
    /// the stream while the cell is locked): the result is `Ok(true)`. The
    /// caller makes sure no step token is in flight. Readers, fsync, the
    /// flusher and the release of the same file wait on the cell lock
    /// meanwhile.
    fn to_overlay_fallback(&self, g: &mut CellGuard<'_>) -> Result<bool, i32> {
        self.to_overlay_in(g, StepMode::Fallback)
    }

    /// The body of `to_overlay` and `to_overlay_fallback`.
    fn to_overlay_in(&self, g: &mut CellGuard<'_>, mode: StepMode) -> Result<bool, i32> {
        let s = &g.file;
        let WriteMode::Streaming { state, next_expected_offset, .. } = &s.write_mode else {
            return Ok(true);
        };
        let (ino, next, generation, committed) = (s.ino, *next_expected_offset, s.generation, s.last_committed_root);
        let clone = (next > 0).then(|| state.clone());
        let io = move || self.overlay_base(ino, clone, next);
        let (base, base_len, old, digest) = match mode {
            StepMode::Fallback => {
                debug_assert!(g.stepping.is_none(), "a locked step runs with no step in flight");
                io()?
            }
            StepMode::Unlocked | StepMode::Settle => g.run_step(io)?,
        };
        if g.retired || (mode != StepMode::Fallback && self.forced_drop(g.no_drop_hook)) {
            return Ok(false);
        }
        let s = &mut g.file;
        // The manifest of an open inode changes only under its cell lock,
        // with a new generation or a new `last_committed_root` (a flush):
        // if neither moved, `old` is still the root the manifest names.
        if s.generation != generation || s.last_committed_root != committed {
            return Ok(false);
        }
        let WriteMode::Streaming { pending, .. } = &mut s.write_mode else { return Ok(false) };
        if base != old || base.is_none() {
            self.meta.set_manifest_digest(ino, digest).map_err(|_| libc::EIO)?;
        }
        let pending = std::mem::take(pending);
        let size = base_len.max(s.byte_count).max(s.min_size);
        let mut ov = Overlay::new(base, base_len, size);
        for (o, v) in pending {
            ov.put(o, v);
        }
        s.byte_count = ov.size;
        s.write_mode = WriteMode::Overlay(ov);
        s.last_committed_root = base;
        s.min_size = 0;
        s.cas_committed = false;
        s.generation = next_gen();
        let modified = s.modified;
        // No older flush snapshot installs over this base.
        g.last_published_gen = g.file.generation;
        self.stamp_content(ino, size, modified)?;
        Ok(true)
    }

    /// Phase B of `to_overlay` (no cell lock needed): the base (the ended
    /// `clone` of a stream of `next` bytes, the committed content, or none)
    /// and its length, the root the manifest names now, and the digest of
    /// the stored manifest node of the base.
    #[allow(clippy::type_complexity, reason = "a private result tuple; an alias would only move the type")]
    fn overlay_base(
        &self,
        ino: u64,
        clone: Option<Stream>,
        next: u64,
    ) -> Result<(Option<ObjectKey>, u64, Option<ObjectKey>, ObjectKey), i32> {
        let cs = &*self.content;
        let store_err = |e: std::io::Error| {
            note_store_busy(&e);
            eprintln!("[{}][FUSE] overlay: content store error: {e}", ts());
            libc::EIO
        };
        let old = self.meta.get_manifest(ino).ok().and_then(|m| m.first().copied());
        let (base, base_len) = match clone {
            Some(st) => (Some(st.finish(cs).map_err(store_err)?), next),
            None if self.has_content(ino)? => {
                let k = old.ok_or(libc::EIO)?;
                (Some(k), content::Reader::open(cs, &k).map_err(store_err)?.len())
            }
            None => (None, 0),
        };
        let digest = self.meta.prepare_manifest(base.as_slice()).map_err(manifest_err)?;
        // A test seam (#655): a test runs a real `fsync` of this file here, in
        // the I/O phase of the switch. With no hook set it costs one short
        // lock and no allocation.
        self.run_push_hook();
        Ok((base, base_len, old, digest))
    }

    /// One step of the stream of the locked cell `g` (D-02). Phase A clones
    /// the stream (it shares the full blocks of the write buffer and copies the
    /// last one, at most 1 MiB, plus the level entries) and
    /// reads its generation. Phase B pushes zeros from the stream end up to
    /// `zeros_to`, then `bytes`, into the clone, as the cell's step with the
    /// cell unlocked (`CellGuard::run_step`; the push hook runs there; the
    /// caller makes sure no step is in flight). Phase C swaps the clone in
    /// only if the stream did not change, and removes the pending entry
    /// `pending_key` that `bytes` came from.
    ///
    /// `Ok(true)`: published; `Ok(false)`: dropped (the stream changed or is
    /// gone, the cell was retired, or a test hook dropped it). On an error
    /// nothing changes.
    fn stream_step(&self, g: &mut CellGuard<'_>, zeros_to: u64, bytes: &[u8], pending_key: Option<u64>) -> Result<bool, i32> {
        self.stream_step_in(g, zeros_to, bytes, pending_key, StepMode::Unlocked)
    }

    /// `stream_step` with Phase B in the cell hold: only for the locked
    /// settle of `test_destroy` (`finalize_locked`), where no request runs.
    /// No push hook runs. Not for a request path: a request that has to run
    /// a locked step uses `stream_step_fallback`.
    fn stream_step_locked(&self, g: &mut CellGuard<'_>, zeros_to: u64, bytes: &[u8], pending_key: Option<u64>) -> Result<bool, i32> {
        self.stream_step_in(g, zeros_to, bytes, pending_key, StepMode::Settle)
    }

    /// `stream_step` as the pessimistic fallback of a write (#655, D-01): the
    /// step runs with the cell locked across its I/O, after the policy asked
    /// for it (`write_in_cell`, after K dropped steps in a row). It takes no
    /// step token, does not consult the drop hook, and cannot be dropped:
    /// nothing else can change the stream while the cell is locked. The
    /// caller makes sure no step token is in flight. The push hook runs after
    /// the I/O (a test can park the step there). Readers, fsync, the flusher
    /// and the release of the same file wait on the cell lock meanwhile.
    fn stream_step_fallback(&self, g: &mut CellGuard<'_>, zeros_to: u64, bytes: &[u8], pending_key: Option<u64>) -> Result<bool, i32> {
        self.stream_step_in(g, zeros_to, bytes, pending_key, StepMode::Fallback)
    }

    /// The body of `stream_step`, `stream_step_locked` and
    /// `stream_step_fallback`.
    fn stream_step_in(
        &self,
        g: &mut CellGuard<'_>,
        zeros_to: u64,
        bytes: &[u8],
        pending_key: Option<u64>,
        mode: StepMode,
    ) -> Result<bool, i32> {
        let s = &g.file;
        let WriteMode::Streaming { state, next_expected_offset, .. } = &s.write_mode else {
            return Ok(false);
        };
        let (mut st, from, generation) = (state.clone(), *next_expected_offset, s.generation);
        let cs = &*self.content;
        let io = |st: &mut Stream| -> std::io::Result<()> {
            if zeros_to > from {
                st.push_zeros(cs, zeros_to - from)?;
            }
            if !bytes.is_empty() {
                st.push(cs, bytes)?;
            }
            Ok(())
        };
        let r = match mode {
            StepMode::Unlocked => g.run_step(|| {
                let r = io(&mut st);
                self.run_push_hook();
                r
            }),
            StepMode::Settle => io(&mut st),
            StepMode::Fallback => {
                let r = io(&mut st);
                self.run_push_hook();
                r
            }
        };
        if let Err(e) = r {
            note_store_busy(&e);
            eprintln!("[{}][FUSE] stream: content store error: {e}", ts());
            return Err(libc::EIO);
        }
        if g.retired || (mode == StepMode::Unlocked && self.forced_drop(g.no_drop_hook)) {
            return Ok(false);
        }
        let s = &mut g.file;
        if s.generation != generation {
            return Ok(false);
        }
        let WriteMode::Streaming { state, next_expected_offset, pending } = &mut s.write_mode else {
            return Ok(false);
        };
        let next = zeros_to.max(from) + bytes.len() as u64;
        *state = st;
        *next_expected_offset = next;
        if let Some(k) = pending_key {
            pending.remove(&k);
        }
        s.byte_count = s.byte_count.max(next);
        s.cas_committed = false;
        s.generation = next_gen();
        Ok(true)
    }

    /// Stream the pending (out-of-order) writes of the locked cell `g` in
    /// offset order, zeros in the gaps, one locked stream step per pending
    /// write. Pending writes exist only on a fresh stream, so the gaps are
    /// zeros; no full-file buffer. Only for `test_destroy`
    /// (`finalize_locked`), where no request runs; never on a request path
    /// (a read composes pending writes from memory).
    fn settle_locked(&self, g: &mut CellGuard<'_>) -> Result<(), i32> {
        loop {
            if g.retired {
                return Ok(());
            }
            let WriteMode::Streaming { pending, .. } = &g.file.write_mode else { return Ok(()) };
            let Some((&o, v)) = pending.first_key_value() else { return Ok(()) };
            let v = v.clone();
            self.stream_step_locked(g, o, &v, Some(o))?;
        }
    }

    /// Push the pending writes of the stream of `g` that now start at its
    /// end, one stream step each, with the I/O unlocked. A dropped step is
    /// tried again; after K dropped steps in a row (the policy of the file
    /// system) the next step runs with the cell locked (#655, D-01), cannot
    /// be dropped, and the entry is streamed. With `write.step_fallback =
    /// off`: at most `STEP_TRIES` in a row, then EIO (counted in
    /// `step_tries`), and the entry stays pending. The count of drops is of
    /// this call to `drain_lined_up` (D-06).
    fn drain_lined_up(&self, g: &mut CellGuard<'_>) -> Result<(), i32> {
        let mut tries = self.tries();
        loop {
            if g.retired {
                return Ok(());
            }
            let decision = tries.decide();
            if decision == StepDecision::GiveUp {
                tries.gave_up();
                return Err(libc::EIO);
            }
            let WriteMode::Streaming { next_expected_offset, pending, .. } = &g.file.write_mode else {
                return Ok(());
            };
            let o = *next_expected_offset;
            let Some(v) = pending.get(&o).cloned() else { return Ok(()) };
            if decision == StepDecision::Locked {
                // The fallback (#655, D-01): the step runs with the cell
                // locked and cannot be dropped. No token is in flight: the
                // caller published its step with the cell held, and each
                // unlocked step of this loop holds the token while the cell
                // is unlocked and clears it before the cell is locked again,
                // so no other step can start meanwhile (WR-04).
                debug_assert!(g.stepping.is_none(), "a locked drain step runs with no step in flight");
                let _stop_ends = tries.fell_back();
                let r = self.stream_step_fallback(g, o, &v, Some(o));
                locked_step_done(r, &mut g.notes, "drain")?;
                tries.published();
            } else if self.stream_step(g, o, &v, Some(o))? {
                tries.published();
            } else {
                tries.dropped();
            }
        }
    }

    /// Store a part of an overlay as a new root (#108), with the cell lock
    /// held across the I/O: the three phases of `rebase_unlocked` in one
    /// lock hold, so the publish always holds. For `usize::MAX` the splice
    /// reads the live overlay (no copy, #98); a smaller step copies its
    /// pieces (about `max(free, MIN_TAKE)` bytes).
    ///
    /// The splice cuts again only the chunks near the stored extents; every
    /// other chunk and whole old node is reused by ID. Fixed memory,
    /// canonical key, CPU in the change (on long repeating non-zero data the
    /// re-chunk can run to the end of the file). A clean overlay is kept.
    ///
    /// GC: a step runs inside one callback under the shared commit gate,
    /// and the old base stays in the manifest until the new root is
    /// installed.
    ///
    /// Used by `finalize_locked` (`test_destroy`, where no request runs) and
    /// by the locked fallback of a cap step (`cap_step`, #655), which counts
    /// its step as an unlocked one does (`rebase_step_counted`). The rebase
    /// hook runs with the cell held in both: a test hook must not wait for
    /// a request of the same file. Returns the rebase trace line, for
    /// the caller to print after its hold.
    fn rebase_step(&self, ino: u64, s: &mut OpenFileState, free: usize) -> Result<Option<String>, i32> {
        self.rebase_step_in(ino, s, free, false)
    }

    /// `rebase_step` that also keeps the step accounting of an unlocked step
    /// (`mark_copy`, `count_published`): the bounded-copy mark, `save_steps`
    /// and `freed_bytes`.
    fn rebase_step_counted(&self, ino: u64, s: &mut OpenFileState, free: usize) -> Result<Option<String>, i32> {
        self.rebase_step_in(ino, s, free, true)
    }

    /// The body of `rebase_step` and `rebase_step_counted`.
    fn rebase_step_in(&self, ino: u64, s: &mut OpenFileState, free: usize, counted: bool) -> Result<Option<String>, i32> {
        let Some((plan, part)) = Self::step_plan(s, free, free != usize::MAX) else {
            return Ok(None);
        };
        if counted {
            Self::mark_copy(&plan);
        }
        let cost_before = plan.cost_before;
        let (root, digest, line) = match (&part, &s.write_mode) {
            (Some(p), _) => self.step_io(ino, p, &plan),
            (None, WriteMode::Overlay(ov)) => self.step_io(ino, ov, &plan),
            (None, WriteMode::Streaming { .. }) => unreachable!("step_plan gives a plan for an overlay only"),
        }?;
        drop(part);
        if self.forced_fail() {
            return Err(libc::EIO);
        }
        let published = self.step_publish(ino, s, plan, (root, digest))?;
        if counted && published {
            self.count_published(cost_before, s);
        }
        Ok(Some(line))
    }

    /// The bounded-copy mark of a step: the most bytes that one step of this
    /// thread's write copied with the cell locked (its Phase A).
    fn mark_copy(plan: &StepPlan) {
        let copied = plan.pieces.iter().map(|&(_, n)| n as u64).sum::<u64>();
        WRITE_MAX_COPY.with(|c| c.set(c.get().max(copied)));
    }

    /// The step accounting after a rebase step published: `save_steps` and
    /// `freed_bytes` (the cost freed from `cost_before`). One place for the
    /// unlocked step (`rebase_unlocked`) and the locked cap step.
    fn count_published(&self, cost_before: usize, s: &OpenFileState) {
        let after = match &s.write_mode {
            WriteMode::Overlay(ov) => ov.cost(),
            _ => 0,
        };
        let c = &*self.flush_ctl;
        c.save_steps.fetch_add(1, Ordering::Relaxed);
        c.freed_bytes.fetch_add(cost_before.saturating_sub(after) as u64, Ordering::Relaxed);
    }

    /// Most dirty cost of one file (#98, RESEARCH Pitfall 1): the limit, the
    /// spare capacity a growing extent can take (1/`GROW_DIV` of its
    /// length: the regrowth of an extent near the limit after a step cut
    /// it), and two rebase steps (Claude's discretion). The write path
    /// gates its apply on it (`write_in_cell`).
    fn hard_cap(&self) -> usize {
        hard_cap_of(self.dirty_limit.load(Ordering::Relaxed))
    }

    /// A rebase step of the writer's own locked cell `g` (D-02, D-13), with
    /// the I/O unlocked (`rebase_unlocked`): skipped if another step of the
    /// cell is in flight or a writer of the cell is at the hard cap (its
    /// step goes first, CR-01); a dropped result is tried again, at most
    /// `REBASE_TRIES` attempts. If all are dropped this returns Ok: the
    /// write is in the overlay already and under the hard cap (the cap gate
    /// of `write_in_cell`), and the next write, the release or a budget step
    /// tries again. Only this file waits.
    fn rebase_cell(&self, g: &mut CellGuard<'_>, free: usize) -> Result<(), i32> {
        for _ in 0..REBASE_TRIES {
            if g.retired || g.stepping.is_some() || g.cap_writers > 0 || self.rebase_unlocked(g, free)? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// At the hard cap: wait for the step in flight with the cell unlocked
    /// (`wait_step`), or run an own unlocked rebase step that frees
    /// `excess` (at least `REBASE_STEP`, at most `final_step`: a switch can
    /// move up to `REORDER_WINDOW` of pending writes in, and one step then
    /// copies no more than `final_step` in its Phase A hold; the caller
    /// steps again while it is above the cap). A dropped own step counts in
    /// `tries`, a published one resets it. After K dropped steps in a row
    /// (the policy of the file system) the step runs locked (#655, D-01):
    /// `rebase_step_counted` with the cell held, no token, no drop hook, so
    /// it cannot be dropped; it counts `save_steps`, `freed_bytes` and the
    /// bounded-copy mark as an unlocked step does, and its trace line goes
    /// to the notes of the guard. The caller looks at the cost again.
    /// The caller has counted itself at the cap (`CellGuard::enter_cap`):
    /// no other writer changes the overlay while this step is in flight, so
    /// only a forced drop (a test hook) or a retire drops it (CR-01).
    fn cap_step(&self, g: &mut CellGuard<'_>, excess: usize, tries: &mut Tries<'_>) -> Result<(), i32> {
        if g.stepping.is_some() {
            return g.wait_step();
        }
        let most = self.final_step.load(Ordering::Relaxed).max(1);
        let free = excess.max(REBASE_STEP).min(most);
        if tries.decide() == StepDecision::Locked {
            // No token is in flight (the wait above); the cell stays locked.
            let _stop_ends = tries.fell_back();
            let ino = g.file.ino;
            if let Some(line) = self.rebase_step_counted(ino, &mut g.file, free)? {
                g.notes.push(line);
            }
            tries.published();
            return Ok(());
        }
        if self.rebase_unlocked(g, free)? {
            tries.published();
        } else {
            tries.dropped();
        }
        Ok(())
    }

    /// One rebase step of the locked cell `g` by the protocol of D-02:
    /// Phase A (cell locked, memory only) copies the pieces and reads the
    /// generation; Phase B (cell unlocked) splices, hashes and puts them and
    /// runs the rebase hook; Phase C (cell locked) publishes only if the
    /// generation did not move. A dropped result is garbage until a GC. On
    /// a Phase B error nothing is put back: the live overlay kept every byte
    /// (RESEARCH Pitfall 2).
    ///
    /// `Ok(false)`: no step ran to the end (another one is in its I/O
    /// phase, or the overlay changed meanwhile); `Ok(true)`: published, or
    /// nothing to do (clean, or the cell was retired meanwhile).
    fn rebase_unlocked(&self, g: &mut CellGuard<'_>, free: usize) -> Result<bool, i32> {
        if g.stepping.is_some() {
            return Ok(false);
        }
        let Some((plan, Some(part))) = Self::step_plan(&g.file, free, true) else {
            return Ok(true);
        };
        Self::mark_copy(&plan);
        let ino = g.file.ino;
        let done = g.run_step(|| -> Result<(Option<ObjectKey>, ObjectKey), i32> {
            let (root, digest, line) = self.step_io(ino, &part, &plan)?;
            eprintln!("{line}");
            Ok((root, digest))
        });
        drop(part);
        if g.retired {
            return Ok(true);
        }
        let done = done?;
        if self.forced_fail() {
            return Err(libc::EIO);
        }
        if self.forced_drop(g.no_drop_hook) {
            return Ok(false);
        }
        let cost_before = plan.cost_before;
        let published = self.step_publish(ino, &mut g.file, plan, done)?;
        if published {
            self.count_published(cost_before, &g.file);
        }
        Ok(published)
    }

    /// Phase A of a rebase step (memory only): the pieces to store, the
    /// generation, and with `copy` a copy of the overlay with those pieces
    /// only. `None` for a clean overlay or a stream.
    fn step_plan(s: &OpenFileState, free: usize, copy: bool) -> Option<(StepPlan, Option<Overlay>)> {
        let WriteMode::Overlay(ov) = &s.write_mode else { return None };
        if ov.is_clean() {
            return None;
        }
        let (pieces, part) = if copy {
            let copied = ov.copy_step(free);
            let pieces = copied.iter().map(|(o, v)| (*o, v.len())).collect();
            let mut part = ov.empty_like();
            for (o, v) in copied {
                part.put(o, v);
            }
            (pieces, Some(part))
        } else {
            (ov.step_ranges(free), None)
        };
        let plan = StepPlan { generation: ov.generation(), size: ov.size, pieces, free, cost_before: ov.cost() };
        Some((plan, part))
    }

    /// Phase B of a rebase step (no cell lock needed): splice the extents
    /// of `src` (the copy, or the live overlay when every extent is stored)
    /// onto its base, store the manifest node of the new root, count, and
    /// run the rebase hook (after the new root is finished, before it is
    /// installed). Returns the new root (none for size 0), its manifest
    /// digest (the empty manifest for size 0) and the rebase trace line
    /// (the caller prints it with no cell lock held).
    #[allow(clippy::type_complexity, reason = "a private result tuple; an alias would only move the type")]
    fn step_io(&self, ino: u64, src: &Overlay, plan: &StepPlan) -> Result<(Option<ObjectKey>, ObjectKey, String), i32> {
        let cs = &*self.content;
        let store_err = |e: std::io::Error| {
            note_store_busy(&e);
            eprintln!("[{}][FUSE] rebase: content store error: {e}", ts());
            libc::EIO
        };
        let size = plan.size;
        let clock = self.clock();
        let t0 = clock.now();
        let ranges = src.extent_ranges();
        let (taken_n, taken_bytes) = (ranges.len(), ranges.iter().map(|r| r.end - r.start).sum::<u64>());
        let (root, stats, base_bytes) = if size == 0 {
            (None, chunk_store::file::SpliceStats::default(), 0)
        } else {
            let mut src_io = OverlaySource::new(cs, src).map_err(store_err)?;
            let (k, stats) = content::splice(cs, src.base.as_ref(), src.visible, &ranges, size, &mut src_io)
                .map_err(store_err)?;
            (Some(k), stats, src_io.base_bytes)
        };
        let splice_ms = clock.now().saturating_sub(t0).as_secs_f64() * 1000.0;
        // A size-0 root gets the empty manifest node here too, so Phase C
        // only swaps digests.
        let digest = self.meta.prepare_manifest(root.as_slice()).map_err(manifest_err)?;
        let rechunked = if root.is_some() { stats.rechunked } else { 0 };
        self.rebase_count.fetch_add(1, Ordering::Relaxed);
        LAST_REBASE_BYTES.with(|c| c.set(rechunked));
        add_to(&WRITE_REBASE_BYTES, rechunked);
        add_to(&WRITE_BASE_BYTES, base_bytes);
        let line = format!("[t={}][rebase] ino={ino} size={size} free={} cost_before={} taken={taken_n}/{taken_bytes} \
            rechunked={rechunked} base_read={base_bytes} reused_entries={} reused_nodes={} nodes_loaded={} splice_ms={splice_ms:.1}",
            crate::util::epoch(), if plan.free == usize::MAX { "all".to_string() } else { plan.free.to_string() },
            plan.cost_before, stats.reused_entries, stats.reused_nodes, stats.nodes_loaded);
        let hook = self.rebase_hook.lock().clone();
        if let Some(hook) = hook {
            hook();
        }
        Ok((root, digest, line))
    }

    /// Phase C of a rebase step (cell locked, memory only, also for a
    /// size-0 root): if the overlay is still at the generation of `plan`,
    /// install the digest of the new root (skipped when it is
    /// `last_committed_root` as it is now; for an overlay it is the root
    /// the manifest names),
    /// remove the stored pieces, and go on with an overlay on the new root
    /// that holds the rest. Else drop the result (`Ok(false)`).
    fn step_publish(
        &self,
        ino: u64,
        s: &mut OpenFileState,
        plan: StepPlan,
        (root, digest): (Option<ObjectKey>, ObjectKey),
    ) -> Result<bool, i32> {
        let WriteMode::Overlay(ov) = &mut s.write_mode else { return Ok(false) };
        if ov.generation() != plan.generation {
            return Ok(false);
        }
        let old = s.last_committed_root;
        if root != old || root.is_none() {
            self.meta.set_manifest_digest(ino, digest).map_err(|_| libc::EIO)?;
        }
        // The manifest names the new root now: the overlay follows it even
        // if the stamp below fails.
        ov.discard(&plan.pieces);
        let mut next = Overlay::new(root, plan.size, plan.size);
        next.set_sweep(ov.sweep());
        let rest = std::mem::replace(ov, Overlay::new(None, 0, 0));
        for (o, v) in rest.into_extents() {
            next.put(o, v);
        }
        *ov = next;
        s.last_committed_root = root;
        s.byte_count = plan.size;
        self.stamp_content(ino, plan.size, s.modified).map(|_| true)
    }

    /// Read `size` bytes at `offset` of the content `root` of `ino` through
    /// the per-inode reader (see [`Self::read_root_with`]). The read bytes
    /// hook (a test hook) runs on the bytes, with no lock held; with no hook
    /// set, the cost is one atomic load and no lock.
    fn read_root(&self, ino: u64, root: &ObjectKey, offset: u64, size: usize) -> std::io::Result<Vec<u8>> {
        let mut out = self.read_root_with(ino, root, |r| r.read(&self.content, offset, size))?;
        if let Some(hook) = self.bytes_hook() {
            hook(ino, &mut out);
        }
        Ok(out)
    }

    /// [`Self::read_root`] into the pooled buffers of the read
    /// (`content::Reader::read_into`, at most `content::READ_INTO_MAX`
    /// bytes): the reply is slices of the extent and decode buffers, with no
    /// copy into one buffer. When the read bytes hook (a test hook) is set,
    /// the bytes are copied into one `Vec`, the hook runs on it, and the
    /// reply is that `Vec`; with no hook the slices are not touched.
    fn read_root_out(&self, ino: u64, root: &ObjectKey, offset: u64, size: usize) -> std::io::Result<ReadOut> {
        let out = self.read_root_with(ino, root, |r| r.read_into(&self.content, offset, size))?;
        let Some(hook) = self.bytes_hook() else {
            return Ok(out);
        };
        let mut bytes = out.to_vec();
        drop(out);
        hook(ino, &mut bytes);
        Ok(ReadOut::from_vec(bytes))
    }

    /// The read bytes hook, if one is set: one atomic load and no lock when
    /// none is set.
    fn bytes_hook(&self) -> Option<ReadBytesHook> {
        if !self.read_bytes_hook_on.load(Ordering::Acquire) {
            return None;
        }
        self.read_bytes_hook.lock().clone()
    }

    /// Do not hold the cache lock across storage access. Two cold readers
    /// may fill the same entry. Eviction affects only the next lookup.
    fn manifest_root(
        &self,
        digest: ObjectKey,
        load: impl FnOnce() -> Result<Vec<ObjectKey>, i32>,
    ) -> Result<Option<ObjectKey>, i32> {
        const LIMIT: usize = 64;
        if let Some(root) = self.manifest_roots.lock().get(&digest).copied() {
            return Ok(Some(root));
        }
        let entries = load()?;
        if let [root] = entries.as_slice() {
            let mut cache = self.manifest_roots.lock();
            if cache.len() >= LIMIT && !cache.contains_key(&digest) {
                cache.clear();
            }
            cache.insert(digest, *root);
        }
        Ok(entries.first().copied())
    }

    /// Run the read `f` on a reader of the content `root` of `ino`, with no
    /// read bytes hook. The map lock is held only to clone or add the `Arc`.
    /// - No entry: open a reader with no lock, read, then keep it with a fork
    ///   of it as the seed.
    /// - The per-inode reader is free: lock it (reopen it when its key is not
    ///   `root`), run the read hook (a test hook) and `f`, then fork it and,
    ///   with the reader unlocked, make the fork the seed.
    /// - Another READ holds it: do not wait (D-07). Fork the seed when its key
    ///   is `root` (its node loads stay cached) and read with the fork; else
    ///   open a reader.
    ///
    /// Each open of a reader here counts in `test_cold_reader_opens`.
    /// Every reader of `ino` here uses the one decoded-chunk slot of its
    /// entry (an open is `content::Reader::open_with_slot` of it, a fork shares
    /// it); a reader opened for a new content keeps it too, because a chunk
    /// id names its checked bytes.
    fn read_root_with<T>(
        &self,
        ino: u64,
        root: &ObjectKey,
        f: impl FnOnce(&mut content::Reader) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let shared = self.readers.lock().get(&ino).cloned();
        let Some(shared) = shared else {
            // The first read of `ino`: open with no lock, then keep it.
            let slot = Arc::new(self.content.buffers().slots().owner());
            let mut r = self.open_reader(root, &slot)?;
            let out = f(&mut r);
            let entry = InodeReader::new(r, slot);
            // The old entries (a full map) and an entry that lost the race
            // against a first READ on another worker drop after the unlock:
            // their slots free buffers, and every READ takes this lock.
            let (old, lost) = {
                let mut readers = self.readers.lock();
                let old = if readers.len() >= 64 && !readers.contains_key(&ino) { std::mem::take(&mut *readers) } else { HashMap::new() };
                let lost = match readers.entry(ino) {
                    std::collections::hash_map::Entry::Occupied(_) => Some(entry),
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(Arc::new(entry));
                        None
                    }
                };
                (old, lost)
            };
            drop(old);
            drop(lost);
            return out;
        };
        let Some(mut r) = shared.reader.try_lock() else {
            let fork = shared.seed.lock().as_ref().filter(|s| s.key() == *root).map(content::Reader::fork);
            let mut r = match fork {
                Some(r) => r,
                None => self.open_reader(root, &shared.slot)?,
            };
            return f(&mut r);
        };
        if r.key() != *root {
            *r = self.open_reader(root, &shared.slot)?;
        }
        let hook = self.read_hook.lock().clone();
        if let Some(hook) = hook {
            hook();
        }
        let out = f(&mut r);
        let seed = r.fork();
        drop(r);
        *shared.seed.lock() = Some(seed);
        out
    }

    /// `content::Reader::open` of `root` for `read_root_with`, counted, with
    /// the decoded-chunk slot `slot` of the inode.
    fn open_reader(&self, root: &ObjectKey, slot: &Arc<storage_engine::SlotOwner>) -> std::io::Result<content::Reader> {
        self.cold_reader_opens.fetch_add(1, Ordering::Relaxed);
        content::Reader::open_with_slot(&self.content, root, Arc::clone(slot))
    }

    /// Test probe: true if the readers map is not locked now (by this thread
    /// or by another one).
    #[doc(hidden)]
    pub fn test_readers_unlocked(&self) -> bool {
        self.readers.try_lock().is_some()
    }

    /// Test counter: the readers that the read paths opened from the store
    /// (a first read of an inode, a new content, a busy reader with no seed
    /// of that content). A READ that forks the seed does not count.
    #[doc(hidden)]
    pub fn test_cold_reader_opens(&self) -> u64 {
        self.cold_reader_opens.load(Ordering::Relaxed)
    }

    /// Test hook: true if the inode of write handle `fh` is still in
    /// Streaming mode.
    pub fn test_is_streaming(&self, fh: u64) -> bool {
        self.ino_of_fh(fh)
            .and_then(|ino| self.with_cell(ino, |s| matches!(s.write_mode, WriteMode::Streaming { .. })))
            .unwrap_or(false)
    }

    /// Set access, modification and change times of a new inode to now.
    fn stamp_new(meta: &mut InodeMeta) {
        let (sec, nsec) = now_pair();
        meta.atime_sec = sec;
        meta.atime_nsec = nsec;
        meta.mtime_sec = sec;
        meta.mtime_nsec = nsec;
        meta.ctime_sec = sec;
        meta.ctime_nsec = nsec;
    }

    /// A directory's entries changed: set its mtime and ctime to now.
    fn touch_dir(&self, ino: u64) -> Result<(), i32> {
        let (sec, nsec) = now_pair();
        self.meta.modify_inode(ino, |inode| {
            inode.mtime_sec = sec;
            inode.mtime_nsec = nsec;
            inode.ctime_sec = sec;
            inode.ctime_nsec = nsec;
        }).map_err(|e| meta_error_to_errno(&e))
    }

    /// Add `delta` to the link count of `ino` (directory ".." bookkeeping).
    fn adjust_nlinks(&self, ino: u64, delta: i32) -> Result<(), i32> {
        self.meta.modify_inode(ino, |inode| {
            inode.nlinks = (inode.nlinks as i64 + delta as i64).max(0) as u32;
        }).map_err(|e| meta_error_to_errno(&e))
    }

    /// One name of non-directory `ino` went: its link count goes down by one
    /// (not below 0), and while links are left its ctime changes too.
    /// Returns the inode after the change.
    fn drop_link(&self, ino: u64) -> Result<InodeMeta, i32> {
        let (sec, nsec) = now_pair();
        self.meta.modify_inode(ino, |inode| {
            inode.nlinks = inode.nlinks.saturating_sub(1);
            if inode.nlinks > 0 {
                inode.ctime_sec = sec;
                inode.ctime_nsec = nsec;
            }
            inode.clone()
        }).map_err(|e| meta_error_to_errno(&e))
    }

    /// With the parent's stripe held: the parent is still a live directory
    /// (PITFALLS 6c: an rmdir of the parent that ran first).
    fn live_dir(&self, ino: u64) -> Result<(), i32> {
        let m = self.meta.get_inode(ino).map_err(|e| meta_error_to_errno(&e))?;
        if m.mode & S_IFMT != S_IFDIR {
            return Err(libc::ENOTDIR);
        }
        Ok(())
    }

    /// Run `f` with `stripe(ino)` held and then the inode's cell locked, if
    /// it has a live one (RESEARCH Pattern 4 rule 5: stripe, then cell), so
    /// a setattr or xattr change of the inode is ordered with its writes.
    ///
    /// No stripe is held while the cell is awaited (WR-01 of the Phase 72
    /// review): a locked fallback step (#655) holds the cell across its store
    /// I/O, and a stripe is shared by other inodes (1 of 256), whose opens,
    /// closes, creates and unlinks must not wait for that I/O. So under the
    /// stripe the cell lock is only tried. If another thread holds it, the
    /// stripe is released, the cell is awaited with no stripe held, and the
    /// pass starts again with the stripe (the rank order stays stripe, then
    /// cell). Each pass that starts again waited for one hold of the cell.
    fn with_inode_locked<R>(&self, ino: u64, f: impl FnOnce(Option<&mut OpenFileState>) -> R) -> R {
        loop {
            let ns = self.ns.lock(&[ino]);
            let cell = self.cells.get(ino);
            self.pause(Pause::FieldsStriped);
            let Some(cell) = cell else { return f(None) };
            if let Some(mut g) = self.try_lock_cell(&cell) {
                let r = f((!g.retired).then_some(&mut g.file));
                drop(g);
                drop(ns);
                return r;
            }
            drop(ns);
            drop(self.lock_cell(&cell));
        }
    }

    /// Orphans kept for open handles (for tests).
    pub fn test_orphan_count(&self) -> usize {
        self.handles.lock().orphans.len()
    }

    /// Lock the namespace for an operation on the inodes `known` and the
    /// children named by `lookups` (`(parent, name)`), with the rename mutex
    /// first if `cross_dir` (RESEARCH Pattern 4 rule 2). A child is read
    /// from its parent, then all stripes are locked in ascending order, and
    /// the children are read again under them: on a change the stripes are
    /// released and taken again for the new set. Returns the guard and the
    /// lookup results under it (stable while the guard is held, since every
    /// change of a directory's entries holds the directory's stripe).
    pub(crate) fn lock_namespace(
        &self,
        cross_dir: bool,
        known: &[u64],
        lookups: &[(u64, &str)],
    ) -> (NsGuard<'_>, Vec<Result<u64, MetaError>>) {
        let look = || lookups.iter().map(|&(p, n)| self.meta.lookup(p, n)).collect::<Vec<_>>();
        let same = |a: &[Result<u64, MetaError>], b: &[Result<u64, MetaError>]| {
            a.iter().map(|r| r.as_ref().ok()).eq(b.iter().map(|r| r.as_ref().ok()))
        };
        let mut rename = cross_dir.then(|| self.ns.lock_rename());
        let mut seen = look();
        loop {
            let mut inos = known.to_vec();
            inos.extend(seen.iter().filter_map(|r| r.as_ref().ok().copied()));
            let g = self.ns.lock_after(rename.take(), &inos);
            let now = look();
            if same(&seen, &now) {
                return (g, now);
            }
            rename = g.into_rename();
            seen = now;
        }
    }

    /// Reclaim all orphans (used at unmount: no handle survives it).
    fn reclaim_all_orphans(&self) {
        let orphans: Vec<u64> = self.handles.lock().orphans.drain().collect();
        for ino in orphans {
            self.reclaim_inode(ino);
        }
    }


    /// Used by integration tests to bypass the FUSE request/reply layer.
    /// Create a regular file inode in `parent_ino` directory, returning `(ino, fh)`.
    pub fn test_create(
        &self,
        parent_ino: u64,
        name: &str,
        mode: u32,
        umask: u32,
        uid: u32,
        gid: u32,
    ) -> Result<(u64, u64), i32> {
        self.create_logged(parent_ino, name, mode, umask, uid, gid, 0, None, &mut |_| {})
    }

    /// `test_create` at inode `at` (replay; `None`: the next free one) that
    /// logs (D-08): the `Create` record (with `flags`) goes to `log` in the
    /// hold that also opens the handle. `O_TRUNC` needs no truncate: the
    /// new inode is empty (a truncate here would wait for a step and do
    /// store I/O with the stripes held, WR-02).
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    fn create_logged(
        &self,
        parent_ino: u64,
        name: &str,
        mode: u32,
        umask: u32,
        uid: u32,
        gid: u32,
        flags: i32,
        at: Option<u64>,
        log: LogOp<'_>,
    ) -> Result<(u64, u64), i32> {
        let file_mode = S_IFREG | (mode & !umask & 0o7777);
        let mut file_meta = InodeMeta::new_file(0, uid, gid, file_mode);
        Self::stamp_new(&mut file_meta);
        // The parent's stripe and the new inode's are held until the handle
        // is counted and the record appended (`new_entry`).
        let (ino, _ns) = self.new_entry(parent_ino, name, at, &file_meta)?;
        self.touch_dir(parent_ino)?;
        let fh = self.open_handle(ino, true, false);
        self.open_write(ino, false, None)?;
        log(crate::oplog::Op::Create { parent: parent_ino, name: name.to_string(), mode, umask, uid, gid, flags, ino });
        Ok((ino, fh))
    }

    /// The new inode `meta` (at `at` in replay) linked as `name` in
    /// `parent`, which must be a live directory; returns it with the stripes
    /// of the parent and the new inode held. The number is taken before the
    /// stripes (nothing can reach an inode with no name), so both stripes
    /// lock in ascending order. While the guard is held, a request that
    /// finds the new name and works on the inode by its number (open, link,
    /// setattr, xattrs) waits for the inode's stripe, so its record comes
    /// after the create's (D-08); an unlink of the name waits for the
    /// parent's, so it cannot reclaim the inode before the handle of a
    /// create is counted.
    fn new_entry(&self, parent: u64, name: &str, at: Option<u64>, meta: &InodeMeta) -> Result<(u64, NsGuard<'_>), i32> {
        let ino = new_inode(&self.meta, at, meta).map_err(|e| meta_error_to_errno(&e))?;
        // A held stripe is a wait: the pause point shows it to a test.
        let ns = match self.ns.try_lock(&[parent, ino]) {
            Some(ns) => ns,
            None => {
                self.pause(Pause::EntryStripeWait);
                self.ns.lock(&[parent, ino])
            }
        };
        let linked = self.live_dir(parent).and_then(|()| self.meta.link(parent, name, ino).map_err(|e| meta_error_to_errno(&e)));
        if let Err(e) = linked {
            if let Err(d) = self.meta.delete_inode(ino) {
                eprintln!("[{}][FUSE] undo of create {ino}: delete failed: {d}", ts());
            }
            return Err(e);
        }
        let hook = self.mkdir_hook.lock().clone();
        if let Some(hook) = hook {
            hook();
        }
        Ok((ino, ns))
    }

    /// Write `data` at `offset` into the file handle `fh`. Returns bytes written.
    ///
    /// Dual dispatch on WriteMode:
    /// - Streaming: sequential writes via push_bytes (O(log N) memory).
    ///   If offset != next_expected_offset (and not inside the reorder window),
    ///   triggers a one-way switch to an overlay (`to_overlay`).
    /// - Overlay: pwrite semantics into the extents (memory follows the
    ///   written bytes; nothing is allocated by offset or file size).
    ///
    /// The write runs under the cell lock of the inode, but each stream
    /// step (push, zero gap, the switch to an overlay) and the rebase step
    /// of an overlay past its limit do their I/O with the cell unlocked
    /// (D-02): the stream is cloned, pushed with no cell lock, and swapped
    /// in only if it did not change. One step of a cell is in flight at a
    /// time (the step token): another stream writer waits for it with the
    /// cell unlocked. A dropped step is tried again with its I/O unlocked;
    /// after K dropped steps in a row (the policy, #655) the next step runs
    /// with the cell locked and cannot be dropped. With `write.step_fallback =
    /// off`: at most `STEP_TRIES` in a row, then EIO.
    /// Only a write handle may write (else EBADF).
    pub fn test_write(&self, fh: u64, offset: u64, data: &[u8]) -> Result<u32, i32> {
        self.write_logged(fh, offset, data, 0, None).0.map(|(n, _)| n)
    }

    /// `test_write` that also returns the effective offset (for an append:
    /// the end of file it wrote at).
    pub fn test_write_at(&self, fh: u64, offset: u64, data: &[u8]) -> Result<(u32, u64), i32> {
        self.write_logged(fh, offset, data, 0, None).0
    }

    /// `test_write` that logs (D-08): with `time`, the `Write` record (the
    /// inode of the cell, the effective offset) is appended in the cell-lock
    /// hold that applies the write, exactly once per applied write. Returns
    /// the bytes written and the effective offset, and the LSN of the record
    /// for `log_write_out` (also after an error that came after the apply).
    /// `flags` are the open flags of the request: with `O_APPEND` (or on a
    /// handle opened with it) the write goes to the end of file (D-12).
    /// This path always pays for the budget at once (`Admit { pay: true }`,
    /// the Phase 19 path: replay and in-process callers).
    pub(crate) fn write_logged(
        &self,
        fh: u64,
        offset: u64,
        data: &[u8],
        flags: i32,
        time: Option<(i64, u32)>,
    ) -> (Result<(u32, u64), i32>, Option<Lsn>) {
        self.write_logged_admitted(fh, offset, data, flags, time, Admit { pay: true })
    }

    /// `write_logged` with the answer of `throttle_write`: `pay_budget`
    /// runs only when `admit.pay`. The writer's own limit step and the hard
    /// cap gate run in both cases.
    pub(crate) fn write_logged_admitted(
        &self,
        fh: u64,
        offset: u64,
        data: &[u8],
        flags: i32,
        time: Option<(i64, u32)>,
        admit: Admit,
    ) -> (Result<(u32, u64), i32>, Option<Lsn>) {
        let mut lsn = None;
        let mut switch = None;
        let r = self.write_in_cell(fh, offset, data, flags, time, admit, &mut lsn, &mut switch);
        // The cell guard is gone: print the debug line of a switch now.
        if let Some(SwitchNote { ino, offset, expected, pending, fresh, overlap }) = switch {
            eprintln!("[{}][FUSE] write: fh={} ino={} switches to overlay (offset={} len={} expected={} pending={} fresh={} overlap={})",
                ts(), fh, ino, offset, data.len(), expected, pending, fresh, overlap);
        }
        (r, lsn)
    }

    /// The body of `write_logged`; `lsn` gets the LSN of the record, and
    /// `switch` the fields of the debug line of a switch to an overlay.
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    fn write_in_cell(
        &self,
        fh: u64,
        mut offset: u64,
        data: &[u8],
        flags: i32,
        time: Option<(i64, u32)>,
        admit: Admit,
        lsn: &mut Option<Lsn>,
        switch: &mut Option<SwitchNote>,
    ) -> Result<(u32, u64), i32> {
        WRITE_REBASE_BYTES.with(|c| c.set(0));
        WRITE_BASE_BYTES.with(|c| c.set(0));
        WRITE_MAX_COPY.with(|c| c.set(0));
        let Some(h) = self.handle(fh).filter(|h| h.write) else { return Err(libc::EBADF) };
        let ino = h.ino;
        // An append ignores the request offset (D-12, D-17). Replay does not
        // append: each record carries the offset the write used.
        let append = (h.append || flags & libc::O_APPEND != 0) && !self.replaying.load(Ordering::Relaxed);
        if !append && write_end(offset, data.len()).is_none() {
            return Err(libc::EFBIG);
        }
        let Some(cell) = self.cells.get(ino) else { return Err(libc::EBADF) };
        let mut g = self.lock_cell(&cell);
        if g.retired {
            return Err(libc::EBADF);
        }
        // Called in the hold that applies the write (with the cell locked).
        let log = |lsn: &mut Option<Lsn>, at: u64| {
            if let Some(time) = time {
                *lsn = if self.replaying.load(Ordering::Relaxed) {
                    None
                } else {
                    self.meta.log_append(crate::oplog::encode_write(time, cell.ino, at, data))
                };
            }
        };
        let mut end = offset.saturating_add(data.len() as u64);
        // Dropped steps in a row of this call (D-06); the policy of the file
        // system says how each is tried again.
        let mut tries = self.tries();
        // Dirty cost before this write (after a switch: of the new overlay).
        let mut cost_before;
        let result = loop {
            if g.retired {
                // The handle was released while a step ran unlocked.
                return Err(libc::EBADF);
            }
            // The `off` mode: the policy gives up at 16 drops in a
            // row (the old rule, EIO and `step_tries`). With any other policy
            // every step kind of this loop has a locked twin, so no count of
            // drops ends the call: after K drops the next step runs locked.
            let decision = tries.decide();
            if decision == StepDecision::GiveUp {
                tries.gave_up();
                // No other write changes the stream while a step is in flight
                // (they wait for the token), nor an overlay while a writer is
                // at the hard cap (CR-01), so only a forced drop (a test
                // hook), the retire of the cell, or an fsync that installs a
                // newer snapshot (at most once) can drop this many steps in a
                // row (a size change waits for the token too).
                drop(g);
                eprintln!("[{}][FUSE] write: fh={fh} ino={ino}: {STEP_TRIES} steps in a row were dropped", ts());
                return Err(libc::EIO);
            }
            let streaming = matches!(g.file.write_mode, WriteMode::Streaming { .. });
            if streaming && g.stepping.is_some() {
                // A stream writer waits for the step in flight with the cell
                // unlocked (readers never wait for it), then looks again.
                g.wait_step()?;
                continue;
            }
            if append {
                // The end of file now, under the cell lock. Each turn takes
                // it again: an unlocked step can move it, and then its
                // publish is dropped (the generation moved) and this turn
                // runs again. A fresh stream on an existing file takes the
                // committed size: the inode read (a node read if the inode
                // is not cached) runs as a step with the cell unlocked, and
                // counts only if the stream did not change meanwhile (the
                // size of an open inode changes only under its cell lock;
                // IN-02). No step is in flight: a stream writer waited above.
                let s = &g.file;
                offset = if s.byte_count > 0 || matches!(s.write_mode, WriteMode::Overlay(_)) {
                    s.byte_count
                } else {
                    let generation = s.generation;
                    let size = if decision == StepDecision::Locked {
                        // The fallback (#655, D-01): the read runs with the
                        // cell locked, takes no token, and cannot be dropped
                        // (no step is in flight: a stream writer waited above).
                        let _stop_ends = tries.fell_back();
                        self.committed_size(ino)
                    } else {
                        g.run_step(|| self.committed_size(ino))
                    };
                    // A read error is its errno (CR-01): never offset 0.
                    let size = size?;
                    if g.retired || g.file.generation != generation {
                        tries.dropped();
                        continue;
                    }
                    size
                };
                end = write_end(offset, data.len()).ok_or(libc::EFBIG)?;
            }
            cost_before = dirty_cost(&g.file);
            if let WriteMode::Overlay(ov) = &g.file.write_mode {
                // The hard cap (#98): apply only if the dirty cost stays
                // under it. Else count this writer at the cap, wait for the
                // step in flight or run an own unlocked step, with no cell
                // lock held, and look again. While a writer is at the cap,
                // every overlay writer (also one whose write adds no cost)
                // waits for the step in flight before it applies, and no
                // ordinary step starts, so the step at the cap publishes
                // (CR-01).
                let (cap, after) = (self.hard_cap(), ov.cost_after(offset, data.len()));
                if g.cap_writers > 0 && g.stepping.is_some() {
                    g.wait_step()?;
                    continue;
                }
                if cost_before > 0 && after > cap {
                    g.enter_cap();
                    self.cap_step(&mut g, after - cap, &mut tries)?;
                    continue;
                }
                g.leave_cap();
                let r = Self::overlay_write(&mut g.file, offset, data);
                if r.is_ok() {
                    log(lsn, offset);
                }
                break r;
            }
            let WriteMode::Streaming { next_expected_offset, pending, .. } = &g.file.write_mode else { continue };
            let next = *next_expected_offset;
            // Streaming from scratch is only right when the file starts
            // empty; otherwise unwritten parts must keep the old bytes. The
            // first write reads the committed size and manifest as a step
            // with the cell unlocked, then checks that the stream did not
            // change.
            let fresh = if next > 0 || !pending.is_empty() {
                true
            } else {
                let generation = g.file.generation;
                let has = if decision == StepDecision::Locked {
                    // The fallback (#655, D-01): the check runs with the cell
                    // locked, takes no token, and cannot be dropped.
                    let _stop_ends = tries.fell_back();
                    self.has_content(ino)
                } else {
                    g.run_step(|| self.has_content(ino))
                };
                // A read error is its errno (CR-01): never a fresh stream.
                let has = has?;
                if g.retired || g.file.generation != generation {
                    tries.dropped();
                    continue;
                }
                !has
            };
            let s = &mut g.file;
            let WriteMode::Streaming { pending, .. } = &mut s.write_mode else { continue };
            let overlaps_pending = pending.range(..end).next_back()
                .is_some_and(|(&o, v)| o + v.len() as u64 > offset);
            let pending_bytes: usize = pending.values().map(Vec::len).sum();

            if fresh && !overlaps_pending && offset > next + REORDER_WINDOW as u64 {
                // A jump past the reorder window is a sparse write, not
                // reordered writes: stream the pending writes and the gap as zeros
                // (O(1) memory), one step at a time, and go on.
                let piece = pending.first_key_value().filter(|(o, _)| **o < offset).map(|(&o, v)| (o, v.clone()));
                let (zeros_to, bytes, key) = match &piece {
                    Some((o, v)) => (*o, v.as_slice(), Some(*o)),
                    None => (offset, &[][..], None),
                };
                if decision == StepDecision::Locked {
                    // The fallback (#655, D-01): the step runs with the cell
                    // locked and cannot be dropped. A stream writer waited
                    // for the token at the top of this turn, and a locked
                    // turn does not unlock the cell before here (WR-04).
                    debug_assert!(g.stepping.is_none(), "a locked gap step runs with no step in flight");
                    let _stop_ends = tries.fell_back();
                    let r = self.stream_step_fallback(&mut g, zeros_to, bytes, key);
                    if let Err(e) = locked_step_done(r, &mut g.notes, "gap") {
                        eprintln!("[{}][FUSE] test_write: CAS I/O error while filling a gap", ts());
                        return Err(e);
                    }
                    tries.published();
                    continue;
                }
                match self.stream_step(&mut g, zeros_to, bytes, key) {
                    Ok(true) => tries.published(),
                    Ok(false) => tries.dropped(),
                    Err(e) => {
                        eprintln!("[{}][FUSE] test_write: CAS I/O error while filling a gap", ts());
                        return Err(e);
                    }
                }
                continue;
            }

            if fresh && offset == next && !overlaps_pending {
                // In order: push, then the pending writes that now line up.
                if decision == StepDecision::Locked {
                    // The policy asks for the fallback (#655, D-01): this
                    // step runs with the cell locked, takes no token and
                    // cannot be dropped. A stream writer waited for the
                    // token at the top of this turn, so none is in flight
                    // (a locked turn does not unlock the cell before here,
                    // WR-04).
                    debug_assert!(g.stepping.is_none(), "a locked in-order step runs with no step in flight");
                    let _stop_ends = tries.fell_back();
                    let r = self.stream_step_fallback(&mut g, next, data, None);
                    locked_step_done(r, &mut g.notes, "stream")?;
                } else if !self.stream_step(&mut g, next, data, None)? {
                    tries.dropped();
                    continue;
                }
                tries.published();
                // Still the hold of Phase C that published the write: log it
                // before `drain_lined_up` can unlock the cell.
                log(lsn, offset);
                g.file.modified = Some(now_pair());
                // This write is in; a pending write that fails here stays
                // pending (a read composes it, the release streams it later).
                if let Err(e) = self.drain_lined_up(&mut g) {
                    eprintln!("[{}][FUSE] test_write: CAS I/O error while draining pending writes: {e}", ts());
                }
                break Ok(data.len() as u32);
            }
            if fresh && offset > next && !overlaps_pending && pending_bytes + data.len() <= REORDER_WINDOW {
                // Ahead of the stream: wait in the reorder window.
                pending.insert(offset, data.to_vec());
                s.byte_count = s.byte_count.max(end);
                s.cas_committed = false;
                s.modified = Some(now_pair());
                s.generation = next_gen();
                log(lsn, offset);
                break Ok(data.len() as u32);
            }
            // Random write: switch to an overlay on the stored content (the
            // debug line is printed after the hold, by `write_logged`).
            *switch = Some(SwitchNote { ino, offset, expected: next, pending: pending_bytes, fresh, overlap: overlaps_pending });
            // Older pending writes go in first; the next turn applies this
            // (newest) write to the overlay.
            if decision == StepDecision::Locked {
                // The policy asks for the fallback (#655, D-01): the switch
                // runs with the cell locked and cannot be dropped. A stream
                // writer waited for the token at the top of this turn (a
                // locked turn does not unlock the cell before here, WR-04).
                debug_assert!(g.stepping.is_none(), "a locked switch runs with no step in flight");
                let _stop_ends = tries.fell_back();
                let r = self.to_overlay_fallback(&mut g);
                locked_step_done(r, &mut g.notes, "switch")?;
                tries.published();
            } else if self.to_overlay(&mut g)? {
                tries.published();
            } else {
                tries.dropped();
            }
        };
        if result.is_ok() {
            // For the idle and hot rules of the flusher: after the apply,
            // before the own steps below.
            cell.last_write.store(self.flush_ctl.now_ms(), Ordering::Relaxed);
        }

        // An overlay past the dirty limit (also right after a switch that
        // moved pending writes in) stores a part of itself as a new root now,
        // in this callback (never at fsync or at a commit). One step frees
        // the larger of the cost this write added and `REBASE_STEP`, down
        // to `limit - REBASE_STEP`: the work of one write does not grow with
        // the limit (#108), and the cost never grows while it is above the
        // limit (after a switch that left it above the hard cap, the gate
        // above already stepped it down to the cap, in steps of at most
        // `final_step`). Not the sum of both: bigwrite showed the 1 MiB
        // writes, whose steps freed 2 MiB, as the slowest ones. The added cost
        // counts at most the bytes of the write (and one extent overhead):
        // the spare capacity of a growing extent (up to 1/8 of its length)
        // is freed by the next steps, so a step does not grow with the limit.
        let limit = self.dirty_limit.load(Ordering::Relaxed);
        let added = dirty_cost(&g.file).saturating_sub(cost_before).min(data.len() + crate::overlay::EXTENT_OVERHEAD);
        // From here the write is applied and logged (WR-01): a failed step
        // below does not fail it (an `O_APPEND` write sent again would be
        // in the file twice). The work is left to the next write, the
        // release or a budget step; the reason is printed after the hold.
        let after_err = |g: &mut CellGuard<'_>, what: &str, e: i32| {
            g.notes.push(format!("[{}][FUSE] write: fh={fh} ino={ino}: {what} failed (errno {e}); the write is in, the next write or the release steps again", ts()));
        };
        // A write does not return with the cost above the hard cap: if the
        // apply passed it after all (the gate predicts the extent growth),
        // step or wait as at the gate until the cost is under it, unless a
        // step fails.
        let cap = self.hard_cap();
        while result.is_ok() && !g.retired && matches!(&g.file.write_mode, WriteMode::Overlay(_)) && dirty_cost(&g.file) > cap {
            // With the `off` policy only: after K dropped steps in a row
            // `cap_step` runs the step locked (#655, D-01), which cannot be
            // dropped, so no count of drops ends this loop with another policy.
            if tries.decide() == StepDecision::GiveUp {
                // This count does not fail the write: it returns Ok, and only
                // `after_err` reports the error.
                tries.gave_up();
                after_err(&mut g, &format!("the hard cap: {STEP_TRIES} steps in a row were dropped, so the step"), libc::EIO);
                break;
            }
            let excess = dirty_cost(&g.file) - cap;
            g.enter_cap();
            if let Err(e) = self.cap_step(&mut g, excess, &mut tries) {
                after_err(&mut g, "the hard-cap step", e);
                break;
            }
        }
        g.leave_cap();
        let cost = dirty_cost(&g.file);
        let over = matches!(&g.file.write_mode, WriteMode::Overlay(_)) && cost > limit;
        // The write is in the overlay already (a read sees all of it or
        // none): the step does its I/O with the cell unlocked (D-02).
        if result.is_ok() && over {
            let free = (cost - limit.saturating_sub(REBASE_STEP)).min(added.max(REBASE_STEP));
            if let Err(e) = self.rebase_cell(&mut g, free) {
                after_err(&mut g, "the rebase step", e);
            }
        }
        if g.retired {
            // The last release finalized the file (with this write) while
            // the step was unlocked.
            return result.map(|n| (n, offset));
        }
        // Then the budget of all open files (#105), with the same bound,
        // unless the throttle let the write in below the budget.
        let n = result?;
        if admit.pay
            && let Err(e) = self.pay_budget(&mut g, added)
        {
            after_err(&mut g, "the budget step", e);
        }
        Ok((n, offset))
    }

    /// The writer pays for its own file with steps (#105). `g` is the locked
    /// cell of the file being written (only this cell is locked, D-13), and
    /// `added` the dirty cost its write added. The check reads only the
    /// global total. If it is above the budget, this file stores steps until
    /// the cost `max(added, REBASE_STEP)` is freed, the total is
    /// `REBASE_STEP` below the budget, or the file is clean. A write can
    /// always free the bytes it added, so the total does not grow while it is
    /// above the budget, and a write pays for at most that much work. This
    /// runs when no flusher runs (replay, in-process callers) or after a
    /// throttle wait ended with no room (Phase 20). Work on other files is
    /// done only by the flusher thread, never by a request.
    fn pay_budget(&self, g: &mut CellGuard<'_>, added: usize) -> Result<(), i32> {
        let budget = self.dirty_budget.load(Ordering::Relaxed);
        let target = budget.saturating_sub(REBASE_STEP);
        let mut cap: Option<usize> = None;
        let mut freed = 0usize;
        loop {
            g.sync_dirty();
            let total = self.dirty_total.load(Ordering::Relaxed);
            if cap.is_none() && total <= budget {
                return Ok(());
            }
            let cap = *cap.get_or_insert((total - target.min(total)).min(added.max(REBASE_STEP)));
            if freed >= cap || total <= target {
                return Ok(());
            }
            if g.retired {
                return Ok(());
            }
            let before = dirty_cost(&g.file);
            self.free_dirty(g, cap - freed)?;
            let step = before.saturating_sub(dirty_cost(&g.file));
            if step == 0 {
                return Ok(());
            }
            freed += step;
        }
    }

    /// Admission of a write (Phase 20). Call it before the commit gate, a
    /// stripe or a cell: it holds no lock but the short lock of the flush
    /// control block. Below the budget the write goes on and does not pay.
    /// With no flusher running (replay, in-process callers) it pays at once
    /// (the Phase 19 path). Else the writer waits, in slices of
    /// `THROTTLE_SLICE`, until the total is below the budget (then it does
    /// not pay), the flusher stopped or ended (`stop_flusher`, a panic), a
    /// flusher pass that began in the wait could not free memory
    /// (`FlushFlags::pass_stuck`, for example a store error: more wait
    /// cannot help), or the wait limit passed: then it writes and pays with
    /// steps of its own file (`pay_budget`); a write never fails here. A
    /// waiting writer kicks the flusher again under the flags lock, so a
    /// pass begins after its wait began. A total at or
    /// above half the budget wakes the flusher at once, unless the last
    /// pass published no step at half the budget or more and the total is
    /// below the budget (`FlushCtl::empty_pass`, `FlushCtl::kick_for`). In a debug build it panics when the
    /// thread holds any ranked lock (the gate too).
    pub fn throttle_write(&self) -> Admit {
        debug_assert!(
            sync::rank::held().is_empty(),
            "throttle_write with a lock held: {:?}",
            sync::rank::held()
        );
        let ctl = &*self.flush_ctl;
        let (total, budget) = self.dirty_now();
        ctl.kick_for(total, budget);
        if total < budget {
            return Admit { pay: false };
        }
        if !ctl.running.load(Ordering::Acquire) {
            return Admit { pay: true };
        }
        Admit { pay: throttle_wait(ctl, || self.dirty_now()) }
    }

    /// Start the flusher thread of a mount (`flusher::spawn_flusher`). It
    /// holds only a `Weak` of the file system; `stop_flusher` joins it.
    pub fn start_flusher(self: &Arc<Self>) {
        let h = crate::flusher::spawn_flusher(Arc::downgrade(self));
        let old = self.flusher_thread.lock().replace(h);
        debug_assert!(old.is_none(), "one flusher thread per file system");
    }

    /// Ask the flusher loop to end, wake every throttled writer (each one
    /// then writes and pays with steps of its own file), then join the
    /// flusher thread of `start_flusher`, if any. Calling it again does
    /// nothing new. It does not join when it runs on the flusher thread
    /// (no caller does that today; a test hook in a flusher step could,
    /// and a join there would wait for its own thread). In a debug build it
    /// panics when the thread holds any ranked lock (the gate too): a join
    /// under the gate can wait for ever behind a queued commit.
    ///
    /// The join waits for at most one flusher step: the flusher checks the
    /// stop flag of the loop before each gate hold and each step, and its
    /// sleep wakes on the stop. One step is bounded by its own timed waits.
    /// The flusher thread runs in the stop rule (`storage_engine::StopEnds`,
    /// Phase 73.1): after a stop signal of the store, an engine wait for a
    /// free upload slot ends at its next turn (at most one wait slice), and
    /// the step ends as `FlushStep::Stopped` with the data still dirty for
    /// the final commit. With no stop, such a wait ends when no pack upload of
    /// the store ends for `Tuning::slot_stall` (the flusher has no
    /// hand-back). The step-token waits end after `stall_limit` with no
    /// progress of the store or of the step, or at once at a stop of the
    /// store.
    pub fn stop_flusher(&self) {
        debug_assert!(
            sync::rank::held().is_empty(),
            "stop_flusher with a lock held: {:?}",
            sync::rank::held()
        );
        self.flush_ctl.request_stop();
        // Take the handle, then join with no lock held.
        let Some(h) = self.flusher_thread.lock().take() else { return };
        if h.thread().id() == std::thread::current().id() {
            return;
        }
        if h.join().is_err() {
            eprintln!("[{}][FLUSH] the flusher thread ended with a panic", ts());
        }
    }

    /// Keep the request lock of this root in the store process
    /// (`crate::store_host::StoreHost::register`), for [`Self::stop_ctl`].
    pub(crate) fn set_ctl_gate(&self, gate: Arc<crate::store_host::RootGate>) {
        let first = self.ctl_gate.set(gate).is_ok();
        debug_assert!(first, "one request lock per file system");
    }

    /// The state of the requests of this root (the `ctl/` server). `None`
    /// when no request thread serves this file system (a read-only mount, a
    /// file system of a test or a tool). Else [`CtlState::Running`] until
    /// [`Self::stop_ctl`] starts, [`CtlState::Stopping`] while it waits for
    /// the request in flight on this root (and, for the last root of the
    /// store process, for the end of the request thread), and
    /// [`CtlState::Stopped`] after. When `stop_ctl` runs on the request
    /// thread itself it does not wait, so the state stays `Stopping`. A
    /// program that embeds SliceFS can read it to see that a request still
    /// runs during an unmount. The read takes no lock (atomic flags), so it
    /// can be called with any lock held, the commit gate too.
    pub fn ctl_state(&self) -> Option<CtlState> {
        Some(self.ctl_gate.get()?.state())
    }

    /// Close this root for requests, if a request thread serves it: no
    /// request of this root is claimed or run after the close, and the close
    /// waits for the one request in flight on this root. When no other root
    /// of the store process is open, the request thread ends too, and with it
    /// the server lock (`ctl/server.lock`), so after the return no client
    /// sees a server (one mount: as before Phase 60). Calling it again does
    /// nothing. It does not wait when it runs on the request thread. In a
    /// debug build it panics when the thread holds any ranked lock (the gate
    /// too), as [`Self::stop_flusher`].
    pub fn stop_ctl(&self) {
        debug_assert!(
            sync::rank::held().is_empty(),
            "stop_ctl with a lock held: {:?}",
            sync::rank::held()
        );
        if let Some(gate) = self.ctl_gate.get() {
            gate.close();
        }
    }

    /// The end of a mount (the FUSE `destroy` callback): stop and join the
    /// flusher, then the request thread (F2: no request runs after this
    /// point, so none runs after the final commit; the join waits for at
    /// most the one request in flight), with no lock held, then take the
    /// gate shared and run
    /// `test_destroy` (it writes open files with locked steps, so no
    /// flusher step may run then). The join comes before the gate: under
    /// the gate it could wait for a flusher that waits for the gate behind
    /// a queued commit, and that commit waits for this hold. First it
    /// marks the file system as shut down, so a commit that waits for the
    /// gate now does no commit after the destroy work (see
    /// `commit_timer::timed_commit`), also when it was queued for the gate
    /// before this hold (#332). Returns the result of
    /// `test_destroy` (true if the commit succeeded), and keeps it for
    /// [`Self::final_commit_ok`].
    ///
    /// The final unit (the finalize of the open files, the final commit and
    /// the close of the chunk store, see `final_try`) runs on the blocking
    /// busy retry (D-14, D-17 of Phase 71): a try that meets a busy store
    /// ends with its busy result, and the retry tries the unit again while
    /// the store makes progress. The retry does not end at the stop flag (the
    /// FUSE `destroy` sets it before this call) or at the shut down flag
    /// (this call sets it first). It ends when no upload of the store ends
    /// for `final_limit()`: after a stop that is the unmount limit when it is
    /// below the stall limit (D-01, D-05 of Phase 73.1), else the stall
    /// limit. A second stop signal still ends the process at once. Each try takes the gate shared for its own span,
    /// so no lock is held in a pause. A step that a try made (the final
    /// commit) is not made again. At a give-up the per-WAL branch of #846
    /// runs once with the busy result as its error (`final_gave_up`).
    pub fn shutdown(&self) -> bool {
        self.shut_down.store(true, Ordering::SeqCst);
        self.stop_flusher();
        self.stop_ctl();
        let ok = self.final_unit();
        self.final_commit_ok.store(ok, Ordering::SeqCst);
        ok
    }

    /// The final unit of `shutdown` on the busy retry (see `shutdown`).
    /// After a stop the unit runs in the `HandBack` scope of `stop_bound`
    /// (D-01 of Phase 73.1): an upload wait of a try (a put, a flush, a
    /// close; also in `final_gave_up`) hands back with a busy result when no
    /// slot is free for the bound, and the retry decides. It is never a
    /// `StopEnds` scope: a `Stopped` result is not busy, so the try would
    /// fail at once while uploads still end (Pitfall 1 of Phase 73.1).
    fn final_unit(&self) -> bool {
        if self.read_only {
            return true;
        }
        // D-01 of Phase 73.1: after a stop, each upload wait of the unit
        // (also the waits of `final_gave_up`) hands back at the bound, and the
        // retry decides. Never `StopEnds` here: `Stopped` is not busy, so the
        // try would fail at once while uploads still end.
        let _bound = self.stop_bound().map(|b| storage_engine::HandBack::enter(Some(b)));
        let mut done = FinalDone::default();
        let opts = crate::handlers::RetryOpts { heed_stop: false, heed_shutdown: false, busy_by_result: true, ..crate::handlers::RetryOpts::default() };
        let tried = crate::handlers::retry_busy_with(
            self,
            "final commit",
            opts,
            || {
                let _op = self.gate_shared();
                self.final_try(&mut done, FinalMode::Retried)
            },
            Result::is_err,
        );
        match tried {
            crate::handlers::Retried::Done(Ok(end)) => end == FinalEnd::Clean,
            // Busy is the type of the result: an `Err` is busy, so `Done`
            // has none. The arm keeps the match whole.
            crate::handlers::Retried::Done(Err(busy)) | crate::handlers::Retried::GaveUp { last: Err(busy), .. } => self.final_gave_up(&mut done, &busy),
            crate::handlers::Retried::GaveUp { last: Ok(end), .. } => end == FinalEnd::Clean,
        }
    }

    /// The end of a final unit whose retry gave up on a busy store: the
    /// per-WAL branch of #846 runs once with the busy result `busy` as the
    /// error of its step. No step runs again.
    fn final_gave_up(&self, done: &mut FinalDone, busy: &FinalBusy) -> bool {
        let _op = self.gate_shared();
        let end = self.final_try(done, FinalMode::GaveUp(busy));
        if matches!(end, Ok(FinalEnd::LogKept)) {
            // The one place of the busy kind: the unit gave up on a busy
            // store and left the write log (and the lease) for the next
            // mount. The text keeps the words of the #846 branch (the
            // default words of the stop report after a commit), with the
            // busy reason first.
            let mut record = self.final_failure.lock();
            let base = record.take().map_or_else(|| format!("{FINAL_COMMIT_FAILED}; {LEASE_STAYS}"), |f| f.text);
            let text = format!("{}; {base}", busy_reason(self.final_limit()));
            eprintln!("[{}][FUSE] destroy: {text}", ts());
            *record = Some(FinalFailure { text, busy: true });
        }
        matches!(end, Ok(FinalEnd::Clean))
    }

    /// True after `shutdown()` started.
    pub fn is_shut_down(&self) -> bool {
        self.shut_down.load(Ordering::SeqCst)
    }

    /// True when the final commit of `shutdown()` worked. False before a
    /// shutdown and after a shutdown whose commit failed (WR-01).
    pub fn final_commit_ok(&self) -> bool {
        self.final_commit_ok.load(Ordering::SeqCst)
    }

    /// Why the last `shutdown()` did not end clean: what the unmount kept
    /// and what it lost, true for the WAL strategy of the mount (#846).
    /// `None` after a clean shutdown, and before one.
    pub fn final_failure(&self) -> Option<String> {
        self.final_failure.lock().as_ref().map(|f| f.text.clone())
    }

    /// True when the record of [`Self::final_failure`] is busy: the final
    /// unit of the last `shutdown()` gave up on a busy store (no progress for
    /// `final_limit()`) and left the write log for the next mount. False
    /// after a clean shutdown, before one, and after any other failure.
    pub fn final_failure_is_busy(&self) -> bool {
        self.final_failure.lock().as_ref().is_some_and(|f| f.busy)
    }

    /// Keep `text` as the record of [`Self::final_failure`] (not busy).
    fn set_final_failure(&self, text: String) {
        *self.final_failure.lock() = Some(FinalFailure { text, busy: false });
    }

    /// The flush control block.
    pub(crate) fn flush_ctl(&self) -> &Arc<FlushCtl> {
        &self.flush_ctl
    }

    /// The shared dirty total and the budget, now.
    pub(crate) fn dirty_now(&self) -> (usize, usize) {
        (self.dirty_total.load(Ordering::Relaxed), self.dirty_budget.load(Ordering::Relaxed))
    }

    /// The dirty limit of one file, now.
    pub(crate) fn dirty_limit_now(&self) -> usize {
        self.dirty_limit.load(Ordering::Relaxed)
    }

    /// Every cell with dirty cost that the flusher can step (not a
    /// transient cell). Reads the cell map shard by shard and atomics only;
    /// no cell is locked.
    pub(crate) fn flush_targets(&self) -> Vec<FlushTarget> {
        self.cells
            .all()
            .into_iter()
            .filter(|c| !c.transient && c.dirty.load(Ordering::Relaxed) > 0)
            .map(|cell| FlushTarget { cell })
            .collect()
    }

    /// One flusher step of `t`: the commit gate shared, then the cell lock,
    /// then `free_dirty` of about `want` bytes (its I/O with the cell
    /// unlocked under the step token), then the cell and the gate are
    /// released, in that order. A cell that is retired, has a step in
    /// flight or a writer at the hard cap is skipped: the flusher never
    /// waits for a step token with the gate held. A dirty cell with no
    /// write handle (a failed last release) is stepped like any other; it
    /// is never retired or removed here.
    pub(crate) fn flush_step(&self, t: &FlushTarget, want: usize) -> FlushStep {
        let gate = self.gate_shared();
        let mut g = self.lock_cell(&t.cell);
        if g.retired || t.cell.transient || g.stepping.is_some() || g.cap_writers > 0 {
            drop(g);
            drop(gate);
            return FlushStep::Skipped;
        }
        let before = dirty_cost(&g.file);
        clear_store_busy();
        let r = self.free_dirty(&mut g, want);
        let after = if g.retired { 0 } else { dirty_cost(&g.file) };
        drop(g);
        drop(gate);
        match r {
            // A busy store (a slow seal or sync) is no failure: the file
            // keeps its dirty data and the step is tried again later.
            Err(_) if take_store_busy() => FlushStep::Busy,
            // A wait of the stop rule that ended at the stop (D-07 of Phase
            // 73.1). The engine gives no own error type for it here
            // (chunk-store maps `Stopped` to a plain I/O error), so the step
            // reads the stop flag and the scope of the thread. A real error
            // at the same time is seen again by the final commit.
            Err(_) if self.stop_flag().is_set() && storage_engine::StopEnds::current() => FlushStep::Stopped,
            Err(e) => FlushStep::Failed(e),
            Ok(()) if after < before => FlushStep::Freed(before - after),
            Ok(()) => FlushStep::Nothing,
        }
    }

    /// Free about `want` bytes of dirty cost of the locked cell `g`: a
    /// rebase step of its overlay (`rebase_cell`, D-02); a stream with
    /// pending writes becomes an overlay first (no content is read or cut
    /// there), as an unlocked step under the token. If a step is in flight,
    /// or the switch is dropped, it frees nothing (as a skipped step).
    fn free_dirty(&self, g: &mut CellGuard<'_>, want: usize) -> Result<(), i32> {
        if matches!(&g.file.write_mode, WriteMode::Streaming { pending, .. } if !pending.is_empty())
            && (g.stepping.is_some() || !self.to_overlay(g)? || g.retired)
        {
            return Ok(());
        }
        self.rebase_cell(g, want).map_err(|_| libc::EIO)
    }

    /// pwrite into the overlay of `s` (no I/O, no allocation by offset).
    fn overlay_write(s: &mut OpenFileState, offset: u64, data: &[u8]) -> Result<u32, i32> {
        let WriteMode::Overlay(ov) = &mut s.write_mode else {
            return Err(libc::EIO);
        };
        ov.write(offset, data);
        s.byte_count = ov.size;
        s.cas_committed = false;
        s.modified = Some(now_pair());
        Ok(data.len() as u32)
    }

    /// Release file handle `fh`, finalizing streaming state to CAS and updating the inode.
    /// Used by integration tests to bypass the FUSE request/reply layer.
    ///
    /// Consumes the State via `state.end()` (this is release — handle is closing).
    /// If the final digest matches `last_committed_root` (fsync already committed this
    /// exact state), skips the redundant manifest write.
    ///
    /// Empty files (byte_count==0) set empty manifest without CAS push.
    ///
    /// One try of both steps of a release (`release_logged`): the handle
    /// leaves the table first, so a write handle is counted out of its cell
    /// exactly once; only the last write handle of the inode finalizes. An
    /// unknown handle is ignored. A busy store gives EIO, and the dirty cell
    /// stays in the map.
    pub fn test_release(&self, ino: u64, fh: u64) -> Result<(), i32> {
        self.release_logged(ino, fh, None).0
    }

    /// Step 1 of a release (D-05): take the handle `fh` from the table, take
    /// one off the write handles of its cell (a write handle), and take one
    /// off the open count of its inode (`uncount`). It does no store work.
    /// It runs once for a handle: only one caller gets the handle from the
    /// table, so a second call for the same `fh` gives `None` and changes
    /// nothing. The open count goes down before the finalize of step 2: the
    /// last handle of an unlinked inode reclaims the inode here and drops
    /// its dirty cell (`reclaim_inode`), with no store work. Not for a
    /// `follow` mount (`release_logged` ends a handle there).
    pub(crate) fn release_detach(&self, fh: u64) -> Option<Detached> {
        let h = self.take_handle(fh)?;
        if h.write
            && let Some(cell) = self.cells.get(h.ino)
        {
            let mut g = self.lock_cell(&cell);
            if !g.retired {
                g.write_handles = g.write_handles.saturating_sub(1);
            }
        }
        self.uncount(h.ino);
        Some(Detached { ino: h.ino, write: h.write })
    }

    /// Step 2 of a release (D-05): finalize the cell of `ino` (see
    /// `finalize`). No cell or a retired cell gives `Ok`. A cell with a
    /// write handle gives `Ok` too: a new writer owns it, and its last
    /// release finalizes. It can run again: after an error the dirty cell
    /// stays in the map (WR-04), and the next call stores it. With `time`
    /// (the time of the release request), the call that retires the cell
    /// appends the `Release` record of the inode in that hold (D-08). A
    /// call that does not retire it appends nothing: also a call that finds
    /// the cell retired after a step that ran with the cell unlocked (a
    /// second finalize of the same cell, or an unlink that reclaimed the
    /// inode), so one retire gives one record.
    pub(crate) fn finalize_released(&self, ino: u64, time: Option<(i64, u32)>) -> (Result<(), i32>, Option<Lsn>) {
        let Some(cell) = self.cells.get(ino) else { return (Ok(()), None) };
        let mut g = self.lock_cell(&cell);
        if g.retired || g.write_handles > 0 {
            return (Ok(()), None);
        }
        let (r, retired) = self.finalize(&cell, &mut g);
        let rec = |time| crate::oplog::Record { time, op: crate::oplog::Op::Release { ino: cell.ino } };
        let lsn = if retired { time.and_then(|t| self.log_append(rec(t))) } else { None };
        (r, lsn)
    }

    /// Test seam: the write handles and the dirty state of the live cell of
    /// `ino` (`None`: the map has no live cell for `ino`).
    #[cfg(test)]
    pub(crate) fn test_cell_of(&self, ino: u64) -> Option<CellView> {
        let cell = self.cells.get(ino)?;
        let g = self.lock_cell(&cell);
        (!g.retired).then(|| CellView { write_handles: g.write_handles, dirty: !Self::is_clean(&g.file) })
    }

    /// Test seam: true when the directory handle `fh` has a resume cursor.
    #[cfg(test)]
    pub(crate) fn test_has_dir_cursor(&self, fh: u64) -> bool {
        self.dir_cursors.lock().contains_key(&fh)
    }

    /// Test seam: the open handles of `ino` that the table counts.
    #[cfg(test)]
    pub(crate) fn test_open_count(&self, ino: u64) -> usize {
        self.handles.lock().open_count.get(&ino).copied().unwrap_or(0) as usize
    }

    /// `test_release` that logs: one try of both steps of a release (D-05,
    /// D-04), `release_detach` and then, for a write handle,
    /// `finalize_released` with `time`. Returns the LSN of the `Release`
    /// record, if one was appended. An error leaves the handle detached and
    /// the dirty cell in the map (WR-04).
    pub(crate) fn release_logged(&self, ino: u64, fh: u64, time: Option<(i64, u32)>) -> (Result<(), i32>, Option<Lsn>) {
        if self.follow.is_some() {
            // The handle ends: the view that it kept loses one user. The last
            // drop of a view is a store write, so it runs with no lock held.
            // At the last handle of the inode on the view of this handle,
            // free the decoded-chunk slot of the inode in that view (the view
            // can stay: the current view, handles of other inodes).
            let (bound, last) = {
                let mut t = self.handles.lock();
                let bound = t.views.remove(&fh);
                let last = bound.as_ref().is_some_and(|(v, i)| !t.views.values().any(|(w, j)| j == i && Arc::ptr_eq(v, w)));
                (bound, last)
            };
            if let (Some((view, _)), true) = (&bound, last) {
                view.fs().drop_slot(ino);
            }
            drop(bound);
            return (Ok(()), None);
        }
        match self.release_detach(fh) {
            Some(Detached { ino, write: true }) => self.finalize_released(ino, time),
            Some(Detached { write: false, .. }) | None => (Ok(()), None),
        }
    }

    /// Flush the write buffer for `fh` to CAS, then reset the buffer to empty.
    ///
    /// Unlike `test_release`, the file handle remains open after this call.
    /// Used by `test_fsync` and the FUSE `fsync()` callback.
    pub fn test_fsync(&self, _ino: u64, fh: u64) -> Result<(), i32> {
        self.flush_handle(fh)?;
        // Flush WAL to disk — ensures all pending mutations are durable
        self.meta.flush_wal().map_err(|_| libc::EIO)?;
        Ok(())
    }

    /// Read `size` bytes from inode `ino` starting at `offset`.
    ///
    /// Supports read-during-write (STRM-03): checks for open write handles on
    /// the inode and materializes uncommitted content via clone+end+get_node.
    /// Cross-handle reads work — a read-only handle sees uncommitted writes from
    /// a separate write handle on the same inode.
    ///
    /// Falls back to committed manifest when no open write handle exists.
    ///
    /// The cell lock is held only for memory copies (D-02): the overlay
    /// view of the range, or for a stream the clone (only if the range
    /// starts in the streamed prefix), the sizes and the parts of pending
    /// writes inside the range. The read then composes the result with no
    /// lock: stream bytes, zeros up to the size, the pending parts on top.
    /// Pending writes overlap neither each other nor the streamed prefix
    /// (the insert rule), so this is the content a settle would give. A
    /// read runs no stream step and never waits for the step token.
    ///
    /// The reply of a committed file (no open write handle) is the pooled
    /// slices of `content::Reader::read_into` ([`Self::read_root_out`]), so
    /// at most `content::READ_INTO_MAX` bytes: more than the largest FUSE
    /// READ. A file with an open write handle (stream or overlay) composes
    /// its bytes in one owned buffer, as one segment of the `ReadOut`. This
    /// is the one place that chooses between the two; the FUSE callback
    /// sends any `ReadOut` with `data_iov`.
    fn read_reply(&self, ino: u64, offset: u64, size: u32) -> Result<ReadOut, i32> {
        if let Some(v) = self.served() {
            return v.fs().read_reply(ino, offset, size);
        }
        // Check for open write handles on this inode (cross-handle read support).
        enum WriterSnapshot {
            /// The stream clone (if the range starts below `streamed`), the
            /// streamed end, the size, and the pending parts in the range.
            Streaming { clone: Option<Stream>, streamed: u64, size: u64, parts: Vec<(u64, Vec<u8>)> },
            Overlay(crate::overlay::RangeView),
        }

        let writer_snapshot: Option<WriterSnapshot> = match self.cells.get(ino) {
            None => None,
            // A closed-file size change: not locked (its splice runs under
            // it). The read uses the committed manifest, which the change
            // replaces in one install: the old or the new content, never a
            // mix, and no wait for the splice.
            Some(cell) if cell.transient => None,
            Some(cell) => {
                let g = self.lock_cell(&cell);
                let s = &g.file;
                if g.retired || s.byte_count == 0 {
                    None
                } else {
                    match &s.write_mode {
                        // Overlay: copy only the extent parts inside the range.
                        WriteMode::Overlay(ov) => Some(WriterSnapshot::Overlay(ov.view(offset, size as u64))),
                        WriteMode::Streaming { state, next_expected_offset, pending } => {
                            let (streamed, size_now) = (*next_expected_offset, s.byte_count);
                            let end = offset.saturating_add(size as u64).min(size_now);
                            // Pending entries do not overlap, so their ends
                            // are in order too: walk back from `end`.
                            let mut parts: Vec<(u64, Vec<u8>)> = pending
                                .range(..end)
                                .rev()
                                .take_while(|(o, v)| *o + v.len() as u64 > offset)
                                .map(|(&o, v)| {
                                    let from = offset.max(o);
                                    let to = end.min(o + v.len() as u64);
                                    (from, v[(from - o) as usize..(to - o) as usize].to_vec())
                                })
                                .collect();
                            parts.reverse();
                            let clone = (offset < streamed).then(|| state.clone());
                            Some(WriterSnapshot::Streaming { clone, streamed, size: size_now, parts })
                        }
                    }
                }
            }
        };
        // cell lock released

        let root: ObjectKey = match writer_snapshot {
            Some(WriterSnapshot::Streaming { clone, streamed, size: logical, parts }) => {
                let end = offset.saturating_add(size as u64).min(logical);
                if offset >= end {
                    return Ok(ReadOut::from_vec(Vec::new()));
                }
                let mut out = match clone {
                    // Uncommitted content: finish a clone of the writer to get a root.
                    Some(st) => {
                        let root = st.finish(&self.content).map_err(|_| libc::EIO)?;
                        let n = (end.min(streamed) - offset) as usize;
                        self.read_root(ino, &root, offset, n).map_err(|_| libc::EIO)?
                    }
                    None => Vec::new(),
                };
                // Past the streamed bytes (gaps, a setattr extension): zeros.
                out.resize((end - offset) as usize, 0);
                for (o, bytes) in parts {
                    let at = (o - offset) as usize;
                    out[at..at + bytes.len()].copy_from_slice(&bytes);
                }
                return Ok(ReadOut::from_vec(out));
            }
            Some(WriterSnapshot::Overlay(view)) => {
                // Base bytes, zeros and the extent parts: memory O(request).
                let base = view.base;
                return view.read(|o, n| match &base {
                    Some(k) => self.read_root(ino, k, o, n),
                    None => Ok(Vec::new()),
                }).map(ReadOut::from_vec).map_err(|_| libc::EIO);
            }
            None if self.read_only => {
                // Resolve the inode in this view on every request. Only the
                // checked digest-to-root mapping is immutable across reads.
                let digest = self.meta.manifest_of(ino).map_err(|_| libc::EIO)?.ok_or(libc::EIO)?;
                let root = self.manifest_root(digest, || self.meta.manifest_entries(&digest).map_err(|_| libc::EIO))?;
                let Some(root) = root else { return Ok(ReadOut::from_vec(Vec::new())) };
                root
            }
            None => {
                // Fall back to committed manifest
                let manifest = self.meta.get_manifest(ino).map_err(|_| libc::EIO)?;
                if manifest.is_empty() { return Ok(ReadOut::from_vec(Vec::new())); }
                manifest[0]
            }
        };

        self.read_root_out(ino, &root, offset, size as usize).map_err(|_| libc::EIO)
    }

    /// [`Self::read_reply`] as one `Vec`, for tests that bypass the FUSE
    /// request/reply layer. A committed reply is at most
    /// `content::READ_INTO_MAX` bytes, so a larger request reads on in
    /// windows of that size, as one call did before the pooled reply.
    pub fn test_read(&self, ino: u64, offset: u64, size: u32) -> Result<Vec<u8>, i32> {
        let mut out = Vec::new();
        loop {
            let want = size - out.len() as u32;
            let part = self.read_reply(ino, offset + out.len() as u64, want)?;
            for s in part.io_slices() {
                out.extend_from_slice(&s);
            }
            if part.len() != content::READ_INTO_MAX || part.len() as u32 == want {
                return Ok(out);
            }
        }
    }

    /// [`SliceFsFilesystem::test_read`] through the handle `fh`: on a following
    /// mount the read goes to the view that the handle was opened on, so the
    /// handle never sees a file change under it. A handle that is not known
    /// (and a mount that does not follow) reads as `test_read` does.
    pub fn read_handle(&self, ino: u64, fh: u64, offset: u64, size: u32) -> Result<Vec<u8>, i32> {
        match self.served_by(fh, false) {
            Some(v) => v.fs().test_read(ino, offset, size),
            None => self.test_read(ino, offset, size),
        }
    }

    /// [`Self::read_handle`] as the FUSE READ callback needs it: the bytes
    /// stay in the buffers of the read (see [`Self::read_reply`] for which
    /// reply is pooled slices and which is one owned buffer). They go back
    /// to their pool when the `ReadOut` drops, after the reply is sent.
    pub fn read_handle_reply(&self, ino: u64, fh: u64, offset: u64, size: u32) -> Result<ReadOut, i32> {
        match self.served_by(fh, false) {
            Some(v) => v.fs().read_reply(ino, offset, size),
            None => self.read_reply(ino, offset, size),
        }
    }

    /// The open of a following mount: the handle keeps the current view, and
    /// the inode check and every later read use that view only. A change of
    /// the file (a write or `O_TRUNC`) is EROFS.
    fn open_on_view(&self, ino: u64, change: bool) -> Result<(u64, bool), i32> {
        if change {
            return Err(libc::EROFS);
        }
        let view = self.served().expect("a following mount has a view");
        // Only a gone inode is ENOENT: a busy store or a read error is not
        // (owner answer Q1 of Phase 71).
        if let Err(e) = view.fs().meta().get_inode(ino) {
            return Err(meta_error_to_errno(&e));
        }
        let fh = self.next_fh.fetch_add(1, Ordering::Relaxed) + 1;
        self.handles.lock().views.insert(fh, (view, ino));
        Ok((fh, false))
    }

    /// Flush the streaming state for `fh` to CAS without closing the handle.
    ///
    /// Uses clone+end pattern: clones the in-progress State, calls end() on the
    /// clone to produce a ObjectKey snapshot, sets manifest, keeps original State
    /// alive for further writes. After fsync, subsequent writes continue appending
    /// to the same State accumulator.
    ///
    /// Tracks `last_committed_root`: a later flush of the same root skips
    /// the install.
    ///
    /// For a read-only or unknown handle it returns Ok and does nothing.
    /// The content of `ino` is now `size` bytes, last changed at `modified`
    /// (now if unknown): set size, mtime and ctime. ctime does not go back
    /// past a later change (a chmod after the last write).
    fn stamp_content(&self, ino: u64, size: u64, modified: Option<(i64, u32)>) -> Result<(), i32> {
        let (sec, nsec) = modified.unwrap_or_else(now_pair);
        self.meta.modify_inode(ino, |inode| {
            inode.size = size;
            inode.mtime_sec = sec;
            inode.mtime_nsec = nsec;
            if (sec, nsec) > (inode.ctime_sec, inode.ctime_nsec) {
                inode.ctime_sec = sec;
                inode.ctime_nsec = nsec;
            }
        }).map_err(|_| libc::EIO)
    }

    /// Commit with a clean cut of the write log (#20): first write the
    /// streamed prefix of each open write handle into its manifest (an
    /// overlay's base is there already), so that the root holds every request
    /// logged before the commit, apart from the bytes logged again after it.
    /// No content is hashed in full here. The caller holds the commit gate
    /// exclusively (no request is in flight).
    pub fn commit_cut(&self) -> Result<ObjectKey, MetaError> {
        // As the commit timer does: sync the objects so far first. The chunk
        // store keeps the bytes written since its last sync in RAM, and the
        // relog of the cut would add its pieces on top of them. An error
        // here is seen again by the sync of the commit, which then fails.
        let _ = self.content.sync();
        let cut = self.commit_cut_begin()?;
        self.commit_cut_finish(cut)
    }

    /// Second half of [`Self::commit_cut`] (#108): write the metadata, sync,
    /// commit the head to the branch. Needs no gate: requests after the cut go to the next
    /// generation of the log and of the store.
    pub fn commit_cut_finish(&self, cut: CommitCut<'_>) -> Result<ObjectKey, MetaError> {
        self.commit_cut_finish_outcome(cut).map(|o| o.root)
    }

    /// [`Self::commit_cut_finish`] that returns what the commit did: its
    /// root, its head commit and whether it wrote a commit object.
    /// Each commit of a mount goes through here, so its log line names the
    /// commit and its parent ([`commit_cut_line`]).
    pub fn commit_cut_finish_outcome(&self, cut: CommitCut<'_>) -> Result<metadata::store::CommitOutcome, MetaError> {
        let clock = self.clock();
        let t = clock.now();
        let outcome = self.meta.finish_commit_outcome(cut.prepared)?;
        eprintln!("[t={}]{}", crate::util::epoch(), commit_cut_line(clock.now().saturating_sub(t).as_millis(), &outcome));
        Ok(outcome)
    }

    /// First half of [`Self::commit_cut`] (#108), under the exclusive commit
    /// gate: the generation switch. Puts the streamed prefixes into the
    /// manifests, takes the metadata state (`begin_commit`, which cuts the
    /// write log), and logs again what is only in RAM, into the new
    /// generation of the log. No node of the root is written and nothing is
    /// synced here; [`Self::commit_cut_finish`] does that with the gate released.
    pub fn commit_cut_begin(&self) -> Result<CommitCut<'_>, MetaError> {
        self.commit_cut_begin_with(None)
    }

    /// [`Self::commit_cut_begin`] with the message of the commit object
    /// (`root commit -m`; `None` or an empty text: no message).
    pub fn commit_cut_begin_with(&self, message: Option<String>) -> Result<CommitCut<'_>, MetaError> {
        use crate::oplog::{Op, Record};
        // The exclusive gate is held: lock the cells one at a time.
        let cells = self.cells.all();
        // Streamed prefixes go into the manifests (cheap: an ended clone).
        for cell in &cells {
            // The busy mark tells a busy flush from a real error (the errno
            // does not). It is cleared before each flush, so a stale mark of
            // an earlier call does not make a real error busy (research P6).
            clear_store_busy();
            let r = {
                let mut g = self.lock_cell(cell);
                // Locked: the exclusive gate is held, so no request runs.
                if g.retired { Ok(()) } else { self.flush_cell(&mut g, FlushIo::Locked).map(|_| ()) }
            };
            if let Err(e) = r {
                // Owner answer Q1 of Phase 71: a busy store is `Busy`. The
                // mark stays set for the caller: a retry loop (`retry_busy`)
                // tells busy by the mark.
                if chunk_store::take_store_busy() {
                    chunk_store::mark_store_busy();
                    return Err(MetaError::busy_unknown());
                }
                return Err(MetaError::Corrupted(format!("cut: flush of open file {} failed: errno {e}", cell.ino)));
            }
        }
        // Bytes that are only in RAM (pending out-of-order writes, overlay
        // extents) are not hashed under the gate: they are logged again after
        // the cut, so replay puts them on top of the root.
        // The records carry the time of the last write, not the commit time:
        // replay stamps it as the mtime. A last record puts back a later
        // ctime (the truncate in replay sets ctime to the write time).
        // Before the commit only descriptors are taken (no overlay bytes are
        // copied); the exclusive gate keeps the states as they are until the
        // records are logged.
        enum Relog {
            Pending(Vec<Record>),
            Overlay { cell: Arc<FileCell>, base_len: u64, visible: u64, size: u64, extents: Vec<std::ops::Range<u64>> },
        }
        struct Item { ino: u64, time: (i64, u32), ctime: Option<(i64, u32)>, what: Relog }
        let mut items: Vec<Item> = Vec::new();
        for cell in &cells {
            {
                let g = self.lock_cell(cell);
                if g.retired {
                    continue;
                }
                let s = &g.file;
                let ino = s.ino;
                let time = s.modified.unwrap_or_else(now_pair);
                let what = match &s.write_mode {
                    WriteMode::Streaming { pending, .. } if !pending.is_empty() => Relog::Pending(
                        pending.iter().map(|(&off, data)| Record { time, op: Op::Write { ino, offset: off, data: data.clone() } }).collect(),
                    ),
                    WriteMode::Overlay(ov) if !ov.is_clean() => Relog::Overlay {
                        cell: Arc::clone(cell), base_len: ov.base_len, visible: ov.visible, size: ov.size, extents: ov.extent_ranges(),
                    },
                    _ => continue,
                };
                let ctime = self.meta.get_inode(ino).ok()
                    .map(|inode| (inode.ctime_sec, inode.ctime_nsec))
                    .filter(|&c| c > time);
                items.push(Item { ino, time, ctime, what });
            }
        }
        let clock = self.clock();
        let t_commit = clock.now();
        let prepared = self.meta.begin_commit_with(message)?;
        let commit_ms = clock.now().saturating_sub(t_commit).as_millis();
        let t_relog = clock.now();
        // These records go into the new generation of the log, after the cut
        // and before any later request. When the head is committed, the journal
        // drops the records before the cut, so these are then the only copy of
        // bytes an fsync may already have made durable: `commit_head` syncs them
        // before it commits the head. A crash before that replays them on top
        // of the old head and the old log, where they change nothing. The bytes
        // are at most the dirty budget.
        let relog_bytes = (|| -> Result<u64, MetaError> {
            let mut relog_bytes = 0u64;
            for Item { ino, time, ctime, what } in items {
                match what {
                    Relog::Pending(recs) => {
                        for rec in recs {
                            if let Op::Write { data, .. } = &rec.op {
                                relog_bytes += data.len() as u64;
                            }
                            self.log_record(rec);
                        }
                    }
                    Relog::Overlay { cell, base_len, visible, size, extents } => {
                        // The base is the manifest root. Shrink first (the zeros
                        // past `visible` come back), then the size, then the
                        // extents in pieces of at most RELOG_PIECE, one at a time.
                        let size_rec = |n: u64| Record { time, op: Op::Setattr {
                            ino, mode: None, uid: None, gid: None, size: Some(n), atime: None, mtime: None,
                        } };
                        if visible < base_len {
                            self.log_record(size_rec(visible));
                        }
                        if size != visible {
                            self.log_record(size_rec(size));
                        }
                        for r in extents {
                            let mut off = r.start;
                            while off < r.end {
                                let n = (r.end - off).min(RELOG_PIECE);
                                let data = {
                                    let g = self.lock_cell(&cell);
                                    match &g.file.write_mode {
                                        WriteMode::Overlay(ov) if !g.retired => ov.copy_out(off, n as usize),
                                        _ => Vec::new(),
                                    }
                                };
                                if data.len() as u64 != n {
                                    // `prepared` drops: the commit is not made.
                                    return Err(MetaError::Corrupted(format!("cut: extent of open file {ino} changed during the cut")));
                                }
                                relog_bytes += n;
                                self.log_record(Record { time, op: Op::Write { ino, offset: off, data } });
                                off += n;
                            }
                        }
                    }
                }
                if let Some(ctime) = ctime {
                    self.log_record(Record { time: ctime, op: Op::Setattr {
                        ino, mode: None, uid: None, gid: None, size: None, atime: None, mtime: Some(time),
                    } });
                }
            }
            Ok(relog_bytes)
        })()?;
        self.last_relog_bytes.store(relog_bytes, Ordering::Relaxed);
        let relog_ms = clock.now().saturating_sub(t_relog).as_millis();
        eprintln!("[t={}][commit-cut] begin_ms={commit_ms} relog_bytes={relog_bytes} relog_ms={relog_ms}",
            crate::util::epoch());
        Ok(CommitCut { prepared })
    }

    /// Write the streamed content of handle `fh` into the manifest of `ino`.
    /// An overlay needs nothing: its base is in the manifest, and its extents
    /// are durable through the write log (#20). A rebase at each fsync would
    /// cost a write of the changed chunks and nodes per fsync (#3).
    /// Any write handle of the inode flushes the shared cell; a read-only
    /// or unknown handle does nothing. The end of the snapshot runs with
    /// the cell unlocked (see `flush_cell`).
    fn flush_handle(&self, fh: u64) -> Result<(), i32> {
        self.flush_logged(fh, None).0
    }

    /// `flush_handle` that logs: with `time`, a flush that installed (its
    /// Phase C ran) appends its `Flush` record in that hold (D-08); a flush
    /// with nothing to do appends none.
    pub(crate) fn flush_logged(&self, fh: u64, time: Option<(i64, u32)>) -> (Result<(), i32>, Option<Lsn>) {
        let Some(ino) = self.ino_of_fh(fh) else { return (Ok(()), None) };
        let Some(cell) = self.cells.get(ino) else { return (Ok(()), None) };
        let mut g = self.lock_cell(&cell);
        if g.retired {
            return (Ok(()), None);
        }
        match self.flush_cell(&mut g, FlushIo::Unlocked) {
            Ok(true) => {
                let rec = |time| crate::oplog::Record { time, op: crate::oplog::Op::Flush { ino: cell.ino } };
                (Ok(()), time.and_then(|t| self.log_append(rec(t))))
            }
            r => (r.map(|_| ()), None),
        }
    }

    /// Write the streamed content of the locked cell `g` into its manifest
    /// (fsync, flush, the commit cut, the last release; D-02, RESEARCH
    /// Pitfall 5). Phase A clones the stream and reads its generation.
    /// Phase B (by `mode`; with the cell unlocked the push hook runs there)
    /// ends the clone, zero-padded to `min_size`, and stores the manifest
    /// node. Phase C installs it only if no newer snapshot, and no
    /// other install (a switch to an overlay, a truncate to 0), came first
    /// (`last_published_gen`); the install is skipped when the new root is
    /// `last_committed_root` as it is then. The state is clean
    /// (`cas_committed`) only if the stream did not change after the
    /// snapshot.
    ///
    /// Pending (out-of-order) bytes stay pending: settling them here would
    /// stream zeros for the gaps, and the late writes that fill the gaps
    /// would then force the handle into an overlay. The write log keeps
    /// pending bytes durable (#20), so the manifest takes the streamed prefix.
    ///
    /// `Ok(true)`: Phase C ran (the flush did work, with the cell locked).
    fn flush_cell(&self, g: &mut CellGuard<'_>, mode: FlushIo) -> Result<bool, i32> {
        let s = &g.file;
        if s.byte_count == 0 {
            // Empty file -- nothing to flush
            return Ok(false);
        }
        if s.cas_committed && s.last_committed_root.is_some() {
            // No write since the last fsync: the manifest is current.
            // (The NFS backend sent a COMMIT per group of writes; skip the re-hash.)
            return Ok(false);
        }
        let WriteMode::Streaming { state, next_expected_offset, .. } = &s.write_mode else {
            return Ok(false);
        };
        let (ino, snap, streamed) = (s.ino, state.clone(), *next_expected_offset);
        let (min_size, byte_count, modified, generation) = (s.min_size, s.byte_count, s.modified, s.generation);
        let io = || -> Result<(ObjectKey, ObjectKey), i32> {
            let k = self.end_padded(snap, streamed, min_size)?;
            Ok((k, self.meta.prepare_manifest(&[k]).map_err(manifest_err)?))
        };
        let (new, digest) = match mode {
            FlushIo::Locked => io(),
            FlushIo::Unlocked => g.unlocked(|| {
                let r = io();
                self.run_push_hook();
                r
            }),
            FlushIo::Step => g.run_step(|| {
                let r = io();
                self.run_push_hook();
                r
            }),
        }?;
        // Phase C: a newer snapshot, or another install, came first.
        if g.retired || g.last_published_gen >= generation || !matches!(g.file.write_mode, WriteMode::Streaming { .. }) {
            return Ok(false);
        }
        g.last_published_gen = generation;
        let s = &mut g.file;
        let old = s.last_committed_root;
        if old != Some(new) {
            self.meta.set_manifest_digest(ino, digest).map_err(|_| libc::EIO)?;
            s.last_committed_root = Some(new);
        }
        s.cas_committed = s.generation == generation;
        // With no write since the snapshot, `modified` can still have moved:
        // a setattr of the mtime in the I/O phase sets it and wins (as at a
        // close). Stamp the current one then, not the snapshot's.
        let modified = if s.cas_committed { s.modified } else { modified };
        self.stamp_content(ino, byte_count, modified).map(|_| true)
    }

    /// Truncate/extend a file to `new_size` bytes. If `fh` is Some and open,
    /// operates on the in-flight write state; otherwise streams the committed
    /// content into a new tree in 1 MiB pieces.
    ///
    /// Dual dispatch on WriteMode:
    /// - Streaming: an extension only records the size; 0 starts a fresh
    ///   stream; any other size switches to an overlay (no content read).
    /// - Overlay: only the size and the extents change (no I/O, no allocation
    ///   by size); a resize to 0 goes back to a fresh stream.
    ///
    /// A size change goes to the open write state of the inode whatever
    /// handle it names (an NFS SETATTR from cp, with the removed NFS
    /// backend, carried no handle).
    pub fn test_setattr_size(&self, ino: u64, _fh: Option<u64>, new_size: u64) -> Result<(), i32> {
        self.setattr_size_logged(ino, new_size, &mut |_| {})
    }

    /// `test_setattr_size` that logs a size-only `Setattr` in the cell hold
    /// of the change (the open cell or the transient cell).
    ///
    /// A closed file (case B) is first claimed under `stripe(ino)`: the
    /// inode exists (else ENOENT), its transient cell is locked and in the
    /// cell map, and the inode is pinned like an open handle (`pin_inode`).
    /// The splice and the install then run under the cell with the stripe
    /// released; the pin makes an unlink meanwhile keep an orphan, which
    /// `uncount` reclaims after the change (race (a), window 1). The install
    /// stays in the cell hold, so an open or a second size change cannot
    /// enter between the splice and the install (research variant of D-27).
    fn setattr_size_logged(&self, ino: u64, new_size: u64, log: LogOp<'_>) -> Result<(), i32> {
        if new_size > MAX_FILE_SIZE {
            return Err(libc::EFBIG);
        }
        let size_op = || crate::oplog::Op::Setattr {
            ino, mode: None, uid: None, gid: None, size: Some(new_size), atime: None, mtime: None,
        };
        loop {
            // Each pass takes `stripe(ino)` first. A create (or mknod) that
            // has linked `ino` holds it until its record is appended
            // (`new_entry`): so this change's record comes after it (WR-03,
            // D-08). The caller holds no stripe (stripes rank before cells).
            // A held stripe is a wait: the pause point shows it to a test.
            let ns = match self.ns.try_lock(&[ino]) {
                Some(ns) => ns,
                None => {
                    self.pause(Pause::SizeStripeWait);
                    self.ns.lock(&[ino])
                }
            };
            // Case A: the inode has an open write state (also one that its
            // last release is still storing). The stripe is released before
            // the cell lock: the change can wait for steps.
            if let Some(cell) = self.cells.get(ino) {
                drop(ns);
                let mut g = self.lock_cell(&cell);
                if g.retired {
                    continue;
                }
                match self.setattr_size_open(&mut g, new_size) {
                    Ok(true) => {
                        log(size_op());
                        return Ok(());
                    }
                    // The last release retired the cell while this change
                    // waited for its step: the file is closed now (case B).
                    Ok(false) => continue,
                    Err(e) => return Err(e),
                }
            }
            // Case B: no open write state. The claim, under the stripe: the
            // inode exists; a transient cell, locked before it goes into the
            // map (stripe 3 before cell 4), orders this change against an
            // open or another size change of the inode, and a setattr of
            // other fields either ran before the claim or finds the cell and
            // waits for it (window 2: its inode write and its record both
            // come after this change's); the pin keeps an unlinked inode as
            // an orphan (window 1). The cell lock is held across the splice
            // with the stripe released. This is the one I/O under a cell
            // lock on a request path, accepted (RESEARCH Pattern 1): the
            // file is closed, so no writer and no reader waits for it (a
            // read does not lock a transient cell; it reads the committed
            // manifest, which this change replaces in one install). Only an
            // open, a second size change or a fields setattr of the inode
            // waits (19-07 order).
            // Only a gone inode is ENOENT: a busy store or a read error is
            // not (owner answer Q1 of Phase 71).
            if let Err(e) = self.meta.get_inode(ino) {
                return Err(meta_error_to_errno(&e));
            }
            let cell = Arc::new(FileCell::transient(ino, &self.cells.clock));
            let mut g = self.lock_cell(&cell);
            if !self.cells.insert_new(&cell) {
                drop(g);
                drop(ns);
                continue;
            }
            self.pin_inode(ino);
            drop(ns);
            self.pause(Pause::SizeClaimed);
            // No return between the pin and `uncount`.
            let r = self.setattr_size_closed(ino, new_size);
            if r.is_ok() {
                log(size_op());
            }
            g.retired = true;
            self.cells.remove(&cell);
            // The cell first: `uncount` takes the stripe (rank 3).
            drop(g);
            self.uncount(ino);
            return r;
        }
    }

    /// Case B of `test_setattr_size` (the caller holds the transient cell):
    /// splice the committed content to the new size, truncated or
    /// zero-extended. NotFound from get_manifest means the inode exists but
    /// has no content yet (brand-new file created by create() before any
    /// write/release). Treat as empty content. The rebase hook runs after
    /// the splice, before the install (for tests).
    fn setattr_size_closed(&self, ino: u64, new_size: u64) -> Result<(), i32> {
        let old_manifest = match self.meta.get_manifest(ino) {
            Ok(m) => m,
            Err(MetaError::NotFound(_)) => vec![],
            Err(_) => return Err(libc::EIO),
        };

        // Splice the old content to the new size: only the chunks near the
        // old end (a cut, or the last chunk of an extend) are cut again; the
        // other chunks and whole nodes keep their IDs, and an extend pushes
        // zero chunks without a hash. Same key as a full write.
        if new_size == 0 {
            self.meta.set_manifest(ino, &[]).map_err(manifest_err)?;
        } else {
            let cs = &*self.content;
            let store_err = |e: std::io::Error| {
                eprintln!("[{}][FUSE] setattr size: content store error: {e}", ts());
                libc::EIO
            };
            let old_root = old_manifest.first().copied();
            let old_len = match &old_root {
                Some(k) => content::Reader::open(cs, k).map_err(store_err)?.len(),
                None => 0,
            };
            let mut ov = Overlay::new(old_root, old_len, old_len);
            ov.truncate(new_size);
            let mut src = OverlaySource::new(cs, &ov).map_err(store_err)?;
            let (new_digest, stats) = content::splice(cs, old_root.as_ref(), ov.visible, &[], new_size, &mut src)
                .map_err(store_err)?;
            LAST_REBASE_BYTES.with(|c| c.set(stats.rechunked));
            let hook = self.rebase_hook.lock().clone();
            if let Some(hook) = hook {
                hook();
            }
            self.meta.set_manifest(ino, &[new_digest]).map_err(manifest_err)?;
        }

        // Update inode
        self.stamp_size(ino, new_size)
    }

    /// The size change of `test_setattr_size` on the locked cell `g`. A
    /// size change is writer-side: each pass first waits for the step token
    /// with the cell released (`wait_step`: EIO only for a step with no
    /// progress), also for the memory-only changes, so it never drops a
    /// step in flight (of a
    /// write or of the last release, see `finalize_steps`). Its own I/O
    /// runs as unlocked steps under the token: the content check of a
    /// stream extension, the manifest read and the empty manifest of a
    /// truncate to 0, and for a cut of a stream the settle of the pending
    /// writes and the switch to an overlay. A dropped step is tried again;
    /// after K dropped steps in a row (the policy of the file system, #655)
    /// the next step runs with the cell locked (each of the four steps has a
    /// locked twin) and cannot be dropped. With `write.step_fallback = off`:
    /// at most `STEP_TRIES` in a row, then EIO (counted in `step_tries`). The
    /// hold changes only memory, the manifest digest and the inode.
    ///
    /// `Ok(false)`: the cell was retired while this change waited (the
    /// caller looks the inode up again); nothing was changed.
    fn setattr_size_open(&self, g: &mut CellGuard<'_>, new_size: u64) -> Result<bool, i32> {
        let ino = g.file.ino;
        let mut tries = self.tries();
        loop {
            let decision = tries.decide();
            if decision == StepDecision::GiveUp {
                tries.gave_up();
                g.notes.push(format!("[{}][FUSE] setattr size: ino={ino}: {STEP_TRIES} steps in a row were dropped", ts()));
                return Err(libc::EIO);
            }
            // The precondition of a locked step too: no token in flight.
            g.wait_step()?;
            if g.retired {
                return Ok(false);
            }
            let locked = decision == StepDecision::Locked;
            let streaming = matches!(g.file.write_mode, WriteMode::Streaming { .. });
            if streaming && new_size > 0 && new_size >= g.file.byte_count {
                // Extending a stream: record the size, no materializing. A
                // fresh stream on a file with stored bytes cannot (it would
                // lose them): the check is a step with the cell unlocked.
                let extend = if g.file.byte_count > 0 {
                    true
                } else {
                    let generation = g.file.generation;
                    let has = if locked {
                        // The fallback (#655, D-01): the check runs with the
                        // cell locked, takes no token, and cannot be dropped.
                        let _stop_ends = tries.fell_back();
                        self.has_content(ino)
                    } else {
                        g.run_step(|| self.has_content(ino))
                    };
                    // A read error is its errno (CR-01): never an extension
                    // of a stream with no base.
                    let has = has?;
                    if g.retired {
                        return Ok(false);
                    }
                    if g.file.generation != generation {
                        tries.dropped();
                        continue;
                    }
                    !has
                };
                if extend {
                    let s = &mut g.file;
                    s.min_size = new_size;
                    s.byte_count = new_size;
                    s.cas_committed = false;
                    s.modified = Some(now_pair());
                    s.generation = next_gen();
                    return self.stamp_size(ino, new_size).map(|_| true);
                }
            }
            if new_size == 0 {
                // Back to an empty stream (a new state: a new generation).
                // The empty manifest node comes from a step with the cell
                // unlocked; it is still right to install if the state did
                // not change (the manifest of an open inode changes only
                // under its cell lock, with a new generation or a new
                // `last_committed_root`).
                let (generation, committed) = (g.file.generation, g.file.last_committed_root);
                let digest = if locked {
                    // The fallback (#655, D-01): the node is made with the
                    // cell locked; no token, no drop.
                    let _stop_ends = tries.fell_back();
                    let digest = self.meta.prepare_manifest(&[]).map_err(manifest_err)?;
                    // A test seam, as in `overlay_base` (#655): with the cell
                    // held, a hook must not lock this file.
                    self.run_push_hook();
                    digest
                } else {
                    g.run_step(|| -> Result<_, i32> {
                        let digest = self.meta.prepare_manifest(&[]).map_err(manifest_err)?;
                        // A test seam (#655): a test runs a real `fsync` of
                        // this file here, in the I/O phase of the step. With
                        // no hook set it costs one short lock.
                        self.run_push_hook();
                        Ok(digest)
                    })?
                };
                if g.retired {
                    return Ok(false);
                }
                if g.file.generation != generation || g.file.last_committed_root != committed {
                    tries.dropped();
                    continue;
                }
                g.file = OpenFileState { modified: Some(now_pair()), ..OpenFileState::new(ino) };
                // No flush snapshot of the old content installs after this.
                g.last_published_gen = g.file.generation;
                self.meta.set_manifest_digest(ino, digest).map_err(|_| libc::EIO)?;
                return self.stamp_size(ino, 0).map(|_| true);
            }
            if streaming {
                // A stream that is not purely extended: stream its pending
                // writes (one step each), then switch to an overlay on the
                // content so far; the next pass cuts or extends there. No
                // file content is read.
                let first = match &g.file.write_mode {
                    WriteMode::Streaming { pending, .. } => pending.first_key_value().map(|(&o, v)| (o, v.clone())),
                    WriteMode::Overlay(_) => None,
                };
                let published = if locked {
                    // The fallback (#655, D-01): the step runs with the cell
                    // locked and cannot be dropped (`wait_step` above left
                    // no token in flight).
                    let _stop_ends = tries.fell_back();
                    let r = match first {
                        Some((o, v)) => self.stream_step_fallback(g, o, &v, Some(o)),
                        None => self.to_overlay_fallback(g),
                    };
                    locked_step_done(r, &mut g.notes, "size change")?;
                    true
                } else {
                    match first {
                        Some((o, v)) => self.stream_step(g, o, &v, Some(o))?,
                        None => self.to_overlay(g)?,
                    }
                };
                if g.retired {
                    return Ok(false);
                }
                if published {
                    tries.published();
                } else {
                    tries.dropped();
                }
                continue;
            }
            // An overlay: only the size and the extents change (memory).
            let s = &mut g.file;
            if let WriteMode::Overlay(ov) = &mut s.write_mode {
                ov.truncate(new_size);
                s.byte_count = ov.size;
            }
            s.min_size = 0;
            s.cas_committed = false;
            s.modified = Some(now_pair());
            return self.stamp_size(ino, new_size).map(|_| true);
        }
    }

    /// A truncate or extend to `size`: it changes the content, so mtime and
    /// ctime both change (to now).
    fn stamp_size(&self, ino: u64, size: u64) -> Result<(), i32> {
        let (sec, nsec) = now_pair();
        self.meta.modify_inode(ino, |inode| {
            inode.size = size;
            inode.mtime_sec = sec;
            inode.mtime_nsec = nsec;
            inode.ctime_sec = sec;
            inode.ctime_nsec = nsec;
        }).map_err(|_| libc::EIO)
    }

    /// Update permission bits (preserving file type bits) for an inode.
    pub fn test_setattr_mode(&self, ino: u64, mode: u32) -> Result<(), i32> {
        let _ns = self.ns.lock(&[ino]);
        let (now_sec, now_nsec) = now_pair();
        self.meta.modify_inode(ino, |inode| {
            inode.mode = (inode.mode & S_IFMT) | (mode & 0o7777);
            inode.ctime_sec = now_sec;
            inode.ctime_nsec = now_nsec;
        }).map_err(|_| libc::EIO)
    }

    /// Update uid and/or gid for an inode.
    pub fn test_setattr_uid_gid(
        &self,
        ino: u64,
        uid: Option<u32>,
        gid: Option<u32>,
    ) -> Result<(), i32> {
        let _ns = self.ns.lock(&[ino]);
        let (now_sec, now_nsec) = now_pair();
        self.meta.modify_inode(ino, |inode| {
            if let Some(u) = uid {
                inode.uid = u;
            }
            if let Some(g) = gid {
                inode.gid = g;
            }
            inode.ctime_sec = now_sec;
            inode.ctime_nsec = now_nsec;
        }).map_err(|_| libc::EIO)
    }

    /// Update mtime for an inode to a specific (sec, nsec).
    pub fn test_setattr_mtime(&self, ino: u64, mtime_sec: i64, mtime_nsec: u32) -> Result<(), i32> {
        let _ns = self.ns.lock(&[ino]);
        let (now_sec, now_nsec) = now_pair();
        self.meta.modify_inode(ino, |inode| {
            inode.mtime_sec = mtime_sec;
            inode.mtime_nsec = mtime_nsec;
            inode.ctime_sec = now_sec;
            inode.ctime_nsec = now_nsec;
        }).map_err(|_| libc::EIO)
    }

    /// Create a regular file inode via mknod (without opening it).
    ///
    /// Unlike `test_create()`, this does NOT allocate a file handle.
    /// The caller must issue a separate `open()` to get a writable handle.
    /// Returns the new inode number on success.
    ///
    /// Non-regular file types (device nodes, FIFOs) return ENOSYS.
    pub fn test_mknod(&self, parent: u64, name: &str, mode: u32, uid: u32, gid: u32, umask: u32) -> Result<u64, i32> {
        self.test_mknod_rdev(parent, name, mode, 0, uid, gid, umask).map(|(ino, _)| ino)
    }

    /// mknod with a device number. Creates regular files, FIFOs, sockets and
    /// character/block device nodes (the kernel implements their I/O; only
    /// the type bits and `rdev` are stored). Returns `(ino, InodeMeta)`.
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    pub fn test_mknod_rdev(
        &self, parent: u64, name: &str, mode: u32, rdev: u32, uid: u32, gid: u32, umask: u32,
    ) -> Result<(u64, InodeMeta), i32> {
        self.mknod_logged(parent, name, mode, rdev, uid, gid, umask, None, &mut |_| {})
    }

    /// `test_mknod_rdev` at inode `at` (replay) that logs its `Mknod` record
    /// in the parent-stripe hold (D-08).
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    pub(crate) fn mknod_logged(
        &self, parent: u64, name: &str, mode: u32, rdev: u32, uid: u32, gid: u32, umask: u32,
        at: Option<u64>, log: LogOp<'_>,
    ) -> Result<(u64, InodeMeta), i32> {
        let file_type = match mode & S_IFMT {
            0 | S_IFREG => S_IFREG,
            t @ (S_IFIFO | S_IFSOCK | S_IFCHR | S_IFBLK) => t,
            _ => return Err(libc::EINVAL),
        };
        let file_mode = file_type | (mode & !umask & 0o7777);
        let mut file_meta = InodeMeta::new_file(0, uid, gid, file_mode);
        Self::stamp_new(&mut file_meta);
        if file_type == S_IFCHR || file_type == S_IFBLK {
            file_meta.rdev = rdev;
        }
        let (ino, _ns) = self.new_entry(parent, name, at, &file_meta)?;
        self.touch_dir(parent)?;
        let meta = self.meta.get_inode(ino).map_err(|e| meta_error_to_errno(&e))?;
        log(crate::oplog::Op::Mknod { parent, name: name.to_string(), mode, umask, rdev, uid, gid, ino });
        Ok((ino, meta))
    }

    /// Return `(blocks, bfree, bavail, files, ffree, bsize)` — the same values
    /// that `statfs()` passes to the kernel. Used by integration tests.
    pub fn test_statfs_values(&self) -> (u64, u64, u64, u64, u64, u32) {
        self.compute_statfs()
    }

    /// Compute statfs values — extracted so both `statfs()` and unit tests can call it.
    ///
    /// Three-tier space reporting:
    /// - blocks/bfree/bavail: the space of the store ([`StoreSpace::space`]; for a
    ///   directory, the disk that holds it)
    /// - files: actual live inode count from `inode_count` AtomicU64
    /// - ffree: approximate free inode slots (u64::MAX - inode_count)
    ///
    /// Returns `(blocks, bfree, bavail, files, ffree, bsize)`.
    pub fn compute_statfs(&self) -> (u64, u64, u64, u64, u64, u32) {
        if let Some(v) = self.served() {
            return v.fs().compute_statfs();
        }
        let files = self.meta.inode_count();
        let ffree = u64::MAX.saturating_sub(files);

        if let Some(ref sp) = self.store_path
            && let Some((blocks, bfree, bavail, bsize)) = StoreSpace::of(sp).space()
        {
            return (blocks, bfree, bavail, files, ffree, bsize);
        }

        // Graceful fallback when store_path is None or statvfs fails.
        (0, 0, 0, files, ffree, 4096)
    }

    // ── Directory and link simulate helpers (Phase 4 Plan 03) ─────────────────

    /// Create a subdirectory named `name` in `parent_ino`.
    ///
    /// Delegates to `DictMetadataStore::create_directory` which handles:
    /// - inode allocation, . and .. entries, adding name to parent, parent nlinks increment.
    ///
    /// Returns the new directory's inode number.
    pub fn simulate_mkdir(
        &self,
        parent_ino: u64,
        name: &str,
        mode: u32,
        umask: u32,
        uid: u32,
        gid: u32,
    ) -> Result<u64, i32> {
        self.mkdir_logged(parent_ino, name, mode, umask, uid, gid, None, &mut |_| {}).map(|(ino, _)| ino)
    }

    /// `simulate_mkdir` at inode `at` (replay) that logs its `Mkdir` record
    /// in the stripe hold (D-08). Returns `(ino, InodeMeta)`. As `new_entry`
    /// does, it takes the number first and locks the stripes of the parent
    /// and of the new directory before the directory is linked: a request
    /// that finds the new name (a create in it, a setattr) waits for the new
    /// directory's stripe, so its record comes after the `Mkdir` record.
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    pub(crate) fn mkdir_logged(
        &self,
        parent_ino: u64,
        name: &str,
        mode: u32,
        umask: u32,
        uid: u32,
        gid: u32,
        at: Option<u64>,
        log: LogOp<'_>,
    ) -> Result<(u64, InodeMeta), i32> {
        let dir_mode = S_IFDIR | (mode & !umask & 0o7777);
        let mut dir_meta = InodeMeta::new_directory(0, uid, gid, dir_mode);
        Self::stamp_new(&mut dir_meta);
        let ino = at.unwrap_or_else(|| self.meta.reserve_ino());
        let _ns = self.ns.lock(&[parent_ino, ino]);
        self.live_dir(parent_ino)?;
        let ino = self.meta.create_directory_at(parent_ino, name, ino, &dir_meta).map_err(|e| meta_error_to_errno(&e))?;
        let hook = self.mkdir_hook.lock().clone();
        if let Some(hook) = hook {
            hook();
        }
        self.touch_dir(parent_ino)?;
        let meta = self.meta.get_inode(ino).map_err(|e| meta_error_to_errno(&e))?;
        log(crate::oplog::Op::Mkdir { parent: parent_ino, name: name.to_string(), mode, umask, uid, gid, ino });
        Ok((ino, meta))
    }

    /// Remove empty directory `name` from `parent_ino`.
    ///
    /// Returns ENOTEMPTY if the directory still has entries beyond . and ..
    /// Returns EISDIR if the target is not a directory (though lookup normally guards this).
    pub fn simulate_rmdir(&self, parent_ino: u64, name: &str) -> Result<(), i32> {
        self.rmdir_logged(parent_ino, name, &mut |_| {})
    }

    /// `simulate_rmdir` that logs its record in the stripe hold (D-08).
    pub(crate) fn rmdir_logged(&self, parent_ino: u64, name: &str, log: LogOp<'_>) -> Result<(), i32> {
        // Resolve name to inode, with the parent and child stripes held (a
        // create in the child holds the child's stripe too).
        let (_ns, found) = self.lock_namespace(false, &[parent_ino], &[(parent_ino, name)]);
        let ino = found[0].as_ref().map_err(meta_error_to_errno).copied()?;

        // Verify it is a directory
        let inode = self.meta.get_inode(ino).map_err(|e| meta_error_to_errno(&e))?;
        if inode.mode & S_IFMT != S_IFDIR {
            return Err(libc::ENOTDIR);
        }

        // Empty: no entry but `.` and `..` (the scan stops at the first
        // other name; no listing).
        if !self.meta.dir_is_empty(ino).map_err(|e| meta_error_to_errno(&e))? {
            return Err(libc::ENOTEMPTY);
        }

        // Remove directory entry from parent and delete directory inode
        self.meta
            .unlink(parent_ino, name)
            .map_err(|e| meta_error_to_errno(&e))?;
        self.meta.delete_inode(ino).map_err(|e| meta_error_to_errno(&e))?;

        // Decrement parent nlinks (removing the .. backlink from the deleted subdir)
        self.meta
            .modify_inode(parent_ino, |m| m.nlinks = m.nlinks.saturating_sub(1))
            .map_err(|e| meta_error_to_errno(&e))?;
        self.touch_dir(parent_ino)?;
        log(crate::oplog::Op::Rmdir { parent: parent_ino, name: name.to_string() });
        Ok(())
    }

    /// Remove file (non-directory) `name` from `parent_ino`.
    ///
    /// Manages nlinks lifecycle:
    /// - Decrements nlinks.
    /// - When nlinks reaches 0: deletes the inode (its content is garbage for the GC).
    /// - When nlinks > 0: updates inode (hard link still exists elsewhere).
    ///
    /// Returns EISDIR if the target is a directory (use rmdir instead).
    pub fn simulate_unlink(&self, parent_ino: u64, name: &str) -> Result<(), i32> {
        self.unlink_logged(parent_ino, name, &mut |_| {})
    }

    /// `simulate_unlink` that logs its record in the stripe hold (D-08).
    pub(crate) fn unlink_logged(&self, parent_ino: u64, name: &str, log: LogOp<'_>) -> Result<(), i32> {
        // Resolve name, with the parent and child stripes held.
        let (_ns, found) = self.lock_namespace(false, &[parent_ino], &[(parent_ino, name)]);
        let ino = found[0].as_ref().map_err(meta_error_to_errno).copied()?;

        // Must not be a directory
        let inode = self.meta.get_inode(ino).map_err(|e| meta_error_to_errno(&e))?;
        if inode.mode & S_IFMT == S_IFDIR {
            return Err(libc::EISDIR);
        }

        // Remove directory entry
        self.meta
            .unlink(parent_ino, name)
            .map_err(|e| meta_error_to_errno(&e))?;

        let inode = self.drop_link(ino)?;
        if inode.nlinks == 0 {
            // Reclaim now, or keep as an orphan while handles are open.
            self.drop_last_link(inode)?;
        }
        self.touch_dir(parent_ino)?;
        log(crate::oplog::Op::Unlink { parent: parent_ino, name: name.to_string() });
        Ok(())
    }

    /// Create a hard link: add `newname` in `newparent_ino` pointing at `ino`.
    ///
    /// POSIX disallows hard links to directories — returns EPERM.
    /// Returns the new inode number (same as `ino`).
    pub fn simulate_link(&self, ino: u64, newparent_ino: u64, newname: &str) -> Result<u64, i32> {
        self.link_logged(ino, newparent_ino, newname, &mut |_| {}).map(|(ino, _)| ino)
    }

    /// `simulate_link` that logs its record in the stripe hold (D-08).
    /// Returns `(ino, InodeMeta)`.
    pub(crate) fn link_logged(
        &self,
        ino: u64,
        newparent_ino: u64,
        newname: &str,
        log: LogOp<'_>,
    ) -> Result<(u64, InodeMeta), i32> {
        // The inode and the new parent, under their stripes.
        let (_ns, _) = self.lock_namespace(false, &[ino, newparent_ino], &[]);
        let inode = self.meta.get_inode(ino).map_err(|e| meta_error_to_errno(&e))?;
        // An orphan (no link left, kept for open handles) gets no new name:
        // its last close reclaims it.
        if inode.nlinks == 0 {
            return Err(libc::ENOENT);
        }
        self.live_dir(newparent_ino)?;

        // Disallow hard links to directories
        if inode.mode & S_IFMT == S_IFDIR {
            return Err(libc::EPERM);
        }

        // Add new directory entry
        self.meta
            .link(newparent_ino, newname, ino)
            .map_err(|e| meta_error_to_errno(&e))?;

        // Increment nlinks and update ctime
        let (now_sec, now_nsec) = now_pair();
        let meta = self.meta.modify_inode(ino, |inode| {
            inode.nlinks += 1;
            inode.ctime_sec = now_sec;
            inode.ctime_nsec = now_nsec;
            inode.clone()
        }).map_err(|e| meta_error_to_errno(&e))?;
        self.touch_dir(newparent_ino)?;
        log(crate::oplog::Op::Link { ino, newparent: newparent_ino, newname: newname.to_string() });
        Ok((ino, meta))
    }

    /// Rename `name` in `parent_ino` to `newname` in `newparent_ino`.
    ///
    /// `flags` maps to Linux rename2 flags:
    /// - 0: normal rename (overwrite target if it exists)
    /// - 1 (RENAME_NOREPLACE): return EEXIST if target already exists
    /// - 2 (RENAME_EXCHANGE): return ENOSYS (not supported)
    pub fn simulate_rename(
        &self,
        parent_ino: u64,
        name: &str,
        newparent_ino: u64,
        newname: &str,
        flags: u32,
    ) -> Result<(), i32> {
        self.rename_logged(parent_ino, name, newparent_ino, newname, flags, &mut |_| {})
    }

    /// Refuse to move the directory `dir` into `target_parent` when `dir` is
    /// `target_parent` or one of its ancestors: that move would detach `dir`
    /// and its subtree from the tree as a cycle (race (b) of Phase 19).
    ///
    /// The walk reads `..` from `target_parent` up to the root (the root is
    /// its own parent) and returns `EINVAL` when it meets `dir`. The caller
    /// holds the rename mutex, which is enough: every other cross-directory
    /// move waits for it, a rename in one directory changes no `..`, and
    /// `rmdir` removes only an empty directory, while each directory above
    /// `target_parent` has a child on the walk and the stripe of
    /// `target_parent` is held. After `MAX_ANCESTOR_STEPS` steps (only on a
    /// damaged store with a `..` cycle) it returns `ELOOP`. It changes
    /// nothing, so a refused rename writes no record.
    fn check_not_ancestor(&self, dir: u64, target_parent: u64) -> Result<(), i32> {
        let mut cur = target_parent;
        for _ in 0..MAX_ANCESTOR_STEPS {
            if cur == dir {
                return Err(libc::EINVAL);
            }
            let up = self.meta.lookup(cur, "..").map_err(|e| meta_error_to_errno(&e))?;
            if up == cur {
                return Ok(());
            }
            cur = up;
        }
        Err(libc::ELOOP)
    }

    /// `simulate_rename` that logs its record in the stripe hold (D-08).
    pub(crate) fn rename_logged(
        &self,
        parent_ino: u64,
        name: &str,
        newparent_ino: u64,
        newname: &str,
        flags: u32,
        log: LogOp<'_>,
    ) -> Result<(), i32> {
        let op = || crate::oplog::Op::Rename {
            parent: parent_ino, name: name.to_string(), newparent: newparent_ino, newname: newname.to_string(), flags,
        };
        // RENAME_EXCHANGE not supported
        if flags & 2 != 0 {
            return Err(libc::ENOSYS);
        }

        // Both parents, the source and the replaced target under their
        // stripes; a cross-directory rename takes the rename mutex first.
        let (_ns, found) = self.lock_namespace(
            parent_ino != newparent_ino,
            &[parent_ino, newparent_ino],
            &[(parent_ino, name), (newparent_ino, newname)],
        );
        let mut found = found.into_iter();
        let (src, dst) = (found.next().expect("two lookups"), found.next().expect("two lookups"));

        // Resolve source inode
        let src_ino = src.map_err(|e| meta_error_to_errno(&e))?;
        let src_is_dir = self.meta.get_inode(src_ino).map_err(|e| meta_error_to_errno(&e))?
            .mode & S_IFMT == S_IFDIR;

        // A directory must not move into itself or its own subtree; the
        // rename mutex is held here (race (b), D-28).
        if src_is_dir && parent_ino != newparent_ino {
            self.check_not_ancestor(src_ino, newparent_ino)?;
        }

        // RENAME_NOREPLACE: fail if target already exists
        let target_ino = match dst {
            Ok(ino) => Some(ino),
            // A busy store is not "no target" (owner answer Q1 of Phase 71):
            // the rename stops with its errno.
            Err(e @ (MetaError::NameTooLong(_) | MetaError::Busy { .. })) => return Err(meta_error_to_errno(&e)),
            Err(_) => None,
        };
        if flags & 1 != 0 && target_ino.is_some() {
            return Err(libc::EEXIST);
        }

        if let Some(dst_ino) = target_ino {
            // POSIX: old and new name the same file -> do nothing.
            if dst_ino == src_ino {
                log(op());
                return Ok(());
            }
            let dst_inode = self.meta.get_inode(dst_ino).map_err(|e| meta_error_to_errno(&e))?;
            let dst_is_dir = dst_inode.mode & S_IFMT == S_IFDIR;
            match (src_is_dir, dst_is_dir) {
                (true, false) => return Err(libc::ENOTDIR),
                (false, true) => return Err(libc::EISDIR),
                _ => {}
            }
            if dst_is_dir && !self.meta.dir_is_empty(dst_ino).map_err(|e| meta_error_to_errno(&e))? {
                return Err(libc::ENOTEMPTY);
            }
            self.meta
                .unlink(newparent_ino, newname)
                .map_err(|e| meta_error_to_errno(&e))?;
            if dst_is_dir {
                // The replaced empty directory goes away with its ".." link.
                self.meta.delete_inode(dst_ino).map_err(|e| meta_error_to_errno(&e))?;
                self.adjust_nlinks(newparent_ino, -1)?;
            } else {
                let left = self.drop_link(dst_ino)?;
                if left.nlinks == 0 {
                    // Reclaim now, or keep as an orphan while handles are open.
                    self.drop_last_link(left)?;
                }
            }
        }

        // Link source at new location and unlink from old location
        self.meta
            .link(newparent_ino, newname, src_ino)
            .map_err(|e| meta_error_to_errno(&e))?;
        self.meta
            .unlink(parent_ino, name)
            .map_err(|e| meta_error_to_errno(&e))?;

        // A directory moved to another parent: fix its ".." and both parents' nlink.
        if src_is_dir && parent_ino != newparent_ino {
            self.meta.set_parent(src_ino, newparent_ino).map_err(|e| meta_error_to_errno(&e))?;
            self.adjust_nlinks(parent_ino, -1)?;
            self.adjust_nlinks(newparent_ino, 1)?;
        }
        self.touch_dir(parent_ino)?;
        if newparent_ino != parent_ino {
            self.touch_dir(newparent_ino)?;
        }

        // Update ctime on moved inode
        let (now_sec, now_nsec) = now_pair();
        self.meta.modify_inode(src_ino, |m| {
            m.ctime_sec = now_sec;
            m.ctime_nsec = now_nsec;
        }).map_err(|e| meta_error_to_errno(&e))?;
        log(op());
        Ok(())
    }

    /// Create a symbolic link named `link_name` in `parent_ino` with `target` as content.
    ///
    /// Target is stored as CAS content in the dictionary; manifest points to it.
    /// Returns the new symlink inode number.
    pub fn simulate_symlink(
        &self,
        parent_ino: u64,
        link_name: &str,
        target: &str,
        uid: u32,
        gid: u32,
    ) -> Result<u64, i32> {
        self.symlink_logged(parent_ino, link_name, target, uid, gid, None, &mut |_| {}).map(|(ino, _)| ino)
    }

    /// `simulate_symlink` at inode `at` (replay) that logs its `Symlink`
    /// record in the parent-stripe hold (D-08). Returns `(ino, InodeMeta)`.
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    pub(crate) fn symlink_logged(
        &self,
        parent_ino: u64,
        link_name: &str,
        target: &str,
        uid: u32,
        gid: u32,
        at: Option<u64>,
        log: LogOp<'_>,
    ) -> Result<(u64, InodeMeta), i32> {
        let target_bytes = target.as_bytes();
        let mut symlink_meta = InodeMeta {
            ino: 0,
            mode: S_IFLNK | 0o777,
            uid,
            gid,
            nlinks: 1,
            size: target_bytes.len() as u64,
            mtime_sec: 0,
            mtime_nsec: 0,
            ctime_sec: 0,
            ctime_nsec: 0,
            rdev: 0, atime_sec: 0, atime_nsec: 0,
        };
        Self::stamp_new(&mut symlink_meta);

        // Store target as CAS content (raw bytes; the chunk store compresses it),
        // before the parent's stripe: no stripe is held across content I/O.
        // If the create fails, the object is garbage for the GC.
        let content_digest = content::put_all(&self.content, target_bytes).map_err(|_| libc::EIO)?;
        // The manifest page too, before the entry: a failed put (a busy
        // store, #830) then leaves no entry with no manifest behind.
        let digest = self.meta.prepare_manifest(&[content_digest]).map_err(manifest_err)?;

        // The inode, linked into the parent, with both stripes held.
        let (ino, _ns) = self.new_entry(parent_ino, link_name, at, &symlink_meta)?;
        self.touch_dir(parent_ino)?;

        self.meta.set_manifest_digest(ino, digest).map_err(|_| libc::EIO)?;

        // Update inode size to raw target length (uncompressed)
        let len = target_bytes.len() as u64;
        let meta = self.meta.modify_inode(ino, |m| { m.size = len; m.clone() }).map_err(|_| libc::EIO)?;
        log(crate::oplog::Op::Symlink {
            parent: parent_ino, name: link_name.to_string(), target: target.to_string(), uid, gid, ino,
        });
        Ok((ino, meta))
    }

    /// Read the target of a symbolic link inode as a `String`: EINVAL for a
    /// target that is not UTF-8 (see [`Self::readlink_bytes`]).
    pub fn simulate_readlink(&self, ino: u64) -> Result<String, i32> {
        String::from_utf8(self.readlink_bytes(ino)?).map_err(|_| libc::EINVAL)
    }

    /// Read the target of a symbolic link inode: the stored bytes, UTF-8 or
    /// not (D-4: a seed keeps a raw target). Loads the manifest and reads
    /// the bytes from the CAS.
    pub fn readlink_bytes(&self, ino: u64) -> Result<Vec<u8>, i32> {
        if let Some(v) = self.served() {
            return v.fs().readlink_bytes(ino);
        }
        let manifest = self.meta.get_manifest(ino).map_err(|_| libc::EINVAL)?;
        let Some(root_digest) = manifest.first() else {
            return Ok(Vec::new());
        };
        content::get_all(&self.content, root_digest).ok_or(libc::EINVAL)
    }

    /// Lookup of the name bytes `name` in directory `parent` (D-4: UTF-8 or
    /// not). Returns `(child_ino, InodeMeta)`; the empty name is not found.
    pub fn lookup_bytes(&self, parent: u64, name: &[u8]) -> Result<(u64, InodeMeta), i32> {
        if let Some(v) = self.served() {
            return v.fs().lookup_bytes(parent, name);
        }
        let child_ino = self.meta.lookup_name(parent, name).map_err(|e| meta_error_to_errno(&e))?;
        let mut meta = self.meta.get_inode(child_ino).map_err(|e| meta_error_to_errno(&e))?;
        self.overlay_open_size(&mut meta);
        Ok((child_ino, meta))
    }

    // ── Testable wrappers for FUSE callbacks ─────────────────────────────────

    /// Get inode attributes. Returns `InodeMeta` on success.
    pub fn test_getattr(&self, ino: u64) -> Result<InodeMeta, MetaError> {
        if let Some(v) = self.served() {
            return v.fs().test_getattr(ino);
        }
        let mut meta = self.meta.get_inode(ino)?;
        self.overlay_open_size(&mut meta);
        Ok(meta)
    }

    /// Bytes written through an open handle stay in its write state until
    /// release; report that size so fstat/stat during a write are correct.
    fn overlay_open_size(&self, meta: &mut InodeMeta) {
        self.with_cell(meta.ino, |s| {
            if s.byte_count > 0 {
                meta.size = s.byte_count;
            }
            // Unflushed writes: show the mtime (and ctime) the close will stamp.
            if let Some((sec, nsec)) = s.modified {
                meta.mtime_sec = sec;
                meta.mtime_nsec = nsec;
                if (sec, nsec) > (meta.ctime_sec, meta.ctime_nsec) {
                    meta.ctime_sec = sec;
                    meta.ctime_nsec = nsec;
                }
            }
        });
    }

    /// Lookup a name in a directory. Returns `(child_ino, InodeMeta)` on success.
    pub fn test_lookup(&self, parent: u64, name: &str) -> Result<(u64, InodeMeta), i32> {
        self.lookup_bytes(parent, name.as_bytes())
    }

    /// List directory entries starting at `offset`.
    /// Returns `Vec<(ino, kind, name)>` tuples; EINVAL if a name is not
    /// UTF-8 (the byte form is `readdir_entries`).
    ///
    /// For tests only (a whole listing in RAM): the FUSE callback streams
    /// through `readdir_handle`.
    #[doc(hidden)]
    pub fn test_readdir(&self, ino: u64, offset: u64) -> Result<Vec<(u64, FileType, String)>, i32> {
        let mut result = Vec::new();
        let mut raw = false;
        self.readdir_entries(ino, offset, &mut |child, kind, name, _| match std::str::from_utf8(name) {
            Ok(name) => {
                result.push((child, kind, name.to_string()));
                ControlFlow::Continue(())
            }
            Err(_) => {
                raw = true;
                ControlFlow::Break(())
            }
        })?;
        if raw {
            return Err(libc::EINVAL);
        }
        Ok(result)
    }

    /// Call `f` with each entry of directory `ino` from entry index
    /// `offset` on (name byte order, `.` and `..` included): the child ino,
    /// its file type, the name bytes (D-4: UTF-8 or not) and the offset of
    /// the next entry. `Break`
    /// stops it (a full reply buffer). Streamed from the store's directory
    /// scan: no list of the directory is built; the entries before `offset`
    /// are scanned and skipped. The type is the stored type byte of the
    /// entry; for a byte of 0 (linked before its inode existed) the child
    /// inode is read.
    pub fn readdir_entries(
        &self,
        ino: u64,
        offset: u64,
        f: &mut DirVisit<'_>,
    ) -> Result<(), i32> {
        if let Some(v) = self.served() {
            return v.fs().readdir_entries(ino, offset, f);
        }
        self.dir_page(ino, None, 0, offset, f)

    }

    /// The scan of `readdir_entries` and `readdir_handle`: the entries
    /// after the name bytes `after` (`None`: from the start), numbered from
    /// `first` + 1; the entries numbered up to `skip` are scanned, not given.
    fn dir_page(
        &self,
        ino: u64,
        after: Option<&[u8]>,
        first: u64,
        skip: u64,
        f: &mut DirVisit<'_>,
    ) -> Result<(), i32> {
        let mut index = first;
        self.meta
            .for_each_dir_entry_after_name(ino, after, &mut |name, child, kind| {
                index += 1;
                if index <= skip {
                    return ControlFlow::Continue(());
                }
                let kind = dt_file_type(kind).unwrap_or_else(|| match self.meta.get_inode(child) {
                    Ok(m) => inode_to_file_attr(&m).kind,
                    Err(_) => FileType::RegularFile,
                });
                f(child, kind, name, index)
            })
            .map_err(|e| meta_error_to_errno(&e))
    }

    /// `readdir_entries` for the open directory handle `fh`, with its
    /// resume cursor (`DirCursor`): if `offset` is the offset of an entry of
    /// the last reply of `fh`, the scan resumes after that entry's name, and
    /// the offsets go on from `offset`. A name created or removed between
    /// two replies then moves no other entry, and a sequential listing
    /// reads each entry once. Offset 0 starts at the start; any other
    /// offset (a seekdir to an older one) skips `offset` entries from the
    /// start (`readdir_entries`).
    pub fn readdir_handle(
        &self,
        ino: u64,
        fh: u64,
        offset: u64,
        f: &mut DirVisit<'_>,
    ) -> Result<(), i32> {
        // The directory handle keeps the view that it was opened on, so the
        // pages of one listing come from one commit.
        if let Some(v) = self.served_by(fh, true) {
            return v.fs().readdir_handle(ino, fh, offset, f);
        }
        let after = if offset == 0 {
            None
        } else {
            self.dir_cursors.lock().get(&fh).filter(|c| c.ino == ino).and_then(|c| {
                c.page.iter().find(|(o, _)| *o == offset).map(|(_, name)| name.clone())
            })
        };
        let mut page = Vec::new();
        let mut keep = |child: u64, kind: FileType, name: &[u8], next: u64| {
            let r = f(child, kind, name, next);
            if r.is_continue() {
                page.push((next, name.to_vec()));
            }
            r
        };
        match &after {
            Some(name) => self.dir_page(ino, Some(name.as_slice()), offset, offset, &mut keep)?,
            None => self.dir_page(ino, None, 0, offset, &mut keep)?,
        }
        // The end of the directory (an empty reply) keeps the cursor.
        if !page.is_empty() {
            self.dir_cursors.lock().insert(fh, DirCursor { ino, page });
        }
        Ok(())
    }

    /// The directory handle `fh` is closed: drop its resume cursor.
    #[doc(hidden)]
    pub fn release_dir_handle(&self, fh: u64) {
        if self.follow.is_some() {
            // The view of the handle holds the cursor. The last drop of a view
            // is a store write: it runs with no lock held.
            let bound = self.handles.lock().dir_views.remove(&fh);
            let view = bound.or_else(|| self.served());
            if let Some(v) = view {
                v.fs().release_dir_handle(fh);
            }
            return;
        }
        self.dir_cursors.lock().remove(&fh);
    }

    /// Open a file. Returns `(fh, is_write)` on success.
    /// If `O_TRUNC` is set and the file is opened for writing, truncates to size 0.
    pub fn test_open(&self, ino: u64, flags: i32) -> Result<(u64, bool), i32> {
        self.open_logged(ino, flags, None).0
    }

    /// `test_open` that logs: with `time`, a write open with `O_TRUNC`
    /// appends its `Truncate` record in the cell-lock hold of the truncate.
    pub(crate) fn open_logged(&self, ino: u64, flags: i32, time: Option<(i64, u32)>) -> (Result<(u64, bool), i32>, Option<Lsn>) {
        let acc_mode = flags & libc::O_ACCMODE;
        let is_write = acc_mode == libc::O_WRONLY || acc_mode == libc::O_RDWR;

        if self.follow.is_some() {
            return (self.open_on_view(ino, is_write || flags & libc::O_TRUNC != 0), None);
        }

        // Under stripe(ino): the inode exists (a create that linked it has
        // logged its record), and the handle is counted before an unlink
        // can decide that nobody has it open. Only that needs the stripe:
        // the cell work below (a truncate can wait for a step and do store
        // I/O) runs with it released (WR-02); the counted handle keeps an
        // unlinked inode alive as an orphan.
        let fh = {
            let _ns = self.ns.lock(&[ino]);
            // Only a missing inode is ENOENT. A read error of the store is
            // EIO: the replay must not take it for a gone inode (#846
            // review WR-03).
            if let Err(e) = self.meta.get_inode(ino) {
                // A busy read (owner answer Q1 of Phase 71): the busy mark
                // of this thread, as `manifest_err` sets it, so a caller
                // that can wait (the replay) tries the open again.
                if matches!(e, MetaError::Busy { .. }) {
                    chunk_store::mark_store_busy();
                }
                return (Err(meta_error_to_errno(&e)), None);
            }
            self.open_handle(ino, is_write, flags & libc::O_APPEND != 0)
        };

        let mut lsn = None;
        if is_write {
            // Every write handle of the inode shares its cell.
            // FUSE_ATOMIC_O_TRUNC: the truncate runs under the same cell lock.
            match self.open_write(ino, flags & libc::O_TRUNC != 0, time) {
                Ok(l) => lsn = l,
                Err(e) => {
                    // `open_write` counted the handle out of the cell;
                    // `uncount` takes the stripe again.
                    if self.take_handle(fh).is_some() {
                        self.uncount(ino);
                    }
                    return (Err(e), None);
                }
            }
        }

        (Ok((fh, is_write)), lsn)
    }

    /// Get an extended attribute value. Returns the raw bytes.
    pub fn test_getxattr(&self, ino: u64, name: &str) -> Result<Vec<u8>, i32> {
        if let Some(v) = self.served() {
            return v.fs().test_getxattr(ino, name);
        }
        self.meta.get_xattr(ino, name).map_err(|_| libc::ENODATA)
    }

    /// List extended attribute names for an inode.
    /// Returns a null-separated byte buffer of attribute names.
    pub fn test_listxattr(&self, ino: u64) -> Result<Vec<u8>, i32> {
        if let Some(v) = self.served() {
            return v.fs().test_listxattr(ino);
        }
        let names = self.meta.list_xattrs(ino).map_err(|e| meta_error_to_errno(&e))?;
        let mut buf = Vec::new();
        for name in &names {
            buf.extend_from_slice(name.as_bytes());
            buf.push(0);
        }
        Ok(buf)
    }

    /// The reply to a getxattr request (the FUSE path). Memory is bounded
    /// by the request, never by the value (`xattr_len`, `read_xattr`):
    /// - `size` 0 asks for the length: no value byte is read;
    /// - `RESOURCE_FORK` is read by `position` (macOS): up to `size` bytes
    ///   from there, only the chunks of that range, with no ERANGE;
    /// - another name: a value above `size` is ERANGE before any value
    ///   read, else the value is read whole (at most `size` bytes); a
    ///   position above 0 is EINVAL.
    ///
    /// An absent name is ENODATA, a name above 255 bytes ERANGE (Linux).
    pub fn getxattr_reply(&self, ino: u64, name: &str, size: u32, position: u32) -> Result<XattrReply, i32> {
        if let Some(v) = self.served() {
            return v.fs().getxattr_reply(ino, name, size, position);
        }
        let fork = name == RESOURCE_FORK;
        if position > 0 && !fork {
            return Err(libc::EINVAL);
        }
        if size == 0 {
            let len = self.meta.xattr_len(ino, name).map_err(|e| getxattr_errno(&e))?;
            return u32::try_from(len).map(XattrReply::Size).map_err(|_| libc::E2BIG);
        }
        if fork {
            let v = self.meta.read_xattr(ino, name, u64::from(position), size as usize);
            return v.map(XattrReply::Data).map_err(|e| getxattr_errno(&e));
        }
        let len = self.meta.xattr_len(ino, name).map_err(|e| getxattr_errno(&e))?;
        if len > u64::from(size) {
            return Err(libc::ERANGE);
        }
        // One byte more than the buffer: a value replaced since its length
        // was read and now too long is ERANGE, never a cut value. The read
        // allocates at most the value length.
        let v = self.meta.read_xattr(ino, name, 0, size as usize + 1).map_err(|e| getxattr_errno(&e))?;
        if v.len() > size as usize {
            return Err(libc::ERANGE);
        }
        Ok(XattrReply::Data(v))
    }

    /// The reply to a listxattr request (the FUSE path), from a streamed
    /// scan of the names (`for_each_xattr_name`, name byte order); no list
    /// of all names is built. `size` 0 gives the sum of (name length + 1)
    /// with no buffer; else the NUL-separated names, or ERANGE as soon as
    /// the next name does not fit (the scan stops there).
    pub fn listxattr_reply(&self, ino: u64, size: u32) -> Result<XattrReply, i32> {
        if let Some(v) = self.served() {
            return v.fs().listxattr_reply(ino, size);
        }
        let mut over = false;
        if size == 0 {
            let mut total: u64 = 0;
            self.meta
                .for_each_xattr_name(ino, &mut |n| {
                    total += n.len() as u64 + 1;
                    if total > u64::from(u32::MAX) {
                        over = true;
                        return ControlFlow::Break(());
                    }
                    ControlFlow::Continue(())
                })
                .map_err(|e| meta_error_to_errno(&e))?;
            return if over { Err(libc::E2BIG) } else { Ok(XattrReply::Size(total as u32)) };
        }
        // The buffer grows with the names (no allocation of `size` up front).
        let mut buf = Vec::new();
        self.meta
            .for_each_xattr_name(ino, &mut |n| {
                if buf.len() + n.len() + 1 > size as usize {
                    over = true;
                    return ControlFlow::Break(());
                }
                buf.extend_from_slice(n.as_bytes());
                buf.push(0);
                ControlFlow::Continue(())
            })
            .map_err(|e| meta_error_to_errno(&e))?;
        if over { Err(libc::ERANGE) } else { Ok(XattrReply::Data(buf)) }
    }

    /// Set an extended attribute.
    /// Under `stripe(ino)` (then its cell): the inode must still exist, so
    /// a set that loses the race with the delete of the inode leaves no
    /// xattr entry behind.
    pub fn test_setxattr(&self, ino: u64, name: &str, value: &[u8]) -> Result<(), i32> {
        self.setxattr_logged(ino, name, value, 0, &mut |_| {})
    }

    /// `test_setxattr` that logs its record in the stripe (and cell) hold.
    /// `flags` are the setxattr flags of the request: `XATTR_CREATE` on a
    /// name that exists is EEXIST, `XATTR_REPLACE` on a name that does not
    /// is ENODATA (the callback sends ENOATTR on macOS), both at once is
    /// EINVAL. The check and the set are in the same inode hold, so two
    /// creates of one name cannot both succeed. Other flag bits are ignored.
    pub(crate) fn setxattr_logged(&self, ino: u64, name: &str, value: &[u8], flags: i32, log: LogOp<'_>) -> Result<(), i32> {
        let create = flags & libc::XATTR_CREATE != 0;
        let replace = flags & libc::XATTR_REPLACE != 0;
        if create && replace {
            return Err(libc::EINVAL);
        }
        self.with_inode_locked(ino, |_| {
            self.meta.get_inode(ino).map_err(|e| meta_error_to_errno(&e))?;
            if create || replace {
                let exists = match self.meta.xattr_len(ino, name) {
                    Ok(_) => true,
                    Err(MetaError::NotFound(_)) => false,
                    Err(e) => return Err(xattr_errno(&e)),
                };
                if create && exists {
                    return Err(libc::EEXIST);
                }
                if replace && !exists {
                    return Err(libc::ENODATA);
                }
            }
            self.meta.set_xattr(ino, name, value).map_err(|e| xattr_errno(&e))?;
            log(crate::oplog::Op::Setxattr { ino, name: name.to_string(), value: value.to_vec() });
            Ok(())
        })
    }

    /// Remove an extended attribute.
    pub fn test_removexattr(&self, ino: u64, name: &str) -> Result<(), i32> {
        self.removexattr_logged(ino, name, &mut |_| {})
    }

    /// `test_removexattr` that logs its record in the stripe (and cell) hold.
    pub(crate) fn removexattr_logged(&self, ino: u64, name: &str, log: LogOp<'_>) -> Result<(), i32> {
        self.with_inode_locked(ino, |_| {
            self.meta.get_inode(ino).map_err(|e| meta_error_to_errno(&e))?;
            self.meta.remove_xattr(ino, name).map_err(|e| xattr_errno(&e))?;
            log(crate::oplog::Op::Removexattr { ino, name: name.to_string() });
            Ok(())
        })
    }

    /// Combined setattr: apply mode, uid, gid, mtime, and size changes.
    /// Returns the updated `InodeMeta`.
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    pub fn test_setattr(
        &self,
        ino: u64,
        mode: Option<u32>,
        uid: Option<u32>,
        gid: Option<u32>,
        size: Option<u64>,
        fh: Option<u64>,
        mtime: Option<(i64, u32)>,
    ) -> Result<InodeMeta, i32> {
        self.test_setattr_full(ino, mode, uid, gid, size, fh, None, mtime)
    }

    /// Set only access and modification times (utimensat).
    pub fn test_setattr_times(
        &self,
        ino: u64,
        atime: Option<(i64, u32)>,
        mtime: Option<(i64, u32)>,
    ) -> Result<InodeMeta, i32> {
        self.test_setattr_full(ino, None, None, None, None, None, atime, mtime)
    }

    /// setattr with every supported field.
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    pub fn test_setattr_full(
        &self,
        ino: u64,
        mode: Option<u32>,
        uid: Option<u32>,
        gid: Option<u32>,
        size: Option<u64>,
        fh: Option<u64>,
        atime: Option<(i64, u32)>,
        mtime: Option<(i64, u32)>,
    ) -> Result<InodeMeta, i32> {
        self.setattr_logged(ino, mode, uid, gid, size, fh, atime, mtime, &mut |_| {})
    }

    /// `test_setattr_full` that logs (D-08). A size change logs a size-only
    /// `Setattr` in the cell hold of the size change, so it keeps its order
    /// with the writes of the inode; the other fields then log a `Setattr`
    /// without the size in the stripe-and-cell hold of their apply (also
    /// when they are all `None`: that hold sets the ctime).
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    pub(crate) fn setattr_logged(
        &self,
        ino: u64,
        mode: Option<u32>,
        uid: Option<u32>,
        gid: Option<u32>,
        size: Option<u64>,
        _fh: Option<u64>,
        atime: Option<(i64, u32)>,
        mtime: Option<(i64, u32)>,
        log: LogOp<'_>,
    ) -> Result<InodeMeta, i32> {
        // Size first: it rewrites the inode (size, mtime, ctime); the other
        // fields of the same request are applied on top of the result. The
        // size change is ordered by the cell lock alone (the open cell, or
        // the transient cell of a closed file), not under the stripe: it can
        // run stream steps or a splice (RESEARCH Pattern 4 rule 1).
        if let Some(new_size) = size {
            self.setattr_size_logged(ino, new_size, &mut *log)?;
        }
        // The other fields: stripe, then the cell (if open), so they are
        // ordered with the writes of the inode.
        self.with_inode_locked(ino, |cell| {
        // Always update ctime
        let (now_sec, now_nsec) = now_pair();
        let inode = self.meta.modify_inode(ino, |inode| {
            if let Some((sec, nsec)) = atime {
                inode.atime_sec = sec;
                inode.atime_nsec = nsec;
            }
            if let Some(m) = mode {
                inode.mode = (inode.mode & S_IFMT) | (m & 0o7777);
            }
            if let Some(u) = uid {
                inode.uid = u;
            }
            if let Some(g) = gid {
                inode.gid = g;
            }
            if let Some((sec, nsec)) = mtime {
                inode.mtime_sec = sec;
                inode.mtime_nsec = nsec;
            }
            inode.ctime_sec = now_sec;
            inode.ctime_nsec = now_nsec;
            inode.clone()
        }).map_err(|e| meta_error_to_errno(&e))?;
        if let (Some((sec, nsec)), Some(s)) = (mtime, cell) {
            // An explicit mtime (utimens) on a file with unflushed writes
            // wins over the time of those writes: the close stamps this one.
            if s.modified.is_some() {
                s.modified = Some((sec, nsec));
            }
        }
        log(crate::oplog::Op::Setattr { ino, mode, uid, gid, size: None, atime, mtime });
        Ok(inode)
        })
    }

    // ── Higher-level testable wrappers ───────────────────────────────────────
    //
    // These combine the core test_*/simulate_* method with the get_inode
    // call that the FUSE callback needs, moving logic out of untestable
    // Filesystem trait methods into testable pub methods.

    /// Create a file and return `(ino, fh, InodeMeta)`.
    /// Handles `O_TRUNC` flag atomically.
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    pub fn test_create_full(
        &self,
        parent: u64,
        name: &str,
        mode: u32,
        umask: u32,
        uid: u32,
        gid: u32,
        flags: i32,
    ) -> Result<(u64, u64, InodeMeta), i32> {
        self.create_full_logged(parent, name, mode, umask, uid, gid, flags, None, &mut |_| {})
    }

    /// `test_create_full` at inode `at` that logs (see `create_logged`).
    #[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
    pub(crate) fn create_full_logged(
        &self,
        parent: u64,
        name: &str,
        mode: u32,
        umask: u32,
        uid: u32,
        gid: u32,
        flags: i32,
        at: Option<u64>,
        log: LogOp<'_>,
    ) -> Result<(u64, u64, InodeMeta), i32> {
        let (ino, fh) = self.create_logged(parent, name, mode, umask, uid, gid, flags, at, log)?;
        if flags & libc::O_APPEND != 0
            && let Some(h) = self.handles.lock().by_fh.get_mut(&fh)
        {
            h.append = true;
        }
        let meta = self.meta.get_inode(ino).map_err(|e| meta_error_to_errno(&e))?;
        Ok((ino, fh, meta))
    }

    /// Create a directory and return `(ino, InodeMeta)`.
    pub fn test_mkdir_full(
        &self,
        parent: u64,
        name: &str,
        mode: u32,
        umask: u32,
        uid: u32,
        gid: u32,
    ) -> Result<(u64, InodeMeta), i32> {
        self.mkdir_logged(parent, name, mode, umask, uid, gid, None, &mut |_| {})
    }

    /// Create a node (mknod) and return `(ino, InodeMeta)`.
    pub fn test_mknod_full(
        &self,
        parent: u64,
        name: &str,
        mode: u32,
        uid: u32,
        gid: u32,
        umask: u32,
    ) -> Result<(u64, InodeMeta), i32> {
        self.test_mknod_rdev(parent, name, mode, 0, uid, gid, umask)
    }

    /// Create a symlink and return `(ino, InodeMeta)`.
    pub fn test_symlink_full(
        &self,
        parent: u64,
        link_name: &str,
        target: &str,
        uid: u32,
        gid: u32,
    ) -> Result<(u64, InodeMeta), i32> {
        self.symlink_logged(parent, link_name, target, uid, gid, None, &mut |_| {})
    }

    /// Create a hard link and return `(ino, InodeMeta)`.
    pub fn test_link_full(
        &self,
        ino: u64,
        newparent: u64,
        newname: &str,
    ) -> Result<(u64, InodeMeta), i32> {
        self.link_logged(ino, newparent, newname, &mut |_| {})
    }

    /// Flush write buffer without closing the handle.
    /// Wrapper around `flush_handle` exposed for testing.
    pub fn test_flush(&self, _ino: u64, fh: u64) -> Result<(), i32> {
        self.flush_handle(fh)
    }

    /// Release with read-only handle check (matches FUSE release behavior).
    /// The handle table says whether `fh` is a write handle.
    pub fn test_release_full(&self, ino: u64, fh: u64) -> Result<(), i32> {
        self.test_release(ino, fh)
    }

    /// Destroy: store the open files, commit and shut down WAL.
    /// Returns true if the commit succeeded and every open file was stored.
    /// When an open file cannot be stored (#846), the result depends on the
    /// write log. A log that keeps the requests: no commit is made (it would
    /// cover the log), and the log stays, synced, for the next mount. No
    /// such log (`no-wal`): the commit is the only way to keep the other
    /// changes, so it is made, and the bytes of the file that were not
    /// stored are lost. Then [`Self::final_failure`] says which. In the first
    /// case the file stays dirty and the content store stays open, so a
    /// later call (an embedder) can try again. When the log stays for the
    /// next mount (no final commit), the drop of the content store keeps the
    /// lease of the branch, as after a crash (#846 review IN-05): a writer
    /// with another journal must not take the branch first, because its open
    /// would set the log aside.
    pub fn test_destroy(&self) -> bool {
        // The read-only daemon mode writes nothing. The kernel sends no
        // write with the `RO` mount option, and each handler that changes
        // the store gives EROFS, also when a backend ignores `RO`. Nothing is
        // committed, so the store does not change.
        if self.read_only {
            return true;
        }
        matches!(self.final_try(&mut FinalDone::default(), FinalMode::Once), Ok(FinalEnd::Clean))
    }

    /// One try of the final unit (D-14 of Phase 71): the finalize of the
    /// open files, the final commit and the shut down of the WAL (once: a
    /// try after a made commit skips them, `done`), then the close of the
    /// chunk store. See `test_destroy` for the per-WAL branches of a failed
    /// step (#846). `mode` says what a busy step does: `Once` runs its
    /// branch at once; `Retried` ends the try with the busy result (before
    /// that, the write log is written out and synced for the next mount, so
    /// a stop in the pause of the retry keeps its records); `GaveUp` runs
    /// the branch with the busy result of the last try and runs no step of
    /// it again.
    fn final_try(&self, done: &mut FinalDone, mode: FinalMode<'_>) -> Result<FinalEnd, FinalBusy> {
        debug_assert!(!self.flush_ctl.running.load(Ordering::Acquire), "test_destroy while a flusher runs");
        *self.final_failure.lock() = None;
        self.content.keep_lease_at_drop(false);
        let lost = match &done.committed {
            Some(lost) => lost.clone(),
            None => match self.final_commit_step(mode)? {
                FinalStep::Committed(lost) => {
                    done.committed = Some(lost.clone());
                    self.pause(Pause::FinalCommitMade);
                    lost
                }
                FinalStep::Ended(end) => return Ok(end),
            },
        };
        if matches!(mode, FinalMode::GaveUp(FinalBusy::Close)) {
            // The final commit is made: a close that did not end loses
            // nothing, and the mount ends clean (R3-W2). The next open of
            // the store scans the pack that the close did not seal.
            eprintln!(
                "[{}][FUSE] destroy: the close of the chunk store did not end: the store made no progress for {}; the final commit is made",
                ts(),
                limit_words(self.final_limit())
            );
        } else if let Err(e) = self.content.close() {
            // Seal the active pack (sync, index), so the next open needs no
            // scan. A busy close keeps the writer, so the retry runs only
            // the close again.
            match metadata::store_io::busy_or(e, |e| MetaError::Io(std::io::Error::other(e))) {
                MetaError::Busy { .. } if matches!(mode, FinalMode::Retried) => return Err(FinalBusy::Close),
                e => eprintln!("[{}][FUSE] destroy: content store close failed: {}", ts(), e),
            }
        }
        let Some(failure) = lost else { return Ok(FinalEnd::Clean) };
        eprintln!("[{}][FUSE] destroy: {failure}", ts());
        self.set_final_failure(failure);
        Ok(FinalEnd::Lost)
    }

    /// The finalize of the open files and the final commit of `final_try`.
    fn final_commit_step(&self, mode: FinalMode<'_>) -> Result<FinalStep, FinalBusy> {
        // With no write log that can give the changes back (`no-wal`, or a
        // failed append), the whole step (each finalize and the final
        // commit) waits its own stall limit (after a stop: its own bound, the
        // `HandBack` of `final_unit`), also after an earlier give-up
        // of the store with no progress since (plan 71-18, owner decision):
        // it is the last chance to keep the changes, and a store that makes
        // progress within the limit keeps them. With a log that can replay,
        // the rule of 71-18 holds: a wait in the give-up state ends at once,
        // and the log keeps the changes for the next mount.
        let _own = (!self.meta.log_can_replay()).then(storage_engine::OwnStall::enter);
        // Write the content of handles that are still open (e.g. a forced
        // unmount), so the commit below keeps it.
        let mut not_stored: Vec<(u64, i32)> = Vec::new();
        let mut log = Ok(());
        let cells = self.cells.all();
        if !cells.is_empty() {
            // Write out and sync the log before the first finalize, which
            // can wait one stall limit on a busy store: a stop that kills
            // the process in that wait keeps the records of a buffered log
            // (#846 review IN-01). An error shows again below, at a failed
            // finalize; a commit after a good one makes the log moot.
            let _ = self.meta.flush_wal();
        }
        // At a give-up the busy finalize of the last try is not run again:
        // its file goes first to the branch of a failed finalize.
        let given = match mode {
            FinalMode::GaveUp(&FinalBusy::Finalize { ino, .. }) => Some(ino),
            _ => None,
        };
        if let FinalMode::GaveUp(&FinalBusy::Finalize { ino, errno }) = mode
            && let Some(end) = self.finalize_failed(ino, errno, &mut not_stored, &mut log)
        {
            return Ok(FinalStep::Ended(end));
        }
        for cell in cells {
            if Some(cell.ino) == given {
                continue;
            }
            let mut g = self.lock_cell(&cell);
            if g.retired {
                continue;
            }
            // No request runs now: the steps keep the cell locked.
            clear_store_busy();
            let Err(e) = self.finalize_locked(&cell, &mut g) else { continue };
            drop(g);
            if take_store_busy() && matches!(mode, FinalMode::Retried) {
                // A busy store: the try ends with no commit and no keep, and
                // the retry runs the finalize and the commit again (D-14,
                // D-28). Write out and sync the log first (IN-01), so a stop
                // in the pause keeps its records.
                let _ = self.meta.sync_for_replay();
                return Err(FinalBusy::Finalize { ino: cell.ino, errno: e });
            }
            if let Some(end) = self.finalize_failed(cell.ino, e, &mut not_stored, &mut log) {
                return Ok(FinalStep::Ended(end));
            }
        }
        // No handle survives unmount: unlinked-but-open inodes go away now.
        self.reclaim_all_orphans();
        // At a give-up the commit is not made again: its busy result is the
        // error of the branch below.
        let given = match mode {
            FinalMode::GaveUp(FinalBusy::Commit(e)) => Some(e),
            _ => None,
        };
        let made = if given.is_some() { None } else { Some(self.meta.commit()) };
        let e = match (&made, given) {
            (Some(Ok(_)), _) => {
                let _ = self.meta.shutdown_wal();
                let lost = log.err().map(|why| format!("{}: {why}; the final commit keeps all other changes of the mount", lost_text(&not_stored)));
                return Ok(FinalStep::Committed(lost));
            }
            (Some(Err(e)), _) | (None, Some(e)) => e,
            (None, None) => unreachable!("no commit and no given error"),
        };
        if matches!(mode, FinalMode::Retried) && matches!(e, MetaError::Busy { .. }) {
            // The retry pauses next: write out and sync the log first
            // (IN-01), so a stop in the pause keeps its records.
            let _ = self.meta.sync_for_replay();
            let Some(Err(busy)) = made else { unreachable!("a busy commit is an error") };
            return Err(FinalBusy::Commit(busy));
        }
        if not_stored.is_empty() {
            log = self.meta.sync_for_replay();
        }
        // The words of the commit error, one time for both lost ends below
        // (plan 73.1-09: a busy error names the time with no pack upload).
        let commit_error = final_commit_error(e, self.final_limit());
        let failure = match &log {
            // The log stays for the next mount (the default text of the
            // stop report says so), and so does the lease.
            Ok(()) => {
                self.content.keep_lease_at_drop(true);
                return Ok(FinalStep::Ended(FinalEnd::LogKept));
            }
            Err(why) if not_stored.is_empty() => {
                format!("the final commit at the unmount failed ({commit_error}); the changes since the last commit are lost: {why}")
            }
            Err(why) => format!("{}: {why}; the final commit failed too ({commit_error}), so all changes since the last commit are lost", lost_text(&not_stored)),
        };
        eprintln!("[{}][FUSE] destroy: {failure}", ts());
        self.set_final_failure(failure);
        Ok(FinalStep::Ended(FinalEnd::Lost))
    }

    /// The per-WAL branch of #846 for the open file `ino` whose finalize
    /// failed with `e`. `Some` ends the destroy work with its end; `None`
    /// goes on with the other files (no usable log: the file is noted in
    /// `not_stored`).
    fn finalize_failed(&self, ino: u64, e: i32, not_stored: &mut Vec<(u64, i32)>, log: &mut Result<(), metadata::store::NoReplay>) -> Option<FinalEnd> {
        if not_stored.is_empty() {
            *log = self.meta.sync_for_replay();
        }
        if log.is_ok() {
            // No final commit (#846): it would cover the write log, and
            // the bytes of this file are in no commit (a busy store, a
            // store error). The log is now their only copy, and
            // `sync_for_replay` wrote it out and synced it, so the next
            // mount replays it, as after a crash. The other files wait
            // for that replay too: one more finalize can wait one more
            // stall limit and gives nothing.
            eprintln!("[{}][FUSE] destroy: could not store open file inode {}: errno {}; no final commit: the next mount replays the write log", ts(), ino, e);
            self.set_final_failure(format!(
                "the store of open file inode {ino} failed at the unmount (errno {e}); the mount made no final commit; the next mount replays a write log that the mount left; {LEASE_STAYS}"
            ));
            self.content.keep_lease_at_drop(true);
            return Some(FinalEnd::LogKept);
        }
        // No write log can give the bytes back: only the commit keeps
        // the changes of the mount. Store the other files too, then
        // commit all that is stored.
        eprintln!("[{}][FUSE] destroy: could not store open file inode {}: errno {}; its bytes that are not stored are lost", ts(), ino, e);
        not_stored.push((ino, e));
        None
    }
}

/// The files whose bytes were not stored at the destroy, for the message.
fn lost_text(not_stored: &[(u64, i32)]) -> String {
    let files: Vec<String> = not_stored.iter().map(|(ino, e)| format!("inode {ino} (errno {e})")).collect();
    format!("the store of open files failed at the unmount: {}; the bytes of these files that were not stored are lost", files.join(", "))
}

/// The record of [`SliceFsFilesystem::final_failure`]: the words for the
/// user and the busy kind (Plan 71-09).
#[derive(Debug)]
struct FinalFailure {
    /// What the unmount kept and what it lost.
    text: String,
    /// The final unit gave up on a busy store and left the write log.
    busy: bool,
}

/// The steps of the final unit that a try made (D-14 of Phase 71): a later
/// try does not make them again.
#[derive(Default)]
struct FinalDone {
    /// `Some` when the final commit is made and the WAL is shut down. The
    /// inner text names the files whose bytes were lost (no usable log).
    committed: Option<Option<String>>,
}

/// What a busy step of a try of the final unit does (see `final_try`).
#[derive(Clone, Copy)]
enum FinalMode<'a> {
    /// The rule of #846 (`test_destroy`): the per-WAL branch at once.
    Once,
    /// A try of the retry of `shutdown`: the try ends with the busy result.
    Retried,
    /// The retry gave up: the per-WAL branch with this busy result.
    GaveUp(&'a FinalBusy),
}

/// The busy step of a try of the final unit.
#[derive(Debug)]
enum FinalBusy {
    /// The finalize of the open file `ino` met a busy store (`errno`).
    Finalize { ino: u64, errno: i32 },
    /// The final commit met a busy store.
    Commit(MetaError),
    /// The close of the chunk store after the final commit met a busy store.
    Close,
}

/// The words of a final commit that failed with a write log for the next
/// mount (the default text of `mount::StopReport::result`).
pub(crate) const FINAL_COMMIT_FAILED: &str =
    "the final commit at the unmount failed; the head does not hold the last writes of the mount; the next mount replays a write log that the mount left";

/// The busy reason of a final unit that gave up after `limit` with no
/// progress of the store.
fn busy_reason(limit: Duration) -> String {
    format!("the store is busy: it made no progress for {} (no pack upload ended)", limit_words(limit))
}

/// The words of the error `e` of a final commit that was not made, in the
/// record of a lost end (no write log). A busy error gives the time with no
/// pack upload: its stall limit, else `limit` (the limit of the final retry,
/// `final_limit()`, at which the final thread hands back). It does not give
/// the words of a busy error ("the store is busy; try the call again"): the
/// unmount does not try again, and the end is not busy (exit 1). Any other
/// error gives its own text.
fn final_commit_error(e: &MetaError, limit: Duration) -> String {
    match e {
        MetaError::Busy { stall, .. } => format!("no pack upload ended for {}", limit_words(stall.unwrap_or(limit))),
        e => e.to_string(),
    }
}

/// A limit as whole seconds ("60 s"), else as milliseconds ("150 ms").
pub(crate) fn limit_words(limit: Duration) -> String {
    if limit.subsec_nanos() == 0 { format!("{} s", limit.as_secs()) } else { format!("{} ms", limit.as_millis()) }
}

/// How a try of the final unit ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FinalEnd {
    /// The final commit is made and nothing was lost.
    Clean,
    /// No final commit: the write log and the lease stay for the next mount.
    LogKept,
    /// Bytes or changes were lost (no usable log); the record says which.
    Lost,
}

/// The end of the finalize and commit steps of a try.
enum FinalStep {
    /// The final commit is made (and the lost files, if any).
    Committed(Option<String>),
    /// The destroy work ended with no final commit.
    Ended(FinalEnd),
}



#[cfg(test)]
mod tests {
    use super::*;
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use std::time::Instant;
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};
    use tempfile::TempDir;

    /// Plan 73.1-09: a busy error of a final commit that was not made is not
    /// a busy end (the unmount does not try again, and it exits 1). Its words
    /// say that no pack upload ended for the limit (the limit of the wait,
    /// else the limit of the final retry), not "the store is busy; try the
    /// call again". Any other error keeps its text.
    #[test]
    fn stop731_a_busy_final_commit_that_was_not_made_names_the_limit_with_no_upload() {
        let bound = Duration::from_secs(1);
        let hand_back = final_commit_error(&MetaError::busy_unknown(), bound);
        assert_eq!(hand_back, "no pack upload ended for 1 s", "the hand-back at the bound");
        let stall = final_commit_error(&MetaError::busy(Some(Duration::from_millis(150)), None), bound);
        assert_eq!(stall, "no pack upload ended for 150 ms", "the stall of the wait");
        for words in [&hand_back, &stall] {
            assert!(!words.contains("busy") && !words.contains("try the call again"), "{words}");
        }
        let other = MetaError::Corrupted("commit: object sync failed".into());
        assert_eq!(final_commit_error(&other, bound), other.to_string(), "another error keeps its text");
    }

    #[test]
    fn manifest_cache_only_reuses_successful_singletons_by_digest() {
        let (fs, _dir) = fresh_fs();
        let (a, b, root) = (ObjectKey::example(1), ObjectKey::example(2), ObjectKey::example(3));
        assert_eq!(fs.manifest_root(a, || Err(libc::EIO)), Err(libc::EIO));
        assert_eq!(fs.manifest_root(a, || Ok(vec![])), Ok(None));
        assert_eq!(fs.manifest_root(a, || Ok(vec![b, root])), Ok(Some(b)));
        assert!(fs.manifest_roots.lock().is_empty());
        assert_eq!(fs.manifest_root(a, || Ok(vec![root])), Ok(Some(root)));
        assert_eq!(fs.manifest_root(a, || panic!("unexpected second fetch")), Ok(Some(root)));
        assert_eq!(fs.manifest_root(b, || Err(libc::EIO)), Err(libc::EIO));
        for i in 4..=80 {
            fs.manifest_root(ObjectKey::example(i), || Ok(vec![b])).unwrap();
            assert!(fs.manifest_roots.lock().len() <= 64);
        }
        assert_eq!(fs.manifest_root(a, || Err(libc::EIO)), Err(libc::EIO));
    }

    const S_IFDIR_TEST: u32 = 0o040_000;
    const S_IFREG_TEST: u32 = 0o100_000;

    /// Phase 36 review WR-01: the line of a commit names the commit and the
    /// parent link of a new commit object; `crash_load` parses this form.
    #[test]
    fn the_commit_cut_line_names_the_commit_and_its_parent() {
        let (c, p) = (ObjectKey::example(1), ObjectKey::example(2));
        let o = metadata::store::CommitOutcome { root: ObjectKey::example(3), commit: c, new: true, parent: Some(p) };
        assert_eq!(commit_cut_line(7, &o), format!("[commit-cut] finish_ms=7 commit={} parent={}", c.to_hex(), p.to_hex()));
        let o = metadata::store::CommitOutcome { new: false, parent: None, ..o };
        assert_eq!(commit_cut_line(0, &o), format!("[commit-cut] finish_ms=0 commit={} parent=-", c.to_hex()));
    }

    fn fresh_fs() -> (SliceFsFilesystem, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let meta = DictMetadataStore::new(io.clone());
        let fs = SliceFsFilesystem::new(meta, io, None);
        (fs, dir)
    }

    /// The unmount line: the codec counters first (ab.sh and the flusher
    /// test read that prefix), then the buffer counters, on one line.
    #[test]
    fn the_pools_line_shows_the_codecs_and_the_buffers() {
        let (fs, _dir) = fresh_fs();
        let line = fs.pools_line();
        assert!(line.starts_with("pools: compress hits="), "{line}");
        assert!(line.contains(" buffers hits=") && line.contains("held_bytes="), "{line}");
        assert!(!line.contains('\n'), "{line}");
    }

    /// A step in flight that never ends, inside a scope whose deadline has
    /// passed: `wait_step` gives EIO at once, before the stall limit (60 s).
    /// A second wait for a new step token in the same scope also gives EIO:
    /// the store made no progress, and the new token is the start of that
    /// wait, not a change that it saw.
    #[test]
    fn wait_step_ends_at_the_request_deadline() {
        let (fs, _dir) = fresh_fs();
        let cell = FileCell::new(5, &(Arc::new(storage_engine::SystemClock::default()) as Arc<dyn storage_engine::Clock>));
        let mut g = fs.lock_cell(&cell);
        g.stepping = Some(StepToken::default());
        let before = fs.busy_counters().snapshot();
        let by = |n: u64| storage_engine::BusySnapshot { request_deadline: n, ..before };
        {
            let _scope = crate::request::RequestScope::enter(fs.clock(), Duration::ZERO);
            assert_eq!(g.wait_step(), Err(libc::EIO));
            assert_eq!(fs.busy_counters().snapshot(), by(1), "one exit at the deadline counts one request_deadline");
            g.stepping = Some(StepToken::default());
            assert_eq!(g.wait_step(), Err(libc::EIO), "a new step token with no store progress does not move the deadline");
            assert_eq!(fs.busy_counters().snapshot(), by(2));
        }
        g.stepping = None;
        assert_eq!(g.wait_step(), Ok(()), "no step in flight: nothing to wait for");
        assert_eq!(fs.busy_counters().snapshot(), by(2), "a wait with no step counts nothing");
    }

    /// A file system whose content store is on `clock`.
    fn fs_on(dir: &TempDir, clock: Arc<dyn storage_engine::Clock>) -> SliceFsFilesystem {
        let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
        store.clock = clock;
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
        SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None)
    }

    /// A step in flight with no progress, the stall limit of 60 s, and a
    /// request of 10 s on a manual clock: the waiter gets EIO when the
    /// clock passes the request deadline, with no real wait of 10 s.
    #[test]
    fn wait_step_ends_at_the_deadline_of_the_manual_clock() {
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let fs = fs_on(&dir, manual.clone());
        let before = fs.busy_counters().snapshot();
        let cell = FileCell::new(5, &(Arc::new(storage_engine::SystemClock::default()) as Arc<dyn storage_engine::Clock>));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let (fs, cell, manual) = (&fs, &cell, &manual);
            s.spawn(move || {
                let mut g = fs.lock_cell(cell);
                g.stepping = Some(StepToken::default());
                let r = {
                    let _scope = crate::request::RequestScope::enter(manual.clone(), Duration::from_secs(10));
                    // The deadline is set before the clock moves.
                    ready_tx.send(()).unwrap();
                    g.wait_step()
                };
                g.stepping = None;
                tx.send(r).unwrap();
            });
            ready_rx.recv_timeout(Duration::from_secs(10)).expect("the waiter is in its request");
            // The waiter waits on the clock before the clock moves: an
            // advance before its wait would only make the request expired.
            let start = Instant::now();
            while manual.next_deadline() != Some(Duration::from_secs(10)) {
                assert!(start.elapsed() < Duration::from_secs(5), "the step waiter does not wait on the manual clock");
                std::thread::yield_now();
            }
            manual.advance(Duration::from_secs(10));
            let r = rx.recv_timeout(Duration::from_secs(5)).expect("the waiter ends at the deadline of the manual clock");
            assert_eq!(r, Err(libc::EIO));
        });
        // The deadline check comes first: the exit counts request_deadline, not step_wait.
        assert_eq!(fs.busy_counters().snapshot(), storage_engine::BusySnapshot { request_deadline: 1, ..before });
    }

    /// A step token whose count moves every 5 s for 5 rounds (25 s, more
    /// than twice the limit), a stall limit of 10 s and no request scope, on
    /// a manual clock: no exit while it moves. Then no move: EIO exactly
    /// 10 s after the last move, with one `step_wait` and no other count
    /// (review W6).
    #[test]
    fn wait_step_ends_at_the_stall_limit_and_counts_step_wait() {
        const ROUNDS: u32 = 5;
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let fs = fs_on(&dir, manual.clone());
        let (limit, round) = (Duration::from_secs(10), Duration::from_secs(5));
        fs.test_set_stall_limit(limit);
        let before = fs.busy_counters().snapshot();
        let cell = FileCell::new(5, &(Arc::new(storage_engine::SystemClock::default()) as Arc<dyn storage_engine::Clock>));
        let token = StepToken::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let (r, at) = std::thread::scope(|s| {
            let (fs, cell, manual, token) = (&fs, &cell, &manual, &token);
            s.spawn(move || {
                let mut g = fs.lock_cell(cell);
                g.stepping = Some(token.clone());
                let r = g.wait_step();
                g.stepping = None;
                tx.send((r, storage_engine::Clock::now(&**manual))).unwrap();
            });
            // The waiter waits on the clock until `end` (its stall).
            let waits_until = |end: Duration| {
                let start = Instant::now();
                while manual.next_deadline() != Some(end) {
                    assert!(start.elapsed() < Duration::from_secs(5), "the step waiter does not wait until {end:?} on the manual clock");
                    std::thread::yield_now();
                }
            };
            waits_until(limit);
            for n in 1..=ROUNDS {
                manual.advance(round);
                token.progress.fetch_add(1, Ordering::Relaxed);
                // The waiter saw the move: its stall starts again now.
                waits_until(round * n + limit);
                assert_eq!(fs.busy_counters().snapshot(), before, "round {n} moved the step: no exit, no count");
            }
            manual.advance(limit - Duration::from_nanos(1));
            assert!(rx.try_recv().is_err(), "no exit before the limit after the last move");
            manual.advance(Duration::from_nanos(1));
            rx.recv_timeout(Duration::from_secs(5)).expect("the waiter ends at the stall limit")
        });
        assert_eq!(r, Err(libc::EIO));
        assert_eq!(at, round * ROUNDS + limit, "EIO exactly the stall limit after the last move");
        assert_eq!(fs.busy_counters().snapshot(), storage_engine::BusySnapshot { step_wait: before.step_wait + 1, ..before });
    }

    /// A store clock that passes each call to a `ManualClock`. When armed for
    /// a thread, a count and a time, it adds 1 to the count inside the first
    /// `now()` of that thread at or after that time outside a wait in slices,
    /// before it gives the time: a move of the step between the read of the
    /// step token and the read of the clock of the check of the turn. (The
    /// wait of the step reads the clock in its slice scope too, and then ends
    /// by the time; its own condition reads the token again, so a move there
    /// is seen by any check.)
    struct MoveInNow {
        clock: Arc<storage_engine::ManualClock>,
        armed: std::sync::Mutex<Option<(std::thread::ThreadId, Arc<AtomicU64>, Duration)>>,
        in_wait: std::sync::Mutex<std::collections::HashSet<std::thread::ThreadId>>,
    }

    impl storage_engine::Clock for MoveInNow {
        fn now(&self) -> Duration {
            let mut armed = self.armed.lock().unwrap();
            if let Some((id, count, at)) = armed.as_ref()
                && *id == std::thread::current().id()
                && !self.in_wait.lock().unwrap().contains(id)
                && storage_engine::Clock::now(&*self.clock) >= *at
            {
                count.fetch_add(1, Ordering::AcqRel);
                *armed = None;
            }
            drop(armed);
            storage_engine::Clock::now(&*self.clock)
        }
        fn sleep(&self, d: Duration) {
            storage_engine::Clock::sleep(&*self.clock, d);
        }
        fn slice(&self, left: Duration, s: storage_engine::InScope) -> Duration {
            self.in_wait.lock().unwrap().insert(std::thread::current().id());
            self.clock.slice(left, s)
        }
        fn wait_ends(&self, s: storage_engine::InScope) {
            self.in_wait.lock().unwrap().remove(&std::thread::current().id());
            self.clock.wait_ends(s);
        }
        fn track(&self, name: &str) -> Option<Box<dyn storage_engine::LoopTrack>> {
            self.clock.track(name)
        }
    }

    /// On a panic of the test thread, it moves the manual clock on, so that a
    /// step waiter on that clock ends by its stall: the scope of the test
    /// then ends and the test fails, and does not hang.
    struct EndWaitOnPanic<'a>(&'a storage_engine::ManualClock, Duration);

    impl Drop for EndWaitOnPanic<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.0.advance(self.1);
            }
        }
    }

    /// #853: the step wait reads the step token in the snapshot of its check
    /// (`Patience::check_with`). The step moves between the read of the token
    /// and the read of the clock of the turn at the stall limit: the move came
    /// before that time, so the wait goes on and ends with EIO exactly the
    /// stall limit after the move, not at the first limit.
    #[test]
    fn wait_step_sees_a_move_of_the_step_between_its_reads_of_the_token_and_the_clock() {
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let clock = Arc::new(MoveInNow { clock: manual.clone(), armed: std::sync::Mutex::new(None), in_wait: Default::default() });
        let fs = fs_on(&dir, clock.clone());
        let limit = Duration::from_secs(10);
        fs.test_set_stall_limit(limit);
        let before = fs.busy_counters().snapshot();
        let cell = FileCell::new(5, &(Arc::new(storage_engine::SystemClock::default()) as Arc<dyn storage_engine::Clock>));
        let token = StepToken::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let (r, at) = std::thread::scope(|s| {
            let (fs, cell, manual, token) = (&fs, &cell, &manual, &token);
            let waiter = s.spawn(move || {
                let mut g = fs.lock_cell(cell);
                g.stepping = Some(token.clone());
                let r = g.wait_step();
                g.stepping = None;
                tx.send((r, storage_engine::Clock::now(&**manual))).unwrap();
            });
            let _end = EndWaitOnPanic(manual, limit * 3);
            // The waiter waits on the clock until `end` (its stall); an exit
            // of the waiter before that is the failure of the test.
            let waits_until = |end: Duration| {
                let start = Instant::now();
                while manual.next_deadline() != Some(end) {
                    if let Ok((r, at)) = rx.try_recv() {
                        panic!("the step waiter gave {r:?} at {at:?}: it missed the move of the step that came before the time it read");
                    }
                    assert!(start.elapsed() < Duration::from_secs(5), "the step waiter does not wait until {end:?} on the manual clock");
                    std::thread::yield_now();
                }
            };
            waits_until(limit);
            *clock.armed.lock().unwrap() = Some((waiter.thread().id(), Arc::clone(&token.progress), limit));
            manual.advance(limit);
            // The advance settles at the read of the wait; the check of the
            // turn reads the clock after that wait ended by the time.
            let start = Instant::now();
            while clock.armed.lock().unwrap().is_some() {
                assert!(start.elapsed() < Duration::from_secs(5), "the check of the turn at the limit did not read the clock");
                std::thread::yield_now();
            }
            waits_until(limit + limit);
            manual.advance(limit - Duration::from_nanos(1));
            assert!(rx.try_recv().is_err(), "no exit before the limit after the move");
            manual.advance(Duration::from_nanos(1));
            rx.recv_timeout(Duration::from_secs(5)).expect("the waiter ends at the stall limit")
        });
        assert_eq!(r, Err(libc::EIO));
        assert_eq!(at, limit + limit, "EIO exactly the stall limit after the move");
        assert_eq!(fs.busy_counters().snapshot(), storage_engine::BusySnapshot { step_wait: before.step_wait + 1, ..before });
    }

    /// With the gate held exclusive by another thread, a reader in a scope
    /// whose deadline has passed gets `Err(EIO)` and does not block. With no
    /// scope, and after the other thread releases, it gets the gate.
    #[test]
    fn the_gate_wait_ends_at_the_request_deadline() {
        let (fs, _dir) = fresh_fs();
        let before = fs.busy_counters().snapshot();
        let held = std::sync::Barrier::new(2);
        let release = std::sync::Barrier::new(2);
        std::thread::scope(|sc| {
            sc.spawn(|| {
                let _x = fs.gate_exclusive();
                held.wait();
                release.wait();
            });
            held.wait();
            {
                let _scope = crate::request::RequestScope::enter(fs.clock(), Duration::ZERO);
                assert_eq!(fs.gate_shared_bounded().err(), Some(libc::EIO));
                assert!(chunk_store::sync::rank::held().is_empty(), "the failed wait left no rank entry");
            }
            release.wait();
        });
        let failed = fs.busy_counters().snapshot();
        assert_eq!(failed.gate_deadline, before.gate_deadline + 1, "the failed wait counts once");
        assert!(fs.gate_shared_bounded().is_ok(), "no scope, the gate is free");
        let after = fs.busy_counters().snapshot();
        assert_eq!(after, failed, "a wait that ends with the gate counts nothing");
        assert_eq!(after, storage_engine::BusySnapshot { gate_deadline: 1, ..Default::default() }, "no other source counted");
    }

    #[test]
    fn test_inode_to_file_attr_directory() {
        let meta = InodeMeta::new_directory(1, 0, 0, S_IFDIR_TEST | 0o755);
        let attr = inode_to_file_attr(&meta);
        assert_eq!(attr.kind, FileType::Directory);
        assert_eq!(attr.perm, 0o755);
        assert_eq!(attr.ino, INodeNo(1));
    }

    #[test]
    fn test_inode_to_file_attr_regular_file() {
        let meta = InodeMeta::new_file(2, 1000, 1000, S_IFREG_TEST | 0o644);
        let attr = inode_to_file_attr(&meta);
        assert_eq!(attr.kind, FileType::RegularFile);
        assert_eq!(attr.perm, 0o644);
        assert_eq!(attr.ino, INodeNo(2));
    }

    #[test]
    fn test_meta_error_to_errno() {
        use slicefs_traits::metadata::MetaError;
        assert_eq!(meta_error_to_errno(&MetaError::NotFound(0)), libc::ENOENT);
        assert_eq!(meta_error_to_errno(&MetaError::AlreadyExists(0)), libc::EEXIST);
        assert_eq!(meta_error_to_errno(&MetaError::NotADirectory(0)), libc::ENOTDIR);
        assert_eq!(meta_error_to_errno(&MetaError::IsADirectory(0)), libc::EISDIR);
        assert_eq!(meta_error_to_errno(&MetaError::Corrupted("x".into())), libc::EIO);
    }

    #[test]
    fn test_getattr_root_is_directory() {
        let (fs, _dir) = fresh_fs();
        let meta = fs.meta.get_inode(1).unwrap();
        let attr = inode_to_file_attr(&meta);
        assert_eq!(attr.ino, INodeNo(1));
        assert_eq!(attr.kind, FileType::Directory);
    }

    #[test]
    fn test_lookup_nonexistent_returns_notfound() {
        let (fs, _dir) = fresh_fs();
        let result = fs.meta.lookup(1, "nonexistent_file");
        assert!(result.is_err());
        let errno = meta_error_to_errno(&result.unwrap_err());
        assert_eq!(errno, libc::ENOENT);
    }

    #[test]
    fn test_readdir_root_contains_dot_entries() {
        let (fs, _dir) = fresh_fs();
        let entries = fs.meta.list_directory(1).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"."), "root must contain '.'");
        assert!(names.contains(&".."), "root must contain '..'");
    }

    #[test]
    fn test_read_returns_correct_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let content = b"hello, SliceFS content!";
        // Write content into the chunk store

        let meta_store = DictMetadataStore::new(io.clone());
        let file_meta = InodeMeta::new_file(0, 0, 0, S_IFREG_TEST | 0o644);
        let ino = meta_store.create_inode(&file_meta).unwrap();
        meta_store.link(1, "testfile", ino).unwrap();

        let fs = SliceFsFilesystem::new(meta_store, io.clone(), None);
        let root_key = content::put_all(fs.content(), content).unwrap();
        fs.meta.set_manifest(ino, &[root_key]).unwrap();

        let manifest = fs.meta.get_manifest(ino).unwrap();
        assert!(!manifest.is_empty());

        let bytes = fs.read_content(&manifest[0]).unwrap();

        assert_eq!(bytes, content);
    }

    #[test]
    fn test_read_with_offset() {
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let content = b"hello, SliceFS offset test!";

        let meta_store = DictMetadataStore::new(io.clone());
        let file_meta = InodeMeta::new_file(0, 0, 0, S_IFREG_TEST | 0o644);
        let ino = meta_store.create_inode(&file_meta).unwrap();

        let fs = SliceFsFilesystem::new(meta_store, io.clone(), None);
        let root_key = content::put_all(fs.content(), content).unwrap();
        fs.meta.set_manifest(ino, &[root_key]).unwrap();

        let manifest = fs.meta.get_manifest(ino).unwrap();
        let bytes = fs.read_content(&manifest[0]).unwrap();
        let offset = 7usize;
        let bytes_from_offset = &bytes[offset..];

        assert_eq!(bytes_from_offset, &content[offset..]);
    }

    #[test]
    fn test_statfs_files_not_hardcoded() {
        // statfs files field should reflect actual inode count, not hardcoded 1_000_000.
        // Fresh store has 1 inode (root), so inode_count() == 1 != 1_000_000.
        let dir = tempfile::TempDir::new().unwrap();
        let io = Arc::new(std::sync::Mutex::new(
            metadata::store_io::StoreIo::open(dir.path()).unwrap(),
        ));
        let meta = metadata::store::DictMetadataStore::new(io.clone());
        let fs = super::SliceFsFilesystem::new(
            meta,
            io,
            Some(dir.path().to_path_buf()),
        );
        let (_blocks, _bfree, _bavail, files, _ffree, _bsize) = fs.test_statfs_values();
        assert_ne!(files, 1_000_000, "files must not be hardcoded 1_000_000");
        assert_eq!(files, 1, "fresh store files must equal inode_count (1)");
    }

    // ── fresh_fs_with_store: helper that sets store_path ─────────────────────

    fn fresh_fs_with_store() -> (SliceFsFilesystem, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let meta = DictMetadataStore::new(io.clone());
        let fs = SliceFsFilesystem::new(meta, io, Some(dir.path().to_path_buf()));
        (fs, dir)
    }

    // ── test_getattr ─────────────────────────────────────────────────────────

    #[test]
    fn test_getattr_root_returns_directory() {
        let (fs, _dir) = fresh_fs();
        let meta = fs.test_getattr(1).unwrap();
        assert_eq!(meta.ino, 1);
        assert_ne!(meta.mode & S_IFDIR, 0);
    }

    #[test]
    fn test_getattr_nonexistent_returns_not_found() {
        let (fs, _dir) = fresh_fs();
        let result = fs.test_getattr(999);
        assert!(result.is_err());
    }

    #[test]
    fn test_getattr_created_file() {
        let (fs, _dir) = fresh_fs();
        let (ino, _fh) = fs.test_create(1, "hello.txt", 0o644, 0, 1000, 1000).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.uid, 1000);
        assert_eq!(meta.gid, 1000);
        assert_ne!(meta.mode & S_IFREG, 0);
    }

    // ── test_lookup ──────────────────────────────────────────────────────────

    #[test]
    fn test_lookup_dot_returns_self() {
        let (fs, _dir) = fresh_fs();
        let (ino, meta) = fs.test_lookup(1, ".").unwrap();
        assert_eq!(ino, 1);
        assert_ne!(meta.mode & S_IFDIR, 0);
    }

    #[test]
    fn test_lookup_created_file() {
        let (fs, _dir) = fresh_fs();
        let (created_ino, _fh) = fs.test_create(1, "myfile", 0o644, 0, 0, 0).unwrap();
        let (found_ino, meta) = fs.test_lookup(1, "myfile").unwrap();
        assert_eq!(found_ino, created_ino);
        assert_ne!(meta.mode & S_IFREG, 0);
    }

    #[test]
    fn test_lookup_nonexistent_returns_enoent() {
        let (fs, _dir) = fresh_fs();
        let err = fs.test_lookup(1, "no_such_file").unwrap_err();
        assert_eq!(err, libc::ENOENT);
    }

    // ── test_readdir ─────────────────────────────────────────────────────────

    #[test]
    fn test_readdir_root_has_dot_dotdot() {
        let (fs, _dir) = fresh_fs();
        let entries = fs.test_readdir(1, 0).unwrap();
        let names: Vec<&str> = entries.iter().map(|(_, _, n)| n.as_str()).collect();
        assert!(names.contains(&"."));
        assert!(names.contains(&".."));
    }

    #[test]
    fn test_readdir_after_create() {
        let (fs, _dir) = fresh_fs();
        fs.test_create(1, "alpha", 0o644, 0, 0, 0).unwrap();
        fs.test_create(1, "beta", 0o644, 0, 0, 0).unwrap();
        let entries = fs.test_readdir(1, 0).unwrap();
        let names: Vec<&str> = entries.iter().map(|(_, _, n)| n.as_str()).collect();
        assert!(names.contains(&"alpha"));
        assert!(names.contains(&"beta"));
    }

    #[test]
    fn test_readdir_with_offset_skips_entries() {
        let (fs, _dir) = fresh_fs();
        fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
        let all = fs.test_readdir(1, 0).unwrap();
        let skipped = fs.test_readdir(1, 1).unwrap();
        assert_eq!(skipped.len(), all.len() - 1);
    }

    // A readdir reply is filled from the streamed scan: from an entry
    // index, in name byte order, each entry with the offset of the next,
    // and the scan stops when the reply is full (`Break`).
    #[test]
    fn readdir_streams_from_an_offset_until_the_reply_is_full() {
        let (fs, _dir) = fresh_fs();
        for n in ["c", "a", "b", "d"] {
            fs.test_create(1, n, 0o644, 0, 0, 0).unwrap();
        }
        let page = |offset: u64, room: usize| {
            let mut got = Vec::new();
            fs.readdir_entries(1, offset, &mut |_, _, name, next| {
                if got.len() == room {
                    return ControlFlow::Break(());
                }
                got.push((String::from_utf8(name.to_vec()).unwrap(), next));
                ControlFlow::Continue(())
            })
            .unwrap();
            got
        };
        let all = page(0, usize::MAX);
        let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, [".", "..", "a", "b", "c", "d"]);
        let offsets: Vec<u64> = all.iter().map(|(_, o)| *o).collect();
        assert_eq!(offsets, [1, 2, 3, 4, 5, 6]);
        // Pages of two, each resumed at the offset of its last entry.
        let mut resumed = Vec::new();
        let mut at = 0;
        loop {
            let p = page(at, 2);
            let Some((_, last)) = p.last() else { break };
            at = *last;
            resumed.extend(p);
        }
        assert_eq!(resumed, all);
        assert!(page(6, 2).is_empty(), "past the end");
    }

    // Review 26 B-WR-01: pages of one directory handle, with names removed
    // and created between the pages (before the cursor, the cursor's own
    // name, after it): every name that did not change comes exactly once.
    #[test]
    fn readdir_pages_give_each_unchanged_name_once_across_changes() {
        let (fs, _dir) = fresh_fs();
        let names: Vec<String> = (0..30).map(|i| format!("n{i:02}")).collect();
        for n in &names {
            fs.test_create(1, n, 0o644, 0, 0, 0).unwrap();
        }
        let fh = fs.alloc_dir_handle();
        let page = |offset: u64| {
            let mut got: Vec<(String, u64)> = Vec::new();
            fs.readdir_handle(1, fh, offset, &mut |_, _, name, next| {
                if got.len() == 4 {
                    return ControlFlow::Break(());
                }
                got.push((String::from_utf8(name.to_vec()).unwrap(), next));
                ControlFlow::Continue(())
            })
            .unwrap();
            got
        };
        let (mut seen, mut removed) = (Vec::new(), HashSet::new());
        let mut at = 0;
        for round in 0.. {
            let p = page(at);
            let Some((last, next)) = p.last().cloned() else { break };
            at = next;
            seen.extend(p.into_iter().map(|(n, _)| n));
            match round % 3 {
                // A name before the cursor (seen already).
                0 => {
                    let n = seen.iter().find(|n| n.starts_with('n') && !removed.contains(*n) && **n != last).cloned();
                    if let Some(n) = n {
                        fs.simulate_unlink(1, &n).unwrap();
                        removed.insert(n);
                    }
                }
                // The cursor's own name.
                1 if last.starts_with('n') => {
                    fs.simulate_unlink(1, &last).unwrap();
                    removed.insert(last);
                }
                // A new name before the cursor and one after it.
                _ => {
                    for n in [format!("a{round:02}"), format!("z{round:02}")] {
                        fs.test_create(1, &n, 0o644, 0, 0, 0).unwrap();
                    }
                }
            }
        }
        assert!(removed.len() >= 4, "the test removed names: {removed:?}");
        for n in [".", ".."].into_iter().map(String::from).chain(names.into_iter().filter(|n| !removed.contains(n))) {
            assert_eq!(seen.iter().filter(|s| **s == n).count(), 1, "{n} in {seen:?}");
        }
    }

    // The kernel can use only a part of a reply and ask again at the offset
    // of the last entry it used: the cursor resumes there too.
    #[test]
    fn readdir_resumes_inside_the_last_reply() {
        let (fs, _dir) = fresh_fs();
        for n in ["a", "b", "c", "d", "e", "f"] {
            fs.test_create(1, n, 0o644, 0, 0, 0).unwrap();
        }
        let fh = fs.alloc_dir_handle();
        let page = |offset: u64| {
            let mut got: Vec<(String, u64)> = Vec::new();
            fs.readdir_handle(1, fh, offset, &mut |_, _, name, next| {
                if got.len() == 4 {
                    return ControlFlow::Break(());
                }
                got.push((String::from_utf8(name.to_vec()).unwrap(), next));
                ControlFlow::Continue(())
            })
            .unwrap();
            got
        };
        let first = page(0);
        assert_eq!(first.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), [".", "..", "a", "b"]);
        // Only `.`, `..` and `a` were used; then `a` goes.
        fs.simulate_unlink(1, "a").unwrap();
        let next = page(first[2].1);
        assert_eq!(next.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["b", "c", "d", "e"]);
    }

    #[test]
    fn test_readdir_nonexistent_dir() {
        let (fs, _dir) = fresh_fs();
        let result = fs.test_readdir(999, 0);
        assert!(result.is_err(), "readdir on non-existent ino should fail");
    }

    #[test]
    fn test_readdir_shows_correct_file_types() {
        let (fs, _dir) = fresh_fs();
        fs.test_create(1, "file.txt", 0o644, 0, 0, 0).unwrap();
        fs.simulate_mkdir(1, "subdir", 0o755, 0, 0, 0).unwrap();
        fs.simulate_symlink(1, "link", "/tmp", 0, 0).unwrap();
        let entries = fs.test_readdir(1, 0).unwrap();
        let file_entry = entries.iter().find(|(_, _, n)| n == "file.txt").unwrap();
        assert_eq!(file_entry.1, FileType::RegularFile);
        let dir_entry = entries.iter().find(|(_, _, n)| n == "subdir").unwrap();
        assert_eq!(dir_entry.1, FileType::Directory);
        let link_entry = entries.iter().find(|(_, _, n)| n == "link").unwrap();
        assert_eq!(link_entry.1, FileType::Symlink);
    }

    // ── test_open ────────────────────────────────────────────────────────────

    #[test]
    fn test_open_rdonly() {
        let (fs, _dir) = fresh_fs();
        let (ino, _fh) = fs.test_create(1, "f.txt", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, _fh);
        let (fh, is_write) = fs.test_open(ino, libc::O_RDONLY).unwrap();
        assert!(!is_write);
        assert!(fh > 0);
    }

    #[test]
    fn test_open_wronly() {
        let (fs, _dir) = fresh_fs();
        let (ino, _fh) = fs.test_create(1, "f.txt", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, _fh);
        let (fh, is_write) = fs.test_open(ino, libc::O_WRONLY).unwrap();
        assert!(is_write);
        assert!(fh > 0);
    }

    #[test]
    fn test_open_rdwr() {
        let (fs, _dir) = fresh_fs();
        let (ino, _fh) = fs.test_create(1, "f.txt", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, _fh);
        let (_fh2, is_write) = fs.test_open(ino, libc::O_RDWR).unwrap();
        assert!(is_write);
    }

    #[test]
    fn test_open_with_trunc() {
        let (fs, _dir) = fresh_fs();
        // Create file and write content
        let (ino, fh) = fs.test_create(1, "f.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello world").unwrap();
        fs.test_release(ino, fh).unwrap();
        // Open with O_TRUNC
        let (fh2, _) = fs.test_open(ino, libc::O_WRONLY | libc::O_TRUNC).unwrap();
        // Size should be 0 after truncation
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.size, 0);
        fs.test_release(ino, fh2).unwrap();
    }

    // ── test_getxattr / test_setxattr / test_listxattr / test_removexattr ────

    #[test]
    fn test_xattr_set_get_list_remove() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, fh);

        // Set
        fs.test_setxattr(ino, "user.key", b"value").unwrap();

        // Get
        let val = fs.test_getxattr(ino, "user.key").unwrap();
        assert_eq!(val, b"value");

        // List
        let list = fs.test_listxattr(ino).unwrap();
        assert!(!list.is_empty());
        // Should contain "user.key\0"
        let expected = b"user.key\0";
        assert!(list.windows(expected.len()).any(|w| w == expected));

        // Remove
        fs.test_removexattr(ino, "user.key").unwrap();

        // Get after remove should fail
        let err = fs.test_getxattr(ino, "user.key").unwrap_err();
        assert_eq!(err, libc::ENODATA);
    }

    #[test]
    fn test_getxattr_nonexistent_attr() {
        let (fs, _dir) = fresh_fs();
        let err = fs.test_getxattr(1, "user.nonexistent").unwrap_err();
        assert_eq!(err, libc::ENODATA);
    }

    #[test]
    fn test_listxattr_empty() {
        let (fs, _dir) = fresh_fs();
        let buf = fs.test_listxattr(1).unwrap();
        assert_eq!(buf.len(), 0);
    }

    // ── test_setattr ─────────────────────────────────────────────────────────

    #[test]
    fn test_setattr_mode() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, fh);
        let meta = fs.test_setattr(ino, Some(0o755), None, None, None, None, None).unwrap();
        assert_eq!(meta.mode & 0o7777, 0o755);
    }

    #[test]
    fn test_setattr_uid_gid() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, fh);
        let meta = fs.test_setattr(ino, None, Some(500), Some(600), None, None, None).unwrap();
        assert_eq!(meta.uid, 500);
        assert_eq!(meta.gid, 600);
    }

    #[test]
    fn test_setattr_mtime() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, fh);
        let meta = fs.test_setattr(ino, None, None, None, None, None, Some((12345, 678))).unwrap();
        assert_eq!(meta.mtime_sec, 12345);
        assert_eq!(meta.mtime_nsec, 678);
    }

    #[test]
    fn test_setattr_size_truncate_closed_file() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello world").unwrap();
        fs.test_release(ino, fh).unwrap();
        // Truncate to 5 bytes
        let meta = fs.test_setattr(ino, None, None, None, Some(5), None, None).unwrap();
        assert_eq!(meta.size, 5);
        // Read back
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"hello");
    }

    #[test]
    fn test_sequential_chunked_read_of_large_file() {
        let (fs, _dir) = fresh_fs();
        let data: Vec<u8> = (0..1_500_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        let (ino, fh) = fs.test_create(1, "big", 0o644, 0, 0, 0).unwrap();
        for (i, c) in data.chunks(65536).enumerate() {
            fs.test_write(fh, (i * 65536) as u64, c).unwrap();
        }
        // Read while the write handle is open (streaming snapshot root).
        assert_eq!(fs.test_read(ino, 1_000_000, 10).unwrap(), &data[1_000_000..1_000_010]);
        fs.test_release(ino, fh).unwrap();
        let mut out = Vec::new();
        loop {
            let chunk = fs.test_read(ino, out.len() as u64, 131072).unwrap();
            if chunk.is_empty() { break; }
            out.extend(chunk);
        }
        assert_eq!(out, data);
        // Backwards seek after the sequential pass.
        assert_eq!(fs.test_read(ino, 7, 5).unwrap(), &data[7..12]);
    }

    #[test]
    fn test_read_sees_new_content_after_rewrite() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"first version").unwrap();
        fs.test_release(ino, fh).unwrap();
        assert_eq!(fs.test_read(ino, 0, 5).unwrap(), b"first");
        let fh = fs.test_open(ino, libc::O_WRONLY | libc::O_TRUNC).unwrap().0;
        fs.test_write(fh, 0, b"second").unwrap();
        fs.test_release(ino, fh).unwrap();
        assert_eq!(fs.test_read(ino, 0, 100).unwrap(), b"second");
    }

    #[test]
    fn test_setattr_size_beyond_max_returns_efbig() {
        // pjdfstest truncate/12: a huge length must fail with EFBIG, not abort the daemon.
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hi").unwrap();
        assert_eq!(fs.test_setattr_size(ino, Some(fh), 999_999_999_999_999), Err(libc::EFBIG));
        fs.test_release(ino, fh).unwrap();
        assert_eq!(fs.test_setattr_size(ino, None, 999_999_999_999_999), Err(libc::EFBIG));
        assert_eq!(fs.test_read(ino, 0, 100).unwrap(), b"hi");
    }

    #[test]
    fn test_write_beyond_max_returns_efbig() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hi").unwrap();
        assert_eq!(fs.test_write(fh, 999_999_999_999_999, b"x"), Err(libc::EFBIG));
        // The handle is still usable after the rejected write.
        assert_eq!(fs.test_write(fh, 2, b"!"), Ok(1));
        fs.test_release(ino, fh).unwrap();
        assert_eq!(fs.test_read(ino, 0, 100).unwrap(), b"hi!");
    }

    #[test]
    fn test_setattr_size_extend_closed_file() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hi").unwrap();
        fs.test_release(ino, fh).unwrap();
        // Extend to 10 bytes
        let meta = fs.test_setattr(ino, None, None, None, Some(10), None, None).unwrap();
        assert_eq!(meta.size, 10);
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(data.len(), 10);
        assert_eq!(&data[0..2], b"hi");
        // Extended region should be zero-filled
        assert!(data[2..].iter().all(|&b| b == 0));
    }

    #[test]
    fn test_setattr_size_truncate_to_zero_closed_file() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"data").unwrap();
        fs.test_release(ino, fh).unwrap();
        let meta = fs.test_setattr(ino, None, None, None, Some(0), None, None).unwrap();
        assert_eq!(meta.size, 0);
    }

    #[test]
    fn test_setattr_size_with_open_fh_streaming() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello world").unwrap();
        // Truncate while handle is open (streaming mode)
        fs.test_setattr_size(ino, Some(fh), 5).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.size, 5);
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"hello");
    }

    #[test]
    fn test_setattr_size_zero_with_open_fh_streaming() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"data").unwrap();
        fs.test_setattr_size(ino, Some(fh), 0).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.size, 0);
        fs.test_release(ino, fh).unwrap();
    }

    #[test]
    fn test_setattr_mode_preserves_type_bits() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, fh);
        fs.test_setattr_mode(ino, 0o777).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        // Type bits should still be S_IFREG
        assert_ne!(meta.mode & S_IFREG, 0);
        assert_eq!(meta.mode & 0o7777, 0o777);
    }

    #[test]
    fn test_setattr_uid_gid_separate() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, fh);
        // Set only uid
        fs.test_setattr_uid_gid(ino, Some(42), None).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.uid, 42);
        assert_eq!(meta.gid, 0);
        // Set only gid
        fs.test_setattr_uid_gid(ino, None, Some(99)).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.uid, 42);
        assert_eq!(meta.gid, 99);
    }

    #[test]
    fn test_setattr_mtime_specific() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let _ = fs.test_release(ino, fh);
        fs.test_setattr_mtime(ino, 999, 123).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.mtime_sec, 999);
        assert_eq!(meta.mtime_nsec, 123);
    }

    // ── test_create / test_mknod ─────────────────────────────────────────────

    #[test]
    fn test_create_allocates_unique_inos() {
        let (fs, _dir) = fresh_fs();
        let (ino1, fh1) = fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
        let (ino2, fh2) = fs.test_create(1, "b", 0o644, 0, 0, 0).unwrap();
        assert_ne!(ino1, ino2);
        assert_ne!(fh1, fh2);
    }

    #[test]
    fn test_create_duplicate_name_fails() {
        let (fs, _dir) = fresh_fs();
        fs.test_create(1, "dup", 0o644, 0, 0, 0).unwrap();
        let err = fs.test_create(1, "dup", 0o644, 0, 0, 0).unwrap_err();
        assert_eq!(err, libc::EEXIST);
    }

    #[test]
    fn test_create_applies_umask() {
        let (fs, _dir) = fresh_fs();
        let (ino, _fh) = fs.test_create(1, "f", 0o666, 0o022, 0, 0).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.mode & 0o7777, 0o644);
    }

    #[test]
    fn test_mknod_creates_file_without_fh() {
        let (fs, _dir) = fresh_fs();
        let ino = fs.test_mknod(1, "node", S_IFREG_TEST | 0o644, 0, 0, 0).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_ne!(meta.mode & S_IFREG, 0);
    }

    #[test]
    fn test_mknod_char_device_succeeds() {
        let (fs, _dir) = fresh_fs();
        // S_IFCHR = 0o020_000
        let (_ino, meta) = fs.test_mknod_rdev(1, "chardev", 0o020_000 | 0o644, 7, 0, 0, 0).unwrap();
        assert_eq!(meta.rdev, 7);
    }

    // ── test_write / test_read pipeline ──────────────────────────────────────

    #[test]
    fn test_write_read_roundtrip() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let n = fs.test_write(fh, 0, b"hello").unwrap();
        assert_eq!(n, 5);
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"hello");
    }

    #[test]
    fn test_write_sequential_multiple() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"aaa").unwrap();
        fs.test_write(fh, 3, b"bbb").unwrap();
        fs.test_write(fh, 6, b"ccc").unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"aaabbbccc");
    }

    #[test]
    fn test_write_nonsequential_triggers_buffered_fallback() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello").unwrap();
        // Non-sequential write at offset 10 (gap)
        fs.test_write(fh, 10, b"world").unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(data.len(), 15);
        assert_eq!(&data[0..5], b"hello");
        assert_eq!(&data[10..15], b"world");
    }

    #[test]
    fn test_write_bad_fh_returns_ebadf() {
        let (fs, _dir) = fresh_fs();
        let err = fs.test_write(99999, 0, b"test").unwrap_err();
        assert_eq!(err, libc::EBADF);
    }

    #[test]
    fn test_read_empty_file() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "empty", 0o644, 0, 0, 0).unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(data.len(), 0);
    }

    #[test]
    fn test_read_with_offset_and_size() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"abcdefghij").unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 3, 4).unwrap();
        assert_eq!(&data, b"defg");
    }

    #[test]
    fn test_read_beyond_eof_returns_empty() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"short").unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 100, 50).unwrap();
        assert_eq!(data.len(), 0);
    }

    // ── test_release ─────────────────────────────────────────────────────────

    #[test]
    fn test_release_nonexistent_fh_is_ok() {
        let (fs, _dir) = fresh_fs();
        // Releasing a non-existent fh should succeed (already closed)
        fs.test_release(1, 99999).unwrap();
    }

    #[test]
    fn test_release_empty_file_no_existing_content() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        // Release without writing anything
        fs.test_release(ino, fh).unwrap();
        // Should have empty manifest
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(data.len(), 0);
    }

    // ── test_fsync ───────────────────────────────────────────────────────────

    #[test]
    fn test_fsync_commits_data() {
        let (fs, _dir) = fresh_fs_with_store();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"synced data").unwrap();
        fs.test_fsync(ino, fh).unwrap();
        // Data should be readable even though handle is still open
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"synced data");
        fs.test_release(ino, fh).unwrap();
    }

    #[test]
    fn test_fsync_noop_for_readonly_handle() {
        let (fs, _dir) = fresh_fs();
        // fsync on a non-existent fh should be a no-op
        fs.test_fsync(1, 99999).unwrap();
    }

    #[test]
    fn test_fsync_then_write_then_release() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"part1").unwrap();
        fs.test_fsync(ino, fh).unwrap();
        fs.test_write(fh, 5, b"part2").unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"part1part2");
    }

    // ── simulate_mkdir / simulate_rmdir ──────────────────────────────────────

    #[test]
    fn test_mkdir_creates_directory() {
        let (fs, _dir) = fresh_fs();
        let ino = fs.simulate_mkdir(1, "subdir", 0o755, 0, 0, 0).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_ne!(meta.mode & S_IFDIR, 0);
    }

    #[test]
    fn test_mkdir_duplicate_fails() {
        let (fs, _dir) = fresh_fs();
        fs.simulate_mkdir(1, "subdir", 0o755, 0, 0, 0).unwrap();
        let err = fs.simulate_mkdir(1, "subdir", 0o755, 0, 0, 0).unwrap_err();
        assert_eq!(err, libc::EEXIST);
    }

    #[test]
    fn test_rmdir_empty_directory() {
        let (fs, _dir) = fresh_fs();
        fs.simulate_mkdir(1, "subdir", 0o755, 0, 0, 0).unwrap();
        fs.simulate_rmdir(1, "subdir").unwrap();
        let err = fs.test_lookup(1, "subdir").unwrap_err();
        assert_eq!(err, libc::ENOENT);
    }

    #[test]
    fn test_rmdir_nonempty_fails() {
        let (fs, _dir) = fresh_fs();
        let dir_ino = fs.simulate_mkdir(1, "subdir", 0o755, 0, 0, 0).unwrap();
        fs.test_create(dir_ino, "file", 0o644, 0, 0, 0).unwrap();
        let err = fs.simulate_rmdir(1, "subdir").unwrap_err();
        assert_eq!(err, libc::ENOTEMPTY);
    }

    #[test]
    fn test_rmdir_non_directory_fails() {
        let (fs, _dir) = fresh_fs();
        fs.test_create(1, "file", 0o644, 0, 0, 0).unwrap();
        let err = fs.simulate_rmdir(1, "file").unwrap_err();
        assert_eq!(err, libc::ENOTDIR);
    }

    // ── simulate_unlink ──────────────────────────────────────────────────────

    #[test]
    fn test_unlink_file() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"data").unwrap();
        fs.test_release(ino, fh).unwrap();
        fs.simulate_unlink(1, "f").unwrap();
        let err = fs.test_lookup(1, "f").unwrap_err();
        assert_eq!(err, libc::ENOENT);
    }

    #[test]
    fn test_unlink_directory_fails() {
        let (fs, _dir) = fresh_fs();
        fs.simulate_mkdir(1, "d", 0o755, 0, 0, 0).unwrap();
        let err = fs.simulate_unlink(1, "d").unwrap_err();
        assert_eq!(err, libc::EISDIR);
    }

    // ── simulate_link ────────────────────────────────────────────────────────

    #[test]
    fn test_link_creates_hard_link() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "original", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"content").unwrap();
        fs.test_release(ino, fh).unwrap();
        let linked_ino = fs.simulate_link(ino, 1, "hardlink").unwrap();
        assert_eq!(linked_ino, ino);
        // Both names should resolve to same inode
        let (found_ino, _) = fs.test_lookup(1, "hardlink").unwrap();
        assert_eq!(found_ino, ino);
        // nlinks should be 2
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.nlinks, 2);
    }

    #[test]
    fn test_link_directory_fails() {
        let (fs, _dir) = fresh_fs();
        let dir_ino = fs.simulate_mkdir(1, "d", 0o755, 0, 0, 0).unwrap();
        let err = fs.simulate_link(dir_ino, 1, "link_to_dir").unwrap_err();
        assert_eq!(err, libc::EPERM);
    }

    #[test]
    fn test_unlink_with_hard_links_decrements_nlinks() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
        fs.test_release(ino, fh).unwrap();
        fs.simulate_link(ino, 1, "b").unwrap();
        // Unlink one name
        fs.simulate_unlink(1, "a").unwrap();
        // File should still exist via "b"
        let (found_ino, meta) = fs.test_lookup(1, "b").unwrap();
        assert_eq!(found_ino, ino);
        assert_eq!(meta.nlinks, 1);
    }

    // ── simulate_rename ──────────────────────────────────────────────────────

    #[test]
    fn test_rename_basic() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "old", 0o644, 0, 0, 0).unwrap();
        fs.test_release(ino, fh).unwrap();
        fs.simulate_rename(1, "old", 1, "new", 0).unwrap();
        assert_eq!(fs.test_lookup(1, "old").unwrap_err(), libc::ENOENT);
        let (found_ino, _) = fs.test_lookup(1, "new").unwrap();
        assert_eq!(found_ino, ino);
    }

    #[test]
    fn test_rename_overwrite_target() {
        let (fs, _dir) = fresh_fs();
        let (ino1, fh1) = fs.test_create(1, "src", 0o644, 0, 0, 0).unwrap();
        fs.test_release(ino1, fh1).unwrap();
        let (_ino2, fh2) = fs.test_create(1, "dst", 0o644, 0, 0, 0).unwrap();
        fs.test_release(_ino2, fh2).unwrap();
        fs.simulate_rename(1, "src", 1, "dst", 0).unwrap();
        let (found_ino, _) = fs.test_lookup(1, "dst").unwrap();
        assert_eq!(found_ino, ino1);
    }

    #[test]
    fn test_rename_noreplace_fails_if_exists() {
        let (fs, _dir) = fresh_fs();
        fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
        fs.test_create(1, "b", 0o644, 0, 0, 0).unwrap();
        let err = fs.simulate_rename(1, "a", 1, "b", 1).unwrap_err(); // RENAME_NOREPLACE=1
        assert_eq!(err, libc::EEXIST);
    }

    /// Owner answer Q1 of Phase 71: a busy lookup of the target of a rename
    /// is not "no target". A `RENAME_NOREPLACE` rename stops with EIO and
    /// replaces nothing; with lookups that work it gives EEXIST.
    #[test]
    fn a_noreplace_rename_whose_target_lookup_is_busy_stops_with_eio() {
        let (fs, _dir) = fresh_fs();
        let dir_a = fs.simulate_mkdir(1, "a", 0o755, 0, 0, 0).unwrap();
        let dir_b = fs.simulate_mkdir(1, "b", 0o755, 0, 0, 0).unwrap();
        let (src, fh) = fs.test_create(dir_a, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_release(src, fh).unwrap();
        let (dst, fh) = fs.test_create(dir_b, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_release(dst, fh).unwrap();
        // Two busy lookups: `lock_namespace` looks the names up, takes the
        // locks, and looks them up again until two looks agree.
        fs.meta().test_busy_lookups(dir_b, 2);
        assert_eq!(fs.simulate_rename(dir_a, "f", dir_b, "f", 1), Err(libc::EIO)); // RENAME_NOREPLACE=1
        assert_eq!(fs.test_lookup(dir_a, "f").unwrap().0, src, "the source moved");
        assert_eq!(fs.test_lookup(dir_b, "f").unwrap().0, dst, "the target was replaced");
        assert_eq!(fs.simulate_rename(dir_a, "f", dir_b, "f", 1), Err(libc::EEXIST));
    }

    #[test]
    fn test_rename_exchange_returns_enosys() {
        let (fs, _dir) = fresh_fs();
        fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
        fs.test_create(1, "b", 0o644, 0, 0, 0).unwrap();
        let err = fs.simulate_rename(1, "a", 1, "b", 2).unwrap_err(); // RENAME_EXCHANGE=2
        assert_eq!(err, libc::ENOSYS);
    }

    // ── simulate_symlink / simulate_readlink ─────────────────────────────────

    #[test]
    fn test_symlink_readlink_roundtrip() {
        let (fs, _dir) = fresh_fs();
        let ino = fs.simulate_symlink(1, "link", "/tmp/target", 0, 0).unwrap();
        let target = fs.simulate_readlink(ino).unwrap();
        assert_eq!(target, "/tmp/target");
    }

    #[test]
    fn test_symlink_is_link_type() {
        let (fs, _dir) = fresh_fs();
        let ino = fs.simulate_symlink(1, "link", "/foo", 0, 0).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.mode & S_IFMT, S_IFLNK);
    }

    // ── compute_statfs ───────────────────────────────────────────────────────

    #[test]
    fn test_statfs_no_store_path() {
        let (fs, _dir) = fresh_fs(); // store_path = None
        let (blocks, bfree, bavail, files, ffree, bsize) = fs.compute_statfs();
        assert_eq!(blocks, 0);
        assert_eq!(bfree, 0);
        assert_eq!(bavail, 0);
        assert_eq!(files, 1); // root inode
        assert!(ffree > 0);
        assert_eq!(bsize, 4096);
    }

    #[test]
    fn test_statfs_with_store_path() {
        let (fs, _dir) = fresh_fs_with_store();
        let (blocks, _bfree, _bavail, files, _ffree, bsize) = fs.compute_statfs();
        // With a real store path, statvfs should return non-zero values
        assert!(blocks > 0, "blocks should be > 0 on a real filesystem");
        assert!(bsize > 0, "bsize should be > 0");
        assert_eq!(files, 1);
    }

    // ── inode_to_file_attr edge cases ────────────────────────────────────────

    #[test]
    fn test_inode_to_file_attr_symlink() {
        let meta = InodeMeta {
            ino: 10,
            mode: S_IFLNK | 0o777,
            uid: 0,
            gid: 0,
            nlinks: 1,
            size: 10,
            mtime_sec: 0,
            mtime_nsec: 0,
            ctime_sec: 0,
            ctime_nsec: 0,
            rdev: 0, atime_sec: 0, atime_nsec: 0,
        };
        let attr = inode_to_file_attr(&meta);
        assert_eq!(attr.kind, FileType::Symlink);
        assert_eq!(attr.perm, 0o777);
    }

    #[test]
    fn test_inode_to_file_attr_negative_mtime() {
        let meta = InodeMeta {
            ino: 1,
            mode: S_IFREG | 0o644,
            uid: 0,
            gid: 0,
            nlinks: 1,
            size: 0,
            mtime_sec: -100,
            mtime_nsec: 0,
            ctime_sec: -50,
            ctime_nsec: 0,
            rdev: 0, atime_sec: 0, atime_nsec: 0,
        };
        let attr = inode_to_file_attr(&meta);
        // Should not panic for negative timestamps
        assert!(attr.mtime < UNIX_EPOCH);
        assert!(attr.ctime < UNIX_EPOCH);
    }

    #[test]
    fn test_inode_to_file_attr_blocks_calculation() {
        let meta = InodeMeta {
            ino: 1,
            mode: S_IFREG | 0o644,
            uid: 0,
            gid: 0,
            nlinks: 1,
            size: 1024,
            mtime_sec: 0,
            mtime_nsec: 0,
            ctime_sec: 0,
            ctime_nsec: 0,
            rdev: 0, atime_sec: 0, atime_nsec: 0,
        };
        let attr = inode_to_file_attr(&meta);
        // blocks = (1024 + 511) / 512 = 2
        assert_eq!(attr.blocks, 2);
    }

    // ── meta_error_to_fuse_errno ─────────────────────────────────────────────

    #[test]
    fn test_meta_error_to_fuse_errno_all_variants() {
        // Errno doesn't implement PartialEq, so we just verify the function
        // doesn't panic for all variants and returns a value.
        let _ = meta_error_to_fuse_errno(&MetaError::NotFound(0));
        let _ = meta_error_to_fuse_errno(&MetaError::AlreadyExists(0));
        let _ = meta_error_to_fuse_errno(&MetaError::NotADirectory(0));
        let _ = meta_error_to_fuse_errno(&MetaError::IsADirectory(0));
        let _ = meta_error_to_fuse_errno(&MetaError::NotEmpty(0));
        let _ = meta_error_to_fuse_errno(&MetaError::InvalidName("x".into()));
        let _ = meta_error_to_fuse_errno(&MetaError::Corrupted("x".into()));
        let _ = meta_error_to_fuse_errno(&MetaError::Io(std::io::Error::other("x")));
    }

    // ── meta_error_to_errno full coverage ────────────────────────────────────

    #[test]
    fn test_meta_error_to_errno_all_variants() {
        assert_eq!(meta_error_to_errno(&MetaError::NotEmpty(0)), libc::ENOTEMPTY);
        assert_eq!(meta_error_to_errno(&MetaError::InvalidName("x".into())), libc::EINVAL);
        assert_eq!(meta_error_to_errno(&MetaError::Io(std::io::Error::other("x"))), libc::EIO);
    }

    // ── Buffered mode write tests ────────────────────────────────────────────

    #[test]
    fn test_write_buffered_mode_pwrite() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        // Write at offset 0 first (streaming)
        fs.test_write(fh, 0, b"AAAA").unwrap();
        // Write at offset 0 again (non-sequential, triggers buffered)
        fs.test_write(fh, 0, b"BB").unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"BBAA");
    }

    #[test]
    fn test_write_buffered_mode_extend() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"abc").unwrap();
        // Non-sequential triggers buffered
        fs.test_write(fh, 0, b"X").unwrap();
        // Now in buffered mode, write beyond current size
        fs.test_write(fh, 10, b"YZ").unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(data.len(), 12);
        assert_eq!(data[0], b'X');
        assert_eq!(&data[10..12], b"YZ");
    }

    // Two write handles share one overlay (one cell). Writes through both,
    // in any order, and a release of the first handle first, keep every byte.
    #[test]
    fn two_write_handles_on_an_overlay_keep_every_write() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let mut model: Vec<u8> = (0..1u32 << 20).map(|i| (i * 7 + 3) as u8).collect();
        fs.test_write(fh, 0, &model).unwrap();
        fs.test_release(ino, fh).unwrap();

        let (h1, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        let (h2, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        let mut write = |h: u64, off: usize, data: &[u8]| {
            fs.test_write(h, off as u64, data).unwrap();
            model[off..off + data.len()].copy_from_slice(data);
        };
        write(h1, 1000, &[0xA1; 100]); // the file has content: switch
        assert!(!fs.test_is_streaming(h1));
        write(h2, 500_000, &[0xB2; 300]);
        write(h1, 2000, &[0xC3; 50]);
        fs.test_release(ino, h1).unwrap(); // the cell stays for h2
        write(h2, 3000, &[0xD4; 10]);
        fs.test_release(ino, h2).unwrap();

        assert_eq!(fs.meta.get_inode(ino).unwrap().size, model.len() as u64);
        assert!(fs.test_read(ino, 0, model.len() as u32 + 1).unwrap() == model, "content after both releases");
    }

    // ── test_setattr_size with buffered mode ────────────────────────────────

    #[test]
    fn test_setattr_size_buffered_truncate() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello").unwrap();
        // Non-sequential write triggers buffered mode
        fs.test_write(fh, 0, b"H").unwrap();
        // Now truncate while in buffered mode
        fs.test_setattr_size(ino, Some(fh), 3).unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"Hel");
    }

    #[test]
    fn test_setattr_size_buffered_truncate_to_zero() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello").unwrap();
        fs.test_write(fh, 0, b"H").unwrap(); // trigger buffered
        fs.test_setattr_size(ino, Some(fh), 0).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.size, 0);
        fs.test_release(ino, fh).unwrap();
    }

    #[test]
    fn test_setattr_size_buffered_extend() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"ab").unwrap();
        fs.test_write(fh, 0, b"A").unwrap(); // trigger buffered
        fs.test_setattr_size(ino, Some(fh), 10).unwrap();
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(data.len(), 10);
        assert_eq!(data[0], b'A');
    }

    // ── cross-handle read tests ──────────────────────────────────────────────

    #[test]
    fn test_read_during_write_streaming() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"uncommitted data").unwrap();
        // Read from another "handle" (test_read uses the cell of the inode)
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"uncommitted data");
        fs.test_release(ino, fh).unwrap();
    }

    #[test]
    fn test_read_during_write_buffered() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello").unwrap();
        fs.test_write(fh, 0, b"H").unwrap(); // trigger buffered
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"Hello");
        fs.test_release(ino, fh).unwrap();
    }

    // ── fsync with buffered mode ─────────────────────────────────────────────

    #[test]
    fn test_fsync_buffered_mode() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello").unwrap();
        fs.test_write(fh, 0, b"H").unwrap(); // trigger buffered
        fs.test_fsync(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"Hello");
        fs.test_release(ino, fh).unwrap();
    }

    #[test]
    fn test_fsync_empty_file_is_noop() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        // fsync on empty file should be fine
        fs.test_fsync(ino, fh).unwrap();
        fs.test_release(ino, fh).unwrap();
    }

    // ── release after fsync (skip redundant commit) ──────────────────────────

    #[test]
    fn test_release_after_fsync_skips_redundant_commit() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"data").unwrap();
        fs.test_fsync(ino, fh).unwrap();
        // Release should detect that fsync already committed and skip
        fs.test_release(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"data");
    }

    // ── meta / io accessors ──────────────────────────────────────────────────

    #[test]
    fn test_meta_accessor() {
        let (fs, _dir) = fresh_fs();
        let meta = fs.meta();
        // Should be able to get root inode
        assert!(meta.get_inode(1).is_ok());
    }

    #[test]
    fn test_io_accessor() {
        let (fs, _dir) = fresh_fs();
        let io = fs.io();
        // Should be able to lock
        let _guard = io.lock().unwrap();
    }

    // ── rename across directories ────────────────────────────────────────────

    #[test]
    fn test_rename_across_directories() {
        let (fs, _dir) = fresh_fs();
        let dir_a = fs.simulate_mkdir(1, "a", 0o755, 0, 0, 0).unwrap();
        let dir_b = fs.simulate_mkdir(1, "b", 0o755, 0, 0, 0).unwrap();
        let (ino, fh) = fs.test_create(dir_a, "file", 0o644, 0, 0, 0).unwrap();
        fs.test_release(ino, fh).unwrap();
        fs.simulate_rename(dir_a, "file", dir_b, "moved", 0).unwrap();
        assert_eq!(fs.test_lookup(dir_a, "file").unwrap_err(), libc::ENOENT);
        let (found, _) = fs.test_lookup(dir_b, "moved").unwrap();
        assert_eq!(found, ino);
    }

    // ── test_setattr combined ────────────────────────────────────────────────

    #[test]
    fn test_setattr_combined_mode_uid_gid_mtime() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_release(ino, fh).unwrap();
        let meta = fs.test_setattr(
            ino,
            Some(0o755),
            Some(100),
            Some(200),
            None,
            None,
            Some((1234567890, 42)),
        ).unwrap();
        assert_eq!(meta.mode & 0o7777, 0o755);
        assert_eq!(meta.uid, 100);
        assert_eq!(meta.gid, 200);
        assert_eq!(meta.mtime_sec, 1234567890);
        assert_eq!(meta.mtime_nsec, 42);
    }

    #[test]
    fn test_setattr_with_size_change() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello world data").unwrap();
        fs.test_release(ino, fh).unwrap();
        // Note: when size is set, test_setattr re-loads the inode after the
        // size change, so mode/uid/gid changes applied before the reload are
        // overwritten. Test size separately.
        let meta = fs.test_setattr(
            ino,
            None,
            None,
            None,
            Some(5),
            None,
            None,
        ).unwrap();
        assert_eq!(meta.size, 5);
        // Now apply mode/uid/gid separately
        let meta2 = fs.test_setattr(
            ino,
            Some(0o755),
            Some(100),
            Some(200),
            None,
            None,
            None,
        ).unwrap();
        assert_eq!(meta2.mode & 0o7777, 0o755);
        assert_eq!(meta2.uid, 100);
        assert_eq!(meta2.gid, 200);
        assert_eq!(meta2.size, 5);
    }

    #[test]
    fn test_setattr_nonexistent_inode() {
        let (fs, _dir) = fresh_fs();
        let err = fs.test_setattr(999, Some(0o755), None, None, None, None, None).unwrap_err();
        assert_ne!(err, 0);
    }

    // ── readlink edge cases ──────────────────────────────────────────────────

    #[test]
    fn test_readlink_empty_manifest() {
        let (fs, _dir) = fresh_fs();
        // Create a symlink-like inode manually with empty manifest
        let sym_meta = InodeMeta {
            ino: 0,
            mode: S_IFLNK | 0o777,
            uid: 0, gid: 0, nlinks: 1, size: 0,
            mtime_sec: 0, mtime_nsec: 0, ctime_sec: 0, ctime_nsec: 0, rdev: 0, atime_sec: 0, atime_nsec: 0,
        };
        let ino = fs.meta.create_inode(&sym_meta).unwrap();
        fs.meta.link(1, "emptylink", ino).unwrap();
        fs.meta.set_manifest(ino, &[]).unwrap();
        let target = fs.simulate_readlink(ino).unwrap();
        assert_eq!(target, "");
    }

    // ── setattr_size on file with no manifest yet ────────────────────────────

    #[test]
    fn test_setattr_size_no_manifest() {
        let (fs, _dir) = fresh_fs();
        // Create a file via mknod (no manifest, no open handle)
        let ino = fs.test_mknod(1, "newfile", S_IFREG | 0o644, 0, 0, 0).unwrap();
        // Extend to 10 bytes (no manifest yet -- should handle NotFound gracefully)
        fs.test_setattr_size(ino, None, 10).unwrap();
        let meta = fs.test_getattr(ino).unwrap();
        assert_eq!(meta.size, 10);
    }

    // ── rename with target that has hardlinks ────────────────────────────────

    #[test]
    fn test_rename_overwrite_target_with_hardlinks() {
        let (fs, _dir) = fresh_fs();
        let (src_ino, fh1) = fs.test_create(1, "src", 0o644, 0, 0, 0).unwrap();
        fs.test_release(src_ino, fh1).unwrap();
        let (dst_ino, fh2) = fs.test_create(1, "dst", 0o644, 0, 0, 0).unwrap();
        fs.test_release(dst_ino, fh2).unwrap();
        fs.simulate_link(dst_ino, 1, "dst_link").unwrap();
        // Rename src -> dst (overwrites dst, but dst_link still exists)
        fs.simulate_rename(1, "src", 1, "dst", 0).unwrap();
        // dst_link should still exist and point to the original dst inode
        let (found, meta) = fs.test_lookup(1, "dst_link").unwrap();
        assert_eq!(found, dst_ino);
        assert_eq!(meta.nlinks, 1);
    }

    // ── Higher-level testable wrapper tests ──────────────────────────────────

    #[test]
    fn test_create_full_basic() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh, meta) = fs.test_create_full(1, "file.txt", 0o644, 0, 0, 0, 0).unwrap();
        assert!(ino > 1);
        assert!(fh > 0);
        assert_ne!(meta.mode & S_IFREG, 0);
        fs.test_release(ino, fh).unwrap();
    }

    #[test]
    fn test_create_full_with_o_trunc() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh, meta) = fs.test_create_full(1, "f", 0o644, 0, 0, 0, libc::O_TRUNC).unwrap();
        assert_eq!(meta.size, 0);
        fs.test_release(ino, fh).unwrap();
    }

    #[test]
    fn test_create_full_duplicate_fails() {
        let (fs, _dir) = fresh_fs();
        let (_ino, _fh, _) = fs.test_create_full(1, "f", 0o644, 0, 0, 0, 0).unwrap();
        let err = fs.test_create_full(1, "f", 0o644, 0, 0, 0, 0).unwrap_err();
        assert_eq!(err, libc::EEXIST);
    }

    #[test]
    fn test_mkdir_full_basic() {
        let (fs, _dir) = fresh_fs();
        let (ino, meta) = fs.test_mkdir_full(1, "dir", 0o755, 0, 0, 0).unwrap();
        assert!(ino > 1);
        assert_ne!(meta.mode & S_IFDIR, 0);
    }

    #[test]
    fn test_mknod_full_basic() {
        let (fs, _dir) = fresh_fs();
        let (ino, meta) = fs.test_mknod_full(1, "node", S_IFREG_TEST | 0o644, 0, 0, 0).unwrap();
        assert!(ino > 1);
        assert_ne!(meta.mode & S_IFREG, 0);
    }

    #[test]
    fn test_symlink_full_basic() {
        let (fs, _dir) = fresh_fs();
        let (ino, meta) = fs.test_symlink_full(1, "link", "/target", 0, 0).unwrap();
        assert!(ino > 1);
        assert_eq!(meta.mode & S_IFMT, S_IFLNK);
        assert_eq!(meta.size, "/target".len() as u64);
    }

    #[test]
    fn test_link_full_basic() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "orig", 0o644, 0, 0, 0).unwrap();
        fs.test_release(ino, fh).unwrap();
        let (linked_ino, meta) = fs.test_link_full(ino, 1, "hardlink").unwrap();
        assert_eq!(linked_ino, ino);
        assert_eq!(meta.nlinks, 2);
    }

    #[test]
    fn test_flush_basic() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"flushed").unwrap();
        fs.test_flush(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"flushed");
        fs.test_release(ino, fh).unwrap();
    }

    #[test]
    fn test_flush_noop_for_unknown_fh() {
        let (fs, _dir) = fresh_fs();
        fs.test_flush(1, 99999).unwrap();
    }

    #[test]
    fn test_release_full_readonly_handle() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_release(ino, fh).unwrap();
        // Open read-only
        let (fh2, is_write) = fs.test_open(ino, libc::O_RDONLY).unwrap();
        assert!(!is_write);
        // test_release_full should detect no write state and return Ok
        fs.test_release_full(ino, fh2).unwrap();
    }

    #[test]
    fn test_release_full_write_handle() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"data").unwrap();
        fs.test_release_full(ino, fh).unwrap();
        let data = fs.test_read(ino, 0, 100).unwrap();
        assert_eq!(&data, b"data");
    }

    #[test]
    fn test_destroy_basic() {
        let (fs, _dir) = fresh_fs_with_store();
        let ok = fs.test_destroy();
        assert!(ok, "destroy should succeed on fresh fs");
    }

    /// A file system on a new store with a per-op write log on its branch.
    fn fs_with_write_log() -> (SliceFsFilesystem, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let (io, log) = StoreIo::open_on_branch(dir.path()).unwrap();
        let io = Arc::new(Mutex::new(io));
        let mut meta = DictMetadataStore::new(io.clone());
        meta.set_wal(metadata::wal::create_wal(metadata::wal::WalConfig::PerOp, log).unwrap());
        let fs = SliceFsFilesystem::new(meta, io, Some(dir.path().to_path_buf()));
        (fs, dir)
    }

    /// #846: a file that the destroy work cannot store (here a rebase step
    /// of its overlay fails, as on a busy store) stops the destroy work
    /// before the commit, when a write log keeps the requests. `test_destroy`
    /// gives false, the head does not move (a commit would cover the write
    /// log of the file), and the file stays dirty. A second destroy, on a
    /// store that works, stores the file and commits.
    #[test]
    fn a_failed_finalize_at_destroy_makes_no_commit_and_keeps_the_file_dirty() {
        let (fs, dir) = fs_with_write_log();
        let base = vec![1u8; 64 << 10];
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        assert_eq!(fs.test_write(fh, 0, &base), Ok(base.len() as u32));
        fs.test_release(ino, fh).unwrap();
        fs.meta().commit().unwrap();
        let head = fs.meta().head_commit();
        assert!(head.is_some(), "the first version is committed");
        // A write at the start of a file with content: an overlay.
        let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        let patch = vec![9u8; 4096];
        assert_eq!(fs.test_write(fh, 0, &patch), Ok(patch.len() as u32));
        fs.test_fail_steps(1);
        assert!(!fs.test_destroy(), "a destroy whose finalize failed must not report a commit");
        assert_eq!(fs.meta().head_commit(), head, "no final commit after a failed finalize");
        assert!(fs.has_open_writes(), "the file stays dirty after a failed finalize");
        assert!(fs.test_destroy(), "a second destroy on a store that works commits");
        assert_ne!(fs.meta().head_commit(), head, "the second destroy made the final commit");
        assert!(!fs.has_open_writes(), "the second destroy stored the file");
        // The destroy closed the content store: read the final commit on a
        // new open of the store.
        let root = fs.meta().current_root().expect("the root of the final commit");
        drop(fs);
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let meta = DictMetadataStore::load_from_root(io.clone(), &root).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, None);
        let mut want = base;
        want[..patch.len()].copy_from_slice(&patch);
        assert!(fs.test_read(ino, 0, want.len() as u32).unwrap() == want, "the committed file has the patch");
    }

    /// CR-01 of the #846 review: with no write log, a commit is the only way
    /// to keep the changes of the mount. A file that the destroy work cannot
    /// store does not stop the final commit: the commit keeps the other
    /// file, `test_destroy` gives false, and `final_failure` names the inode
    /// of the file and says that the mount has no write log (no replay).
    #[test]
    fn with_no_write_log_a_failed_finalize_at_destroy_commits_the_rest_and_names_the_file() {
        let (fs, dir) = fresh_fs_with_store();
        let base = vec![1u8; 64 << 10];
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        assert_eq!(fs.test_write(fh, 0, &base), Ok(base.len() as u32));
        fs.test_release(ino, fh).unwrap();
        fs.meta().commit().unwrap();
        let head = fs.meta().head_commit();
        // A file that is stored, not committed: only the final commit keeps it.
        let kept = vec![7u8; 8 << 10];
        let (kept_ino, kfh) = fs.test_create(1, "kept", 0o644, 0, 0, 0).unwrap();
        assert_eq!(fs.test_write(kfh, 0, &kept), Ok(kept.len() as u32));
        fs.test_release(kept_ino, kfh).unwrap();
        let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        assert_eq!(fs.test_write(fh, 0, &[9u8; 4096]), Ok(4096));
        fs.test_fail_steps(1);
        assert!(!fs.test_destroy(), "a destroy whose finalize failed must report the loss");
        assert_ne!(fs.meta().head_commit(), head, "with no write log the final commit must be made");
        let text = fs.final_failure().expect("the failure says what was lost");
        assert!(text.contains(&format!("inode {ino} (errno")) && text.contains("no write log"), "{text}");
        assert!(!text.contains("replay"), "no write log: no replay: {text}");
        // The destroy closed the content store: read the final commit on a
        // new open of the store.
        let root = fs.meta().current_root().expect("the root of the final commit");
        drop(fs);
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let meta = DictMetadataStore::load_from_root(io.clone(), &root).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, None);
        assert!(fs.test_read(kept_ino, 0, kept.len() as u32).unwrap() == kept, "the first final commit keeps the stored file");
    }

    /// WR-01 of the #846 review: an append of the write log failed earlier
    /// (the create record of `hole` did not reach the log: the log has a
    /// hole until the next commit). Then a file that the destroy work cannot
    /// store. The log cannot give the changes back, so the destroy work
    /// commits all that is stored (`hole`, closed after the failed append),
    /// gives false, and names the file and the log in `final_failure`. Before
    /// the fix it made no commit and promised a replay of a log with a hole.
    #[test]
    fn after_a_failed_log_append_a_failed_finalize_at_destroy_commits_what_is_stored() {
        let (fs, dir) = fs_with_write_log();
        let base = vec![1u8; 64 << 10];
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        assert_eq!(fs.test_write(fh, 0, &base), Ok(base.len() as u32));
        fs.test_release(ino, fh).unwrap();
        fs.meta().commit().unwrap();
        let head = fs.meta().head_commit();
        // The handlers log their requests: the create record of `hole` is
        // the append that fails.
        fs.meta().test_fail_next_log_append();
        let hole = vec![7u8; 8 << 10];
        let crate::handlers::CreateResult::Ok(hole_ino, hfh, _) = crate::handlers::handle_create(&fs, 1, "hole", 0o100_644, 0o022, 0, 0, libc::O_RDWR) else {
            panic!("create hole")
        };
        assert!(matches!(crate::handlers::handle_write(&fs, hfh, 0, &hole), crate::handlers::WriteResult::Ok(n) if n as usize == hole.len()), "write hole");
        assert!(matches!(crate::handlers::handle_release(&fs, hole_ino, hfh), crate::handlers::EmptyResult::Ok), "release hole");
        assert!(fs.meta().flush_wal().is_err(), "the failed append leaves a hole in the log until the next commit");
        let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        assert_eq!(fs.test_write(fh, 0, &[9u8; 4096]), Ok(4096));
        fs.test_fail_steps(1);
        assert!(!fs.test_destroy(), "a destroy whose finalize failed must report the loss");
        assert_ne!(fs.meta().head_commit(), head, "a log with a hole: the final commit must be made");
        let text = fs.final_failure().expect("the failure says what was lost");
        assert!(text.contains(&format!("inode {ino} (errno")) && text.contains("the write log is not complete"), "{text}");
        assert!(!text.contains("replay"), "a log with a hole: no replay: {text}");
        let root = fs.meta().current_root().expect("the root of the final commit");
        drop(fs);
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let meta = DictMetadataStore::load_from_root(io.clone(), &root).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, None);
        assert!(fs.test_read(hole_ino, 0, hole.len() as u32).unwrap() == hole, "the final commit keeps the file that was stored after the failed append");
    }

    /// A write log that holds nothing and says that it keeps the requests.
    /// At each `flush_and_sync` it records the put count of the content
    /// store, so a test sees the order of the syncs and the puts.
    struct PutsAtSync {
        cs: Arc<chunk_store::ChunkStore>,
        seen: Arc<Mutex<Vec<u64>>>,
    }

    impl metadata::wal::WalStrategy for PutsAtSync {
        fn append(&self, _: &metadata::wal::WalEntry) -> Result<metadata::wal::Lsn, metadata::wal::WalError> {
            Ok(metadata::wal::Lsn(1))
        }
        fn write_out(&self, _: metadata::wal::Lsn) -> Result<(), metadata::wal::WalError> {
            Ok(())
        }
        fn flush_and_sync(&self) -> Result<(), metadata::wal::WalError> {
            self.seen.lock().unwrap().push(self.cs.put_counts().puts);
            Ok(())
        }
        fn shutdown(&self) -> Result<(), metadata::wal::WalError> {
            Ok(())
        }
    }

    /// IN-01 of the #846 review: the destroy work syncs the write log before
    /// the first finalize of an open file. That finalize can wait one stall
    /// limit on a busy store, and a stop that kills the process in that wait
    /// then keeps the records of a buffered log. The log here records the put
    /// count of the store at each sync. The finalize puts the bytes of its
    /// step and then fails (as on a busy store). The first sync of the destroy
    /// work must come before those puts. Before the fix the first sync came
    /// only after the finalize failed.
    #[test]
    fn the_destroy_work_syncs_the_write_log_before_the_first_finalize() {
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let cs = Arc::clone(io.lock().unwrap().store());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut meta = DictMetadataStore::new(io.clone());
        meta.set_wal(Box::new(PutsAtSync { cs: Arc::clone(&cs), seen: Arc::clone(&seen) }));
        let fs = SliceFsFilesystem::new(meta, io, Some(dir.path().to_path_buf()));
        let base = vec![1u8; 64 << 10];
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        assert_eq!(fs.test_write(fh, 0, &base), Ok(base.len() as u32));
        fs.test_release(ino, fh).unwrap();
        fs.meta().commit().unwrap();
        let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        assert_eq!(fs.test_write(fh, 0, &[9u8; 4096]), Ok(4096));
        seen.lock().unwrap().clear();
        let before = cs.put_counts().puts;
        fs.test_fail_steps(1);
        assert!(!fs.test_destroy(), "a destroy whose finalize failed must not report a commit");
        let after = cs.put_counts().puts;
        let seen = seen.lock().unwrap().clone();
        assert!(after > before, "the finalize put the bytes of its step before it failed: the test ran the case ({before} -> {after})");
        assert_eq!(seen.first(), Some(&before), "the first sync of the destroy work must come before the puts of the finalize: syncs saw {seen:?}, puts {before} -> {after}");
    }

    /// IN-05 of the #846 review: a destroy that makes no final commit and
    /// leaves the write log for the next mount (a finalize that failed, or a
    /// final commit that failed) keeps the lease of the branch at the drop of
    /// the file system, as a crash does: a writer with another journal must
    /// not take the branch and commit first (its open would set the log
    /// aside). A destroy that commits gives the lease back; so does the
    /// destroy that commits with no write log to keep (`no-wal`, a log with a
    /// hole).
    #[test]
    fn a_destroy_that_leaves_the_write_log_keeps_the_lease_of_the_branch() {
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum End {
            Clean,
            FinalizeFails,
            CommitFails,
            HoleInTheLog,
        }
        for end in [End::Clean, End::FinalizeFails, End::CommitFails, End::HoleInTheLog] {
            let (fs, dir) = fs_with_write_log();
            let base = vec![1u8; 64 << 10];
            let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
            assert_eq!(fs.test_write(fh, 0, &base), Ok(base.len() as u32));
            fs.test_release(ino, fh).unwrap();
            fs.meta().commit().unwrap();
            let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
            assert_eq!(fs.test_write(fh, 0, &[9u8; 4096]), Ok(4096));
            match end {
                End::Clean => {}
                End::FinalizeFails => fs.test_fail_steps(1),
                End::CommitFails => fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply),
                End::HoleInTheLog => {
                    fs.meta().test_fail_next_log_append();
                    let crate::handlers::CreateResult::Ok(..) = crate::handlers::handle_create(&fs, 1, "hole", 0o100_644, 0o022, 0, 0, libc::O_RDWR) else {
                        panic!("create hole")
                    };
                    fs.test_fail_steps(1);
                }
            }
            let committed = fs.test_destroy();
            let text = fs.final_failure();
            drop(fs);
            let leased = chunk_store::engine::dir_store(dir.path()).unwrap().branch_leased("main").unwrap();
            let log_stays = matches!(end, End::FinalizeFails | End::CommitFails);
            assert_eq!(committed, end == End::Clean, "{end:?}: {text:?}");
            assert_eq!(leased, log_stays, "{end:?}: the lease stays only when the write log stays for the next mount: {text:?}");
            if end == End::FinalizeFails {
                let text = text.expect("the failure text");
                assert!(text.contains(LEASE_STAYS), "{end:?}: the text names the lease: {text}");
            }
        }
    }

    /// IN-05 of the #846 review, a second destroy (`shutdown` is public: a
    /// program that embeds SliceFS can call it again). The first destroy
    /// leaves the write log and keeps the lease. Then an append of the log
    /// fails (the log has a hole), and in the second destroy the finalize
    /// and the final commit fail too: no usable log and no commit stay, so
    /// the drop must give the lease back. The destroy work resets the keep
    /// of the first call at its start; without that reset the lease stays
    /// with nothing to replay.
    #[test]
    fn a_second_destroy_that_leaves_no_usable_log_gives_the_lease_back() {
        let (fs, dir) = fs_with_write_log();
        let base = vec![1u8; 64 << 10];
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        assert_eq!(fs.test_write(fh, 0, &base), Ok(base.len() as u32));
        fs.test_release(ino, fh).unwrap();
        fs.meta().commit().unwrap();
        let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        assert_eq!(fs.test_write(fh, 0, &[9u8; 4096]), Ok(4096));
        fs.test_fail_steps(1);
        assert!(!fs.test_destroy(), "the first destroy leaves the write log");
        let first = fs.final_failure().expect("the failure text of the first destroy");
        assert!(first.contains(LEASE_STAYS), "the first destroy keeps the lease: {first}");
        fs.meta().test_fail_next_log_append();
        fs.meta().log_op(b"lost".to_vec());
        fs.test_fail_steps(1);
        fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply);
        assert!(!fs.test_destroy(), "the second destroy fails too");
        let text = fs.final_failure().expect("the failure text of the second destroy");
        assert!(text.contains("the write log is not complete") && text.contains("the final commit failed too"), "{text}");
        assert!(!text.contains(LEASE_STAYS), "no usable log: the text must not say that the lease stays: {text}");
        drop(fs);
        let leased = chunk_store::engine::dir_store(dir.path()).unwrap().branch_leased("main").unwrap();
        assert!(!leased, "no usable log and no commit stay: the drop must give the lease back");
    }

    // ── statfs with store path that has NUL byte ─────────────────────────────

    #[test]
    fn test_statfs_invalid_path_cstring() {
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let meta = DictMetadataStore::new(io.clone());
        // Create a path with a NUL byte which can't convert to CString
        let bad_path = PathBuf::from("/tmp/\0bad");
        let fs = SliceFsFilesystem::new(meta, io, Some(bad_path));
        let (blocks, bfree, bavail, _files, _ffree, bsize) = fs.compute_statfs();
        assert_eq!(blocks, 0);
        assert_eq!(bfree, 0);
        assert_eq!(bavail, 0);
        assert_eq!(bsize, 4096);
    }

    // ── dirty limit, rebase, relog in pieces (#98) ──────────────────────────

    /// A file system on a disk store with a per-op write log (commit_cut logs).
    fn fs_with_log() -> (SliceFsFilesystem, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let (io, log) = StoreIo::open_on_branch(dir.path()).unwrap();
        let io = Arc::new(Mutex::new(io));
        let wal = metadata::wal::create_wal(metadata::wal::WalConfig::PerOp, log).unwrap();
        let mut meta = DictMetadataStore::new(io.clone());
        meta.set_wal(wal);
        let fs = SliceFsFilesystem::new(meta, io, Some(dir.path().to_path_buf()));
        fs.meta().commit().unwrap();
        (fs, dir)
    }

    /// Seeded bytes (xorshift), so each test gets the same data every run.
    fn seeded(seed: u64, n: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
    }

    /// RAM charged to the overlay of `fh` (0 if it streams).
    fn overlay_cost(fs: &SliceFsFilesystem, fh: u64) -> usize {
        let cost = |s: &mut OpenFileState| match &s.write_mode {
            WriteMode::Overlay(ov) => ov.cost(),
            _ => 0,
        };
        fs.ino_of_fh(fh).and_then(|ino| fs.with_cell(ino, cost)).unwrap_or(0)
    }

    /// The mount options reach the atomics; the dirty data that is there
    /// does not change.
    #[test]
    fn set_dirty_config_stores_the_budget_and_limit() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, &seeded(1, 1 << 20)).unwrap();
        fs.test_release(ino, fh).unwrap();
        let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        fs.test_write(fh, 4096, &seeded(2, 4096)).unwrap();
        let total = fs.test_dirty_total();
        assert!(total > 0, "the overlay write is dirty data");
        assert_eq!(fs.test_dirty_config(), DirtyConfig::default());
        let cfg = DirtyConfig { budget: 8 << 20, limit: 4 << 20, ..DirtyConfig::default() };
        fs.set_dirty_config(&cfg);
        let now = fs.test_dirty_config();
        assert_eq!((now.budget, now.limit), (8 << 20, 4 << 20), "the dirty budget and limit are set");
        assert_eq!(fs.test_dirty_total(), total, "the dirty total did not change");
        fs.test_release(ino, fh).unwrap();
    }

    #[test]
    fn an_overlay_rebases_when_it_crosses_the_dirty_limit() {
        let (fs, _dir) = fresh_fs();
        let limit = 64 << 10;
        fs.test_set_dirty_limit(limit);
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let mut model = seeded(1, 1 << 20);
        for (i, piece) in model.chunks(64 << 10).enumerate() {
            fs.test_write(fh, (i << 16) as u64, piece).unwrap();
        }
        fs.test_release(ino, fh).unwrap();
        assert_eq!(fs.test_rebase_count(), 0, "a streamed file needs no rebase");

        let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        let offsets = seeded(2, 200 * 8);
        for i in 0..200 {
            let w = u64::from_le_bytes(offsets[i * 8..i * 8 + 8].try_into().unwrap());
            let off = (w % ((1 << 20) - 1024)) as usize;
            let data = seeded(100 + i as u64, 1024);
            fs.test_write(fh, off as u64, &data).unwrap();
            model[off..off + 1024].copy_from_slice(&data);
            assert!(overlay_cost(&fs, fh) <= limit + 1024 + crate::overlay::EXTENT_OVERHEAD,
                "write {i}: overlay cost {} over the limit", overlay_cost(&fs, fh));
        }
        let random = fs.test_rebase_count();
        assert!(random >= 2, "random writes: {random} rebase(s)");

        // An in-order rewrite merges into one extent; it must not grow to the file size.
        for (i, piece) in seeded(3, 1 << 20).chunks(4096).enumerate() {
            let off = i * 4096;
            fs.test_write(fh, off as u64, piece).unwrap();
            model[off..off + 4096].copy_from_slice(piece);
            assert!(overlay_cost(&fs, fh) <= limit + 4096 + crate::overlay::EXTENT_OVERHEAD,
                "in-order write {i}: overlay cost {} over the limit", overlay_cost(&fs, fh));
        }
        assert!(fs.test_rebase_count() >= random + 8, "in-order rewrite: {} rebase(s)", fs.test_rebase_count() - random);
        // The splice cuts again only near the last extent (at most 2 x limit
        // plus one write), not the whole 1 MiB file.
        let last = fs.test_last_rebase_bytes();
        assert!(last > 0 && last <= 2 * limit as u64 + 4096 + 8 * 32768, "last rebase re-chunked {last} bytes");
        fs.test_release(ino, fh).unwrap();
        assert!(fs.test_read(ino, 0, (2 << 20) as u32).unwrap() == model, "content after release");
    }

    #[test]
    fn a_switch_that_moves_pending_writes_over_the_limit_rebases_at_once() {
        let (fs, _dir) = fresh_fs();
        fs.test_set_dirty_limit(64 << 10);
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let mut model = vec![0u8; (1 << 20) + (128 << 10)];
        let a = seeded(1, 4096);
        fs.test_write(fh, 0, &a).unwrap();
        model[..4096].copy_from_slice(&a);
        let far = seeded(2, 128 << 10);
        fs.test_write(fh, 1 << 20, &far).unwrap();
        model[1 << 20..].copy_from_slice(&far);
        assert!(fs.test_is_streaming(fh), "the far write waits in the reorder window");
        assert_eq!(fs.test_rebase_count(), 0);
        // The hook runs once, after the new root is finished and before it is
        // installed: it still sees the base of the switch in the manifest.
        let seen: Arc<Mutex<Vec<Option<ObjectKey>>>> = Arc::new(Mutex::new(Vec::new()));
        let (meta, log) = (Arc::clone(&fs.meta), Arc::clone(&seen));
        fs.test_set_rebase_hook(Some(Arc::new(move || {
            log.lock().unwrap().push(meta.get_manifest(ino).ok().and_then(|m| m.first().copied()));
        })));
        let b = seeded(3, 4096);
        fs.test_write(fh, 0, &b).unwrap();
        model[..4096].copy_from_slice(&b);
        assert!(!fs.test_is_streaming(fh));
        assert_eq!(fs.test_rebase_count(), 1, "the switch moved 128 KiB in: one rebase at once");
        // The splice cuts the two written ranges again; the zero gap between
        // them takes the zero shortcut (no read, no hash).
        let last = fs.test_last_rebase_bytes();
        assert!((128 << 10..256 << 10).contains(&last), "rebase re-chunked {last} bytes");
        fs.test_set_rebase_hook(None);
        let seen = seen.lock().unwrap().clone();
        let after = fs.meta.get_manifest(ino).unwrap().first().copied();
        assert_eq!(seen.len(), 1, "one hook call");
        assert!(seen[0].is_some() && seen[0] != after, "the hook ran before install_root");
        assert_eq!(overlay_cost(&fs, fh), 0);
        fs.test_release(ino, fh).unwrap();
        assert!(fs.test_read(ino, 0, (2 << 20) as u32).unwrap() == model, "content after release");
    }

    #[test]
    fn a_commit_relogs_an_overlay_in_pieces_of_at_most_1_mib() {
        let (fs, dir) = fs_with_log();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, &seeded(1, 4096)).unwrap();
        let big = seeded(2, 3 << 20);
        fs.test_write(fh, 0, &big).unwrap(); // a switch: one 3 MiB extent
        assert!(!fs.test_is_streaming(fh));
        let before = fs.test_rebase_count();
        fs.commit_cut().unwrap();
        assert_eq!(fs.test_last_relog_bytes(), 3 << 20);
        assert_eq!(fs.test_rebase_count(), before, "a commit never rebases");

        // The log after the commit: Write records of at most 1 MiB that cover the extent.
        let _keep = &dir;
        fs.meta().flush_wal().unwrap();
        let mut ops: Vec<Vec<u8>> = Vec::new();
        metadata::wal::replay(&fs.meta().branch_log().expect("a write log"), &mut |r| {
            let metadata::wal::Record::Op(bytes) = r;
            ops.push(bytes.to_vec());
            Ok(())
        })
        .unwrap();
        let mut covered = 0u64;
        for raw in &ops {
            if let Some(crate::oplog::Record { op: crate::oplog::Op::Write { ino: i, offset, data }, .. }) = crate::oplog::Record::decode(raw) {
                assert_eq!(i, ino);
                assert!(data.len() as u64 <= RELOG_PIECE, "a relog piece of {} bytes", data.len());
                assert!(data[..] == big[offset as usize..offset as usize + data.len()]);
                covered += data.len() as u64;
            }
        }
        assert_eq!(covered, 3 << 20);
        fs.test_release(ino, fh).unwrap();
        assert!(fs.test_read(ino, 0, (4 << 20) as u32).unwrap() == big);
    }

    #[test]
    fn a_streaming_shrink_to_a_nonzero_size_switches_to_an_overlay() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        let old = seeded(1, 300_000);
        fs.test_write(fh, 0, &old).unwrap();
        fs.test_release(ino, fh).unwrap();
        let root = fs.meta.get_manifest(ino).unwrap()[0];

        let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
        assert!(fs.test_is_streaming(fh));
        let n = 100_000usize;
        fs.test_setattr_size(ino, Some(fh), n as u64).unwrap();
        assert!(!fs.test_is_streaming(fh), "a shrink of a stored file switches to an overlay");
        // The base is the stored root: it stays in the manifest.
        assert_eq!(fs.meta.get_manifest(ino).unwrap(), vec![root]);
        assert_eq!(fs.test_getattr(ino).unwrap().size, n as u64);
        let tail = seeded(2, 5000);
        fs.test_write(fh, 200_000, &tail).unwrap();
        fs.test_release(ino, fh).unwrap();

        let mut model = old[..n].to_vec();
        model.resize(200_000, 0);
        model.extend_from_slice(&tail);
        assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "first n bytes, zeros, the write");
        assert_eq!(fs.test_getattr(ino).unwrap().size, model.len() as u64);
        assert_ne!(fs.meta.get_manifest(ino).unwrap(), vec![root], "a new root replaces the old one");

        // A handle that streamed bytes: a shrink keeps the first n of them.
        let (ino2, fh2) = fs.test_create(1, "g", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh2, 0, &old).unwrap();
        fs.test_setattr_size(ino2, Some(fh2), n as u64).unwrap();
        assert!(!fs.test_is_streaming(fh2));
        fs.test_release(ino2, fh2).unwrap();
        assert!(fs.test_read(ino2, 0, 1 << 20).unwrap() == old[..n], "streamed bytes cut at n");
    }

    /// Race (a), window 2 (Phase 19 item 19-10): a setattr of other fields
    /// that reads the cell map in the window between the stripe step and
    /// the transient-cell insert of a closed-file size change must not
    /// write the inode in another order than its record. The size change is
    /// parked at `Pause::SizeClaimed`, the fields call at
    /// `Pause::FieldsStriped`; the log closure of the size change is the
    /// third pause (after its inode write, before its record).
    #[test]
    fn a_fields_setattr_in_the_claim_window_keeps_the_record_order() {
        use std::sync::mpsc::channel;
        const T: (i64, u32) = (1_000_000_000, 0);
        const WAIT: Duration = Duration::from_secs(10);
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, &seeded(1, 64 << 10)).unwrap();
        fs.test_release(ino, fh).unwrap();

        let (tx, rx) = channel::<&'static str>();
        let (go_s, go_s_rx) = channel::<()>();
        let (go_f, go_f_rx) = channel::<()>();
        let (go_2, go_2_rx) = channel::<()>();
        let (go_s_rx, go_f_rx) = (Mutex::new(go_s_rx), Mutex::new(go_f_rx));
        let (s_seen, f_seen) = (AtomicBool::new(false), AtomicBool::new(false));
        let hook_tx = Mutex::new(tx.clone());
        fs.test_set_pause_hook(Some(Arc::new(move |at| {
            let (seen, msg, go) = match at {
                Pause::SizeClaimed => (&s_seen, "s-claimed", &go_s_rx),
                Pause::FieldsStriped => (&f_seen, "f-armed", &go_f_rx),
                Pause::SizeStripeWait | Pause::EntryStripeWait | Pause::CommitGateWait | Pause::CommitGateReleased | Pause::FinalCommitMade => return,
            };
            if !seen.swap(true, Ordering::SeqCst) {
                hook_tx.lock().unwrap().send(msg).unwrap();
                // real time: watchdog: the hook goes on by itself after WAIT, so a test that fails does not hang
                let _ = go.lock().unwrap().recv_timeout(WAIT);
            }
        })));
        let next = |want: &str| assert_eq!(rx.recv_timeout(WAIT), Ok(want), "waiting for {want}");

        let records = Mutex::new(Vec::new());
        std::thread::scope(|sc| {
            let (fs, records) = (&fs, &records);
            let tx_s = tx.clone();
            let s = sc.spawn(move || {
                fs.setattr_size_logged(ino, 1024, &mut |op| {
                    tx_s.send("s-at-log").unwrap();
                    // real time: watchdog: the log goes on by itself after WAIT, so a test that fails does not hang
                    let _ = go_2_rx.recv_timeout(WAIT);
                    records.lock().unwrap().push(op);
                })
            });
            next("s-claimed");
            let tx_f = tx.clone();
            let f = sc.spawn(move || {
                fs.setattr_logged(ino, None, None, None, None, None, None, Some(T), &mut |op| {
                    records.lock().unwrap().push(op);
                    tx_f.send("f-done").unwrap();
                })
            });
            next("f-armed");
            go_s.send(()).unwrap();
            next("s-at-log");
            go_f.send(()).unwrap();
            // Before the fix the fields call ends here ("f-done"); after it,
            // it waits for the transient cell. The test goes on at either
            // event, not after a fixed time.
            let t = Instant::now();
            while fs.test_cell_waiters() == 0 && rx.try_recv().is_err() {
                assert!(t.elapsed() < WAIT, "the fields call neither ended nor waited for the cell");
                std::thread::yield_now();
            }
            go_2.send(()).unwrap();
            assert_eq!(s.join().unwrap(), Ok(()));
            assert!(f.join().unwrap().is_ok());
        });
        fs.test_set_pause_hook(None);

        let records = records.into_inner().unwrap();
        assert_eq!(records.len(), 2, "one size record and one fields record: {records:?}");
        let last_is_size = matches!(records[1], crate::oplog::Op::Setattr { size: Some(_), .. });
        let m = fs.meta.get_inode(ino).unwrap();
        let live = (m.mtime_sec, m.mtime_nsec);
        if last_is_size {
            assert_ne!(live, T, "the size record is last, but the fields write was last: replay gives another mtime");
        } else {
            assert_eq!(live, T, "the fields record is last, so its mtime must be the live one");
        }
    }

    #[test]
    fn write_end_gives_the_end_or_none() {
        assert_eq!(write_end(0, 0), Some(0));
        assert_eq!(write_end(MAX_FILE_SIZE - 1, 1), Some(MAX_FILE_SIZE));
        assert_eq!(write_end(MAX_FILE_SIZE, 1), None);
        assert_eq!(write_end(u64::MAX, 1), None);
    }

    #[test]
    fn dirty_move_keeps_the_sum() {
        // Costs (5, 3), total 8; the first cell goes to 2, the second to 10.
        let apply = |total: usize, m: DirtyMove| match m {
            DirtyMove::Add(d) => total + d,
            DirtyMove::Sub(d) => total - d,
        };
        let total = apply(8, dirty_move(5, 2));
        assert_eq!(apply(total, dirty_move(3, 10)), 12);
    }

    /// CR-01 of the Phase 72 review, at the base of a switch (`overlay_base`,
    /// reached through `to_overlay` and `to_overlay_fallback` with a fresh
    /// stream). A request reaches it only after a content check of the same
    /// write that read the same nodes, so a hook that fails the next reads
    /// cannot reach it there: this calls it directly. A read error of the
    /// committed state must be an errno. Before the fix it was "no content",
    /// and the switch installed an empty base over the committed bytes.
    // The rig of `patient_wait_tests` (not built with `--cfg loom`).
    #[cfg(not(loom))]
    #[test]
    fn cr01_the_base_of_a_switch_gives_the_errno_of_a_read_error() {
        let tuning = storage_engine::Tuning { pack_objects: 1, ..storage_engine::Tuning::default() };
        let rig = crate::patient_wait_tests::rig_tuned(None, tuning);
        let fs = &rig.fs;
        let (ino, fh) = fs.test_create(1, "b", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, &[7u8; 64 << 10]).unwrap();
        fs.test_release(ino, fh).unwrap();
        let base = |fs: &SliceFsFilesystem| fs.overlay_base(ino, None, 0).map(|(base, len, _, _)| (base.is_some(), len));
        assert_eq!(base(fs), Ok((true, 64 << 10)), "control: the base is the committed content");
        fs.meta().test_fail_inode_reads(ino, 1);
        let inode_fault = base(fs);
        rig.manual.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.commit_cut()).expect("the commit");
        rig.mem.fail_reads(true);
        let manifest_fault = base(fs);
        rig.mem.fail_reads(false);
        eprintln!("cr01 overlay_base: inode fault {inode_fault:?}, manifest fault {manifest_fault:?}");
        assert_eq!(inode_fault, Err(libc::EIO), "a failed inode read keeps its errno");
        assert_eq!(manifest_fault, Err(libc::EIO), "a failed manifest read keeps its errno");
        assert_eq!(base(fs), Ok((true, 64 << 10)), "the store works again");
    }

    /// CR-01 of the Phase 72 review: the reads of the committed state that the
    /// write steps use. A missing inode or manifest is "no content" (a new
    /// file); every other read error is EIO.
    // The rig of `patient_wait_tests` (not built with `--cfg loom`).
    #[cfg(not(loom))]
    #[test]
    fn cr01_the_reads_of_the_committed_state_give_the_errno_of_a_read_error() {
        let tuning = storage_engine::Tuning { pack_objects: 1, ..storage_engine::Tuning::default() };
        let rig = crate::patient_wait_tests::rig_tuned(None, tuning);
        let fs = &rig.fs;
        let (ino, fh) = fs.test_create(1, "c", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, &[9u8; 4096]).unwrap();
        fs.test_release(ino, fh).unwrap();
        let (empty, efh) = fs.test_create(1, "e", 0o644, 0, 0, 0).unwrap();
        fs.test_release(empty, efh).unwrap();
        let gone = 1 << 40;
        assert_eq!((fs.committed_size(ino), fs.has_manifest(ino), fs.has_content(ino)), (Ok(4096), Ok(true), Ok(true)));
        assert_eq!((fs.committed_size(empty), fs.has_content(empty)), (Ok(0), Ok(false)), "a new empty file");
        assert_eq!((fs.committed_size(gone), fs.has_manifest(gone), fs.has_content(gone)), (Ok(0), Ok(false), Ok(false)), "no such inode");
        fs.meta().test_fail_inode_reads(ino, 1);
        assert_eq!(fs.committed_size(ino), Err(libc::EIO), "a failed inode read");
        fs.meta().test_fail_inode_reads(ino, 1);
        assert_eq!(fs.has_content(ino), Err(libc::EIO), "a failed inode read in the content check");
        rig.manual.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.commit_cut()).expect("the commit");
        rig.mem.fail_reads(true);
        let (manifest, content) = (fs.has_manifest(ino), fs.has_content(ino));
        rig.mem.fail_reads(false);
        assert_eq!((manifest, content), (Err(libc::EIO), Err(libc::EIO)), "a failed manifest read");
        assert_eq!(fs.has_content(ino), Ok(true), "the store works again");
    }
}

/// Models of the lock protocol on the real code (Phase 21.2, TSAFE-02):
/// the commit gate (M3) and the shared dirty budget (M2). Run them with
/// `scripts/safety/model.sh`. Threads are counted with the model main thread.
#[cfg(all(test, loom))]
mod loom_tests {
    use super::*;
    use crate::locks::{stripe, NamespaceLocks};
    use raw::atomic::AtomicUsize as ModelUsize;

    /// M3, the commit gate: shared request holds against the exclusive
    /// commit, with the real `hold_shared`/`hold_exclusive`, the real
    /// `NamespaceLocks` and two shim cell locks. Threads: 4 (main, 2
    /// requests and 1 committer). Bound: the `LOOM_MAX_PREEMPTIONS` of
    /// model.sh (default 3).
    ///
    /// Each request holds the gate shared, then the stripes of two inodes
    /// (given in opposite order by the two requests; `NamespaceLocks::lock`
    /// sorts them), then its cell, and counts `started` and then `finished`.
    /// The committer holds the gate exclusively, then locks each cell once,
    /// one at a time. Invariants: no deadlock in any order (gate, stripes
    /// ascending, cell), and `started == finished` while the committer
    /// holds the gate (no request is mid-flight).
    ///
    /// What loom cannot see: loom's `RwLock` lets a new reader in whenever
    /// no writer holds it (it is reader-preferring), and loom reports
    /// deadlocks and failed asserts, not starvation. So the deadlock of
    /// `.planning/research/STACK.md` (a queued exclusive commit blocks new
    /// shared holds while a shared holder waits for the budget) is not shown
    /// here. It is covered by the debug panic of `throttle_write` under any
    /// ranked lock (the gate too), by the `Rank::Gate` same-thread rule (test
    /// `gate_after_a_lock_panics`), by the S5 gate spike and by the stress
    /// harness. `Mutex<StoreIo>` is not modeled: it is a std lock of rank 6
    /// (a leaf), with no condvar, held only for short store calls; the
    /// models replace the store with closures, and TSan and the stress run
    /// cover it. `commit_timer::commit` takes the gate through
    /// `SliceFsFilesystem::gate_exclusive`, so through `hold_exclusive` too
    /// (#839).
    #[test]
    fn loom_gate_commit_excludes_requests() {
        loom::model(|| {
            let (a, b) = (1u64, 2u64);
            assert_ne!(stripe(a), stripe(b), "the two inodes need two stripes");
            let gate = Arc::new(raw::RwLock::new(()));
            let xwaiters = Arc::new(ModelUsize::new(0));
            let wake = Arc::new(GateWake::default());
            let ns = Arc::new(NamespaceLocks::new());
            let cells = Arc::new([sync::Mutex::new_keyed(Rank::Cell, a, ()), sync::Mutex::new_keyed(Rank::Cell, b, ())]);
            let started = Arc::new(ModelUsize::new(0));
            let finished = Arc::new(ModelUsize::new(0));
            let mut threads = Vec::new();
            for (cell, inos) in [(0usize, [a, b]), (1, [b, a])] {
                let (gate, ns, cells) = (Arc::clone(&gate), Arc::clone(&ns), Arc::clone(&cells));
                let (started, finished) = (Arc::clone(&started), Arc::clone(&finished));
                threads.push(raw::thread::spawn(move || {
                    let _gate = hold_shared(&gate);
                    let _ns = ns.lock(&inos);
                    let _cell = cells[cell].lock();
                    started.fetch_add(1, Ordering::SeqCst);
                    finished.fetch_add(1, Ordering::SeqCst);
                }));
            }
            threads.push(raw::thread::spawn(move || {
                let _gate = hold_exclusive(&gate, &xwaiters, &wake);
                assert_eq!(
                    started.load(Ordering::SeqCst),
                    finished.load(Ordering::SeqCst),
                    "a request is mid-flight while the commit holds the gate"
                );
                for c in cells.iter() {
                    drop(c.lock());
                }
            }));
            for t in threads {
                t.join().unwrap();
            }
        });
    }

    /// M3b, the bounded read of the commit gate (`hold_shared_until`, the body
    /// of `gate_shared_bounded`) against an exclusive hold, with the real
    /// `hold_shared_until` and `hold_exclusive`. Threads: 3 (main, a writer
    /// and a reader with no deadline). Bound: the `LOOM_MAX_PREEMPTIONS` of
    /// model.sh (default 3).
    ///
    /// The main thread asks with a turn that gives up at once (as a wait
    /// whose deadline has passed): it gets the gate (and then no writer holds
    /// it) or `None`, and it never blocks. The reader with no turn always
    /// gets in, after the writer drops. No deadlock in any order, and no
    /// reader holds the gate while the writer does. The model passes the turn
    /// as an argument: `gate_shared_bounded` needs a `ChunkStore` for its
    /// `Patience`, which the model does not have.
    #[test]
    fn loom_gate_bounded_read_gives_up_or_gets_in() {
        loom::model(|| {
            let gate = Arc::new(raw::RwLock::new(()));
            let xwaiters = Arc::new(ModelUsize::new(0));
            let wake = Arc::new(GateWake::default());
            let writing = Arc::new(ModelUsize::new(0));
            let (g, x, k, w) = (Arc::clone(&gate), Arc::clone(&xwaiters), Arc::clone(&wake), Arc::clone(&writing));
            let writer = raw::thread::spawn(move || {
                let _gate = hold_exclusive(&g, &x, &k);
                w.fetch_add(1, Ordering::SeqCst);
                w.fetch_sub(1, Ordering::SeqCst);
            });
            let (g, k, w) = (Arc::clone(&gate), Arc::clone(&wake), Arc::clone(&writing));
            let patient = raw::thread::spawn(move || {
                let hold = hold_shared_until(&g, &k, None);
                assert!(hold.is_some(), "a reader with no deadline gets in");
                assert_eq!(w.load(Ordering::SeqCst), 0, "a reader holds the gate while the writer does");
            });
            // A turn that gives up at once: as a deadline that has passed.
            if let Some(_hold) = hold_shared_until(&gate, &wake, Some(&mut |_| false)) {
                assert_eq!(writing.load(Ordering::SeqCst), 0, "a reader holds the gate while the writer does");
            }
            writer.join().unwrap();
            patient.join().unwrap();
        });
    }

    /// M3c, the wake of the bounded read (#839): the real
    /// `hold_shared_until` with the real `GateWake::wait` as its turn, with
    /// no cancel and a limit of one hour, against the real `hold_exclusive`.
    /// Threads: 2 (main, a writer). Bound: the `LOOM_MAX_PREEMPTIONS` of
    /// model.sh (default 3).
    ///
    /// loom waits never time out, so the reader leaves its sleep only by a
    /// wake: the end of the exclusive hold (`GateWake::end` in the drop of
    /// the guard). The reader reads the count of ended holds before each ask
    /// for the gate, so an end after a failed ask always wakes it. A lost
    /// wake shows as a deadlock report. Invariants: the reader gets the gate
    /// in every order, and never while the writer holds it.
    ///
    /// The reader asks only after the writer has the gate (`held`): with no
    /// such order, loom ran 5 schedules and none of them had a failed ask,
    /// so a break with no wake at all passed (69-839-mutations.log, GW7).
    #[test]
    fn loom_gate_bounded_read_wakes_at_the_end_of_an_exclusive_hold() {
        loom::model(|| {
            let gate = Arc::new(raw::RwLock::new(()));
            let xwaiters = Arc::new(ModelUsize::new(0));
            let wake = Arc::new(GateWake::default());
            let writing = Arc::new(ModelUsize::new(0));
            let held = Arc::new(ModelUsize::new(0));
            let (g, x, k, w, h) = (Arc::clone(&gate), Arc::clone(&xwaiters), Arc::clone(&wake), Arc::clone(&writing), Arc::clone(&held));
            let writer = raw::thread::spawn(move || {
                let _gate = hold_exclusive(&g, &x, &k);
                h.store(1, Ordering::SeqCst);
                w.fetch_add(1, Ordering::SeqCst);
                w.fetch_sub(1, Ordering::SeqCst);
            });
            while held.load(Ordering::SeqCst) == 0 {
                raw::thread::yield_now();
            }
            let clock = storage_engine::SystemClock::default();
            let mut track = None;
            let mut turn = |seen: u64| {
                wake.wait(seen, &clock, Duration::from_secs(3600), &|| false, &mut track);
                true
            };
            let hold = hold_shared_until(&gate, &wake, Some(&mut turn));
            assert!(hold.is_some(), "the reader gets the gate after the writer lets go");
            assert_eq!(writing.load(Ordering::SeqCst), 0, "a reader holds the gate while the writer does");
            drop(hold);
            writer.join().unwrap();
        });
    }

    /// The budget of the M2 models (the total starts at or above it).
    const BUDGET: usize = 100;

    /// A real flush control block for the M2 models, as `throttle_write`
    /// finds it before the wait: the flusher is marked as running (the
    /// writer enters the wait only after it saw `running`) and kicked (a
    /// write at or above the budget kicks the flusher before its wait,
    /// `FlushCtl::kick_for`). Real time is not modeled: the wait limit and the
    /// pass interval are one hour, so no wait ends by time, and under loom
    /// `wait_for` never times out anyway. So a lost wakeup shows as a
    /// deadlock report, not as a slow pass (RESEARCH Pitfall 4).
    fn model_ctl() -> Arc<FlushCtl> {
        let ctl = FlushCtl::new(Arc::new(storage_engine::SystemClock::default()), Arc::new(storage_engine::BusyCounters::default()));
        ctl.throttle_wait_ms.store(3_600_000, Ordering::Relaxed);
        ctl.pass_ms.store(3_600_000, Ordering::Relaxed);
        ctl.running.store(true, Ordering::Release);
        ctl.flags.lock().kicked = true;
        Arc::new(ctl)
    }

    /// M2, the shared dirty budget: one writer over the budget in the real
    /// `throttle_wait`, against the real `flusher::flusher_loop` with a pass
    /// that, like a flusher step, lowers a model total below the budget
    /// when it finds it at or above the budget and then calls the real
    /// `FlushCtl::notify_freed` (a pass that finds nothing to free does not
    /// notify). Threads: 3 (main, writer, flusher). Bound: the
    /// `LOOM_MAX_PREEMPTIONS` of model.sh (default 3). Invariants: the
    /// writer leaves the wait with no pay (it never waits while the total
    /// is below the budget, and the notify of the pass is not lost: "the
    /// flusher lowers the total before it takes this lock to notify"), then
    /// `request_stop` ends the flusher; no deadlock in any order.
    #[test]
    fn loom_throttle_writer_leaves_after_a_pass_frees() {
        loom::model(|| {
            let ctl = model_ctl();
            let total = Arc::new(ModelUsize::new(BUDGET));
            let flusher = {
                let (ctl, total) = (Arc::clone(&ctl), Arc::clone(&total));
                raw::thread::spawn(move || {
                    crate::flusher::flusher_loop(&ctl, || {
                        if total.load(Ordering::Relaxed) >= BUDGET {
                            total.store(0, Ordering::Relaxed);
                            ctl.notify_freed();
                        }
                        true
                    })
                })
            };
            let writer = {
                let (ctl, total) = (Arc::clone(&ctl), Arc::clone(&total));
                raw::thread::spawn(move || throttle_wait(&ctl, || (total.load(Ordering::Relaxed), BUDGET)))
            };
            assert!(!writer.join().unwrap(), "the writer pays although the pass freed");
            ctl.request_stop();
            flusher.join().unwrap();
            assert_eq!(ctl.stop_exits.load(Ordering::Relaxed), 0);
        });
    }

    /// M2, the stop: two writers over the budget in the real
    /// `throttle_wait`, the real `flusher_loop` with a pass that frees
    /// nothing, and the real `FlushCtl::request_stop` (the stop step of
    /// `stop_flusher`) on the main thread. Threads: 4 (main, 2 writers,
    /// flusher). Bound: the `LOOM_MAX_PREEMPTIONS` of model.sh (default 3).
    /// Invariants: the stop wakes both writers (or they see it, or see the
    /// flusher gone, when they enter), each pays, `stop_exits` is 2, and the
    /// flusher ends; no deadlock in any order.
    #[test]
    fn loom_throttle_stop_wakes_two_writers() {
        loom::model(|| {
            let ctl = model_ctl();
            let flusher = {
                let ctl = Arc::clone(&ctl);
                raw::thread::spawn(move || crate::flusher::flusher_loop(&ctl, || true))
            };
            let writers: Vec<_> = (0..2)
                .map(|_| {
                    let ctl = Arc::clone(&ctl);
                    raw::thread::spawn(move || throttle_wait(&ctl, || (BUDGET, BUDGET)))
                })
                .collect();
            ctl.request_stop();
            for w in writers {
                assert!(w.join().unwrap(), "a writer does not pay after the stop");
            }
            assert_eq!(ctl.stop_exits.load(Ordering::Relaxed), 2);
            flusher.join().unwrap();
        });
    }

    /// The kick after an empty pass (issue #437): one writer makes two
    /// writes with the total between half the budget and the budget, each
    /// with the real `FlushCtl::kick_for`, against the real `flusher_loop`
    /// with a pass that finds no candidate (one hot file) and ends with the
    /// real `FlushCtl::end_pass`, empty. The flusher starts kicked (by the
    /// write that began pass 1). Threads: 3 (main, writer, flusher). Bound:
    /// the `LOOM_MAX_PREEMPTIONS` of model.sh (default 3). Invariant: at
    /// most 2 passes. A write that kicks in pass 1 can cause pass 2. A write
    /// that read `empty_pass` before pass 1 ended must not set `kicked`
    /// after the flusher took the kick of pass 2: that is a third empty pass.
    #[test]
    fn loom_a_kick_from_before_an_empty_pass_makes_no_third_pass() {
        loom::model(|| {
            let ctl = model_ctl();
            let passes = Arc::new(ModelUsize::new(0));
            let flusher = {
                let (ctl, passes) = (Arc::clone(&ctl), Arc::clone(&passes));
                raw::thread::spawn(move || {
                    crate::flusher::flusher_loop(&ctl, || {
                        let seq = {
                            let mut f = ctl.flags.lock();
                            f.pass_begun += 1;
                            f.pass_begun
                        };
                        passes.fetch_add(1, Ordering::Relaxed);
                        ctl.end_pass(seq, true, false);
                        true
                    })
                })
            };
            let writer = {
                let ctl = Arc::clone(&ctl);
                raw::thread::spawn(move || {
                    for _ in 0..2 {
                        ctl.kick_for(BUDGET * 3 / 4, BUDGET);
                    }
                })
            };
            writer.join().unwrap();
            ctl.request_stop();
            flusher.join().unwrap();
            let n = passes.load(Ordering::Relaxed);
            assert!(n <= 2, "{n} passes after an empty pass (at most 2)");
        });
    }
}

// Kani proofs of the size and limit arithmetic (TSAFE-04). Each harness
// writes its bound. Run with scripts/safety/kani.sh.
#[cfg(kani)]
mod proofs {
    use super::*;

    // Bound: none (any u64 offset, any usize length).
    #[kani::proof]
    fn write_end_is_exact_and_bounded() {
        let offset: u64 = kani::any();
        let len: usize = kani::any();
        let sum = u128::from(offset) + len as u128;
        match write_end(offset, len) {
            Some(e) => assert!(u128::from(e) == sum && e <= MAX_FILE_SIZE),
            None => assert!(sum > u128::from(MAX_FILE_SIZE)),
        }
    }

    // Bound: none (any usize limit).
    #[kani::proof]
    fn hard_cap_is_at_least_the_limit() {
        let limit: usize = kani::any();
        assert!(hard_cap_of(limit) >= limit);
    }

    // Bound: two cells; each old and new cost at most usize::MAX / 4, so the
    // sums fit. The two moves are applied in either order.
    #[kani::proof]
    #[kani::unwind(5)]
    fn dirty_total_stays_the_sum_of_costs() {
        let (a0, a1, b0, b1): (usize, usize, usize, usize) = (kani::any(), kani::any(), kani::any(), kani::any());
        for c in [a0, a1, b0, b1] {
            kani::assume(c <= usize::MAX / 4);
        }
        let moves = if kani::any() { [(a0, a1), (b0, b1)] } else { [(b0, b1), (a0, a1)] };
        let mut total = a0 + b0;
        for (old, cost) in moves {
            let next = match dirty_move(old, cost) {
                DirtyMove::Add(d) => total.checked_add(d),
                DirtyMove::Sub(d) => total.checked_sub(d),
            };
            total = next.expect("the shared total does not wrap");
        }
        assert_eq!(total, a1 + b1);
    }
}
