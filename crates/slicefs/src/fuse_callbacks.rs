//! FUSE `Filesystem` trait implementation for `SliceFsFilesystem`.
//!
//! These are thin wrappers that extract parameters from fuser types,
//! call the corresponding `handle_*` functions from `handlers.rs`,
//! and map results to fuser reply types.
//!
//! All business logic lives in `filesystem.rs` / `handlers.rs`; this module
//! handles only the FUSE protocol layer. fuser's Request/Reply types cannot be
//! constructed in unit tests, so a real in-process mount test on Linux
//! (`tests/fuse_mount_tests.rs`) covers these callbacks.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::io;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use fuser::{
    AccessFlags, BsdFileFlags, Errno, FileHandle, Filesystem, FopenFlags,
    Generation, INodeNo, InitFlags, KernelConfig, LockOwner, OpenFlags, Owner, RenameFlags, ReplyAttr,
    ReplyCreate, ReplyData, ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyLock, ReplyOpen,
    ReplyStatfs, ReplyWrite, ReplyXattr, Request, TimeOrNow, WriteFlags,
};

use crate::filesystem::{SliceFsFilesystem, TTL};
use crate::pool::{Pool, DRAIN_WAIT};
use crate::request::{Patience, RequestScope};
use crate::retry::{retry_or_park, Item, Parked, RetryPark, Step};
use crate::util::ts;
use crate::handlers::{
    handle_create, handle_fsyncdir, handle_getattr, handle_getlk,
    handle_getxattr, handle_link, handle_listxattr, handle_lookup, handle_mkdir,
    handle_mknod, handle_open, handle_read_reply, handle_readlink,
    handle_release, handle_removexattr, handle_rename, handle_rmdir, handle_setattr,
    handle_setxattr_flags, handle_statfs, handle_symlink, handle_unlink, handle_write_admitted, write_name,
    flush_once, fsync_wal, AttrResult, CreateResult, DataResult, EmptyResult, EntryResult, Fails,
    LockResult, OpenResult, StatfsResult, WriteResult, XattrResult,
};

/// True when `SLICEFS_FUSE_TRACE` is set to a value other than `0`; off by
/// default. It is read once, at the first request. The per-request ENTRY
/// and EXIT lines are for debugging only: stderr is unbuffered and takes one
/// global lock, so with the lines on, every request of every worker writes
/// to it under that lock.
fn trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("SLICEFS_FUSE_TRACE").is_some_and(|v| v != "0"))
}

/// `eprintln!` for one per-request ENTRY or EXIT line. When `trace_on()`
/// is false, it prints nothing and formats nothing.
macro_rules! fuse_trace {
    ($($arg:tt)*) => {
        if trace_on() {
            eprintln!($($arg)*);
        }
    };
}

/// The file system as the FUSE session owns it. fuser takes the file system
/// by value; this shares it, so the GC thread of the mount can reach it too.
/// With a pool, the request jobs run on its workers; with none (one
/// worker), they run on the FUSE reader thread. A write, flush or fsync that
/// meets a busy store is parked (`retry::RetryPark`) and the thread goes on.
pub struct MountedFs {
    fs: Arc<SliceFsFilesystem>,
    pool: Option<Pool>,
    park: Arc<RetryPark>,
}

impl std::ops::Deref for MountedFs {
    type Target = SliceFsFilesystem;
    fn deref(&self) -> &SliceFsFilesystem {
        &self.fs
    }
}

impl MountedFs {
    /// The session value of `fs`. `pool` is `None` for one worker; `park` is
    /// the retry thread of the mount (started with the pool).
    pub fn with_park(fs: Arc<SliceFsFilesystem>, pool: Option<Pool>, park: RetryPark) -> Self {
        MountedFs { fs, pool, park: Arc::new(park) }
    }

    /// `with_park` with a park of its own, for the tests.
    #[cfg(test)]
    pub fn new(fs: Arc<SliceFsFilesystem>, pool: Option<Pool>) -> Self {
        let progress = pool.as_ref().map_or_else(Default::default, Pool::progress);
        let park = RetryPark::start_for_fs(progress, &fs).expect("the retry thread starts");
        MountedFs::with_park(fs, pool, park)
    }

    /// Run a request job: on this (reader) thread with no pool, else on a
    /// worker of the pool. `weight` is the payload bytes that the job owns
    /// (0 for most requests).
    ///
    /// The job runs in one `RequestScope` that starts when the job starts
    /// (not when it waits in the queue): one deadline for all its waits
    /// (`request_scope`).
    fn run(&self, weight: usize, job: impl FnOnce() + Send + 'static) {
        let fs = Arc::clone(&self.fs);
        let job = move || {
            let _scope = request_scope(&fs);
            drop(fs);
            job();
        };
        match &self.pool {
            None => {
                // The reader thread runs the job: as on a worker, a cell or
                // stripe lock taken outside the commit gate panics (debug
                // builds; #174 IN-04).
                chunk_store::sync::rank::require_gate(true);
                job()
            }
            Some(pool) => pool.submit(weight, Box::new(job)),
        }
    }
}

/// The scope of one request job: one deadline, `fs.stall_limit()` after the
/// job starts, on the clock of the mount. It ends the job only after
/// `stall_limit` with no progress: each change of the store progress that a
/// wait of the job sees moves it (`request::Patience`). The deadline keeps
/// the progress count of the store at the start of the job
/// (`Deadline::seeing`), so progress before the first wait of the job moves
/// it too (review CR-01). Both entry points of a job (`MountedFs::run` and
/// `write_job`) enter it here.
///
/// The job also runs in the stop rule (`storage_engine::StopEnds`, Phase
/// 73.1 D-06): a wait of the job for an upload slot ends at its next turn
/// when the stop flag of the store is set, and the request fails with EIO
/// (a non-busy error: no park). The data of that request is not
/// acknowledged; the dirty data of earlier requests stays for the final
/// commit. Both scopes are RAII and end with the job: bind the pair to a
/// named variable for the whole job. The final commit never runs in a job
/// scope (with no pool the reader thread runs the jobs and later `destroy`;
/// a `StopEnds` left on it would end the final commit with a non-busy
/// error, Pitfall 1 of Phase 73.1).
pub(crate) fn request_scope(fs: &SliceFsFilesystem) -> (RequestScope, storage_engine::StopEnds) {
    let count = fs.content().progress();
    let deadline = RequestScope::enter_until(crate::request::Deadline::after(fs.clock(), fs.stall_limit()).map(|d| d.seeing(count)));
    (deadline, storage_engine::StopEnds::enter())
}

/// Run one handler inside one shared hold of the commit gate, and return
/// its result with every lock released. The caller sends the reply after
/// this returns, so no reply is sent with the gate held. This and `init`
/// are the only places in this file that take the gate (test
/// `reply_after_locks`). In a debug build, it panics when its result keeps
/// a ranked lock alive at the reply point. The wait for the gate ends at the
/// deadline of the request, after `stall_limit` with no progress of the
/// store, or at the stop flag (also for a request with no deadline,
/// `release` and `releasedir`): the result is then `T::fails(EIO)` and `f`
/// does not run.
fn serve<T: Fails>(fs: &SliceFsFilesystem, f: impl FnOnce() -> T) -> T {
    let r = match fs.gate_shared_bounded() {
        Ok(_op) => f(),
        Err(e) => T::fails(e),
    };
    debug_assert!(
        chunk_store::sync::rank::held().is_empty(),
        "reply with a lock held: {:?}",
        chunk_store::sync::rank::held()
    );
    r
}

/// One `release` request (REL-01, D-06, D-07). It has no deadline: the
/// kernel does not make the process wait for it, and a release that gives
/// up at a deadline would leave the handle and its write state open.
///
/// - If the inode has parked items, the release goes behind them as a
///   [`ReleaseItem`] that did not detach yet, and the reply is `Ok` at
///   once. So the order of the requests of one inode holds.
/// - Else the first attempt runs on this thread ([`release_attempt`]): the
///   detach of the handle, then the finalize of the cell, in one `serve`,
///   with the hand-back of the park (`SLOT_YIELD`). If it is busy (a busy
///   finalize, or a gate wait that ended, SC5), the rest of the work goes
///   to the park as a `ReleaseItem`, and the reply is `Ok` at once. The
///   dirty bytes stay in the cell and in the write log; the item finishes
///   the finalize later.
/// - Any other result is the reply: `Ok`, or EIO for a finalize that failed
///   for another reason (the dirty cell stays in the map, WR-04).
///
/// The kernel does not give the reply of a release to the program
/// (`close(2)` returns the result of `flush`).
pub(crate) fn release_request_parked(fs: &Arc<SliceFsFilesystem>, park: &RetryPark, ino: u64, fh: u64) -> EmptyResult {
    // The time of the request: the `Release` record of the inode has it,
    // also when a parked attempt retires the cell later.
    let time = crate::oplog::frozen_now().unwrap_or_else(crate::filesystem::system_now);
    let start = || Patience::start(fs.content(), fs.stall_limit(), None);
    let item = |detached: bool, wait: Patience| {
        let it = ReleaseItem { fs: Arc::clone(fs), ino, fh, detached, time, slot_yield: park.slot_yield(), clock: fs.clock(), parked_at: fs.clock().now(), busy: 0 };
        Item::new(Box::new(it), Some(wait))
    };
    if park.park_behind(ino, || item(false, start())) {
        return EmptyResult::Ok;
    }
    let mut detached = false;
    match release_attempt(fs, park.slot_yield(), ino, fh, &mut detached, time) {
        Some(r) => r,
        None => {
            fs.count_store_busy_retry();
            eprintln!(
                "[{}][FUSE] release of ino={ino}: the chunk store is busy; the release replies now and goes on in the background while the store makes progress",
                ts()
            );
            // The stall periods of the item count from the park: the first
            // attempt ended at its own limit (the hand-back, or the gate
            // wait that counted `gate_deadline`), so no period counts twice.
            park.park(item(detached, start()));
            EmptyResult::Ok
        }
    }
}

/// One attempt of a release: in one `serve` (the gate wait of a release,
/// SC5), the detach of the handle if `detached` is false (it is then set,
/// so the handle is freed once), then the finalize of the cell of `ino`
/// and the write-out of its `Release` record. Each attempt has the
/// hand-back `slot_yield` and the oplog time `time` of the request.
/// `None`: the store was busy (the busy mark of a store call, or the gate
/// wait ended and nothing ran); the attempt can run again.
fn release_attempt(fs: &SliceFsFilesystem, slot_yield: Option<Duration>, ino: u64, fh: u64, detached: &mut bool, time: (i64, u32)) -> Option<EmptyResult> {
    crate::filesystem::clear_store_busy();
    let _hand_back = storage_engine::HandBack::enter(slot_yield);
    let _time = crate::oplog::Clock::freeze_at(time);
    let mut ran = false;
    let r = crate::request::without_deadline(|| {
        serve(fs, || {
            ran = true;
            release_step(fs, ino, fh, detached, time)
        })
    });
    // The closure did not run: the gate wait ended, and nothing was
    // detached (SC5, D-08).
    let busy = !ran || (matches!(r, EmptyResult::Error(libc::EIO)) && crate::filesystem::take_store_busy());
    (!busy).then_some(r)
}

/// The work of one release attempt, with the gate held (see `release_attempt`).
fn release_step(fs: &SliceFsFilesystem, ino: u64, fh: u64, detached: &mut bool, time: (i64, u32)) -> EmptyResult {
    if !*detached {
        *detached = true;
        if fs.is_following() {
            // A `follow` mount: the handle keeps a view, not a cell. The
            // one-try release frees it and does no store work of the mount.
            return handle_release(fs, ino, fh);
        }
        match fs.release_detach(fh) {
            Some(crate::filesystem::Detached { write: true, .. }) => {}
            // A read handle, or a handle that is not in the table: done.
            _ => return EmptyResult::Ok,
        }
    }
    let (r, lsn) = fs.finalize_released(ino, Some(time));
    fs.log_write_out(lsn);
    match r {
        Ok(()) => EmptyResult::Ok,
        Err(_) => EmptyResult::Error(libc::EIO),
    }
}

/// The rest of a release on a busy store, in the park (D-06): weight 0 (the
/// dirty bytes stay in the cell, under the dirty budget), endless (no
/// deadline; the stall limit does not end it, see [`Parked::endless`]).
/// Each attempt is a [`release_attempt`]; `detached` makes sure that the
/// handle is freed once.
pub(crate) struct ReleaseItem {
    fs: Arc<SliceFsFilesystem>,
    ino: u64,
    fh: u64,
    /// The handle is out of the table (step 1 of the release ran).
    detached: bool,
    /// The time of the release request (its `Release` record).
    time: (i64, u32),
    slot_yield: Option<Duration>,
    /// The clock of the mount, and the time of the park on it.
    clock: Arc<dyn storage_engine::Clock>,
    parked_at: Duration,
    /// The attempts in the park that ended busy.
    busy: u32,
}

impl Parked for ReleaseItem {
    fn attempt(&mut self) -> Step {
        match release_attempt(&self.fs, self.slot_yield, self.ino, self.fh, &mut self.detached, self.time) {
            None => {
                self.busy += 1;
                self.fs.count_store_busy_retry();
                Step::Busy
            }
            Some(EmptyResult::Ok) => Step::Done,
            Some(EmptyResult::Error(e)) => {
                // The reply was `Ok` already. The dirty cell stays in the
                // map (WR-04): the next open and last release, or the
                // unmount, store it.
                eprintln!("[{}][FUSE] release of ino={}: the finalize failed with errno {e} (not a busy store); the dirty bytes stay for the next release or the unmount", ts(), self.ino);
                Step::Done
            }
        }
    }

    fn give_up(self: Box<Self>) {
        eprintln!(
            "[{}][FUSE] release of ino={}: the park ends (a stop or the unmount) after {:.1} s ({} new tries); the dirty bytes stay for the unmount{}",
            ts(),
            self.ino,
            self.clock.now().saturating_sub(self.parked_at).as_secs_f64(),
            self.busy,
            if self.detached { "" } else { ", and the handle stays open" }
        );
    }

    fn ino(&self) -> u64 {
        self.ino
    }

    fn weight(&self) -> usize {
        0
    }

    fn endless(&self) -> bool {
        true
    }
}

/// One `releasedir` request: no deadline, for the same reason as
/// `release_request_parked`. Its wait for the gate ends as the wait of a
/// release attempt does. It has no park (A8). Then it frees the handle with no gate and gives
/// `Ok` (SC5, D-08, decision A8 of Plan 71-05): `release_dir_handle`
/// changes no state that a commit cut reads. It removes the resume cursor
/// of the handle (`dir_cursors`, a short lock that no commit takes). On a
/// `follow` mount it removes the view of the handle (`dir_views`) and can
/// drop the last user of an old view: that drop closes the read-only front
/// of that view (its hold on its commit), not the front of the mount, and a
/// `follow` mount refuses changes, so it makes no commit. So no handle
/// leaks when the gate wait ends.
pub(crate) fn releasedir_request(fs: &SliceFsFilesystem, fh: u64) -> Result<(), i32> {
    crate::request::without_deadline(|| {
        let served = serve(fs, || {
            fs.release_dir_handle(fh);
            Ok(())
        });
        if served.is_err() {
            // Only the gate wait can fail: the handler gives `Ok`.
            fs.release_dir_handle(fh);
        }
        Ok(())
    })
}

/// One `flush` request. Each attempt runs in its own `serve`, so no commit
/// gate is held between two attempts. If the first attempt meets a busy store,
/// the request is parked and the thread goes on (`retry::retry_or_park`); the
/// retry thread sends the reply.
fn flush_request(fs: &Arc<SliceFsFilesystem>, park: &RetryPark, ino: u64, fh: u64, reply: ReplyEmpty) {
    retry_or_park(
        fs,
        park,
        "flush",
        ino,
        0,
        || serve(fs, || flush_once(fs, ino, fh)),
        || {
            let fs = Arc::clone(fs);
            Box::new(move || serve(&fs, || flush_once(&fs, ino, fh)))
        },
        move |r| match r {
            EmptyResult::Ok => {
                fuse_trace!("[{}][FUSE] flush: EXIT ino={}, fh={} -> ok", ts(), ino, fh);
                reply.ok();
            }
            EmptyResult::Error(e) => {
                fuse_trace!("[{}][FUSE] flush: EXIT ino={}, fh={} -> error {}", ts(), ino, fh, e);
                reply.error(Errno::EIO);
            }
        },
    );
}

/// Called after the flush has released the shared gate. Serialize like a
/// timer commit, but keep the exclusive gate until publication so a busy
/// writer cannot continuously invalidate the clean end of the journal.
fn file_fence(fs: &SliceFsFilesystem) -> EmptyResult {
    if let Some(log) = fs.checkpoint_log.as_ref().and_then(std::sync::Weak::upgrade)
        && log.checkpoint_due()
    {
        return crate::pool::uninterruptible(|| {
            let _head = fs.hold_head();
            let _all = fs.gate_exclusive();
            if fs.is_shut_down() {
                return EmptyResult::Error(libc::EIO);
            }
            // An earlier waiter may already have covered this call.
            if log.checkpoint_due() && fs.commit_cut().is_err() {
                return EmptyResult::Error(libc::EIO);
            }
            // Clean after retirement. Otherwise fence any relogged tail
            // and surface sticky errors exactly as in the ordinary path.
            match fs.meta().flush_wal() {
                Ok(()) => EmptyResult::Ok,
                Err(_) => EmptyResult::Error(libc::EIO),
            }
        });
    }
    serve(fs, || fsync_wal(fs))
}

/// One `fsync` request: the flush as in `flush_request`, then the durability
/// step (`flush_wal`) in its own `serve`, on the thread that completed the
/// flush (the request thread, or the retry thread for a parked request).
fn fsync_request(fs: &Arc<SliceFsFilesystem>, park: &RetryPark, ino: u64, fh: u64, reply: ReplyEmpty) {
    let wal_fs = Arc::clone(fs);
    retry_or_park(
        fs,
        park,
        "fsync",
        ino,
        0,
        || serve(fs, || flush_once(fs, ino, fh)),
        || {
            let fs = Arc::clone(fs);
            Box::new(move || serve(&fs, || flush_once(&fs, ino, fh)))
        },
        move |r| match r {
            EmptyResult::Ok => match file_fence(&wal_fs) {
                EmptyResult::Ok => {
                    fuse_trace!("[{}][FUSE] fsync: EXIT ino={}, fh={} -> ok", ts(), ino, fh);
                    reply.ok();
                }
                EmptyResult::Error(e) => {
                    fuse_trace!("[{}][FUSE] fsync: EXIT ino={}, fh={} -> error {}", ts(), ino, fh, e);
                    reply.error(Errno::EIO);
                }
            },
            EmptyResult::Error(e) => {
                fuse_trace!("[{}][FUSE] fsync: EXIT ino={}, fh={} -> error {}", ts(), ino, fh, e);
                reply.error(Errno::EIO);
            }
        },
    );
}

/// The rename flags in the encoding of `handle_rename` and the write log:
/// 1 = do not replace the target, 2 = exchange (refused there). fuser 0.19
/// passes the `renamex_np` flags on macOS (`RENAME_EXCL`, `RENAME_SWAP`)
/// and the `renameat2` flags on Linux, and a filesystem must answer
/// `EINVAL` to a flag it does not support.
fn rename_flags(flags: RenameFlags) -> Result<u32, Errno> {
    #[cfg(target_os = "macos")]
    let known = [(RenameFlags::RENAME_EXCL, 1), (RenameFlags::RENAME_SWAP, 2)];
    #[cfg(target_os = "linux")]
    let known = [(RenameFlags::RENAME_NOREPLACE, 1), (RenameFlags::RENAME_EXCHANGE, 2)];
    let mut rest = flags;
    let mut out = 0;
    for (flag, bit) in known {
        if rest.contains(flag) {
            rest.remove(flag);
            out |= bit;
        }
    }
    if rest.is_empty() { Ok(out) } else { Err(Errno::EINVAL) }
}

/// The fields of one WRITE request that its job needs, copied from the
/// request. The payload is passed apart, so the inline path can borrow it.
#[derive(Clone, Copy)]
struct WriteReq {
    ino: u64,
    fh: u64,
    offset: u64,
    write_flags: u32,
    flags: i32,
    lock_owner: Option<u64>,
}

/// One WRITE: the budget admission with no lock held (Phase 20), then the
/// handler inside `serve`, then the reply. With no pool, `data` is the
/// borrowed request payload (no copy); with a pool, it is the job's copy.
///
/// The first attempt runs here. If it meets a busy store, the request is
/// parked with a copy of the payload and this returns at once: the retry
/// thread tries again and sends the reply (`retry::retry_or_park`). The time
/// from the park to the reply is printed as `busy_wait_ms` (IN-02), apart from
/// the `gate_wait_ms` of the first attempt. Each
/// attempt asks for its own budget admission (#174 IN-01): the answer of an
/// earlier attempt can be 60 s old.
fn write_job(fs: &Arc<SliceFsFilesystem>, park: &RetryPark, w: WriteReq, data: &[u8], reply: ReplyWrite) {
    // The deadline and the times of the slow-write line are on the clock of the mount.
    let clock = fs.clock();
    let _scope = request_scope(fs);
    // The time of the first attempt: the throttle, the gate wait, the handler.
    let mut first = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    retry_or_park(
        fs,
        park,
        "write",
        w.ino,
        data.len(),
        || {
            let t_throttle = clock.now();
            let admit = fs.throttle_write();
            let throttle = clock.now().saturating_sub(t_throttle);
            fuse_trace!("[{}][FUSE] write: ENTRY ino={}, fh={}, offset={}, data_len={}, write_flags={:#x}, flags={:#x}, lock_owner={:?}", ts(), w.ino, w.fh, w.offset, data.len(), w.write_flags, w.flags, w.lock_owner);
            let t_serve = clock.now();
            let (r, handle) = serve(fs, || {
                let t_handle = clock.now();
                // The open flags of the request: O_APPEND writes at the end of file.
                let r = handle_write_admitted(fs, w.fh, w.offset, data, w.flags, admit);
                (r, clock.now().saturating_sub(t_handle))
            });
            // The serve time less the handler time: the gate wait (and its release).
            first = (throttle, clock.now().saturating_sub(t_serve).saturating_sub(handle), handle);
            r
        },
        || {
            let fs = Arc::clone(fs);
            let data = data.to_vec();
            Box::new(move || {
                let admit = fs.throttle_write();
                serve(&fs, || handle_write_admitted(&fs, w.fh, w.offset, &data, w.flags, admit))
            })
        },
        move |r| match r {
            WriteResult::Ok(n) => {
                fuse_trace!("[{}][FUSE] write: EXIT ino={}, fh={} -> ok, written={} bytes", ts(), w.ino, w.fh, n);
                reply.written(n);
            }
            WriteResult::Error(e) => {
                fuse_trace!("[{}][FUSE] write: EXIT ino={}, fh={} -> error {}", ts(), w.ino, w.fh, e);
                reply.error(Errno::from_i32(e));
            }
        },
    );
    let (throttle, gate_wait, handle) = first;
    if (throttle + gate_wait + handle).as_millis() >= 50 {
        eprintln!("[t={}][slow-write] ino={} offset={} len={} throttle_ms={} gate_wait_ms={} handle_ms={}",
            crate::util::epoch(), w.ino, w.offset, data.len(), throttle.as_millis(), gate_wait.as_millis(), handle.as_millis());
    }
}

impl Filesystem for MountedFs {
    fn init(&mut self, _req: &Request, config: &mut KernelConfig) -> io::Result<()> {
        let _op = self.gate_shared();
        eprintln!("[{}][FUSE] init: ENTRY — requesting capabilities: FUSE_ATOMIC_O_TRUNC, FUSE_BIG_WRITES", ts());
        // Advertise FUSE_ATOMIC_O_TRUNC so that FUSE-T passes O_TRUNC directly in
        // the create()/open() flags rather than sending a separate setattr(size=0)
        // after the create. Without this, FUSE-T sends setattr(size=0) for every
        // O_CREAT|O_TRUNC open, which fails with EIO on a brand-new inode (no manifest
        // entry yet) and made FUSE-T's NFS layer (a removed backend) hang.
        let r1 = config.add_capabilities(InitFlags::FUSE_ATOMIC_O_TRUNC);
        // Request FUSE_BIG_WRITES so write requests can exceed a single page (4KB).
        // On macOS, fuser's defaults omit this flag, limiting write throughput.
        let r2 = config.add_capabilities(InitFlags::FUSE_BIG_WRITES);
        eprintln!("[{}][FUSE] init: EXIT ok — FUSE_ATOMIC_O_TRUNC={:?}, FUSE_BIG_WRITES={:?}, store_path={:?}", ts(), r1.is_ok(), r2.is_ok(), self.store_path);
        Ok(())
    }

    fn destroy(&mut self) {
        eprintln!("[{}][FUSE] destroy: ENTRY", ts());
        // STALL-04: from here each wait on `Stall` of this mount ends at once.
        // It is set before the pool drain and the park drain (not in
        // `shutdown`, whose `is_shut_down` comes after both drains). Only the
        // own part is set, so the other mounts of the store process go on.
        // The final commit after the drains runs with the flag set. Its retry
        // does not end at the flag: on a busy store it tries again while the
        // store makes progress (D-17 of Phase 71), and it ends when no upload
        // ends for the bound min(stall limit, unmount limit) (D-01, D-04 of
        // Phase 73.1). A second stop signal ends the process.
        self.fs.stop_flag().stop_own();
        // The reader has ended, so no new job comes. Run every queued job and
        // join the workers first: the destroy work assumes that no request
        // runs. The flusher still runs during the drain.
        if let Some(pool) = self.pool.take() {
            match pool.drain_and_join(DRAIN_WAIT) {
                Ok(stats) => eprintln!("[{}][FUSE] destroy: {stats}", ts()),
                Err(busy) => {
                    eprintln!(
                        "[{}][FUSE] destroy: {busy} worker(s) still busy after {} s: abort; the write log replays at the next mount",
                        ts(),
                        DRAIN_WAIT.as_secs()
                    );
                    std::process::abort();
                }
            }
        }
        // Then the park of the requests that wait for a busy store: run each
        // one to its end and join the retry thread. It gives up only when no
        // progress shows for DRAIN_WAIT.
        if let Err(left) = self.park.close_and_drain(DRAIN_WAIT) {
            eprintln!(
                "[{}][FUSE] destroy: {left} parked request(s) not finished after {} s with no progress: abort; the write log replays at the next mount",
                ts(),
                DRAIN_WAIT.as_secs()
            );
            std::process::abort();
        }
        // Stop and join the flusher before the gate, then the destroy work.
        let ok = self.shutdown();
        // The save-step counters ([Stats]), after the flusher stopped.
        eprintln!("[{}][FUSE] destroy: {}", ts(), self.fs.steps_line());
        eprintln!("[{}][FUSE] destroy: {}", ts(), self.fs.pools_line());
        eprintln!("[{}][FUSE] destroy: EXIT — commit_ok={}", ts(), ok);
    }

    // ── Read operations ───────────────────────────────────────────────────────

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        let ino = ino.0;
        let fh = _fh.map(|f| f.0);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] getattr: ENTRY ino={}, fh={:?}", ts(), ino, fh);
            match serve(&fs, || handle_getattr(&fs, ino)) {
                AttrResult::Ok(attr) => {
                    fuse_trace!("[{}][FUSE] getattr: EXIT ino={} -> ok size={}, mode={:#o}, uid={}, gid={}, nlink={}, kind={:?}", ts(), ino, attr.size, attr.perm, attr.uid, attr.gid, attr.nlink, attr.kind);
                    reply.attr(&fs.ttl(), &attr);
                }
                AttrResult::Error(e) => {
                    fuse_trace!("[{}][FUSE] getattr: EXIT ino={} -> error {}", ts(), ino, e);
                    reply.error(Errno::from_i32(e));
                }
            }
        });
    }

    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let parent = parent.0;
        let name = name.to_os_string();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] lookup: ENTRY parent={}, name={:?}", ts(), parent, name);
            // The name bytes (D-4): a name that is not UTF-8 is looked up as
            // it is, never as the empty name.
            match serve(&fs, || handle_lookup(&fs, parent, name.as_bytes())) {
                EntryResult::Ok(child_ino, attr) => {
                    fuse_trace!("[{}][FUSE] lookup: EXIT parent={}, name={:?} -> found ino={}, size={}, mode={:#o}, kind={:?}", ts(), parent, name, child_ino, attr.size, attr.perm, attr.kind);
                    reply.entry(&fs.ttl(), &attr, Generation(0));
                }
                EntryResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] lookup: EXIT parent={}, name={:?} -> error {}", ts(), parent, name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let (ino, fh) = (ino.0, _fh.0);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] readdir: ENTRY ino={}, fh={}, offset={}", ts(), ino, fh, offset);
            // Streamed from the directory scan into the reply buffer: the
            // scan stops at the first entry that does not fit (no list of
            // the directory is built).
            let r = serve(&fs, || {
                fs.readdir_handle(ino, fh, offset, &mut |entry_ino, kind, name, next_offset| {
                    if reply.add(INodeNo(entry_ino), next_offset, kind, OsStr::from_bytes(name)) {
                        return std::ops::ControlFlow::Break(());
                    }
                    std::ops::ControlFlow::Continue(())
                })
            });
            match r {
                Ok(()) => {
                    fuse_trace!("[{}][FUSE] readdir: EXIT ino={} -> ok", ts(), ino);
                    reply.ok();
                }
                Err(errno) => {
                    fuse_trace!("[{}][FUSE] readdir: EXIT ino={} -> error {}", ts(), ino, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn read(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyData,
    ) {
        let (ino, fh, flags) = (ino.0, _fh.0, _flags.0);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] read: ENTRY ino={}, fh={}, offset={}, size={}, flags={:#x}", ts(), ino, fh, offset, size, flags);
            match serve(&fs, || handle_read_reply(&fs, ino, fh, offset, size)) {
                DataResult::Ok(out) => {
                    fuse_trace!("[{}][FUSE] read: EXIT ino={}, fh={} -> ok, {} bytes returned", ts(), ino, fh, out.len());
                    // One reply from the slices of the read buffers; they go
                    // back to their pool when `out` drops, after the send.
                    reply.data_iov(&out.io_slices());
                }
                DataResult::Error(e) => {
                    fuse_trace!("[{}][FUSE] read: EXIT ino={}, fh={} -> error {}", ts(), ino, fh, e);
                    reply.error(Errno::from_i32(e));
                }
            }
        });
    }

    fn open(&self, _req: &Request, ino: INodeNo, flags: OpenFlags, _kill_suid_gid: bool, reply: ReplyOpen) {
        use fuser::OpenAccMode;
        let acc = flags.acc_mode();
        #[allow(unreachable_patterns, reason = "the catch-all stays in case fuser adds an access mode")]
        let acc_str = match acc {
            OpenAccMode::O_RDONLY => "O_RDONLY",
            OpenAccMode::O_WRONLY => "O_WRONLY",
            OpenAccMode::O_RDWR => "O_RDWR",
            _ => "UNKNOWN",
        };
        let (ino, flags) = (ino.0, flags.0);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            let has_trunc = flags & libc::O_TRUNC != 0;
            let has_append = flags & libc::O_APPEND != 0;
            fuse_trace!("[{}][FUSE] open: ENTRY ino={}, flags={:#x}, acc_mode={}, O_TRUNC={}, O_APPEND={}", ts(), ino, flags, acc_str, has_trunc, has_append);
            match serve(&fs, || handle_open(&fs, ino, flags)) {
                OpenResult::Ok(fh, is_write) => {
                    fuse_trace!("[{}][FUSE] open: EXIT ino={} -> ok, fh={}, writable={}", ts(), ino, fh, is_write);
                    // FOPEN_DIRECT_IO for a following mount, FOPEN_KEEP_CACHE
                    // for a mount of one fixed commit (`SliceFsFilesystem::open_flags`).
                    reply.opened(FileHandle(fh), fs.open_flags());
                }
                OpenResult::Error(e) => {
                    fuse_trace!("[{}][FUSE] open: EXIT ino={} -> error {}", ts(), ino, e);
                    reply.error(Errno::from_i32(e));
                }
            }
        });
    }

    fn opendir(&self, _req: &Request, _ino: INodeNo, _flags: OpenFlags, reply: ReplyOpen) {
        let (ino, flags) = (_ino.0, _flags.0);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] opendir: ENTRY ino={}, flags={:#x}", ts(), ino, flags);
            match serve(&fs, || Ok(fs.alloc_dir_handle())) {
                Ok(fh) => {
                    fuse_trace!("[{}][FUSE] opendir: EXIT ino={} -> ok, fh={}", ts(), ino, fh);
                    // FOPEN_KEEP_CACHE and FOPEN_CACHE_DIR for a mount of
                    // one fixed commit (`SliceFsFilesystem::opendir_flags`).
                    reply.opened(FileHandle(fh), fs.opendir_flags());
                }
                Err(errno) => {
                    fuse_trace!("[{}][FUSE] opendir: EXIT ino={} -> error {}", ts(), ino, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn release(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        flush: bool,
        reply: ReplyEmpty,
    ) {
        let (ino, fh, flags, owner) = (ino.0, fh.0, _flags.0, _lock_owner.map(|l| l.0));
        let (fs, park) = (Arc::clone(&self.fs), Arc::clone(&self.park));
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] release: ENTRY ino={}, fh={}, flush={}, flags={:#x}, lock_owner={:?}", ts(), ino, fh, flush, flags, owner);
            // On a busy store the release parks the rest of its work and
            // replies `Ok` at once (REL-01, D-06).
            match release_request_parked(&fs, &park, ino, fh) {
                EmptyResult::Ok => {
                    fuse_trace!("[{}][FUSE] release: EXIT ino={}, fh={} -> ok", ts(), ino, fh);
                    reply.ok();
                }
                EmptyResult::Error(e) => {
                    fuse_trace!("[{}][FUSE] release: EXIT ino={}, fh={} -> error {}", ts(), ino, fh, e);
                    reply.error(Errno::EIO);
                }
            }
        });
    }

    fn releasedir(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _flags: OpenFlags,
        reply: ReplyEmpty,
    ) {
        let (ino, fh, flags) = (_ino.0, _fh.0, _flags.0);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] releasedir: ENTRY ino={}, fh={}, flags={:#x}", ts(), ino, fh, flags);
            let _ = releasedir_request(&fs, fh);
            fuse_trace!("[{}][FUSE] releasedir: EXIT ino={} -> ok", ts(), ino);
            reply.ok();
        });
    }

    /// Write the streamed content of the file of `fh` into its manifest, in
    /// response to a `close(2)` syscall (see `flush_cell`; an overlay needs
    /// nothing here).
    ///
    /// With the NFS backend of FUSE-T (now removed), an NFS4 CLOSE came as a FUSE
    /// flush, and ENOSYS (the fuser default) made the macOS NFS client stall, so
    /// every write hung. This implementation replies ok().
    ///
    /// Unlike `fsync`, the WAL is NOT synced here — a later `fsync`, `fsyncdir`
    /// or commit makes it durable. `flush` may be called multiple times for the same
    /// file handle (once per dup'd fd that is closed), so the handle stays open.
    fn flush(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        _lock_owner: LockOwner,
        reply: ReplyEmpty,
    ) {
        let (ino, fh, owner) = (ino.0, fh.0, _lock_owner.0);
        let (fs, park) = (Arc::clone(&self.fs), Arc::clone(&self.park));
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] flush: ENTRY ino={}, fh={}, lock_owner={}", ts(), ino, fh, owner);
            flush_request(&fs, &park, ino, fh, reply);
        });
    }

    /// Make the directory changes so far durable (see `handle_fsyncdir`).
    fn fsyncdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        _datasync: bool,
        reply: ReplyEmpty,
    ) {
        let ino = ino.0;
        let fs = Arc::clone(&self.fs);
        // The durability wait stays inside the handler, so inside `serve`.
        self.run(0, move || match serve(&fs, || handle_fsyncdir(&fs)) {
            EmptyResult::Ok => reply.ok(),
            EmptyResult::Error(e) => {
                eprintln!("[{}][FUSE] fsyncdir: ino={} -> error {}", ts(), ino, e);
                reply.error(Errno::EIO);
            }
        });
    }

    /// Write the streamed content of the file of `fh` into its manifest (as
    /// `flush`), then sync the WAL to disk.
    ///
    /// `datasync` is ignored — SliceFS treats fsync and fdatasync identically.
    /// The file handle stays open for subsequent writes. An overlay is not
    /// stored here: the WAL sync makes its writes durable.
    fn fsync(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        _datasync: bool,
        reply: ReplyEmpty,
    ) {
        let (ino, fh) = (ino.0, fh.0);
        let (fs, park) = (Arc::clone(&self.fs), Arc::clone(&self.park));
        // `flush_wal` runs in its own `serve`, after the flush attempts
        // (`fsync_request`), so no attempt pause holds the commit gate.
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] fsync: ENTRY ino={}, fh={}, datasync={}", ts(), ino, fh, _datasync);
            fsync_request(&fs, &park, ino, fh, reply);
        });
    }

    fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
        let ino = _ino.0;
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] statfs: ENTRY ino={}", ts(), ino);
            match serve(&fs, || Ok(handle_statfs(&fs))) {
                Ok(StatfsResult::Ok(blocks, bfree, bavail, files, ffree, bsize)) => {
                    fuse_trace!("[{}][FUSE] statfs: EXIT ino={} -> ok, blocks={}, bfree={}, bavail={}, files={}, ffree={}, bsize={}", ts(), ino, blocks, bfree, bavail, files, ffree, bsize);
                    reply.statfs(blocks, bfree, bavail, files, ffree, bsize, 255, bsize);
                }
                Err(errno) => {
                    fuse_trace!("[{}][FUSE] statfs: EXIT ino={} -> error {}", ts(), ino, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn access(&self, _req: &Request, _ino: INodeNo, _mask: AccessFlags, reply: ReplyEmpty) {
        let (ino, mask) = (_ino.0, _mask.bits());
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] access: ENTRY ino={}, mask={:#x}", ts(), ino, mask);
            serve(&fs, || ());
            fuse_trace!("[{}][FUSE] access: EXIT ino={} -> ok", ts(), ino);
            // Read-only filesystem — all reads are allowed
            reply.ok();
        });
    }

    fn getxattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        name: &OsStr,
        size: u32,
        position: u32,
        reply: ReplyXattr,
    ) {
        let ino = ino.0;
        let name = name.to_os_string();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] getxattr: ENTRY ino={}, name={:?}, size={}, position={}", ts(), ino, name, size, position);
            let name_str = name.to_str().unwrap_or("");
            // `position` is set on macOS only (the resource fork, fuser patch 4).
            match serve(&fs, || handle_getxattr(&fs, ino, name_str, size, position)) {
                XattrResult::Size(sz) => {
                    fuse_trace!("[{}][FUSE] getxattr: EXIT ino={}, name={:?} -> size_query, value_len={}", ts(), ino, name, sz);
                    reply.size(sz);
                }
                XattrResult::Data(value) => {
                    fuse_trace!("[{}][FUSE] getxattr: EXIT ino={}, name={:?} -> ok, value_len={}", ts(), ino, name, value.len());
                    reply.data(&value);
                }
                // An absent name: ENODATA on Linux, ENOATTR on macOS.
                XattrResult::Error(e) if e == libc::ENODATA => {
                    fuse_trace!("[{}][FUSE] getxattr: EXIT ino={}, name={:?} -> NO_XATTR", ts(), ino, name);
                    reply.error(Errno::NO_XATTR);
                }
                // ERANGE, EINVAL, E2BIG, EIO as they are.
                XattrResult::Error(e) => {
                    fuse_trace!("[{}][FUSE] getxattr: EXIT ino={}, name={:?} -> error {}", ts(), ino, name, e);
                    reply.error(Errno::from_i32(e));
                }
            }
        });
    }

    fn listxattr(&self, _req: &Request, ino: INodeNo, size: u32, reply: ReplyXattr) {
        let ino = ino.0;
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] listxattr: ENTRY ino={}, size={}", ts(), ino, size);
            match serve(&fs, || handle_listxattr(&fs, ino, size)) {
                XattrResult::Size(sz) => {
                    fuse_trace!("[{}][FUSE] listxattr: EXIT ino={} -> size_query, total_len={}", ts(), ino, sz);
                    reply.size(sz);
                }
                XattrResult::Data(buf) => {
                    fuse_trace!("[{}][FUSE] listxattr: EXIT ino={} -> ok, total_len={}", ts(), ino, buf.len());
                    reply.data(&buf);
                }
                XattrResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] listxattr: EXIT ino={} -> error {}", ts(), ino, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn setxattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        name: &OsStr,
        value: &[u8],
        _flags: i32,
        _position: u32,
        reply: ReplyEmpty,
    ) {
        let ino = ino.0;
        let name = name.to_os_string();
        // A small value: copied on both paths; the job weighs its length.
        let value = value.to_vec();
        let fs = Arc::clone(&self.fs);
        self.run(value.len(), move || {
            fuse_trace!("[{}][FUSE] setxattr: ENTRY ino={}, name={:?}, value_len={}, flags={:#x}, position={}", ts(), ino, name, value.len(), _flags, _position);
            let name_str = name.to_str().unwrap_or("");
            match serve(&fs, || handle_setxattr_flags(&fs, ino, name_str, &value, _flags)) {
                EmptyResult::Ok => {
                    fuse_trace!("[{}][FUSE] setxattr: EXIT ino={}, name={:?} -> ok", ts(), ino, name);
                    reply.ok();
                }
                // XATTR_REPLACE on a missing name: ENODATA on Linux, ENOATTR on macOS.
                EmptyResult::Error(e) if e == libc::ENODATA => {
                    fuse_trace!("[{}][FUSE] setxattr: EXIT ino={}, name={:?} -> NO_XATTR (replace of a missing name)", ts(), ino, name);
                    reply.error(Errno::NO_XATTR);
                }
                EmptyResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] setxattr: EXIT ino={}, name={:?} -> error {}", ts(), ino, name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn removexattr(&self, _req: &Request, ino: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let ino = ino.0;
        let name = name.to_os_string();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] removexattr: ENTRY ino={}, name={:?}", ts(), ino, name);
            let name_str = name.to_str().unwrap_or("");
            match serve(&fs, || handle_removexattr(&fs, ino, name_str)) {
                EmptyResult::Ok => {
                    fuse_trace!("[{}][FUSE] removexattr: EXIT ino={}, name={:?} -> ok", ts(), ino, name);
                    reply.ok();
                }
                EmptyResult::Error(e) if e == libc::ENODATA => {
                    fuse_trace!("[{}][FUSE] removexattr: EXIT ino={}, name={:?} -> NO_XATTR (not found)", ts(), ino, name);
                    reply.error(Errno::NO_XATTR);
                }
                EmptyResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] removexattr: EXIT ino={}, name={:?} -> error {}", ts(), ino, name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    // ── Write operations ───────────────────────────────────────────────────────

    fn write(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        data: &[u8],
        _write_flags: WriteFlags,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyWrite,
    ) {
        let w = WriteReq {
            ino: ino.0,
            fh: fh.0,
            offset,
            write_flags: _write_flags.bits(),
            flags: _flags.0,
            lock_owner: _lock_owner.map(|l| l.0),
        };
        match &self.pool {
            // One worker: on this thread, with the borrowed payload (no copy).
            None => {
                // As in `run` (#174 IN-04).
                chunk_store::sync::rank::require_gate(true);
                write_job(&self.fs, &self.park, w, data, reply)
            }
            // A pool: the job owns a copy of the payload and weighs its length.
            Some(pool) => {
                let data = data.to_vec();
                let (fs, park) = (Arc::clone(&self.fs), Arc::clone(&self.park));
                pool.submit(data.len(), Box::new(move || write_job(&fs, &park, w, &data, reply)));
            }
        }
    }

    fn create(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: u32,
        umask: u32,
        flags: i32,
        _kill_suid_gid: bool,
        owner: Owner,
        reply: ReplyCreate,
    ) {
        let Owner { uid, gid } = owner;
        let parent = parent.0;
        let name = name.to_os_string();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] create: ENTRY parent={}, name={:?}, mode={:#o}, umask={:#o}, flags={:#x}, uid={}, gid={}", ts(), parent, name, mode, umask, flags, uid, gid);
            let name_str = match write_name(&name) {
                Ok(s) => s,
                Err(_) => {
                    fuse_trace!("[{}][FUSE] create: EXIT parent={}, name={:?} -> EINVAL (invalid name)", ts(), parent, name);
                    return reply.error(Errno::EINVAL);
                }
            };
            match serve(&fs, || handle_create(&fs, parent, name_str, mode, umask, uid, gid, flags)) {
                CreateResult::Ok(ino, fh, attr) => {
                    fuse_trace!("[{}][FUSE] create: EXIT parent={}, name={:?} -> ok, ino={}, fh={}, size={}, mode={:#o}", ts(), parent, name, ino, fh, attr.size, attr.perm);
                    reply.created(&TTL, &attr, Generation(0), FileHandle(fh), FopenFlags::empty());
                }
                CreateResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] create: EXIT parent={}, name={:?} -> error {}", ts(), parent, name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn mkdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: u32,
        umask: u32,
        owner: Owner,
        reply: ReplyEntry,
    ) {
        let Owner { uid, gid } = owner;
        let parent = parent.0;
        let name = name.to_os_string();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] mkdir: ENTRY parent={}, name={:?}, mode={:#o}, umask={:#o}, uid={}, gid={}", ts(), parent, name, mode, umask, uid, gid);
            let name_str = match write_name(&name) {
                Ok(s) => s,
                Err(_) => {
                    fuse_trace!("[{}][FUSE] mkdir: EXIT parent={}, name={:?} -> EINVAL", ts(), parent, name);
                    return reply.error(Errno::EINVAL);
                }
            };
            match serve(&fs, || handle_mkdir(&fs, parent, name_str, mode, umask, uid, gid)) {
                EntryResult::Ok(ino, attr) => {
                    fuse_trace!("[{}][FUSE] mkdir: EXIT parent={}, name={:?} -> ok, ino={}, mode={:#o}", ts(), parent, name, ino, attr.perm);
                    reply.entry(&TTL, &attr, Generation(0));
                }
                EntryResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] mkdir: EXIT parent={}, name={:?} -> error {}", ts(), parent, name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn mknod(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: u32,
        umask: u32,
        rdev: u32,
        owner: Owner,
        reply: ReplyEntry,
    ) {
        let Owner { uid, gid } = owner;
        let parent = parent.0;
        let name = name.to_os_string();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] mknod: ENTRY parent={}, name={:?}, mode={:#o}, umask={:#o}, rdev={}, uid={}, gid={}", ts(), parent, name, mode, umask, rdev, uid, gid);
            let name_str = match write_name(&name) {
                Ok(s) => s,
                Err(_) => return reply.error(Errno::EINVAL),
            };
            match serve(&fs, || handle_mknod(&fs, parent, name_str, mode, umask, rdev, uid, gid)) {
                EntryResult::Ok(ino, attr) => {
                    fuse_trace!("[{}][FUSE] mknod: EXIT parent={}, name={:?} -> ok, ino={}, mode={:#o}", ts(), parent, name, ino, attr.perm);
                    reply.entry(&TTL, &attr, Generation(0));
                }
                EntryResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] mknod: EXIT parent={}, name={:?} -> error {}", ts(), parent, name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn symlink(
        &self,
        _req: &Request,
        parent: INodeNo,
        link_name: &OsStr,
        target: &std::path::Path,
        owner: Owner,
        reply: ReplyEntry,
    ) {
        let Owner { uid, gid } = owner;
        let parent = parent.0;
        let link_name = link_name.to_os_string();
        let target = target.to_path_buf();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] symlink: ENTRY parent={}, link_name={:?}, target={:?}, uid={}, gid={}", ts(), parent, link_name, target, uid, gid);
            let name_str = match write_name(&link_name) {
                Ok(s) => s,
                Err(_) => {
                    fuse_trace!("[{}][FUSE] symlink: EXIT parent={} -> EINVAL (invalid link_name)", ts(), parent);
                    return reply.error(Errno::EINVAL);
                }
            };
            let target_str = match write_name(target.as_os_str()) {
                Ok(s) => s,
                Err(_) => {
                    fuse_trace!("[{}][FUSE] symlink: EXIT parent={} -> EINVAL (invalid target)", ts(), parent);
                    return reply.error(Errno::EINVAL);
                }
            };
            match serve(&fs, || handle_symlink(&fs, parent, name_str, target_str, uid, gid)) {
                EntryResult::Ok(ino, attr) => {
                    fuse_trace!("[{}][FUSE] symlink: EXIT parent={}, link_name={:?} -> ok, ino={}, size={}", ts(), parent, link_name, ino, attr.size);
                    reply.entry(&TTL, &attr, Generation(0));
                }
                EntryResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] symlink: EXIT parent={}, link_name={:?} -> error {}", ts(), parent, link_name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn readlink(&self, _req: &Request, ino: INodeNo, reply: ReplyData) {
        let ino = ino.0;
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] readlink: ENTRY ino={}", ts(), ino);
            match serve(&fs, || handle_readlink(&fs, ino)) {
                DataResult::Ok(bytes) => {
                    fuse_trace!("[{}][FUSE] readlink: EXIT ino={} -> ok, len={}", ts(), ino, bytes.len());
                    reply.data(&bytes);
                }
                DataResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] readlink: EXIT ino={} -> error {}", ts(), ino, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn link(
        &self,
        _req: &Request,
        ino: INodeNo,
        newparent: INodeNo,
        newname: &OsStr,
        reply: ReplyEntry,
    ) {
        let (ino, newparent) = (ino.0, newparent.0);
        let newname = newname.to_os_string();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] link: ENTRY ino={}, newparent={}, newname={:?}", ts(), ino, newparent, newname);
            let name_str = match write_name(&newname) {
                Ok(s) => s,
                Err(_) => {
                    fuse_trace!("[{}][FUSE] link: EXIT ino={} -> EINVAL (invalid name)", ts(), ino);
                    return reply.error(Errno::EINVAL);
                }
            };
            match serve(&fs, || handle_link(&fs, ino, newparent, name_str)) {
                EntryResult::Ok(new_ino, attr) => {
                    fuse_trace!("[{}][FUSE] link: EXIT ino={}, newparent={}, newname={:?} -> ok, ino={}, nlink={}", ts(), ino, newparent, newname, new_ino, attr.nlink);
                    reply.entry(&TTL, &attr, Generation(0));
                }
                EntryResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] link: EXIT ino={} -> error {}", ts(), ino, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn unlink(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let parent = parent.0;
        let name = name.to_os_string();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] unlink: ENTRY parent={}, name={:?}", ts(), parent, name);
            let name_str = match write_name(&name) {
                Ok(s) => s,
                Err(_) => {
                    fuse_trace!("[{}][FUSE] unlink: EXIT parent={}, name={:?} -> EINVAL", ts(), parent, name);
                    return reply.error(Errno::EINVAL);
                }
            };
            match serve(&fs, || handle_unlink(&fs, parent, name_str)) {
                EmptyResult::Ok => {
                    fuse_trace!("[{}][FUSE] unlink: EXIT parent={}, name={:?} -> ok", ts(), parent, name);
                    reply.ok();
                }
                EmptyResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] unlink: EXIT parent={}, name={:?} -> error {}", ts(), parent, name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn rmdir(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let parent = parent.0;
        let name = name.to_os_string();
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] rmdir: ENTRY parent={}, name={:?}", ts(), parent, name);
            let name_str = match write_name(&name) {
                Ok(s) => s,
                Err(_) => {
                    fuse_trace!("[{}][FUSE] rmdir: EXIT parent={}, name={:?} -> EINVAL", ts(), parent, name);
                    return reply.error(Errno::EINVAL);
                }
            };
            match serve(&fs, || handle_rmdir(&fs, parent, name_str)) {
                EmptyResult::Ok => {
                    fuse_trace!("[{}][FUSE] rmdir: EXIT parent={}, name={:?} -> ok", ts(), parent, name);
                    reply.ok();
                }
                EmptyResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] rmdir: EXIT parent={}, name={:?} -> error {}", ts(), parent, name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn rename(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        newparent: INodeNo,
        newname: &OsStr,
        flags: RenameFlags,
        _owner: Option<Owner>,
        reply: ReplyEmpty,
    ) {
        let flags = match rename_flags(flags) {
            Ok(flags) => flags,
            Err(errno) => return reply.error(errno),
        };
        let (parent, newparent) = (parent.0, newparent.0);
        let (name, newname) = (name.to_os_string(), newname.to_os_string());
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] rename: ENTRY parent={}, name={:?}, newparent={}, newname={:?}, flags={:#x}", ts(), parent, name, newparent, newname, flags);
            let name_str = match write_name(&name) {
                Ok(s) => s,
                Err(_) => {
                    fuse_trace!("[{}][FUSE] rename: EXIT -> EINVAL (invalid name)", ts());
                    return reply.error(Errno::EINVAL);
                }
            };
            let newname_str = match write_name(&newname) {
                Ok(s) => s,
                Err(_) => {
                    fuse_trace!("[{}][FUSE] rename: EXIT -> EINVAL (invalid newname)", ts());
                    return reply.error(Errno::EINVAL);
                }
            };
            match serve(&fs, || handle_rename(&fs, parent, name_str, newparent, newname_str, flags)) {
                EmptyResult::Ok => {
                    fuse_trace!("[{}][FUSE] rename: EXIT parent={}, name={:?} -> newparent={}, newname={:?} -> ok", ts(), parent, name, newparent, newname);
                    reply.ok();
                }
                EmptyResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] rename: EXIT parent={}, name={:?} -> error {}", ts(), parent, name, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    fn setattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        mode: Option<u32>,
        uid: Option<u32>,
        gid: Option<u32>,
        size: Option<u64>,
        atime: Option<TimeOrNow>,
        mtime: Option<TimeOrNow>,
        _ctime: Option<SystemTime>,
        fh: Option<FileHandle>,
        _crtime: Option<SystemTime>,
        _chgtime: Option<SystemTime>,
        _bkuptime: Option<SystemTime>,
        _flags: Option<BsdFileFlags>,
        _kill_suid_gid: bool,
        reply: ReplyAttr,
    ) {
        let ino = ino.0;
        let fh_val = fh.map(|f| f.0);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] setattr: ENTRY ino={}, mode={:?}, uid={:?}, gid={:?}, size={:?}, mtime={:?}, fh={:?}", ts(), ino, mode.map(|m| format!("{:#o}", m)), uid, gid, size, mtime.as_ref().map(|t| match t { TimeOrNow::Now => "Now".to_string(), TimeOrNow::SpecificTime(st) => format!("{:?}", st) }), fh_val);
            // Convert TimeOrNow to (sec, nsec) for the testable method
            let to_pair = |t: TimeOrNow| crate::filesystem::system_time_to_pair(match t {
                TimeOrNow::SpecificTime(st) => st,
                TimeOrNow::Now => SystemTime::now(),
            });
            let atime_pair = atime.map(to_pair);
            let mtime_pair = mtime.map(to_pair);
            match serve(&fs, || handle_setattr(&fs, ino, mode, uid, gid, size, fh_val, atime_pair, mtime_pair)) {
                AttrResult::Ok(attr) => {
                    fuse_trace!("[{}][FUSE] setattr: EXIT ino={} -> ok, size={}, mode={:#o}, uid={}, gid={}", ts(), ino, attr.size, attr.perm, attr.uid, attr.gid);
                    reply.attr(&TTL, &attr);
                }
                AttrResult::Error(errno) => {
                    fuse_trace!("[{}][FUSE] setattr: EXIT ino={} -> error {}", ts(), ino, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    /// Test for a POSIX file lock.
    ///
    /// The fuser default returns ENOSYS, which on Linux causes kernel fallback
    /// to local locking. With the NFS backend of FUSE-T (now removed), NFS4
    /// LOCK operations came as FUSE getlk/setlk, and ENOSYS made the NFS4 LOCK
    /// compound fail; with hard mount semantics the NFS client retried forever,
    /// so all reads/writes hung.
    ///
    /// SliceFS keeps no lock table. Return "no conflicting lock" (F_UNLCK)
    /// unconditionally.
    fn getlk(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        _lock_owner: LockOwner,
        start: u64,
        end: u64,
        _typ: i32,
        pid: u32,
        reply: ReplyLock,
    ) {
        let (ino, fh, owner, typ) = (ino.0, _fh.0, _lock_owner.0, _typ);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            let type_str = match typ { x if x == crate::handlers::LOCK_RD => "F_RDLCK", x if x == crate::handlers::LOCK_WR => "F_WRLCK", x if x == crate::handlers::LOCK_UN => "F_UNLCK", _ => "UNKNOWN" };
            fuse_trace!("[{}][FUSE] getlk: ENTRY ino={}, fh={}, lock_owner={}, start={}, end={}, type={}({}), pid={}", ts(), ino, fh, owner, start, end, type_str, typ, pid);
            match serve(&fs, || Ok(handle_getlk(start, end, pid))) {
                Ok(LockResult::Ok(s, e, typ, p)) => {
                    fuse_trace!("[{}][FUSE] getlk: EXIT ino={}, fh={} -> F_UNLCK (no conflict)", ts(), ino, fh);
                    reply.locked(s, e, typ, p);
                }
                Err(errno) => {
                    fuse_trace!("[{}][FUSE] getlk: EXIT ino={}, fh={} -> error {}", ts(), ino, fh, errno);
                    reply.error(Errno::from_i32(errno));
                }
            }
        });
    }

    /// Acquire, modify or release a POSIX file lock.
    ///
    /// Returns success, not ENOSYS: with the NFS backend of FUSE-T (now
    /// removed), NFS4 LOCK/LOCKU came as FUSE setlk, and ENOSYS made the NFS
    /// client hang on hard-mount retry. SliceFS keeps no lock table: all lock requests
    /// succeed as no-ops.
    fn setlk(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        _lock_owner: LockOwner,
        _start: u64,
        _end: u64,
        _typ: i32,
        _pid: u32,
        _sleep: bool,
        reply: ReplyEmpty,
    ) {
        let (ino, fh, owner, typ) = (ino.0, _fh.0, _lock_owner.0, _typ);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            let type_str = match typ { x if x == crate::handlers::LOCK_RD => "F_RDLCK", x if x == crate::handlers::LOCK_WR => "F_WRLCK", x if x == crate::handlers::LOCK_UN => "F_UNLCK", _ => "UNKNOWN" };
            fuse_trace!("[{}][FUSE] setlk: ENTRY ino={}, fh={}, lock_owner={}, start={}, end={}, type={}({}), pid={}, sleep={}", ts(), ino, fh, owner, _start, _end, type_str, typ, _pid, _sleep);
            serve(&fs, || ());
            fuse_trace!("[{}][FUSE] setlk: EXIT ino={}, fh={} -> ok (no-op, no lock table)", ts(), ino, fh);
            reply.ok();
        });
    }

    fn fallocate(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _offset: u64,
        _length: u64,
        _mode: i32,
        reply: ReplyEmpty,
    ) {
        let (ino, fh) = (_ino.0, _fh.0);
        let fs = Arc::clone(&self.fs);
        self.run(0, move || {
            fuse_trace!("[{}][FUSE] fallocate: ENTRY ino={}, fh={}, offset={}, length={}, mode={:#x}", ts(), ino, fh, _offset, _length, _mode);
            serve(&fs, || ());
            // Return ENOSYS (not supported) instead of EROFS (read-only filesystem).
            // EROFS would incorrectly signal to the client that the filesystem is
            // read-only, potentially blocking all subsequent write operations.
            fuse_trace!("[{}][FUSE] fallocate: EXIT ino={} -> ENOSYS (not supported)", ts(), ino);
            reply.error(Errno::ENOSYS);
        });
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use metadata::wal::{create_wal, WalConfig};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use storage_engine::Clock as _;
    use tempfile::TempDir;

    /// A file system on a new per-op write-log store in `dir`.
    fn make_fs(dir: &TempDir) -> Arc<SliceFsFilesystem> {
        let (io, log) = StoreIo::open_on_branch(dir.path()).unwrap();
        let io = Arc::new(Mutex::new(io));
        let wal = create_wal(WalConfig::PerOp, log).unwrap();
        let mut meta = DictMetadataStore::new(io.clone());
        meta.set_wal(wal);
        Arc::new(SliceFsFilesystem::new(meta, io, Some(dir.path().to_path_buf())))
    }

    /// Tracer of VT-01 and Phase 69: the deadline of a request job is
    /// `fs.stall_limit()` on the clock of the mount. A request job run
    /// through `MountedFs::run` (one worker: it runs on this thread) waits
    /// for a step of another writer that is held with no progress. It ends
    /// with EIO after `limit` of the manual clock, with no real wait: `drive`
    /// moves the clock while the job waits on it. The scope and the stall
    /// limit end at the same time and the deadline wins: one
    /// `request_deadline`, no `step_wait`. A longer scope would end by the
    /// stall and count `step_wait`; so the counters show the length of the
    /// scope.
    #[test]
    #[cfg(not(loom))]
    fn a_request_ends_at_its_deadline_on_the_mount_clock() {
        use crate::patient_wait_tests::{rig, Held};
        let rig = rig();
        let mut held = Held::start(&rig);
        let mfs = MountedFs::new(Arc::clone(&rig.fs), None);
        let (limit, step) = (rig.fs.stall_limit(), Duration::from_secs(1));
        let before = rig.counters();
        let (tx, rx) = std::sync::mpsc::channel();
        let (f, other) = (Arc::clone(&rig.fs), held.other);
        let start = rig.manual.now();
        rig.manual.drive(step, limit + Duration::from_secs(60), || {
            mfs.run(0, move || {
                // The write of a request goes through `serve` (test `reply_after_locks`).
                let r = serve(&f, || match f.test_write(other, 128 << 10, &[7u8; 64 << 10]) {
                    Ok(_) => EmptyResult::Ok,
                    Err(e) => EmptyResult::Error(e),
                });
                tx.send(r).unwrap();
            });
        });
        // `run` with no pool turned the strict-gate rule on for this thread.
        chunk_store::sync::rank::require_gate(false);
        let used = rig.manual.now().saturating_sub(start);
        let delta = rig.counters();
        let holder = held.join(&rig);
        let r = rx.try_recv().expect("the job sent its result");
        assert!(matches!(r, EmptyResult::Error(libc::EIO)), "the job got {r:?} after {used:?}");
        assert!(used >= limit && used <= limit + step, "the job ended after {used:?} of the mount clock, not at the stall limit {limit:?} (+{step:?})");
        assert_eq!(
            delta,
            storage_engine::BusySnapshot { request_deadline: before.request_deadline + 1, ..before },
            "the scope of stall_limit ends with the stall: one request_deadline, no step_wait"
        );
        assert_eq!(holder, Ok(64 << 10), "the holder write");
    }

    #[test]
    fn rename_flags_map_to_the_log_encoding() {
        assert_eq!(rename_flags(RenameFlags::empty()), Ok(0));
        #[cfg(target_os = "macos")]
        let (no_replace, exchange) = (RenameFlags::RENAME_EXCL, RenameFlags::RENAME_SWAP);
        #[cfg(target_os = "linux")]
        let (no_replace, exchange) = (RenameFlags::RENAME_NOREPLACE, RenameFlags::RENAME_EXCHANGE);
        assert_eq!(rename_flags(no_replace), Ok(1));
        assert_eq!(rename_flags(exchange), Ok(2));
        // A flag SliceFS does not know (RENAME_WHITEOUT on Linux, an unknown bit on macOS).
        assert_eq!(rename_flags(RenameFlags::from_bits_retain(1 << 30)), Err(Errno::EINVAL));
        assert_eq!(rename_flags(no_replace | RenameFlags::from_bits_retain(1 << 30)), Err(Errno::EINVAL));
    }

    #[test]
    fn run_without_a_pool_runs_on_the_caller() {
        let dir = TempDir::new().unwrap();
        let mfs = MountedFs::new(make_fs(&dir), None);
        let seen = Arc::new(Mutex::new(None));
        let s = Arc::clone(&seen);
        mfs.run(0, move || *s.lock().unwrap() = Some(std::thread::current().id()));
        assert_eq!(*seen.lock().unwrap(), Some(std::thread::current().id()), "the job ran on the caller");
    }

    #[test]
    fn destroy_drains_before_shutdown() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        fs.start_flusher();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !fs.test_flusher_running() && Instant::now() < deadline {
            // real time: event poll: the start of the flusher thread
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(fs.test_flusher_running(), "the flusher runs");
        // The pool is on a clock of its own: the drain of destroy waits in
        // slices of it, so the clock shows when the drain is in its wait. The
        // clock does not move, and only the pool reads it.
        let pool_clock = storage_engine::ManualClock::new();
        let pool = Pool::with_clock(2, pool_clock.clone()).unwrap();
        let mut mfs = MountedFs::new(Arc::clone(&fs), Some(pool));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (s, f, r) = (Arc::clone(&seen), Arc::clone(&fs), Arc::clone(&released));
        // The job stays in flight until the test sees the drain wait for it.
        mfs.run(0, move || {
            // real time: watchdog: the job goes on by itself after 5 s; the test fails on a false got
            let got = release_rx.recv_timeout(Duration::from_secs(5)).is_ok();
            r.store(got, std::sync::atomic::Ordering::SeqCst);
            s.lock().unwrap().push((f.is_shut_down(), f.test_flusher_running()));
        });
        std::thread::scope(|sc| {
            let h = sc.spawn(|| Filesystem::destroy(&mut mfs));
            let t = Instant::now();
            while pool_clock.next_deadline().is_none() {
                assert!(t.elapsed() < Duration::from_secs(5), "the drain of destroy did not start its wait");
                std::thread::yield_now();
            }
            release_tx.send(()).unwrap();
            h.join().unwrap();
        });
        assert!(released.load(std::sync::atomic::Ordering::SeqCst), "the job got the release, not the end of its bound");
        assert_eq!(
            *seen.lock().unwrap(),
            vec![(false, true)],
            "the job ran once, before the shutdown: (shut down, flusher running)"
        );
        assert!(fs.is_shut_down(), "destroy shut the file system down");
    }

    /// STALL-04: the entry of `destroy` sets the own stop flag of its mount,
    /// before the pool drain and before `shutdown`. The process part stays
    /// clear, so the other mounts of the store process go on.
    #[test]
    fn destroy_sets_the_stop_flag_before_the_drain() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        assert!(!fs.stop_flag().is_set(), "the flag is clear before destroy");
        // The pool is on a clock of its own, as in `destroy_drains_before_shutdown`.
        let pool_clock = storage_engine::ManualClock::new();
        let pool = Pool::with_clock(2, pool_clock.clone()).unwrap();
        let mut mfs = MountedFs::new(Arc::clone(&fs), Some(pool));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (s, f) = (Arc::clone(&seen), Arc::clone(&fs));
        // The job stays in flight until the test sees the drain wait for it.
        mfs.run(0, move || {
            // real time: watchdog: the job goes on by itself after 5 s; the test fails on the pair
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            s.lock().unwrap().push((f.stop_flag().is_set(), f.is_shut_down()));
        });
        std::thread::scope(|sc| {
            let h = sc.spawn(|| Filesystem::destroy(&mut mfs));
            let t = Instant::now();
            while pool_clock.next_deadline().is_none() {
                assert!(t.elapsed() < Duration::from_secs(5), "the drain of destroy did not start its wait");
                std::thread::yield_now();
            }
            release_tx.send(()).unwrap();
            h.join().unwrap();
        });
        assert_eq!(*seen.lock().unwrap(), vec![(true, false)], "the job in the drain saw: (flag set, not shut down)");
        assert!(fs.is_shut_down(), "destroy shut the file system down");
        assert!(!fs.stop_flag().for_store().is_set(), "destroy set the own part only, not the process part");
    }

    /// `destroy` runs every parked request to its end before it returns: the
    /// reply of a flush that was parked is sent by then. `destroy` sets the
    /// stop flag first (Phase 69), so the parked flush gets one last attempt
    /// at once; here the store is busy until the stop, so that last attempt
    /// completes (an attempt that succeeds after a stop is not lost).
    #[test]
    fn destroy_drains_the_park() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let mut mfs = MountedFs::new(Arc::clone(&fs), None);
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = fs.stop_flag();
        retry_or_park(
            &fs,
            &mfs.park,
            "flush",
            5,
            0,
            || {
                crate::filesystem::mark_store_busy_for_test();
                EmptyResult::Error(libc::EIO)
            },
            move || {
                Box::new(move || {
                    if stop.is_set() {
                        EmptyResult::Ok
                    } else {
                        crate::filesystem::mark_store_busy_for_test();
                        EmptyResult::Error(libc::EIO)
                    }
                })
            },
            move |r| tx.send(r).unwrap(),
        );
        assert!(rx.try_recv().is_err(), "the flush is parked: no reply before destroy");
        Filesystem::destroy(&mut mfs);
        assert!(matches!(rx.try_recv(), Ok(EmptyResult::Ok)), "the parked flush was finished by destroy");
        assert!(mfs.park.is_empty());
        assert!(fs.is_shut_down());
    }

    /// Review WR-04: at `destroy` a parked request on a store that stays
    /// busy gets exactly one last attempt after the stop, then its reply is
    /// `EIO`, the park is empty, and no busy counter changed (a stop counts
    /// nothing). The park is on a manual clock that no test moves, so no
    /// retry attempt runs before `destroy`: the stop makes the head due at
    /// once.
    #[test]
    #[cfg(not(loom))]
    fn destroy_gives_a_parked_request_on_a_busy_store_one_last_attempt_then_eio() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let rig = crate::patient_wait_tests::rig();
        let fs = Arc::clone(&rig.fs);
        let mut mfs = MountedFs::new(Arc::clone(&fs), None);
        let before = rig.counters();
        let (tx, rx) = std::sync::mpsc::channel();
        let (attempts, after_stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (a, s, stop) = (Arc::clone(&attempts), Arc::clone(&after_stop), fs.stop_flag());
        retry_or_park(
            &fs,
            &mfs.park,
            "flush",
            5,
            0,
            || {
                crate::filesystem::mark_store_busy_for_test();
                EmptyResult::Error(libc::EIO)
            },
            move || {
                Box::new(move || {
                    a.fetch_add(1, Ordering::SeqCst);
                    if stop.is_set() {
                        s.fetch_add(1, Ordering::SeqCst);
                    }
                    crate::filesystem::mark_store_busy_for_test();
                    EmptyResult::Error(libc::EIO)
                })
            },
            move |r| tx.send(r).unwrap(),
        );
        assert!(rx.try_recv().is_err(), "the flush is parked: no reply before destroy");
        assert_eq!(attempts.load(Ordering::SeqCst), 0, "no retry before destroy: the clock did not move");
        rig.manual.drive(Duration::from_secs(1), Duration::from_secs(600), || Filesystem::destroy(&mut mfs));
        let r = rx.try_recv();
        assert!(matches!(r, Ok(EmptyResult::Error(libc::EIO))), "the parked flush on a busy store got {r:?} at destroy");
        assert_eq!(attempts.load(Ordering::SeqCst), 1, "one retry attempt in all");
        assert_eq!(after_stop.load(Ordering::SeqCst), 1, "exactly one last attempt after the stop");
        assert!(mfs.park.is_empty(), "the park is empty");
        assert_eq!(rig.counters(), before, "a stop counts nothing");
    }

    /// A request whose deadline has passed gets the failed result from
    /// `serve` and its handler does not run.
    #[test]
    fn serve_at_a_passed_request_deadline_fails_without_running_the_handler() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let gate = std::sync::Barrier::new(2);
        let release = std::sync::Barrier::new(2);
        std::thread::scope(|sc| {
            sc.spawn(|| {
                let _x = fs.gate_exclusive();
                gate.wait();
                release.wait();
            });
            gate.wait();
            let _scope = RequestScope::enter(fs.clock(), Duration::ZERO);
            let mut ran = false;
            let r = serve(&fs, || {
                ran = true;
                EmptyResult::Ok
            });
            assert!(matches!(r, EmptyResult::Error(libc::EIO)), "the gate is held, the deadline has passed");
            assert!(!ran, "the handler did not run");
            release.wait();
        });
    }

    /// A release after a passed deadline still finishes: with the gate held
    /// by another thread for a short while, `release_request_parked` waits
    /// for it, returns Ok with nothing parked, and the write handle is gone (a deadline-bound `serve`
    /// would give EIO at once and leave the handle open). The holder gives the
    /// gate up when the releaser reports it is done, or after 200 ms.
    #[test]
    fn a_release_after_a_passed_deadline_still_frees_its_handle() {
        use crate::handlers::{handle_create, CreateResult};
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let (ino, fh) = match handle_create(&fs, 1, "f", 0o644, 0, 0, 0, libc::O_WRONLY) {
            CreateResult::Ok(ino, fh, _) => (ino, fh),
            CreateResult::Error(e) => panic!("create failed: {e}"),
        };
        assert!(fs.handle(fh).is_some(), "the write handle is open");
        let park = RetryPark::start_for_fs(Arc::new(crate::pool::Progress::default()), &fs).unwrap();
        let held = std::sync::Barrier::new(2);
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let (r, dir_r) = std::thread::scope(|sc| {
            let (fs, held, park) = (&fs, &held, &park);
            sc.spawn(move || {
                let _x = fs.gate_exclusive();
                held.wait();
                // real time: watchdog: the holder ends when the release has ended, or after 200 ms if the release waits for the gate
                let _ = done_rx.recv_timeout(Duration::from_millis(200));
            });
            held.wait();
            let releaser = sc.spawn(move || {
                let _scope = RequestScope::enter(fs.clock(), Duration::ZERO);
                let dh = fs.alloc_dir_handle();
                let r = release_request_parked(fs, park, ino, fh);
                let dir_r = releasedir_request(fs, dh);
                let _ = done_tx.send(());
                (r, dir_r)
            });
            releaser.join().unwrap()
        });
        assert!(matches!(r, EmptyResult::Ok), "release finished: {r:?}");
        assert_eq!(dir_r, Ok(()), "releasedir finished");
        assert!(fs.handle(fh).is_none(), "the write handle is freed");
        assert!(park.is_empty(), "nothing is parked");
    }

    /// A result that keeps a ranked entry alive (for the test below).
    #[cfg(debug_assertions)]
    struct Kept(#[allow(dead_code, reason = "kept only for its drop")] chunk_store::sync::rank::Marker);

    #[cfg(debug_assertions)]
    impl Fails for Kept {
        fn fails(_errno: i32) -> Self {
            unreachable!("the test takes the gate with no deadline")
        }
    }

    /// The debug assert of `serve`: a result that keeps a ranked entry alive
    /// past the gate drop panics at the reply point.
    #[cfg(debug_assertions)]
    #[test]
    fn serve_panics_when_a_lock_is_held_at_the_reply() {
        use chunk_store::sync::{rank, Rank};
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _kept = serve(&fs, || Kept(rank::enter(Rank::Short)));
        }));
        let err = r.expect_err("serve returned with a lock held and did not panic");
        let msg = err
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        assert!(msg.contains("reply with a lock held"), "panic message: {msg:?}");
        assert!(rank::held().is_empty(), "the unwind left a rank entry: {:?}", rank::held());
    }
}
