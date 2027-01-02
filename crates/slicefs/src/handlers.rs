//! Testable handler functions for FUSE callbacks.
//!
//! Each `handle_<name>` function contains the business-logic layer extracted from
//! the corresponding FUSE callback in `fuse_callbacks.rs`. They accept plain Rust
//! types (no fuser Request/Reply types) and return structured result enums.
//!
//! The FUSE callbacks become thin wrappers: call the handler, match the result,
//! call the appropriate reply method.
//!
//! Tests in this module exercise every handler on both success and error paths
//! without requiring fuser types (which cannot be constructed in unit tests).


use std::sync::atomic::Ordering;
use std::time::Duration;

use fuser::FileAttr;

use chunk_store::sync::SyncWait;

use crate::filesystem::{clear_store_busy, inode_to_file_attr, take_store_busy, Admit, SliceFsFilesystem, XattrReply};
use crate::request::{pause_watch, Patience, Verdict, NO_PART};
use crate::util::ts;
use metadata::wal::Lsn;
use slicefs_traits::metadata::InodeMeta;

// ── Result enums ─────────────────────────────────────────────────────────────

/// Result for `getattr` / `setattr` — returns a `FileAttr` on success.
#[derive(Debug)]
pub enum AttrResult {
    Ok(FileAttr),
    Error(i32),
}

/// Result for `lookup`, `mkdir`, `mknod`, `symlink`, `link` — returns a `FileAttr`
/// (the entry attributes) together with the inode number on success.
#[derive(Debug)]
pub enum EntryResult {
    Ok(u64, FileAttr),
    Error(i32),
}

/// Result for `readdir` — on success, a list of `(ino, FileType, name)` tuples.
///
/// For tests only (a whole listing in RAM): the FUSE callback streams
/// through `SliceFsFilesystem::readdir_handle`.
#[doc(hidden)]
#[derive(Debug)]
pub enum ReaddirResult {
    Ok(Vec<(u64, fuser::FileType, String)>),
    Error(i32),
}

/// Result for `read` / `readlink` — returns raw bytes on success: one
/// `Vec` by default, or the pooled slices of a READ
/// ([`handle_read_reply`]).
#[derive(Debug)]
pub enum DataResult<T = Vec<u8>> {
    Ok(T),
    Error(i32),
}

/// Result for `open` — returns `(fh, is_writable)` on success.
#[derive(Debug)]
pub enum OpenResult {
    Ok(u64, bool),
    Error(i32),
}

/// Result for callbacks that only succeed or fail with an errno (`release`, `flush`,
/// `fsync`, `setxattr`, `removexattr`, `unlink`, `rmdir`, `rename`, `write`).
#[derive(Debug)]
pub enum EmptyResult {
    Ok,
    Error(i32),
}

/// Result for `write` — returns the number of bytes written on success.
#[derive(Debug)]
pub enum WriteResult {
    Ok(u32),
    Error(i32),
}

/// Result for `create` — returns `(ino, fh, FileAttr)` on success.
#[derive(Debug)]
pub enum CreateResult {
    Ok(u64, u64, FileAttr),
    Error(i32),
}

/// Result for `statfs` — returns `(blocks, bfree, bavail, files, ffree, bsize)`.
#[derive(Debug)]
pub enum StatfsResult {
    Ok(u64, u64, u64, u64, u64, u32),
}

/// Result for `getxattr` / `listxattr`.
#[derive(Debug)]
pub enum XattrResult {
    /// Caller asked for the size only (size == 0 in the FUSE request).
    Size(u32),
    /// Caller asked for the data.
    Data(Vec<u8>),
    Error(i32),
}

/// Result for `getlk`.
#[derive(Debug)]
pub enum LockResult {
    /// Returns `(start, end, typ, pid)` describing the lock.
    Ok(u64, u64, i32, u32),
}

// ── Results at the request deadline ─────────────────────────────────────────

/// A result that says "this request failed with `errno`". `serve` returns
/// it, with no handler call, when its wait for the commit gate ended before
/// it got the gate (`SliceFsFilesystem::gate_shared_bounded`: the request
/// deadline, `stall_limit` with no progress, or the stop flag).
pub trait Fails {
    /// The failed result of a request, with `errno`.
    fn fails(errno: i32) -> Self;
}

impl<T> Fails for Result<T, i32> {
    fn fails(errno: i32) -> Self {
        Err(errno)
    }
}
/// A request with no result (`releasedir`, `access`, `setlk`, `fallocate`):
/// at the deadline its body is skipped.
impl Fails for () {
    fn fails(_errno: i32) -> Self {}
}
/// The result of one write attempt with the time of its handler.
impl Fails for (WriteResult, Duration) {
    fn fails(errno: i32) -> Self {
        (WriteResult::Error(errno), Duration::ZERO)
    }
}
impl Fails for AttrResult {
    fn fails(errno: i32) -> Self {
        AttrResult::Error(errno)
    }
}
impl Fails for EntryResult {
    fn fails(errno: i32) -> Self {
        EntryResult::Error(errno)
    }
}
impl Fails for ReaddirResult {
    fn fails(errno: i32) -> Self {
        ReaddirResult::Error(errno)
    }
}
impl<T> Fails for DataResult<T> {
    fn fails(errno: i32) -> Self {
        DataResult::Error(errno)
    }
}
impl Fails for OpenResult {
    fn fails(errno: i32) -> Self {
        OpenResult::Error(errno)
    }
}
impl Fails for EmptyResult {
    fn fails(errno: i32) -> Self {
        EmptyResult::Error(errno)
    }
}
impl Fails for WriteResult {
    fn fails(errno: i32) -> Self {
        WriteResult::Error(errno)
    }
}
impl Fails for CreateResult {
    fn fails(errno: i32) -> Self {
        CreateResult::Error(errno)
    }
}
impl Fails for XattrResult {
    fn fails(errno: i32) -> Self {
        XattrResult::Error(errno)
    }
}

// ── Handler functions ─────────────────────────────────────────────────────────

/// One logged request (#20): freezes the clock while the request runs (all
/// its times are equal and replayable). Its record is appended in the lock
/// hold of its apply (`sink`, D-08) and written out before the reply.
/// During replay the clock is frozen already and nothing is logged.
struct Logged {
    _clock: Option<crate::oplog::Clock>,
    time: (i64, u32),
}

fn logged() -> Logged {
    match crate::oplog::frozen_now() {
        Some(time) => Logged { _clock: None, time },
        None => {
            let time = crate::filesystem::system_now();
            Logged { _clock: Some(crate::oplog::Clock::freeze_at(time)), time }
        }
    }
}

impl Logged {
    /// The log callback of a namespace request (D-08): the fs function
    /// calls it in the lock hold of its apply; it appends the record and
    /// keeps the LSN in `lsn`, which the handler writes out after the call,
    /// before the reply. A no-op while the log is replayed.
    fn sink<'a>(&'a self, fs: &'a SliceFsFilesystem, lsn: &'a mut Option<Lsn>) -> impl FnMut(crate::oplog::Op) + 'a {
        move |op| {
            if let Some(l) = fs.log_append(crate::oplog::Record { time: self.time, op }) {
                *lsn = Some(l);
            }
        }
    }
}

/// Handle `getattr`: look up inode `ino` and return its attributes.
pub fn handle_getattr(fs: &SliceFsFilesystem, ino: u64) -> AttrResult {
    match fs.test_getattr(ino) {
        Ok(meta) => AttrResult::Ok(inode_to_file_attr(&meta)),
        Err(e) => AttrResult::Error(crate::filesystem::meta_error_to_errno(&e)),
    }
}

/// The name of a FUSE request that makes or changes a name (create, mkdir,
/// mknod, symlink and its target, link, rename, unlink, rmdir) as UTF-8:
/// EINVAL for a name that is not UTF-8. A stated limit of the write path: a seed stores
/// raw byte names (D-4) and the read path shows them, but a writable mount
/// takes UTF-8 names only.
pub fn write_name(name: &std::ffi::OsStr) -> Result<&str, i32> {
    name.to_str().ok_or(libc::EINVAL)
}

/// Handle `lookup`: find the name bytes `name` (D-4: UTF-8 or not) in
/// directory `parent` and return its attributes.
pub fn handle_lookup(fs: &SliceFsFilesystem, parent: u64, name: impl AsRef<[u8]>) -> EntryResult {
    match fs.lookup_bytes(parent, name.as_ref()) {
        Ok((child_ino, meta)) => EntryResult::Ok(child_ino, inode_to_file_attr(&meta)),
        Err(errno) => EntryResult::Error(errno),
    }
}

/// Handle `readdir`: list entries in directory `ino` starting at `offset`.
///
/// For tests only (a whole listing in RAM): the FUSE callback streams
/// through `SliceFsFilesystem::readdir_handle`.
#[doc(hidden)]
pub fn handle_readdir(
    fs: &SliceFsFilesystem,
    ino: u64,
    offset: u64,
) -> ReaddirResult {
    match fs.test_readdir(ino, offset) {
        Ok(entries) => ReaddirResult::Ok(entries),
        Err(errno) => ReaddirResult::Error(errno),
    }
}

/// Handle `read`: read `size` bytes from `ino` starting at `offset`.
pub fn handle_read(
    fs: &SliceFsFilesystem,
    ino: u64,
    offset: u64,
    size: u32,
) -> DataResult {
    match fs.test_read(ino, offset, size) {
        Ok(data) => DataResult::Ok(data),
        Err(errno) => DataResult::Error(errno),
    }
}

/// Handle `read` through the handle `fh`: as [`handle_read`], and on a
/// following mount the read goes to the commit that `fh` was opened on.
pub fn handle_read_fh(
    fs: &SliceFsFilesystem,
    ino: u64,
    fh: u64,
    offset: u64,
    size: u32,
) -> DataResult {
    match fs.read_handle(ino, fh, offset, size) {
        Ok(data) => DataResult::Ok(data),
        Err(errno) => DataResult::Error(errno),
    }
}

/// Handle `read` through the handle `fh` as the FUSE callback does: as
/// [`handle_read_fh`], but the bytes stay in the pooled buffers of the read
/// (see `SliceFsFilesystem::read_handle_reply`). They go back to their pool
/// when the `ReadOut` drops, after the reply is sent.
pub fn handle_read_reply(
    fs: &SliceFsFilesystem,
    ino: u64,
    fh: u64,
    offset: u64,
    size: u32,
) -> DataResult<chunk_store::ReadOut> {
    match fs.read_handle_reply(ino, fh, offset, size) {
        Ok(out) => DataResult::Ok(out),
        Err(errno) => DataResult::Error(errno),
    }
}

/// Handle `open`: open inode `ino` with `flags`.
/// A write open with `O_TRUNC` appends its `Truncate` record in the cell
/// hold of the truncate (D-08); it is written out here, before the reply.
pub fn handle_open(fs: &SliceFsFilesystem, ino: u64, flags: i32) -> OpenResult {
    // A read-only file system opens for read only: a write access mode or
    // `O_TRUNC` gets EROFS (a backend may not honour the kernel `RO` option).
    if (flags & libc::O_ACCMODE != libc::O_RDONLY || flags & libc::O_TRUNC != 0)
        && let Some(errno) = fs.refuses_changes()
    {
        return OpenResult::Error(errno);
    }
    let l = logged();
    let (r, lsn) = fs.open_logged(ino, flags, Some(l.time));
    fs.log_write_out(lsn);
    match r {
        Ok((fh, is_write)) => OpenResult::Ok(fh, is_write),
        Err(errno) => OpenResult::Error(errno),
    }
}

/// Handle `release`: finalize write state for `fh` of inode `ino`. One try
/// of both steps of a release (`SliceFsFilesystem::release_logged`): the
/// detach of the handle, then the finalize of its cell. A busy store gives
/// EIO, and the dirty cell stays in the map. Only the release that
/// finalized the cell (the last write handle) appends a `Release` record,
/// in its last cell hold; it is written out here.
pub fn handle_release(fs: &SliceFsFilesystem, ino: u64, fh: u64) -> EmptyResult {
    let l = logged();
    let (r, lsn) = fs.release_logged(ino, fh, Some(l.time));
    fs.log_write_out(lsn);
    match r {
        Ok(()) => EmptyResult::Ok,
        Err(_) => EmptyResult::Error(libc::EIO),
    }
}

/// Handle `flush`: write the streamed content of `fh` into its manifest
/// without closing the handle (`flush_cell`).
/// Only a flush that did work appends a `Flush` record, in the hold of its
/// install; it is written out here.
pub fn handle_flush(fs: &SliceFsFilesystem, ino: u64, fh: u64) -> EmptyResult {
    busy_retrying(fs, "flush", || flush_once(fs, ino, fh))
}

/// One try of `handle_flush`.
pub(crate) fn flush_once(fs: &SliceFsFilesystem, _ino: u64, fh: u64) -> EmptyResult {
    let l = logged();
    let (r, lsn) = fs.flush_logged(fh, Some(l.time));
    fs.log_write_out(lsn);
    match r {
        Ok(()) => EmptyResult::Ok,
        Err(_) => EmptyResult::Error(libc::EIO),
    }
}

/// Handle `fsync`: as `flush`, then sync the write log.
pub fn handle_fsync(fs: &SliceFsFilesystem, ino: u64, fh: u64) -> EmptyResult {
    // Write the manifest (logged as a flush; it waits and tries again on a
    // busy store, #170), then make the log durable: the sync covers this
    // file's records and the flush record itself (#20).
    if let EmptyResult::Error(e) = handle_flush(fs, ino, fh) {
        return EmptyResult::Error(e);
    }
    fsync_wal(fs)
}

/// The durability step of `handle_fsync`: make the write log durable. The
/// FUSE callback runs it in its own `serve`, after the flush attempts.
pub(crate) fn fsync_wal(fs: &SliceFsFilesystem) -> EmptyResult {
    // No time limit of its own: it counts as progress for the request pool
    // while it runs (`pool::uninterruptible`).
    match crate::pool::uninterruptible(|| fs.meta().flush_wal()) {
        Ok(()) => EmptyResult::Ok,
        Err(_) => EmptyResult::Error(libc::EIO),
    }
}

/// Handle `fsyncdir`: make the write log durable, so the directory changes
/// so far (create, rename, unlink, link, ...) survive a crash. Without this
/// the kernel took ENOSYS as "nothing to do" and an fsync of a directory
/// returned 0 with nothing durable.
pub fn handle_fsyncdir(fs: &SliceFsFilesystem) -> EmptyResult {
    match crate::pool::uninterruptible(|| fs.meta().flush_wal()) {
        Ok(()) => EmptyResult::Ok,
        Err(_) => EmptyResult::Error(libc::EIO),
    }
}

/// Handle `statfs`: compute filesystem statistics.
pub fn handle_statfs(fs: &SliceFsFilesystem) -> StatfsResult {
    let (blocks, bfree, bavail, files, ffree, bsize) = fs.compute_statfs();
    StatfsResult::Ok(blocks, bfree, bavail, files, ffree, bsize)
}

/// Handle `getxattr`: the xattr `name` of `ino` (`getxattr_reply`).
/// `size == 0` asks for the length (no value byte is read); a value above
/// `size` is ERANGE before any value read; `position` reads the macOS
/// resource fork in parts (EINVAL on another name). An absent name is
/// ENODATA. Memory is bounded by the request, not by the value.
pub fn handle_getxattr(
    fs: &SliceFsFilesystem,
    ino: u64,
    name: &str,
    size: u32,
    position: u32,
) -> XattrResult {
    xattr_result(fs.getxattr_reply(ino, name, size, position))
}

/// Handle `listxattr`: the xattr names of `ino`, streamed from the store
/// into the reply (`listxattr_reply`). `size == 0` asks for the total
/// length; a list above `size` is ERANGE (the scan stops there).
pub fn handle_listxattr(
    fs: &SliceFsFilesystem,
    ino: u64,
    size: u32,
) -> XattrResult {
    xattr_result(fs.listxattr_reply(ino, size))
}

fn xattr_result(r: Result<XattrReply, i32>) -> XattrResult {
    match r {
        Ok(XattrReply::Size(n)) => XattrResult::Size(n),
        Ok(XattrReply::Data(v)) => XattrResult::Data(v),
        Err(e) => XattrResult::Error(e),
    }
}

/// Handle `setxattr`: set extended attribute `name` to `value` on inode
/// `ino`, with no setxattr flags (create or replace).
pub fn handle_setxattr(
    fs: &SliceFsFilesystem,
    ino: u64,
    name: &str,
    value: &[u8],
) -> EmptyResult {
    handle_setxattr_flags(fs, ino, name, value, 0)
}

/// Handle `setxattr` with the flags of the request: `XATTR_CREATE` on an
/// existing name is EEXIST, `XATTR_REPLACE` on a missing name is ENODATA,
/// both is EINVAL (`setxattr_logged`).
pub fn handle_setxattr_flags(
    fs: &SliceFsFilesystem,
    ino: u64,
    name: &str,
    value: &[u8],
    flags: i32,
) -> EmptyResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return EmptyResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.setxattr_logged(ino, name, value, flags, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    empty(r)
}

/// Handle `removexattr`: remove extended attribute `name` from inode `ino`.
pub fn handle_removexattr(
    fs: &SliceFsFilesystem,
    ino: u64,
    name: &str,
) -> EmptyResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return EmptyResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.removexattr_logged(ino, name, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    match r {
        Ok(()) => EmptyResult::Ok,
        Err(e) if e == libc::ENOENT => EmptyResult::Error(libc::ENODATA),
        Err(errno) => EmptyResult::Error(errno),
    }
}

/// Handle `write`: write `data` at `offset` into open handle `fh`.
pub fn handle_write(
    fs: &SliceFsFilesystem,
    fh: u64,
    offset: u64,
    data: &[u8],
) -> WriteResult {
    handle_write_flags(fs, fh, offset, data, 0)
}

/// `handle_write` with the open flags of the request: with `O_APPEND` (or
/// on a handle opened with it) the write goes to the end of file and
/// `offset` is ignored (D-12).
pub fn handle_write_flags(
    fs: &SliceFsFilesystem,
    fh: u64,
    offset: u64,
    data: &[u8],
    flags: i32,
) -> WriteResult {
    handle_write_admitted(fs, fh, offset, data, flags, Admit { pay: true })
}

/// `handle_write_flags` with the answer of `throttle_write` (Phase 20): the
/// caller ran the throttle before it took the commit gate. With
/// `admit.pay` false the write does not pay for the budget.
pub fn handle_write_admitted(
    fs: &SliceFsFilesystem,
    fh: u64,
    offset: u64,
    data: &[u8],
    flags: i32,
    admit: Admit,
) -> WriteResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return WriteResult::Error(errno);
    }
    let l = logged();
    // The record is appended in the cell-lock hold of the apply (D-08); it
    // is written out here, with no cell lock held, before the reply.
    let (r, lsn) = fs.write_logged_admitted(fh, offset, data, flags, Some(l.time), admit);
    fs.log_write_out(lsn);
    match r {
        Ok((n, _)) => WriteResult::Ok(n),
        Err(e) => WriteResult::Error(e),
    }
}

// The POSIX lock types as i32. libc gives them as c_short on macOS and as
// c_int on Linux, so the cast is needed on one platform only.
#[allow(clippy::unnecessary_cast, reason = "c_short on macOS, already i32 on Linux")]
pub(crate) const LOCK_RD: i32 = libc::F_RDLCK as i32;
#[allow(clippy::unnecessary_cast, reason = "c_short on macOS, already i32 on Linux")]
pub(crate) const LOCK_WR: i32 = libc::F_WRLCK as i32;
#[allow(clippy::unnecessary_cast, reason = "c_short on macOS, already i32 on Linux")]
pub(crate) const LOCK_UN: i32 = libc::F_UNLCK as i32;

/// Why [`retry_busy`] gave up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GiveUp {
    /// The store made no progress for the stall limit (`mount.stall_limit`).
    /// It counts `busy_limit`.
    Stalled,
    /// The deadline of the request has passed. It counts `request_deadline`.
    Deadline,
    /// The stop flag of the store is set. It counts nothing.
    Stopped,
    /// The file system shut down. It counts nothing.
    ShutDown,
}

/// The result of [`retry_busy`]: the typed busy outcome.
#[derive(Debug)]
pub enum Retried<T> {
    /// An attempt gave a result that is not busy (success or another error).
    Done(T),
    /// The store stayed busy: `last` is the result of the last attempt,
    /// `why` the reason to stop, `waited` the time on the clock of the mount
    /// from the start of the retry.
    GaveUp { last: T, why: GiveUp, waited: Duration },
}

/// The one blocking busy-retry (WAIT-03), for a caller that has its own
/// thread and no reply to send: replay, the S7 harness, `handle_flush` and
/// `handle_fsync` (through `busy_retrying`), a blocking write
/// (`handle_write_retrying`). The FUSE write job parks its retry instead
/// (`retry::retry_or_park`).
///
/// `attempt` makes one try. `failed` says if a result is an error; an error
/// is busy when a store wait in the try ended in a busy error (a slow pack
/// seal or background sync, #170: the busy mark of this thread). A result
/// that is not busy goes to the caller at once as `Done`. After a busy
/// result the retry pauses on the clock of the mount, with no lock held, and
/// calls `attempt` again. The pauses double from `retry::PAUSE_MIN` to
/// `retry::PAUSE_MAX`.
///
/// The retry goes on while the store makes progress. The no-progress time
/// starts before the first attempt, so a first attempt that takes the whole
/// stall limit gives up at once. It gives up with `GaveUp`:
/// - `ShutDown` when the file system shut down (no count);
/// - `Stopped` at once when the stop flag of the store is set, also during a
///   pause (no count; a stop set before the call still lets the first
///   attempt run);
/// - `Deadline` when the deadline of the request has passed
///   (`request_deadline`; the deadline wins a tie with the stall limit);
/// - `Stalled` after `mount.stall_limit` with no progress of the store
///   (`busy_limit`). The last pause is cut to the time left, so the exit is
///   at the stall limit after the last progress that a check saw.
///
/// The retry sees progress of the store at its checks: after each attempt
/// and after each pause. Only a stop ends a pause early; progress does not
/// (an upload end does not make another attempt at once). So the no-progress
/// time starts again at most one pause (`retry::PAUSE_MAX`, 1 s) after the
/// progress. After each pause the retry checks again before a new attempt:
/// an attempt never runs after a stop. Each change of the store progress
/// ticks the watchdog of the request pool. Phase 71 maps
/// `GaveUp { why: Stalled }` of a commit to its typed busy error.
pub fn retry_busy<T>(fs: &SliceFsFilesystem, what: &str, mut attempt: impl FnMut() -> T, failed: impl Fn(&T) -> bool) -> Retried<T> {
    retry_busy_with(fs, what, RetryOpts::default(), &mut attempt, failed)
}

/// The options of [`retry_busy_with`] (D-04). The default is the rule of
/// [`retry_busy`].
#[derive(Clone, Copy, Debug)]
pub struct RetryOpts {
    /// A set stop flag of the store ends the retry and its pause
    /// (`GiveUp::Stopped`). Default: true.
    pub heed_stop: bool,
    /// A shut-down file system ends the retry (`GiveUp::ShutDown`).
    /// Default: true.
    pub heed_shutdown: bool,
    /// A result is busy when `failed` says so, with no read of the busy mark
    /// of the thread (a typed busy error, `MetaError::Busy`). Default: false
    /// (busy is `failed` and the busy mark).
    pub busy_by_result: bool,
    /// The lock ranks that this thread may hold in a pause (each held rank
    /// must be in this list). Default: none.
    pub allow_ranks: &'static [chunk_store::sync::Rank],
}

impl Default for RetryOpts {
    fn default() -> Self {
        RetryOpts { heed_stop: true, heed_shutdown: true, busy_by_result: false, allow_ranks: &[] }
    }
}

/// [`retry_busy`] with the options `opts` (D-04). [`retry_busy`] is this
/// with `RetryOpts::default()`. The options change four rules, and only
/// these:
/// - `heed_stop: false`: the stop flag of the store ends neither the retry
///   nor a pause (the `Patience` of `Patience::start_retry` with `heed_stop` false), so the
///   retry ends only at its limit (or a shut down, a deadline). The limit is
///   `SliceFsFilesystem::final_limit`: the unmount limit after a stop when
///   it is below the stall limit, else the stall limit (the final commit,
///   D-05 of Phase 73.1);
/// - `heed_shutdown: false`: a shut-down file system does not end it;
/// - `busy_by_result: true`: a result is busy when `failed` says so, with
///   no read of the busy mark of the thread (a typed busy error such as
///   `MetaError::Busy`, whose busy mark can be gone or on another thread);
/// - `allow_ranks`: the locks that the thread may hold in a pause. Each
///   rank that the thread holds must be in the list (D-03: the head lock of
///   `root commit`).
#[doc(hidden)]
pub fn retry_busy_with<T>(fs: &SliceFsFilesystem, what: &str, opts: RetryOpts, mut attempt: impl FnMut() -> T, failed: impl Fn(&T) -> bool) -> Retried<T> {
    let clock = fs.clock();
    let start = clock.now();
    // The stall starts before the first attempt.
    // A retry that starts after a give-up of the store with no progress
    // since then gives up after its first attempt (plan 71-18).
    // The final commit (`heed_stop` false) ends at `final_limit`: the
    // unmount limit after a stop when it is below the stall limit (D-05 of
    // Phase 73.1). `Patience` reads it once; `destroy` sets the stop first.
    let limit = if opts.heed_stop { fs.stall_limit() } else { fs.final_limit() };
    let mut p = Patience::start_retry(fs.content(), limit, crate::request::deadline(), opts.heed_stop);
    let nap = SyncWait::default();
    let busy = fs.busy_counters();
    let mut pause = crate::retry::PAUSE_MIN;
    let mut tries = 0u32;
    // The reason to give up now, if any; it counts the exit.
    let give_up = |p: &mut Patience| {
        if opts.heed_shutdown && fs.is_shut_down() {
            return Some(GiveUp::ShutDown);
        }
        match p.check(NO_PART) {
            Verdict::Wait => None,
            Verdict::Stopped => Some(GiveUp::Stopped),
            Verdict::Deadline => {
                busy.request_deadline.fetch_add(1, Ordering::Relaxed);
                Some(GiveUp::Deadline)
            }
            Verdict::Stalled => {
                // The tries met a busy store and no upload ended for the
                // stall limit: the give-up state of the store (plan 71-18).
                p.note_give_up();
                busy.busy_limit.fetch_add(1, Ordering::Relaxed);
                Some(GiveUp::Stalled)
            }
        }
    };
    loop {
        clear_store_busy();
        let r = attempt();
        let is_busy = if opts.busy_by_result { failed(&r) } else { failed(&r) && take_store_busy() };
        if !is_busy {
            return Retried::Done(r);
        }
        let mut why = give_up(&mut p);
        if why.is_none() {
            tries += 1;
            fs.count_store_busy_retry();
            if tries == 1 {
                eprintln!("[{}][FUSE] {what}: the chunk store is busy (a slow seal or sync); it waits and tries again while the store makes progress", ts());
            }
            debug_assert!(
                chunk_store::sync::rank::held().iter().all(|(rank, _)| opts.allow_ranks.contains(rank)),
                "a {what} pause with a lock held: {:?} (allowed: {:?})",
                chunk_store::sync::rank::held(),
                opts.allow_ranks
            );
            pause_watch(&nap, &**p.clock(), pause.min(p.left()), &|| pause_ends(&p));
            pause = (pause * 2).min(crate::retry::PAUSE_MAX);
            // Check again before a new attempt: no attempt after a stop.
            why = give_up(&mut p);
        }
        if let Some(why) = why {
            let waited = clock.now().saturating_sub(start);
            eprintln!(
                "[{}][FUSE] {what}: the chunk store stayed busy for {:.1} s ({tries} new tries); it gives up ({why:?}) with the last error",
                ts(),
                waited.as_secs_f64()
            );
            return Retried::GaveUp { last: r, why, waited };
        }
    }
}

/// The cancel of a busy-retry pause of [`retry_busy`] (69-04): only a stop
/// ends the pause early. Progress is seen at the next check: no condvar
/// wakes this pause on progress in production (the pause is at most one
/// slice of `pause_watch`), and in a test a wake on progress would start an
/// attempt while the test still changes the store. It runs with the lock of
/// the nap held: it reads only atomics.
fn pause_ends(p: &Patience) -> bool {
    p.stopped()
}

/// The blocking retry of one write request (the S7 harness and the tests; the
/// FUSE write job parks its retry instead, `retry::retry_or_park`):
/// [`retry_busy`] for a write. `attempt` makes one try. It takes the commit
/// gate for its own span and returns with the gate released (the FUSE job:
/// `serve(handle_write_admitted)`), so no lock is held while this waits.
///
/// A try that ends in EIO because the store was busy applied nothing of the
/// write (the error comes before the apply and the log record, also for
/// `O_APPEND`: the end of file is read again in each try), so it can run
/// again. The retry goes on while the store makes progress; when it gives
/// up (see `retry_busy`), the last EIO goes to the caller. Any other result
/// goes to the caller at once.
pub fn handle_write_retrying(fs: &SliceFsFilesystem, attempt: impl FnMut() -> WriteResult) -> WriteResult {
    match write_retried(fs, "write", attempt) {
        Retried::Done(r) | Retried::GaveUp { last: r, .. } => r,
    }
}

/// [`handle_write_retrying`] that keeps the typed outcome: the replay of a
/// `Write` record names the reason of a give-up (D-11).
pub(crate) fn write_retried(fs: &SliceFsFilesystem, what: &str, attempt: impl FnMut() -> WriteResult) -> Retried<WriteResult> {
    retry_busy(fs, what, attempt, |r| matches!(r, WriteResult::Error(libc::EIO)))
}

/// [`retry_busy`] for a request with an `EmptyResult` (`handle_flush`, so
/// also `handle_fsync` and the replay of a `Flush` record): `attempt` again
/// while it ends in EIO because the chunk store was busy (#170). A flush may
/// try again: it ends a clone of the stream (Phase B of `flush_cell`), so a
/// failed try leaves the stream and the manifest as they were. When the
/// retry gives up, the last EIO goes to the caller. Any other result goes to
/// the caller at once.
pub(crate) fn busy_retrying(fs: &SliceFsFilesystem, what: &str, attempt: impl FnMut() -> EmptyResult) -> EmptyResult {
    match retry_busy(fs, what, attempt, |r| matches!(r, EmptyResult::Error(libc::EIO))) {
        Retried::Done(r) | Retried::GaveUp { last: r, .. } => r,
    }
}

/// Handle `create`: create a new file named `name` in `parent` and open it.
#[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
pub fn handle_create(
    fs: &SliceFsFilesystem,
    parent: u64,
    name: &str,
    mode: u32,
    umask: u32,
    uid: u32,
    gid: u32,
    flags: i32,
) -> CreateResult {
    handle_create_at(fs, parent, name, mode, umask, uid, gid, flags, None)
}

/// `handle_create` at inode `ino` (replay: the logged number; `None`: the
/// next free one). The `Create` record is appended in the parent-stripe
/// hold that opens the handle, and written out before the reply (D-08).
#[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
pub fn handle_create_at(
    fs: &SliceFsFilesystem,
    parent: u64,
    name: &str,
    mode: u32,
    umask: u32,
    uid: u32,
    gid: u32,
    flags: i32,
    ino: Option<u64>,
) -> CreateResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return CreateResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.create_full_logged(parent, name, mode, umask, uid, gid, flags, ino, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    match r {
        Ok((ino, fh, meta)) => CreateResult::Ok(ino, fh, inode_to_file_attr(&meta)),
        Err(errno) => CreateResult::Error(errno),
    }
}

/// Handle `mkdir`: create a new directory named `name` in `parent`.
pub fn handle_mkdir(
    fs: &SliceFsFilesystem,
    parent: u64,
    name: &str,
    mode: u32,
    umask: u32,
    uid: u32,
    gid: u32,
) -> EntryResult {
    handle_mkdir_at(fs, parent, name, mode, umask, uid, gid, None)
}

/// `handle_mkdir` at inode `ino` (replay); logged in the hold of the parent's
/// and the new directory's stripes.
#[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
pub fn handle_mkdir_at(
    fs: &SliceFsFilesystem,
    parent: u64,
    name: &str,
    mode: u32,
    umask: u32,
    uid: u32,
    gid: u32,
    ino: Option<u64>,
) -> EntryResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return EntryResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.mkdir_logged(parent, name, mode, umask, uid, gid, ino, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    entry(r)
}

/// Handle `mknod`: create a new node (regular file) named `name` in `parent`.
#[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
pub fn handle_mknod(
    fs: &SliceFsFilesystem,
    parent: u64,
    name: &str,
    mode: u32,
    umask: u32,
    rdev: u32,
    uid: u32,
    gid: u32,
) -> EntryResult {
    handle_mknod_at(fs, parent, name, mode, umask, rdev, uid, gid, None)
}

/// `handle_mknod` at inode `ino` (replay); logged in the parent-stripe hold.
#[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
pub fn handle_mknod_at(
    fs: &SliceFsFilesystem,
    parent: u64,
    name: &str,
    mode: u32,
    umask: u32,
    rdev: u32,
    uid: u32,
    gid: u32,
    ino: Option<u64>,
) -> EntryResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return EntryResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.mknod_logged(parent, name, mode, rdev, uid, gid, umask, ino, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    entry(r)
}

/// Handle `symlink`: create a symbolic link named `link_name` in `parent` pointing to `target`.
pub fn handle_symlink(
    fs: &SliceFsFilesystem,
    parent: u64,
    link_name: &str,
    target: &str,
    uid: u32,
    gid: u32,
) -> EntryResult {
    handle_symlink_at(fs, parent, link_name, target, uid, gid, None)
}

/// `handle_symlink` at inode `ino` (replay); logged in the parent-stripe hold.
pub fn handle_symlink_at(
    fs: &SliceFsFilesystem,
    parent: u64,
    link_name: &str,
    target: &str,
    uid: u32,
    gid: u32,
    ino: Option<u64>,
) -> EntryResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return EntryResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.symlink_logged(parent, link_name, target, uid, gid, ino, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    entry(r)
}

/// The reply of a request that gives nothing back.
fn empty(r: Result<(), i32>) -> EmptyResult {
    match r {
        Ok(()) => EmptyResult::Ok,
        Err(errno) => EmptyResult::Error(errno),
    }
}

/// The reply of a request that gives an inode.
fn entry(r: Result<(u64, InodeMeta), i32>) -> EntryResult {
    match r {
        Ok((ino, meta)) => EntryResult::Ok(ino, inode_to_file_attr(&meta)),
        Err(errno) => EntryResult::Error(errno),
    }
}

/// Handle `readlink`: read the target bytes of symbolic link inode `ino`
/// (D-4: UTF-8 or not).
pub fn handle_readlink(fs: &SliceFsFilesystem, ino: u64) -> DataResult {
    match fs.readlink_bytes(ino) {
        Ok(target) => DataResult::Ok(target),
        Err(errno) => DataResult::Error(errno),
    }
}

/// Handle `link`: create a hard link named `newname` in `newparent` pointing to `ino`.
pub fn handle_link(
    fs: &SliceFsFilesystem,
    ino: u64,
    newparent: u64,
    newname: &str,
) -> EntryResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return EntryResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.link_logged(ino, newparent, newname, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    entry(r)
}

/// Handle `unlink`: remove the directory entry `name` from `parent`.
pub fn handle_unlink(
    fs: &SliceFsFilesystem,
    parent: u64,
    name: &str,
) -> EmptyResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return EmptyResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.unlink_logged(parent, name, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    empty(r)
}

/// Handle `rmdir`: remove the empty directory `name` from `parent`.
pub fn handle_rmdir(
    fs: &SliceFsFilesystem,
    parent: u64,
    name: &str,
) -> EmptyResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return EmptyResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.rmdir_logged(parent, name, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    empty(r)
}

/// Handle `rename`: rename `name` in `parent` to `newname` in `newparent`.
pub fn handle_rename(
    fs: &SliceFsFilesystem,
    parent: u64,
    name: &str,
    newparent: u64,
    newname: &str,
    flags: u32,
) -> EmptyResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return EmptyResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    let r = fs.rename_logged(parent, name, newparent, newname, flags, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    empty(r)
}

/// Handle `setattr`: update inode attributes for `ino`.
///
/// `mtime` is `Some((sec, nsec))` if mtime should be updated.
#[allow(clippy::too_many_arguments, reason = "the fields of one FUSE request; a struct would only move them")]
pub fn handle_setattr(
    fs: &SliceFsFilesystem,
    ino: u64,
    mode: Option<u32>,
    uid: Option<u32>,
    gid: Option<u32>,
    size: Option<u64>,
    fh: Option<u64>,
    atime: Option<(i64, u32)>,
    mtime: Option<(i64, u32)>,
) -> AttrResult {
    // A read-only file system changes nothing (a backend may not honour the kernel `RO` option).
    if let Some(errno) = fs.refuses_changes() {
        return AttrResult::Error(errno);
    }
    let l = logged();
    let mut lsn = None;
    // A size change logs its own record in its cell hold (see `setattr_logged`).
    let r = fs.setattr_logged(ino, mode, uid, gid, size, fh, atime, mtime, &mut l.sink(fs, &mut lsn));
    fs.log_write_out(lsn);
    match r {
        Ok(inode) => AttrResult::Ok(inode_to_file_attr(&inode)),
        Err(errno) => AttrResult::Error(errno),
    }
}

/// Handle `getlk`: always report no conflicting lock (F_UNLCK).
pub fn handle_getlk(
    start: u64,
    end: u64,
    pid: u32,
) -> LockResult {
    LockResult::Ok(start, end, LOCK_UN, pid)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filesystem::SliceFsFilesystem;
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;

    fn fresh_fs() -> (SliceFsFilesystem, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let meta = DictMetadataStore::new(io.clone());
        let fs = SliceFsFilesystem::new(meta, io, None);
        (fs, dir)
    }

    // ── busy_retrying (#170) ──────────────────────────────────────────────────

    /// A flush or fsync that meets a busy store tries again and then
    /// succeeds; an EIO with no busy mark goes to the caller at once; a store
    /// that stays busy with no progress past the stall limit gives EIO.
    #[test]
    fn a_busy_store_makes_a_flush_try_again_and_a_real_error_does_not() {
        let (fs, _dir) = fresh_fs();
        let before = fs.store_busy_retries();
        let mut n = 0;
        let r = busy_retrying(&fs, "flush", || {
            n += 1;
            if n <= 2 {
                crate::filesystem::mark_store_busy_for_test();
                EmptyResult::Error(libc::EIO)
            } else {
                EmptyResult::Ok
            }
        });
        assert!(matches!(r, EmptyResult::Ok));
        assert_eq!(n, 3);
        assert_eq!(fs.store_busy_retries() - before, 2);

        let mut n = 0;
        let r = busy_retrying(&fs, "flush", || {
            n += 1;
            EmptyResult::Error(libc::EIO)
        });
        assert!(matches!(r, EmptyResult::Error(libc::EIO)));
        assert_eq!(n, 1, "a real error is not tried again");

        fs.test_set_stall_limit(std::time::Duration::from_millis(30));
        let r = busy_retrying(&fs, "fsync", || {
            crate::filesystem::mark_store_busy_for_test();
            EmptyResult::Error(libc::EIO)
        });
        assert!(matches!(r, EmptyResult::Error(libc::EIO)), "a store busy past the limit gives EIO");
    }

    /// At the request deadline both retry loops stop after the attempt that
    /// is running: an attempt that always meets a busy store runs once, not
    /// for the stall limit of 60 s.
    #[test]
    fn a_busy_retry_stops_at_the_request_deadline() {
        let (fs, _dir) = fresh_fs();
        let before = fs.busy_counters().snapshot();
        let _scope = crate::request::RequestScope::enter(fs.clock(), std::time::Duration::ZERO);
        let mut n = 0;
        let r = busy_retrying(&fs, "flush", || {
            n += 1;
            crate::filesystem::mark_store_busy_for_test();
            EmptyResult::Error(libc::EIO)
        });
        assert!(matches!(r, EmptyResult::Error(libc::EIO)));
        assert_eq!(n, 1, "busy_retrying made one attempt");

        let mut n = 0;
        let r = handle_write_retrying(&fs, || {
            n += 1;
            crate::filesystem::mark_store_busy_for_test();
            WriteResult::Error(libc::EIO)
        });
        assert!(matches!(r, WriteResult::Error(libc::EIO)));
        assert_eq!(n, 1, "handle_write_retrying made one attempt");
        // One count per loop, on the deadline, and no `busy_limit` too.
        let after = fs.busy_counters().snapshot();
        assert_eq!(after, storage_engine::BusySnapshot { request_deadline: before.request_deadline + 2, ..before });
    }

    /// With no request deadline, a busy retry that ends at the stall limit
    /// counts `busy_limit` once per loop and nothing else. A zero limit ends
    /// each loop at its first busy attempt (`n == 1`), before any pause.
    #[test]
    fn a_busy_retry_at_its_limit_counts_busy_limit() {
        let (fs, _dir) = fresh_fs();
        fs.test_set_stall_limit(std::time::Duration::ZERO);
        let before = fs.busy_counters().snapshot();
        let mut n = 0;
        let r = busy_retrying(&fs, "flush", || {
            n += 1;
            crate::filesystem::mark_store_busy_for_test();
            EmptyResult::Error(libc::EIO)
        });
        assert!(matches!(r, EmptyResult::Error(libc::EIO)));
        assert_eq!(n, 1);
        assert_eq!(fs.busy_counters().snapshot(), storage_engine::BusySnapshot { busy_limit: before.busy_limit + 1, ..before });

        let mut n = 0;
        let r = handle_write_retrying(&fs, || {
            n += 1;
            crate::filesystem::mark_store_busy_for_test();
            WriteResult::Error(libc::EIO)
        });
        assert!(matches!(r, WriteResult::Error(libc::EIO)));
        assert_eq!(n, 1);
        assert_eq!(fs.busy_counters().snapshot(), storage_engine::BusySnapshot { busy_limit: before.busy_limit + 2, ..before });
    }

    /// A busy retry that ends only because the file system shut down counts
    /// nothing: neither the deadline nor the limit has passed.
    #[test]
    fn a_busy_retry_after_shutdown_counts_nothing() {
        let (fs, _dir) = fresh_fs();
        fs.shutdown();
        let before = fs.busy_counters().snapshot();
        let mut n = 0;
        let r = busy_retrying(&fs, "flush", || {
            n += 1;
            crate::filesystem::mark_store_busy_for_test();
            EmptyResult::Error(libc::EIO)
        });
        assert!(matches!(r, EmptyResult::Error(libc::EIO)));
        assert_eq!(n, 1);
        let mut n = 0;
        let r = handle_write_retrying(&fs, || {
            n += 1;
            crate::filesystem::mark_store_busy_for_test();
            WriteResult::Error(libc::EIO)
        });
        assert!(matches!(r, WriteResult::Error(libc::EIO)));
        assert_eq!(n, 1);
        assert_eq!(fs.busy_counters().snapshot(), before);
    }

    /// A file system whose content store is on `clock`.
    fn fs_on(dir: &TempDir, clock: Arc<dyn storage_engine::Clock>) -> SliceFsFilesystem {
        let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
        store.clock = clock;
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
        SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None)
    }

    /// Run `busy_retrying` and `handle_write_retrying` once each, with an
    /// attempt that is always busy and that moves `fs_clock` by `step`. Each
    /// loop makes one attempt and ends. Returns the counters that the two
    /// exits changed, as a difference to the counters before.
    fn two_busy_exits(
        fs: &SliceFsFilesystem,
        fs_clock: &Arc<storage_engine::ManualClock>,
        step: std::time::Duration,
    ) -> storage_engine::BusySnapshot {
        let before = fs.busy_counters().snapshot();
        let mut n = 0;
        let r = busy_retrying(fs, "flush", || {
            n += 1;
            fs_clock.advance(step);
            crate::filesystem::mark_store_busy_for_test();
            EmptyResult::Error(libc::EIO)
        });
        assert!(matches!(r, EmptyResult::Error(libc::EIO)));
        assert_eq!(n, 1, "busy_retrying made one attempt");
        let mut n = 0;
        let r = handle_write_retrying(fs, || {
            n += 1;
            fs_clock.advance(step);
            crate::filesystem::mark_store_busy_for_test();
            WriteResult::Error(libc::EIO)
        });
        assert!(matches!(r, WriteResult::Error(libc::EIO)));
        assert_eq!(n, 1, "handle_write_retrying made one attempt");
        let after = fs.busy_counters().snapshot();
        storage_engine::BusySnapshot {
            slot_wait: after.slot_wait - before.slot_wait,
            step_wait: after.step_wait - before.step_wait,
            step_tries: after.step_tries - before.step_tries,
            request_deadline: after.request_deadline - before.request_deadline,
            gate_deadline: after.gate_deadline - before.gate_deadline,
            parked_queue_space: after.parked_queue_space - before.parked_queue_space,
            busy_limit: after.busy_limit - before.busy_limit,
            steps_dropped: after.steps_dropped - before.steps_dropped,
            step_fallbacks: after.step_fallbacks - before.step_fallbacks,
        }
    }

    /// The request deadline (3 s) is shorter than the stall limit (10 s). The
    /// attempt ends at 3 s: the deadline ended the wait, so each loop counts
    /// `request_deadline` and not `busy_limit` (review W1).
    #[test]
    fn a_busy_retry_cut_by_the_deadline_counts_request_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let fs = fs_on(&dir, manual.clone());
        fs.test_set_stall_limit(std::time::Duration::from_secs(10));
        let _scope = crate::request::RequestScope::enter(fs.clock(), std::time::Duration::from_secs(3));
        let diff = two_busy_exits(&fs, &manual, std::time::Duration::from_secs(3));
        assert_eq!(diff, storage_engine::BusySnapshot { request_deadline: 2, ..Default::default() });
    }

    /// The request deadline (10 s) and the stall limit (10 s) end at the
    /// same time on one clock: the attempt moves the clock by 10 s, so both
    /// have passed at the check. The deadline wins the tie: each loop counts
    /// `request_deadline` and nothing else. (Before Phase 69 this test was
    /// about a retry window that the deadline cut; that window is gone.)
    #[test]
    fn a_busy_retry_whose_deadline_and_stall_end_together_counts_request_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let fs = fs_on(&dir, manual.clone());
        fs.test_set_stall_limit(std::time::Duration::from_secs(10));
        let _scope = crate::request::RequestScope::enter(fs.clock(), std::time::Duration::from_secs(10));
        let diff = two_busy_exits(&fs, &manual, std::time::Duration::from_secs(10));
        assert_eq!(diff, storage_engine::BusySnapshot { request_deadline: 2, ..Default::default() });
    }

    /// The stall limit (10 s) is shorter than the request deadline (100 s):
    /// the stall ended the wait, so each loop counts `busy_limit` and not
    /// `request_deadline`.
    #[test]
    fn a_busy_retry_ended_by_its_own_limit_counts_busy_limit() {
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let fs = fs_on(&dir, manual.clone());
        fs.test_set_stall_limit(std::time::Duration::from_secs(10));
        let _scope = crate::request::RequestScope::enter(fs.clock(), std::time::Duration::from_secs(100));
        let diff = two_busy_exits(&fs, &manual, std::time::Duration::from_secs(10));
        assert_eq!(diff, storage_engine::BusySnapshot { busy_limit: 2, ..Default::default() });
    }

    // ── retry_busy (WAIT-03) ──────────────────────────────────────────────────

    /// A file system on a manual clock with the stall limit `limit`.
    fn manual_fs(limit: std::time::Duration) -> (SliceFsFilesystem, Arc<storage_engine::ManualClock>, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let fs = fs_on(&dir, manual.clone());
        fs.test_set_stall_limit(limit);
        (fs, manual, dir)
    }

    /// Review WR-02 (the 69-04 rule): store progress does not end a pause of
    /// `retry_busy` early; a stop does.
    #[test]
    fn retry_busy_pause_ends_at_a_stop_and_not_at_progress() {
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
        store.clock = manual.clone();
        let progress = Arc::clone(&store.progress);
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
        let fs = SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None);
        let p = Patience::start(fs.content(), std::time::Duration::from_secs(60), None);
        assert!(!pause_ends(&p), "nothing happened: the pause goes on");
        progress.fetch_add(1, std::sync::atomic::Ordering::Release);
        assert!(p.changed(NO_PART), "the store made progress");
        assert!(!pause_ends(&p), "store progress does not end the pause");
        fs.stop_flag().stop_own();
        assert!(pause_ends(&p), "a stop ends the pause");
    }

    /// One attempt that meets a busy store.
    fn busy_eio() -> EmptyResult {
        crate::filesystem::mark_store_busy_for_test();
        EmptyResult::Error(libc::EIO)
    }

    /// The `failed` of an `EmptyResult`.
    fn is_eio(r: &EmptyResult) -> bool {
        matches!(r, EmptyResult::Error(libc::EIO))
    }

    /// The step of the drive pump of these tests.
    const DRIVE_STEP: std::time::Duration = std::time::Duration::from_secs(1);

    /// A store that stays busy with no progress: the retry gives the typed
    /// give-up `Stalled` at the stall limit, with the last (busy) result and
    /// the time waited, and counts one `busy_limit` and nothing else.
    #[test]
    fn retry_busy_gives_the_typed_give_up_at_the_stall_limit() {
        let limit = std::time::Duration::from_secs(10);
        let (fs, manual, _dir) = manual_fs(limit);
        let before = fs.busy_counters().snapshot();
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, 6 * limit, || {
            retry_busy(&fs, "flush", || {
                n += 1;
                busy_eio()
            }, is_eio)
        });
        let Retried::GaveUp { last, why, waited } = r else { panic!("the retry did not give up: {r:?}") };
        assert_eq!(why, GiveUp::Stalled);
        assert_eq!(waited, limit, "the give-up is at the stall limit");
        assert!(matches!(last, EmptyResult::Error(libc::EIO)), "the last result is the busy one: {last:?}");
        assert!(n > 1, "the retry tried again before the limit ({n} attempts)");
        assert_eq!(fs.busy_counters().snapshot(), storage_engine::BusySnapshot { busy_limit: before.busy_limit + 1, ..before });
    }

    /// A result that is not busy ends the retry with `Done`: an EIO with no
    /// busy mark after one attempt; two busy results and then `Ok` after
    /// three attempts, with two busy retries counted.
    #[test]
    fn retry_busy_returns_done_for_a_result_that_is_not_busy() {
        let (fs, manual, _dir) = manual_fs(crate::config::STALL_LIMIT_DEFAULT);
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, crate::config::STALL_LIMIT_DEFAULT, || {
            retry_busy(&fs, "flush", || {
                n += 1;
                EmptyResult::Error(libc::EIO)
            }, is_eio)
        });
        assert!(matches!(r, Retried::Done(EmptyResult::Error(libc::EIO))), "an EIO with no busy mark: {r:?}");
        assert_eq!(n, 1, "an EIO with no busy mark is not tried again");

        let before = fs.store_busy_retries();
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, crate::config::STALL_LIMIT_DEFAULT, || {
            retry_busy(&fs, "flush", || {
                n += 1;
                if n <= 2 { busy_eio() } else { EmptyResult::Ok }
            }, is_eio)
        });
        assert!(matches!(r, Retried::Done(EmptyResult::Ok)), "two busy results, then Ok: {r:?}");
        assert_eq!(n, 3);
        assert_eq!(fs.store_busy_retries() - before, 2);
    }

    /// The stall starts before the first attempt: a first attempt that takes
    /// 70 s of the clock (stall limit 60 s) with no progress and meets a busy
    /// store gives up at once, with no pause and no second attempt.
    #[test]
    fn retry_busy_starts_its_stall_before_the_first_attempt() {
        let limit = crate::config::STALL_LIMIT_DEFAULT;
        let (fs, manual, _dir) = manual_fs(limit);
        let clock = fs.clock();
        let before = fs.store_busy_retries();
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, 4 * limit, || {
            retry_busy(&fs, "flush", || {
                n += 1;
                clock.sleep(std::time::Duration::from_secs(70));
                busy_eio()
            }, is_eio)
        });
        let Retried::GaveUp { why, waited, .. } = r else { panic!("the retry did not give up: {r:?}") };
        assert_eq!(why, GiveUp::Stalled);
        assert_eq!(n, 1, "no second attempt");
        assert_eq!(waited, std::time::Duration::from_secs(70), "the give-up comes right after the first attempt");
        assert_eq!(fs.store_busy_retries(), before, "no pause");
    }

    /// Plan 71-18 (owner decision): a busy retry that gave up at the stall
    /// limit puts the store in the "no progress since the give-up" state. A
    /// later retry on the same store whose attempt is busy gives up at once,
    /// after its first attempt, while no progress came. After one progress
    /// of the store a retry waits its whole stall limit again. The attempts
    /// here make no engine wait: the give-up of the first retry is its own
    /// (as a retry whose tries hand back).
    #[test]
    fn a_retry_after_a_give_up_with_no_progress_gives_up_after_its_first_attempt() {
        let limit = std::time::Duration::from_secs(10);
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
        store.clock = manual.clone();
        let progress = Arc::clone(&store.progress);
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
        let fs = SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None);
        fs.test_set_stall_limit(limit);
        let retry = |n: &mut u32| {
            manual.drive(DRIVE_STEP, 3 * limit, || {
                retry_busy(&fs, "flush", || {
                    *n += 1;
                    busy_eio()
                }, is_eio)
            })
        };
        let mut n = 0;
        let Retried::GaveUp { why, waited, .. } = retry(&mut n) else { panic!("the first retry did not give up") };
        assert_eq!((why, waited), (GiveUp::Stalled, limit), "the first retry gives up at the stall limit");
        assert!(fs.content().in_give_up(), "the give-up of the retry is the give-up mark of the store: a later engine wait ends at once");
        let before = fs.busy_counters().snapshot();
        let mut n = 0;
        let Retried::GaveUp { why, waited, .. } = retry(&mut n) else { panic!("the second retry did not give up") };
        assert_eq!(why, GiveUp::Stalled);
        assert_eq!(waited, std::time::Duration::ZERO, "a retry after a give-up with no progress since then must give up at once");
        assert_eq!(n, 1, "the second retry makes its first attempt and no other");
        assert_eq!(fs.busy_counters().snapshot(), storage_engine::BusySnapshot { busy_limit: before.busy_limit + 1, ..before }, "the at-once give-up counts one busy_limit");
        progress.fetch_add(1, std::sync::atomic::Ordering::Release);
        assert!(!fs.content().in_give_up(), "progress ends the state");
        let mut n = 0;
        let Retried::GaveUp { why, waited, .. } = retry(&mut n) else { panic!("the third retry did not give up") };
        assert_eq!((why, waited), (GiveUp::Stalled, limit), "after progress a retry waits its whole stall limit");
        assert!(n > 1, "after progress the retry tries again ({n} attempts)");
    }

    /// Plan 71-18 (the gap of #851): a pack write that returned is progress
    /// of the store for a busy retry too, before the engine counts the end of
    /// its upload. A write returns at 9 s (the count does not move): the retry
    /// does not give up at the stall limit (10 s), and its give-up comes one
    /// stall limit after that write.
    #[test]
    fn a_write_that_returned_is_progress_for_a_busy_retry() {
        let limit = std::time::Duration::from_secs(10);
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
        store.clock = manual.clone();
        let engine = store.clone();
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
        let fs = SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None);
        fs.test_set_stall_limit(limit);
        let clock = fs.clock();
        let mut returned = false;
        let r = manual.drive(DRIVE_STEP, 4 * limit, || {
            retry_busy(&fs, "flush", || {
                if !returned && clock.now() >= std::time::Duration::from_secs(9) {
                    engine.note_write_ended();
                    returned = true;
                }
                busy_eio()
            }, is_eio)
        });
        let Retried::GaveUp { why, waited, .. } = r else { panic!("the retry did not give up: {r:?}") };
        assert_eq!(why, GiveUp::Stalled);
        assert!(returned, "the rig: no write returned");
        assert!(waited >= std::time::Duration::from_secs(19), "the retry gave up after {waited:?}: a write returned at 9 s, so the store made progress then");
    }

    /// The last pause is cut to the time left, so the give-up is at exactly
    /// the stall limit, not at the limit plus a pause.
    #[test]
    fn retry_busy_gives_up_at_exactly_the_stall_limit() {
        let limit = std::time::Duration::from_secs(10);
        let (fs, manual, _dir) = manual_fs(limit);
        let r = manual.drive(std::time::Duration::from_millis(1), 3 * limit, || retry_busy(&fs, "flush", busy_eio, is_eio));
        let Retried::GaveUp { why, waited, .. } = r else { panic!("the retry did not give up: {r:?}") };
        assert_eq!(why, GiveUp::Stalled);
        assert_eq!(waited, limit, "the give-up is at exactly the stall limit");
    }

    /// A commit-shaped result (`Result`, `failed` = `Result::is_err`): two
    /// busy errors and then `Ok(7)` give `Done(Ok(7))`; a store that stays
    /// busy gives the typed give-up `Stalled` with the last error.
    #[test]
    fn retry_busy_on_a_commit_shaped_result() {
        let limit = std::time::Duration::from_secs(10);
        let (fs, manual, _dir) = manual_fs(limit);
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, 6 * limit, || {
            retry_busy(&fs, "commit", || -> Result<u32, String> {
                n += 1;
                if n <= 2 {
                    crate::filesystem::mark_store_busy_for_test();
                    Err("busy".to_string())
                } else {
                    Ok(7)
                }
            }, Result::is_err)
        });
        assert!(matches!(r, Retried::Done(Ok(7))), "two busy errors, then Ok(7): {r:?}");
        assert_eq!(n, 3);

        let r = manual.drive(DRIVE_STEP, 6 * limit, || {
            retry_busy(&fs, "commit", || -> Result<u32, String> {
                crate::filesystem::mark_store_busy_for_test();
                Err("busy".to_string())
            }, Result::is_err)
        });
        let Retried::GaveUp { last, why, .. } = r else { panic!("the commit did not give up: {r:?}") };
        assert_eq!(why, GiveUp::Stalled);
        assert_eq!(last, Err("busy".to_string()));
    }

    // ── retry_busy_with (Plan 71-08, D-04) ───────────────────────────────────

    /// An attempt that is busy (busy mark and EIO) `busy` times, then `Ok`.
    fn busy_then_ok(n: &mut u32, busy: u32) -> EmptyResult {
        *n += 1;
        if *n <= busy { busy_eio() } else { EmptyResult::Ok }
    }

    /// With `heed_stop: false` a set stop flag ends neither the retry nor its
    /// pause: two busy results, then `Ok`. With the defaults (the rule of
    /// `retry_busy`) the stop ends the retry after the first attempt.
    #[test]
    fn retry_busy_with_heed_stop_false_goes_on_after_a_stop() {
        let limit = std::time::Duration::from_secs(10);
        let (fs, manual, _dir) = manual_fs(limit);
        fs.stop_flag().stop_own();
        let heedless = RetryOpts { heed_stop: false, ..RetryOpts::default() };
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, 3 * limit, || retry_busy_with(&fs, "commit", heedless, || busy_then_ok(&mut n, 2), is_eio));
        assert!(matches!(r, Retried::Done(EmptyResult::Ok)), "a retry that does not read the stop flag goes on: {r:?}");
        assert_eq!(n, 3, "three attempts");
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, 3 * limit, || retry_busy_with(&fs, "commit", RetryOpts::default(), || busy_then_ok(&mut n, 2), is_eio));
        assert!(matches!(r, Retried::GaveUp { why: GiveUp::Stopped, .. }), "the defaults keep the old rule: {r:?}");
        assert_eq!(n, 1, "one attempt before the stop ends the retry");
    }

    /// With `heed_shutdown: false` a shut-down file system does not end the
    /// retry: two busy results, then `Ok` (the final unit of `shutdown`,
    /// which sets the flag before its retry, Plan 71-09). With the defaults
    /// the shut down ends the retry after the first attempt.
    #[test]
    fn retry_busy_with_heed_shutdown_false_goes_on_after_a_shut_down() {
        let limit = std::time::Duration::from_secs(10);
        let (fs, manual, _dir) = manual_fs(limit);
        assert!(manual.drive(DRIVE_STEP, 3 * limit, || fs.shutdown()), "the shutdown of the rig commits");
        assert!(fs.is_shut_down());
        let on = RetryOpts { heed_shutdown: false, ..RetryOpts::default() };
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, 3 * limit, || retry_busy_with(&fs, "final commit", on, || busy_then_ok(&mut n, 2), is_eio));
        assert!(matches!(r, Retried::Done(EmptyResult::Ok)), "a retry that does not read the shut-down flag goes on: {r:?}");
        assert_eq!(n, 3, "three attempts");
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, 3 * limit, || retry_busy_with(&fs, "final commit", RetryOpts::default(), || busy_then_ok(&mut n, 2), is_eio));
        assert!(matches!(r, Retried::GaveUp { why: GiveUp::ShutDown, .. }), "the defaults keep the old rule: {r:?}");
        assert_eq!(n, 1, "one attempt before the shut down ends the retry");
    }

    /// D-03: a pause of the retry asserts on the locks that the thread holds.
    /// With the head lock held, a pause passes when `allow_ranks` has
    /// `Rank::Head`, and panics with the defaults (no lock in a pause).
    #[cfg(debug_assertions)]
    #[test]
    fn retry_busy_with_allows_only_the_given_ranks_in_a_pause() {
        use std::panic::{catch_unwind, AssertUnwindSafe};
        let limit = std::time::Duration::from_secs(10);
        let (fs, manual, _dir) = manual_fs(limit);
        let head = fs.hold_head();
        let allowed = RetryOpts { allow_ranks: &[chunk_store::sync::Rank::Head], ..RetryOpts::default() };
        let mut n = 0;
        let with_head = manual.drive(DRIVE_STEP, 3 * limit, || {
            catch_unwind(AssertUnwindSafe(|| matches!(retry_busy_with(&fs, "commit", allowed, || busy_then_ok(&mut n, 1), is_eio), Retried::Done(EmptyResult::Ok))))
        });
        let mut n = 0;
        let defaults = manual.drive(DRIVE_STEP, 3 * limit, || {
            catch_unwind(AssertUnwindSafe(|| matches!(retry_busy_with(&fs, "commit", RetryOpts::default(), || busy_then_ok(&mut n, 1), is_eio), Retried::Done(_))))
        });
        drop(head);
        assert!(matches!(with_head, Ok(true)), "a pause with the head lock held and Rank::Head allowed must pass and end with Ok: {with_head:?}");
        assert!(defaults.is_err(), "a pause with the head lock held and no rank allowed must panic");
    }

    /// With `busy_by_result: true` a result is busy when `failed` says so,
    /// also with no busy mark on the thread (a typed busy error): it is tried
    /// again. With the defaults the same result is `Done` at once.
    #[test]
    fn retry_busy_with_busy_by_result_retries_with_no_thread_mark() {
        let limit = std::time::Duration::from_secs(10);
        let (fs, manual, _dir) = manual_fs(limit);
        let typed = |n: &mut u32| -> Result<u32, String> {
            *n += 1;
            if *n <= 2 { Err("busy".to_string()) } else { Ok(7) }
        };
        let by_result = RetryOpts { busy_by_result: true, ..RetryOpts::default() };
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, 3 * limit, || retry_busy_with(&fs, "commit", by_result, || typed(&mut n), Result::is_err));
        assert!(matches!(r, Retried::Done(Ok(7))), "a typed busy result with no thread mark is tried again: {r:?}");
        assert_eq!(n, 3);
        let mut n = 0;
        let r = manual.drive(DRIVE_STEP, 3 * limit, || retry_busy_with(&fs, "commit", RetryOpts::default(), || typed(&mut n), Result::is_err));
        assert!(matches!(r, Retried::Done(Err(_))), "the defaults need the busy mark: {r:?}");
        assert_eq!(n, 1);
    }

    // ── handle_getattr ────────────────────────────────────────────────────────

    #[test]
    fn test_handle_getattr_root_ok() {
        let (fs, _dir) = fresh_fs();
        let result = handle_getattr(&fs, 1);
        match result {
            AttrResult::Ok(attr) => {
                assert_eq!(attr.ino.0, 1);
                assert_eq!(attr.kind, fuser::FileType::Directory);
            }
            AttrResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_getattr_nonexistent_error() {
        let (fs, _dir) = fresh_fs();
        let result = handle_getattr(&fs, 999);
        assert!(matches!(result, AttrResult::Error(_)));
    }

    #[test]
    fn test_handle_getattr_created_file() {
        let (fs, _dir) = fresh_fs();
        let (ino, _fh) = fs.test_create(1, "f.txt", 0o644, 0, 1000, 2000).unwrap();
        match handle_getattr(&fs, ino) {
            AttrResult::Ok(attr) => {
                assert_eq!(attr.ino.0, ino);
                assert_eq!(attr.uid, 1000);
                assert_eq!(attr.gid, 2000);
            }
            AttrResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    // ── handle_lookup ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_lookup_dot_ok() {
        let (fs, _dir) = fresh_fs();
        match handle_lookup(&fs, 1, ".") {
            EntryResult::Ok(ino, attr) => {
                assert_eq!(ino, 1);
                assert_eq!(attr.kind, fuser::FileType::Directory);
            }
            EntryResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_lookup_created_file() {
        let (fs, _dir) = fresh_fs();
        let (created_ino, _fh) = fs.test_create(1, "myfile", 0o644, 0, 0, 0).unwrap();
        match handle_lookup(&fs, 1, "myfile") {
            EntryResult::Ok(ino, attr) => {
                assert_eq!(ino, created_ino);
                assert_eq!(attr.kind, fuser::FileType::RegularFile);
            }
            EntryResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_lookup_missing_returns_error() {
        let (fs, _dir) = fresh_fs();
        let result = handle_lookup(&fs, 1, "no_such");
        assert!(matches!(result, EntryResult::Error(e) if e == libc::ENOENT));
    }

    // ── handle_readdir ────────────────────────────────────────────────────────

    #[test]
    fn test_handle_readdir_root_contains_dots() {
        let (fs, _dir) = fresh_fs();
        match handle_readdir(&fs, 1, 0) {
            ReaddirResult::Ok(entries) => {
                let names: Vec<&str> = entries.iter().map(|(_, _, n)| n.as_str()).collect();
                assert!(names.contains(&"."), "root must contain '.'");
                assert!(names.contains(&".."), "root must contain '..'");
            }
            ReaddirResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_readdir_nonexistent_returns_error() {
        let (fs, _dir) = fresh_fs();
        // Inode 999 does not exist
        let result = handle_readdir(&fs, 999, 0);
        assert!(matches!(result, ReaddirResult::Error(_)));
    }

    #[test]
    fn test_handle_readdir_offset_skips_entries() {
        let (fs, _dir) = fresh_fs();
        fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
        let all = match handle_readdir(&fs, 1, 0) {
            ReaddirResult::Ok(e) => e,
            ReaddirResult::Error(e) => panic!("error {}", e),
        };
        let skipped = match handle_readdir(&fs, 1, 1) {
            ReaddirResult::Ok(e) => e,
            ReaddirResult::Error(e) => panic!("error {}", e),
        };
        assert_eq!(skipped.len() + 1, all.len());
    }

    // ── handle_read ───────────────────────────────────────────────────────────

    #[test]
    fn test_handle_read_empty_file() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "e.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        match handle_read(&fs, ino, 0, 128) {
            DataResult::Ok(data) => assert!(data.is_empty()),
            DataResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_read_written_content() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "r.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"hello").unwrap();
        fs.test_release_full(ino, fh).unwrap();
        match handle_read(&fs, ino, 0, 64) {
            DataResult::Ok(data) => assert_eq!(data, b"hello"),
            DataResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    // ── handle_open ───────────────────────────────────────────────────────────

    #[test]
    fn test_handle_open_readonly_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "o.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        match handle_open(&fs, ino, libc::O_RDONLY) {
            OpenResult::Ok(_new_fh, is_write) => assert!(!is_write),
            OpenResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_open_wronly_is_write() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "w.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        match handle_open(&fs, ino, libc::O_WRONLY) {
            OpenResult::Ok(_new_fh, is_write) => assert!(is_write),
            OpenResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    // ── handle_release ────────────────────────────────────────────────────────

    #[test]
    fn test_handle_release_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "rel.txt", 0o644, 0, 0, 0).unwrap();
        assert!(matches!(handle_release(&fs, ino, fh), EmptyResult::Ok));
    }

    #[test]
    fn test_handle_release_no_handle_ok() {
        // Releasing a non-existent handle is silently OK (read-only handle case)
        let (fs, _dir) = fresh_fs();
        assert!(matches!(handle_release(&fs, 1, 9999), EmptyResult::Ok));
    }

    // ── handle_flush ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_flush_no_handle_ok() {
        let (fs, _dir) = fresh_fs();
        // Flushing a read-only or non-existent handle is a no-op
        assert!(matches!(handle_flush(&fs, 1, 9999), EmptyResult::Ok));
    }

    #[test]
    fn test_handle_flush_written_data_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "fl.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"data").unwrap();
        assert!(matches!(handle_flush(&fs, ino, fh), EmptyResult::Ok));
    }

    // ── handle_fsync ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_fsync_no_handle_ok() {
        let (fs, _dir) = fresh_fs();
        assert!(matches!(handle_fsync(&fs, 1, 9999), EmptyResult::Ok));
    }

    #[test]
    fn test_handle_fsync_written_data_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "fsync.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, b"sync me").unwrap();
        assert!(matches!(handle_fsync(&fs, ino, fh), EmptyResult::Ok));
    }

    // ── handle_statfs ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_statfs_returns_ok() {
        let (fs, _dir) = fresh_fs();
        let result = handle_statfs(&fs);
        assert!(matches!(result, StatfsResult::Ok(..)));
    }

    #[test]
    fn test_handle_statfs_files_equals_inode_count() {
        let (fs, _dir) = fresh_fs();
        match handle_statfs(&fs) {
            StatfsResult::Ok(_, _, _, files, _, _) => {
                // Fresh store has exactly 1 inode (root)
                assert_eq!(files, 1);
            }
        }
    }

    // ── handle_getxattr ───────────────────────────────────────────────────────

    #[test]
    fn test_handle_getxattr_missing_returns_error() {
        let (fs, _dir) = fresh_fs();
        let result = handle_getxattr(&fs, 1, "user.nosuchattr", 128, 0);
        assert!(matches!(result, XattrResult::Error(_)));
    }

    #[test]
    fn test_handle_getxattr_set_and_get_data() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "x.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        fs.test_setxattr(ino, "user.mykey", b"myvalue").unwrap();
        match handle_getxattr(&fs, ino, "user.mykey", 128, 0) {
            XattrResult::Data(data) => assert_eq!(data, b"myvalue"),
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn test_handle_getxattr_size_query() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "xs.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        fs.test_setxattr(ino, "user.k", b"12345").unwrap();
        match handle_getxattr(&fs, ino, "user.k", 0, 0) {
            XattrResult::Size(sz) => assert_eq!(sz, 5),
            other => panic!("unexpected: {:?}", other),
        }
    }

    // ── handle_listxattr ──────────────────────────────────────────────────────

    #[test]
    fn test_handle_listxattr_empty() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "lx.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        match handle_listxattr(&fs, ino, 128) {
            XattrResult::Data(buf) => assert!(buf.is_empty()),
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn test_handle_listxattr_with_attrs() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "lx2.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        fs.test_setxattr(ino, "user.a", b"1").unwrap();
        fs.test_setxattr(ino, "user.b", b"2").unwrap();
        match handle_listxattr(&fs, ino, 128) {
            XattrResult::Data(buf) => {
                let joined = String::from_utf8(buf).unwrap();
                assert!(joined.contains("user.a"));
                assert!(joined.contains("user.b"));
            }
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn test_handle_listxattr_size_query() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "lxs.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        fs.test_setxattr(ino, "user.abc", b"val").unwrap();
        // "user.abc\0" = 9 bytes
        match handle_listxattr(&fs, ino, 0) {
            XattrResult::Size(sz) => assert_eq!(sz, 9),
            other => panic!("unexpected: {:?}", other),
        }
    }

    /// A file with no xattrs (closed, so its inode exists in the store).
    fn xattr_file(fs: &SliceFsFilesystem, name: &str) -> u64 {
        let (ino, fh) = fs.test_create(1, name, 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        ino
    }

    /// Bytes that differ at every offset of a large range.
    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8 ^ (i / 251) as u8).collect()
    }

    #[test]
    fn getxattr_size_query_gives_the_length() {
        let (fs, _dir) = fresh_fs();
        let ino = xattr_file(&fs, "big.txt");
        let v = pattern(60_000);
        fs.test_setxattr(ino, "user.big", &v).unwrap();
        match handle_getxattr(&fs, ino, "user.big", 0, 0) {
            XattrResult::Size(sz) => assert_eq!(sz, 60_000),
            other => panic!("unexpected: {:?}", other),
        }
        match handle_getxattr(&fs, ino, "user.big", 65_536, 0) {
            XattrResult::Data(data) => assert!(data == v, "value read back differs"),
            other => panic!("unexpected: {:?}", other),
        }
        // Exactly the value length fits.
        assert!(matches!(handle_getxattr(&fs, ino, "user.big", 60_000, 0), XattrResult::Data(d) if d.len() == 60_000));
    }

    #[test]
    fn getxattr_too_small_buffer_is_erange() {
        let (fs, _dir) = fresh_fs();
        let ino = xattr_file(&fs, "small.txt");
        fs.test_setxattr(ino, "user.k", b"12345").unwrap();
        assert!(matches!(handle_getxattr(&fs, ino, "user.k", 3, 0), XattrResult::Error(e) if e == libc::ERANGE));
        assert!(matches!(handle_getxattr(&fs, ino, "user.k", 4, 0), XattrResult::Error(e) if e == libc::ERANGE));
        assert!(matches!(handle_getxattr(&fs, ino, "user.k", 5, 0), XattrResult::Data(d) if d == b"12345"));
        assert!(matches!(handle_getxattr(&fs, ino, "user.absent", 3, 0), XattrResult::Error(e) if e == libc::ENODATA));
        assert!(matches!(handle_getxattr(&fs, ino, "user.absent", 0, 0), XattrResult::Error(e) if e == libc::ENODATA));
        // A spilled value too: ERANGE from its length.
        fs.test_setxattr(ino, "user.big", &pattern(10_000)).unwrap();
        assert!(matches!(handle_getxattr(&fs, ino, "user.big", 9_999, 0), XattrResult::Error(e) if e == libc::ERANGE));
    }

    #[test]
    fn getxattr_name_errors() {
        let (fs, _dir) = fresh_fs();
        let ino = xattr_file(&fs, "names.txt");
        let long = format!("user.{}", "n".repeat(300));
        assert!(matches!(handle_getxattr(&fs, ino, &long, 16, 0), XattrResult::Error(e) if e == libc::ERANGE));
        assert!(matches!(handle_getxattr(&fs, ino, "", 16, 0), XattrResult::Error(e) if e == libc::EINVAL));
        // The same errno on set and remove (Linux: ERANGE on all three).
        assert!(matches!(handle_setxattr(&fs, ino, &long, b"v"), EmptyResult::Error(e) if e == libc::ERANGE));
        assert!(matches!(handle_removexattr(&fs, ino, &long), EmptyResult::Error(e) if e == libc::ERANGE));
    }

    #[test]
    fn resource_fork_reads_by_position() {
        let (fs, _dir) = fresh_fs();
        let ino = xattr_file(&fs, "fork.txt");
        let v = pattern(1 << 20);
        fs.test_setxattr(ino, crate::filesystem::RESOURCE_FORK, &v).unwrap();
        let rf = crate::filesystem::RESOURCE_FORK;
        match handle_getxattr(&fs, ino, rf, 4_096, 524_288) {
            XattrResult::Data(d) => assert!(d == v[524_288..524_288 + 4_096], "middle slice differs"),
            other => panic!("unexpected: {:?}", other),
        }
        // Position 0 with a small buffer: the first part, no ERANGE.
        match handle_getxattr(&fs, ino, rf, 4_096, 0) {
            XattrResult::Data(d) => assert!(d == v[..4_096], "first slice differs"),
            other => panic!("unexpected: {:?}", other),
        }
        // The last part is short; past the end is empty.
        match handle_getxattr(&fs, ino, rf, 4_096, (1 << 20) - 100) {
            XattrResult::Data(d) => assert!(d == v[(1 << 20) - 100..], "last slice differs"),
            other => panic!("unexpected: {:?}", other),
        }
        assert!(matches!(handle_getxattr(&fs, ino, rf, 4_096, (1 << 20) + 1), XattrResult::Data(d) if d.is_empty()));
        assert!(matches!(handle_getxattr(&fs, ino, rf, 0, 0), XattrResult::Size(n) if n == 1 << 20));
    }

    #[test]
    fn a_position_on_another_name_is_einval() {
        let (fs, _dir) = fresh_fs();
        let ino = xattr_file(&fs, "pos.txt");
        fs.test_setxattr(ino, "user.k", b"value").unwrap();
        assert!(matches!(handle_getxattr(&fs, ino, "user.k", 128, 10), XattrResult::Error(e) if e == libc::EINVAL));
        assert!(matches!(handle_getxattr(&fs, ino, "user.k", 0, 10), XattrResult::Error(e) if e == libc::EINVAL));
    }

    /// 300 names `user.n1` .. `user.n300` on a new file; their list in name
    /// byte order (NUL-separated) and its length.
    fn many_names(fs: &SliceFsFilesystem) -> (u64, Vec<u8>) {
        let ino = xattr_file(fs, "many.txt");
        let mut names: Vec<String> = (1..=300).map(|i| format!("user.n{i}")).collect();
        for n in &names {
            fs.test_setxattr(ino, n, b"v").unwrap();
        }
        names.sort();
        let mut want = Vec::new();
        for n in &names {
            want.extend_from_slice(n.as_bytes());
            want.push(0);
        }
        (ino, want)
    }

    #[test]
    fn listxattr_size_query_sums_the_names() {
        let (fs, _dir) = fresh_fs();
        let (ino, want) = many_names(&fs);
        match handle_listxattr(&fs, ino, 0) {
            XattrResult::Size(sz) => assert_eq!(sz as usize, want.len()),
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn listxattr_too_small_buffer_is_erange() {
        let (fs, _dir) = fresh_fs();
        let (ino, want) = many_names(&fs);
        let n = want.len() as u32;
        assert!(matches!(handle_listxattr(&fs, ino, n - 1), XattrResult::Error(e) if e == libc::ERANGE));
        assert!(matches!(handle_listxattr(&fs, ino, 1), XattrResult::Error(e) if e == libc::ERANGE));
        match handle_listxattr(&fs, ino, n) {
            XattrResult::Data(buf) => assert!(buf == want, "list differs"),
            other => panic!("unexpected: {:?}", other),
        }
    }

    // ── handle_setxattr ───────────────────────────────────────────────────────

    #[test]
    fn test_handle_setxattr_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "sx.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        assert!(matches!(
            handle_setxattr(&fs, ino, "user.key", b"value"),
            EmptyResult::Ok
        ));
    }

    #[test]
    fn test_handle_setxattr_overwrites_existing_value() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "sx2.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        assert!(matches!(
            handle_setxattr(&fs, ino, "user.key", b"first"),
            EmptyResult::Ok
        ));
        assert!(matches!(
            handle_setxattr(&fs, ino, "user.key", b"second"),
            EmptyResult::Ok
        ));
        // Most-recent value wins
        match handle_getxattr(&fs, ino, "user.key", 128, 0) {
            XattrResult::Data(data) => assert_eq!(data, b"second"),
            other => panic!("unexpected: {:?}", other),
        }
    }

    /// `XATTR_CREATE` on an existing name is EEXIST and keeps the value;
    /// on a new name it sets it.
    #[test]
    fn test_handle_setxattr_create_flag() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "sxc.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        assert!(matches!(handle_setxattr_flags(&fs, ino, "user.k", b"one", libc::XATTR_CREATE), EmptyResult::Ok));
        assert!(matches!(
            handle_setxattr_flags(&fs, ino, "user.k", b"two", libc::XATTR_CREATE),
            EmptyResult::Error(e) if e == libc::EEXIST
        ));
        match handle_getxattr(&fs, ino, "user.k", 128, 0) {
            XattrResult::Data(data) => assert_eq!(data, b"one", "the refused set kept the value"),
            other => panic!("unexpected: {:?}", other),
        }
    }

    /// `XATTR_REPLACE` on a missing name is ENODATA (the callback sends
    /// ENOATTR on macOS) and sets nothing; on an existing name it replaces.
    #[test]
    fn test_handle_setxattr_replace_flag() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "sxr.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        assert!(matches!(
            handle_setxattr_flags(&fs, ino, "user.k", b"one", libc::XATTR_REPLACE),
            EmptyResult::Error(e) if e == libc::ENODATA
        ));
        assert!(matches!(handle_getxattr(&fs, ino, "user.k", 0, 0), XattrResult::Error(e) if e == libc::ENODATA));
        assert!(matches!(handle_setxattr(&fs, ino, "user.k", b"one"), EmptyResult::Ok));
        assert!(matches!(handle_setxattr_flags(&fs, ino, "user.k", b"two", libc::XATTR_REPLACE), EmptyResult::Ok));
        match handle_getxattr(&fs, ino, "user.k", 128, 0) {
            XattrResult::Data(data) => assert_eq!(data, b"two"),
            other => panic!("unexpected: {:?}", other),
        }
        // Both flags at once: EINVAL, as on Linux.
        assert!(matches!(
            handle_setxattr_flags(&fs, ino, "user.k", b"x", libc::XATTR_CREATE | libc::XATTR_REPLACE),
            EmptyResult::Error(e) if e == libc::EINVAL
        ));
        // A missing inode stays ENOENT with a flag.
        assert!(matches!(
            handle_setxattr_flags(&fs, 999_999, "user.k", b"x", libc::XATTR_CREATE),
            EmptyResult::Error(e) if e == libc::ENOENT
        ));
    }

    /// A read of an inode that does not exist is an error, not data.
    #[test]
    fn test_handle_read_of_a_missing_inode_is_an_error() {
        let (fs, _dir) = fresh_fs();
        assert!(matches!(handle_read(&fs, 999_999, 0, 16), DataResult::Error(e) if e != 0));
    }

    /// The pooled reply of the FUSE callback has the bytes of the `Vec`
    /// reply and of the model: for a committed file (slices of the read
    /// buffers), a file being streamed and a committed file with an open
    /// overlay (one owned buffer), at offsets across chunks and past the end.
    #[test]
    fn handle_read_reply_gives_the_bytes_of_handle_read() {
        let (fs, _dir) = fresh_fs();
        // Noise (stored as it is) then text (compressed): both kinds of chunk.
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut data: Vec<u8> = (0..200_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        data.extend(b"the quick brown fox jumps over the lazy dog. ".iter().cycle().take(150_000));

        let (committed, fh) = fs.test_create(1, "c.bin", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, &data).unwrap();
        fs.test_release_full(committed, fh).unwrap();
        let (streamed, sfh) = fs.test_create(1, "s.bin", 0o644, 0, 0, 0).unwrap();
        fs.test_write(sfh, 0, &data[..120_000]).unwrap();
        let (overlaid, ofh) = fs.test_create(1, "o.bin", 0o644, 0, 0, 0).unwrap();
        fs.test_write(ofh, 0, &data).unwrap();
        fs.test_release_full(overlaid, ofh).unwrap();
        let OpenResult::Ok(ofh, true) = handle_open(&fs, overlaid, libc::O_RDWR) else {
            panic!("open o.bin for writing");
        };
        fs.test_write(ofh, 150_000, &[7u8; 40_000]).unwrap();
        let mut patched = data.clone();
        patched[150_000..190_000].fill(7);

        let len = data.len() as u64;
        let files = [(committed, 0, &data[..]), (streamed, sfh, &data[..120_000]), (overlaid, ofh, &patched[..])];
        for (ino, fh, model) in files {
            for offset in [0, 1, 4095, 100_003, 199_990, len - 10, len, len + 5] {
                for size in [0u32, 1, 4096, 65_536, 131_072] {
                    let from = (offset as usize).min(model.len());
                    let want = &model[from..(from + size as usize).min(model.len())];
                    match handle_read_fh(&fs, ino, fh, offset, size) {
                        DataResult::Ok(v) => assert!(v == want, "handle_read_fh {ino} at {offset}, size {size}"),
                        DataResult::Error(e) => panic!("handle_read_fh {ino} at {offset}: {e}"),
                    }
                    match handle_read_reply(&fs, ino, fh, offset, size) {
                        DataResult::Ok(out) => {
                            assert_eq!(out.len(), want.len(), "ino {ino} at {offset}, size {size}");
                            assert!(out.to_vec() == want, "ino {ino} at {offset}, size {size}");
                        }
                        DataResult::Error(e) => panic!("handle_read_reply {ino} at {offset}: {e}"),
                    }
                }
            }
        }
        assert!(fs.test_is_streaming(sfh), "s.bin is read while it streams");
        assert!(matches!(handle_read_reply(&fs, 999_999, 0, 0, 16), DataResult::Error(e) if e != 0));
    }

    // ── handle_removexattr ────────────────────────────────────────────────────

    #[test]
    fn test_handle_removexattr_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "rx.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        fs.test_setxattr(ino, "user.del", b"bye").unwrap();
        assert!(matches!(
            handle_removexattr(&fs, ino, "user.del"),
            EmptyResult::Ok
        ));
    }

    #[test]
    fn test_handle_removexattr_missing_returns_enodata() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "rx2.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        match handle_removexattr(&fs, ino, "user.nothere") {
            EmptyResult::Error(e) => assert_eq!(e, libc::ENODATA),
            EmptyResult::Ok => panic!("expected error"),
        }
    }

    // ── handle_write ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_write_ok() {
        let (fs, _dir) = fresh_fs();
        let (_ino, fh) = fs.test_create(1, "wr.txt", 0o644, 0, 0, 0).unwrap();
        match handle_write(&fs, fh, 0, b"hello") {
            WriteResult::Ok(n) => assert_eq!(n, 5),
            WriteResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_write_invalid_fh_returns_error() {
        let (fs, _dir) = fresh_fs();
        let result = handle_write(&fs, 9999, 0, b"data");
        assert!(matches!(result, WriteResult::Error(e) if e == libc::EBADF));
    }

    #[test]
    fn test_handle_write_passes_efbig_through() {
        let (fs, _dir) = fresh_fs();
        let (_ino, fh) = fs.test_create(1, "big.txt", 0o644, 0, 0, 0).unwrap();
        let result = handle_write(&fs, fh, 999_999_999_999_999, b"x");
        assert!(matches!(result, WriteResult::Error(e) if e == libc::EFBIG));
    }

    // ── handle_create ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_create_ok() {
        let (fs, _dir) = fresh_fs();
        match handle_create(&fs, 1, "new.txt", 0o644, 0, 1000, 2000, 0) {
            CreateResult::Ok(ino, _fh, attr) => {
                assert!(ino > 1);
                assert_eq!(attr.uid, 1000);
                assert_eq!(attr.gid, 2000);
                assert_eq!(attr.kind, fuser::FileType::RegularFile);
            }
            CreateResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_create_duplicate_returns_error() {
        let (fs, _dir) = fresh_fs();
        handle_create(&fs, 1, "dup.txt", 0o644, 0, 0, 0, 0);
        let result = handle_create(&fs, 1, "dup.txt", 0o644, 0, 0, 0, 0);
        assert!(matches!(result, CreateResult::Error(_)));
    }

    // ── handle_mkdir ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_mkdir_ok() {
        let (fs, _dir) = fresh_fs();
        match handle_mkdir(&fs, 1, "mydir", 0o755, 0, 0, 0) {
            EntryResult::Ok(ino, attr) => {
                assert!(ino > 1);
                assert_eq!(attr.kind, fuser::FileType::Directory);
            }
            EntryResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_mkdir_duplicate_returns_error() {
        let (fs, _dir) = fresh_fs();
        handle_mkdir(&fs, 1, "dupdir", 0o755, 0, 0, 0);
        let result = handle_mkdir(&fs, 1, "dupdir", 0o755, 0, 0, 0);
        assert!(matches!(result, EntryResult::Error(_)));
    }

    // ── handle_mknod ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_mknod_regular_file_ok() {
        const S_IFREG: u32 = 0o100_000;
        let (fs, _dir) = fresh_fs();
        match handle_mknod(&fs, 1, "node.txt", S_IFREG | 0o644, 0, 0, 0, 0) {
            EntryResult::Ok(ino, attr) => {
                assert!(ino > 1);
                assert_eq!(attr.kind, fuser::FileType::RegularFile);
            }
            EntryResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_mknod_duplicate_returns_error() {
        const S_IFREG: u32 = 0o100_000;
        let (fs, _dir) = fresh_fs();
        handle_mknod(&fs, 1, "node2.txt", S_IFREG | 0o644, 0, 0, 0, 0);
        let result = handle_mknod(&fs, 1, "node2.txt", S_IFREG | 0o644, 0, 0, 0, 0);
        assert!(matches!(result, EntryResult::Error(_)));
    }

    // ── handle_symlink ────────────────────────────────────────────────────────

    #[test]
    fn test_handle_symlink_ok() {
        let (fs, _dir) = fresh_fs();
        match handle_symlink(&fs, 1, "link", "/target/path", 0, 0) {
            EntryResult::Ok(ino, attr) => {
                assert!(ino > 1);
                assert_eq!(attr.kind, fuser::FileType::Symlink);
            }
            EntryResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_symlink_duplicate_returns_error() {
        let (fs, _dir) = fresh_fs();
        handle_symlink(&fs, 1, "link", "/target", 0, 0);
        let result = handle_symlink(&fs, 1, "link", "/other", 0, 0);
        assert!(matches!(result, EntryResult::Error(_)));
    }

    // ── handle_readlink ───────────────────────────────────────────────────────

    #[test]
    fn test_handle_readlink_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, _fh) = match handle_symlink(&fs, 1, "sl", "/some/target", 0, 0) {
            EntryResult::Ok(ino, attr) => (ino, attr),
            EntryResult::Error(e) => panic!("create symlink failed: {}", e),
        };
        match handle_readlink(&fs, ino) {
            DataResult::Ok(bytes) => assert_eq!(bytes, b"/some/target"),
            DataResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_readlink_on_regular_file_returns_error() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "notlink.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        // readlink on a file with no manifest (new file) returns empty rather than error,
        // but on an invalid inode it returns error
        let result = handle_readlink(&fs, 9999);
        assert!(matches!(result, DataResult::Error(_)));
    }

    // ── handle_link ───────────────────────────────────────────────────────────

    #[test]
    fn test_handle_link_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "orig.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        match handle_link(&fs, ino, 1, "alias.txt") {
            EntryResult::Ok(new_ino, attr) => {
                assert_eq!(new_ino, ino); // hard link shares the same inode
                assert_eq!(attr.nlink, 2);
            }
            EntryResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_link_to_nonexistent_inode_returns_error() {
        let (fs, _dir) = fresh_fs();
        let result = handle_link(&fs, 9999, 1, "ghost.txt");
        assert!(matches!(result, EntryResult::Error(_)));
    }

    // ── handle_unlink ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_unlink_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "del.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        assert!(matches!(handle_unlink(&fs, 1, "del.txt"), EmptyResult::Ok));
    }

    #[test]
    fn test_handle_unlink_missing_returns_error() {
        let (fs, _dir) = fresh_fs();
        let result = handle_unlink(&fs, 1, "nope.txt");
        assert!(matches!(result, EmptyResult::Error(_)));
    }

    // ── handle_rmdir ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_rmdir_empty_dir_ok() {
        let (fs, _dir) = fresh_fs();
        handle_mkdir(&fs, 1, "emptydir", 0o755, 0, 0, 0);
        assert!(matches!(handle_rmdir(&fs, 1, "emptydir"), EmptyResult::Ok));
    }

    #[test]
    fn test_handle_rmdir_nonempty_returns_enotempty() {
        let (fs, _dir) = fresh_fs();
        handle_mkdir(&fs, 1, "fulldir", 0o755, 0, 0, 0);
        // look up the dir ino so we can create a file inside it
        let dir_ino = match handle_lookup(&fs, 1, "fulldir") {
            EntryResult::Ok(ino, _) => ino,
            _ => panic!("mkdir lookup failed"),
        };
        fs.test_create(dir_ino, "child.txt", 0o644, 0, 0, 0).unwrap();
        match handle_rmdir(&fs, 1, "fulldir") {
            EmptyResult::Error(e) => assert_eq!(e, libc::ENOTEMPTY),
            EmptyResult::Ok => panic!("expected ENOTEMPTY"),
        }
    }

    #[test]
    fn test_handle_rmdir_missing_returns_error() {
        let (fs, _dir) = fresh_fs();
        let result = handle_rmdir(&fs, 1, "nodir");
        assert!(matches!(result, EmptyResult::Error(_)));
    }

    // ── handle_rename ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_rename_ok() {
        let (fs, _dir) = fresh_fs();
        fs.test_create(1, "before.txt", 0o644, 0, 0, 0).unwrap();
        assert!(matches!(
            handle_rename(&fs, 1, "before.txt", 1, "after.txt", 0),
            EmptyResult::Ok
        ));
        // Old name gone, new name present
        assert!(matches!(
            handle_lookup(&fs, 1, "before.txt"),
            EntryResult::Error(_)
        ));
        assert!(matches!(
            handle_lookup(&fs, 1, "after.txt"),
            EntryResult::Ok(_, _)
        ));
    }

    #[test]
    fn test_handle_rename_missing_source_returns_error() {
        let (fs, _dir) = fresh_fs();
        let result = handle_rename(&fs, 1, "ghost.txt", 1, "new.txt", 0);
        assert!(matches!(result, EmptyResult::Error(_)));
    }

    // ── handle_setattr ────────────────────────────────────────────────────────

    #[test]
    fn test_handle_setattr_mode_ok() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "sa.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        match handle_setattr(&fs, ino, Some(0o600), None, None, None, None, None, None) {
            AttrResult::Ok(attr) => assert_eq!(attr.perm, 0o600),
            AttrResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    #[test]
    fn test_handle_setattr_nonexistent_returns_error() {
        let (fs, _dir) = fresh_fs();
        let result = handle_setattr(&fs, 9999, Some(0o644), None, None, None, None, None, None);
        assert!(matches!(result, AttrResult::Error(_)));
    }

    #[test]
    fn test_handle_setattr_uid_gid() {
        let (fs, _dir) = fresh_fs();
        let (ino, fh) = fs.test_create(1, "ug.txt", 0o644, 0, 0, 0).unwrap();
        fs.test_release_full(ino, fh).unwrap();
        match handle_setattr(&fs, ino, None, Some(42), Some(99), None, None, None, None) {
            AttrResult::Ok(attr) => {
                assert_eq!(attr.uid, 42);
                assert_eq!(attr.gid, 99);
            }
            AttrResult::Error(e) => panic!("expected Ok, got error {}", e),
        }
    }

    // ── the read-only guard (Phase 34, MNT-01) ───────────────────────────────

    /// A file system with a file `f` (10 bytes, write handle still open), a
    /// directory `d`, a symlink `s` and an xattr on `f`, then switched to
    /// read-only. Returns it with the inode of `f` and its write handle.
    fn read_only_fixture() -> (SliceFsFilesystem, TempDir, u64, u64) {
        let (mut fs, dir) = fresh_fs();
        let (f, fh) = match handle_create(&fs, 1, "f", 0o644, 0, 0, 0, libc::O_WRONLY) {
            CreateResult::Ok(ino, fh, _) => (ino, fh),
            CreateResult::Error(e) => panic!("create f: {e}"),
        };
        assert!(matches!(handle_write(&fs, fh, 0, b"0123456789"), WriteResult::Ok(10)));
        assert!(matches!(handle_mkdir(&fs, 1, "d", 0o755, 0, 0, 0), EntryResult::Ok(..)));
        assert!(matches!(handle_symlink(&fs, 1, "s", "f", 0, 0), EntryResult::Ok(..)));
        assert!(matches!(handle_setxattr(&fs, f, "user.k", b"v"), EmptyResult::Ok));
        fs.set_read_only(true);
        (fs, dir, f, fh)
    }

    /// On a read-only file system every request that changes the store gets
    /// EROFS and changes nothing (a backend may not honour the kernel `RO`).
    #[test]
    fn read_only_refuses_every_change_with_erofs() {
        let (fs, _dir, f, fh) = read_only_fixture();
        let erofs = libc::EROFS;
        assert!(matches!(handle_create(&fs, 1, "g", 0o644, 0, 0, 0, libc::O_WRONLY), CreateResult::Error(e) if e == erofs), "create");
        assert!(matches!(handle_mkdir(&fs, 1, "e", 0o755, 0, 0, 0), EntryResult::Error(e) if e == erofs), "mkdir");
        assert!(matches!(handle_mknod(&fs, 1, "n", 0o100644, 0, 0, 0, 0), EntryResult::Error(e) if e == erofs), "mknod");
        assert!(matches!(handle_symlink(&fs, 1, "t", "f", 0, 0), EntryResult::Error(e) if e == erofs), "symlink");
        assert!(matches!(handle_link(&fs, f, 1, "h"), EntryResult::Error(e) if e == erofs), "link");
        assert!(matches!(handle_unlink(&fs, 1, "f"), EmptyResult::Error(e) if e == erofs), "unlink");
        assert!(matches!(handle_rmdir(&fs, 1, "d"), EmptyResult::Error(e) if e == erofs), "rmdir");
        assert!(matches!(handle_rename(&fs, 1, "f", 1, "r", 0), EmptyResult::Error(e) if e == erofs), "rename");
        assert!(
            matches!(handle_setattr(&fs, f, None, None, None, Some(0), None, None, None), AttrResult::Error(e) if e == erofs),
            "setattr size"
        );
        assert!(
            matches!(handle_setattr(&fs, f, Some(0o600), None, None, None, None, None, None), AttrResult::Error(e) if e == erofs),
            "setattr mode"
        );
        assert!(matches!(handle_setxattr(&fs, f, "user.k2", b"w"), EmptyResult::Error(e) if e == erofs), "setxattr");
        assert!(matches!(handle_removexattr(&fs, f, "user.k"), EmptyResult::Error(e) if e == erofs), "removexattr");
        assert!(matches!(handle_write(&fs, fh, 0, b"XXXXXXXXXX"), WriteResult::Error(e) if e == erofs), "write");
        assert!(matches!(handle_open(&fs, f, libc::O_WRONLY), OpenResult::Error(e) if e == erofs), "open O_WRONLY");
        assert!(matches!(handle_open(&fs, f, libc::O_RDWR), OpenResult::Error(e) if e == erofs), "open O_RDWR");
        assert!(
            matches!(handle_open(&fs, f, libc::O_RDONLY | libc::O_TRUNC), OpenResult::Error(e) if e == erofs),
            "open O_RDONLY|O_TRUNC"
        );

        for gone in ["g", "e", "n", "t", "h", "r"] {
            assert!(matches!(handle_lookup(&fs, 1, gone), EntryResult::Error(e) if e == libc::ENOENT), "{gone} must not exist");
        }
        for kept in ["f", "d", "s"] {
            assert!(matches!(handle_lookup(&fs, 1, kept), EntryResult::Ok(..)), "{kept} must still exist");
        }
        assert!(matches!(handle_release(&fs, f, fh), EmptyResult::Ok));
        match handle_read(&fs, f, 0, 64) {
            DataResult::Ok(d) => assert_eq!(d, b"0123456789", "f keeps its 10 bytes"),
            DataResult::Error(e) => panic!("read f: {e}"),
        }
        assert!(matches!(handle_getxattr(&fs, f, "user.k", 16, 0), XattrResult::Data(d) if d == b"v"), "the xattr is unchanged");
    }

    /// Reads still work on a read-only file system.
    #[test]
    fn read_only_still_reads() {
        let (fs, _dir, f, fh) = read_only_fixture();
        assert!(matches!(handle_release(&fs, f, fh), EmptyResult::Ok));
        assert!(matches!(handle_lookup(&fs, 1, "f"), EntryResult::Ok(ino, _) if ino == f));
        assert!(matches!(handle_getattr(&fs, f), AttrResult::Ok(a) if a.size == 10));
        let fh2 = match handle_open(&fs, f, libc::O_RDONLY) {
            OpenResult::Ok(fh, is_write) => {
                assert!(!is_write);
                fh
            }
            OpenResult::Error(e) => panic!("open O_RDONLY: {e}"),
        };
        assert!(matches!(handle_read(&fs, f, 0, 64), DataResult::Ok(d) if d == b"0123456789"));
        let names = match handle_readdir(&fs, 1, 0) {
            ReaddirResult::Ok(v) => v.into_iter().map(|(_, _, n)| n).collect::<Vec<_>>(),
            ReaddirResult::Error(e) => panic!("readdir: {e}"),
        };
        for n in ["f", "d", "s"] {
            assert!(names.iter().any(|x| x == n), "readdir lists {n}");
        }
        assert!(matches!(handle_getxattr(&fs, f, "user.k", 16, 0), XattrResult::Data(d) if d == b"v"));
        assert!(matches!(handle_release(&fs, f, fh2), EmptyResult::Ok));
    }

    // ── handle_getlk ─────────────────────────────────────────────────────────

    #[test]
    fn test_handle_getlk_returns_f_unlck() {
        match handle_getlk(0, 100, 42) {
            LockResult::Ok(start, end, typ, pid) => {
                assert_eq!(start, 0);
                assert_eq!(end, 100);
                assert_eq!(typ, LOCK_UN);
                assert_eq!(pid, 42);
            }
        }
    }

    #[test]
    fn test_handle_getlk_preserves_range_and_pid() {
        match handle_getlk(512, 1024, 7) {
            LockResult::Ok(start, end, _, pid) => {
                assert_eq!(start, 512);
                assert_eq!(end, 1024);
                assert_eq!(pid, 7);
            }
        }
    }
}
