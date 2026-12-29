//! Write log of file system requests (#20, part 1).
//!
//! Each mutating request that succeeds is appended to the write log (the
//! journal of the branch) as a [`Record`]: the request's arguments, its result
//! (the inode number a create gave), and the time it used. `fsync` syncs the
//! log; a commit writes a new head of the branch, and the head covers the
//! records before its cut. After a crash, the mount loads the last head and
//! replays the records after it through the same handlers ([`replay`]).
//!
//! Determinism: while a request runs, [`Clock`] freezes "now" for the
//! thread, so all times of one request are equal; replay freezes the logged
//! time. A create is replayed at the inode number it logged.

use std::cell::Cell;
use std::collections::HashMap;

use crate::filesystem::SliceFsFilesystem;
use crate::handlers;
use slicefs_traits::metadata::MetaError;

/// One logged request.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Create { parent: u64, name: String, mode: u32, umask: u32, uid: u32, gid: u32, flags: i32, ino: u64 },
    Mkdir { parent: u64, name: String, mode: u32, umask: u32, uid: u32, gid: u32, ino: u64 },
    Mknod { parent: u64, name: String, mode: u32, umask: u32, rdev: u32, uid: u32, gid: u32, ino: u64 },
    Symlink { parent: u64, name: String, target: String, uid: u32, gid: u32, ino: u64 },
    Link { ino: u64, newparent: u64, newname: String },
    Unlink { parent: u64, name: String },
    Rmdir { parent: u64, name: String },
    Rename { parent: u64, name: String, newparent: u64, newname: String, flags: u32 },
    Setattr {
        ino: u64,
        mode: Option<u32>,
        uid: Option<u32>,
        gid: Option<u32>,
        size: Option<u64>,
        atime: Option<(i64, u32)>,
        mtime: Option<(i64, u32)>,
    },
    Setxattr { ino: u64, name: String, value: Vec<u8> },
    Removexattr { ino: u64, name: String },
    Write { ino: u64, offset: u64, data: Vec<u8> },
    /// `open` with `O_TRUNC` on a writable handle.
    Truncate { ino: u64 },
    /// Release of a write handle: it finalizes the content and sets times.
    Release { ino: u64 },
    /// `flush` or `fsync` of a write handle: writes the manifest, sets times.
    Flush { ino: u64 },
}

/// A logged request and the time it used.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub time: (i64, u32),
    pub op: Op,
}

// ─── clock ──────────────────────────────────────────────────────────────────

thread_local! {
    static FROZEN: Cell<Option<(i64, u32)>> = const { Cell::new(None) };
}

/// While alive, `frozen_now()` returns one fixed time on this thread.
pub struct Clock {
    pub time: (i64, u32),
    prev: Option<(i64, u32)>,
}

impl Clock {
    /// Freeze the clock at `time` until the value is dropped.
    pub fn freeze_at(time: (i64, u32)) -> Clock {
        let prev = FROZEN.with(|f| f.replace(Some(time)));
        Clock { time, prev }
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        FROZEN.with(|f| f.set(self.prev));
    }
}

/// The frozen time of this thread, if a request froze it.
pub fn frozen_now() -> Option<(i64, u32)> {
    FROZEN.with(|f| f.get())
}

// ─── encoding ───────────────────────────────────────────────────────────────

struct Enc(Vec<u8>);

impl Enc {
    fn u8(&mut self, v: u8) { self.0.push(v); }
    fn u32(&mut self, v: u32) { self.0.extend_from_slice(&v.to_le_bytes()); }
    fn i32(&mut self, v: i32) { self.0.extend_from_slice(&v.to_le_bytes()); }
    fn u64(&mut self, v: u64) { self.0.extend_from_slice(&v.to_le_bytes()); }
    fn i64(&mut self, v: i64) { self.0.extend_from_slice(&v.to_le_bytes()); }
    fn bytes(&mut self, v: &[u8]) { self.u32(v.len() as u32); self.0.extend_from_slice(v); }
    fn write(&mut self, ino: u64, offset: u64, data: &[u8]) {
        self.u8(12);
        self.u64(ino);
        self.u64(offset);
        self.bytes(data);
    }
    fn str(&mut self, v: &str) { self.bytes(v.as_bytes()); }
    fn time(&mut self, v: (i64, u32)) { self.i64(v.0); self.u32(v.1); }
    fn opt_u32(&mut self, v: Option<u32>) { match v { Some(x) => { self.u8(1); self.u32(x) } None => self.u8(0) } }
    fn opt_u64(&mut self, v: Option<u64>) { match v { Some(x) => { self.u8(1); self.u64(x) } None => self.u8(0) } }
    fn opt_time(&mut self, v: Option<(i64, u32)>) { match v { Some(x) => { self.u8(1); self.time(x) } None => self.u8(0) } }
}

struct Dec<'a>(&'a [u8]);

impl<'a> Dec<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n { return None; }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> { Some(self.take(1)?[0]) }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    fn i32(&mut self) -> Option<i32> { Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    fn u64(&mut self) -> Option<u64> { Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
    fn i64(&mut self) -> Option<i64> { Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
    fn bytes(&mut self) -> Option<Vec<u8>> { let n = self.u32()? as usize; Some(self.take(n)?.to_vec()) }
    fn str(&mut self) -> Option<String> { String::from_utf8(self.bytes()?).ok() }
    fn time(&mut self) -> Option<(i64, u32)> { Some((self.i64()?, self.u32()?)) }
    fn opt<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<Option<T>> {
        match self.u8()? { 0 => Some(None), 1 => Some(Some(f(self)?)), _ => None }
    }
}

/// Encode directly from the request buffer while the inode is locked.
pub(crate) fn encode_write(time: (i64, u32), ino: u64, offset: u64, data: &[u8]) -> Vec<u8> {
    // Timestamp, tag, inode, offset and byte count precede the payload.
    let mut e = Enc(Vec::with_capacity(12 + 1 + 8 + 8 + 4 + data.len()));
    e.time(time);
    e.write(ino, offset, data);
    e.0
}

impl Record {
    pub fn encode(&self) -> Vec<u8> {
        let mut e = Enc(Vec::new());
        e.time(self.time);
        match &self.op {
            Op::Create { parent, name, mode, umask, uid, gid, flags, ino } => {
                e.u8(1); e.u64(*parent); e.str(name); e.u32(*mode); e.u32(*umask); e.u32(*uid); e.u32(*gid); e.i32(*flags); e.u64(*ino);
            }
            Op::Mkdir { parent, name, mode, umask, uid, gid, ino } => {
                e.u8(2); e.u64(*parent); e.str(name); e.u32(*mode); e.u32(*umask); e.u32(*uid); e.u32(*gid); e.u64(*ino);
            }
            Op::Mknod { parent, name, mode, umask, rdev, uid, gid, ino } => {
                e.u8(3); e.u64(*parent); e.str(name); e.u32(*mode); e.u32(*umask); e.u32(*rdev); e.u32(*uid); e.u32(*gid); e.u64(*ino);
            }
            Op::Symlink { parent, name, target, uid, gid, ino } => {
                e.u8(4); e.u64(*parent); e.str(name); e.str(target); e.u32(*uid); e.u32(*gid); e.u64(*ino);
            }
            Op::Link { ino, newparent, newname } => { e.u8(5); e.u64(*ino); e.u64(*newparent); e.str(newname); }
            Op::Unlink { parent, name } => { e.u8(6); e.u64(*parent); e.str(name); }
            Op::Rmdir { parent, name } => { e.u8(7); e.u64(*parent); e.str(name); }
            Op::Rename { parent, name, newparent, newname, flags } => {
                e.u8(8); e.u64(*parent); e.str(name); e.u64(*newparent); e.str(newname); e.u32(*flags);
            }
            Op::Setattr { ino, mode, uid, gid, size, atime, mtime } => {
                e.u8(9); e.u64(*ino); e.opt_u32(*mode); e.opt_u32(*uid); e.opt_u32(*gid); e.opt_u64(*size); e.opt_time(*atime); e.opt_time(*mtime);
            }
            Op::Setxattr { ino, name, value } => { e.u8(10); e.u64(*ino); e.str(name); e.bytes(value); }
            Op::Removexattr { ino, name } => { e.u8(11); e.u64(*ino); e.str(name); }
            Op::Write { ino, offset, data } => { e.write(*ino, *offset, data); }
            Op::Truncate { ino } => { e.u8(13); e.u64(*ino); }
            Op::Release { ino } => { e.u8(14); e.u64(*ino); }
            Op::Flush { ino } => { e.u8(15); e.u64(*ino); }
        }
        e.0
    }

    pub fn decode(bytes: &[u8]) -> Option<Record> {
        let mut d = Dec(bytes);
        let time = d.time()?;
        let op = match d.u8()? {
            1 => Op::Create { parent: d.u64()?, name: d.str()?, mode: d.u32()?, umask: d.u32()?, uid: d.u32()?, gid: d.u32()?, flags: d.i32()?, ino: d.u64()? },
            2 => Op::Mkdir { parent: d.u64()?, name: d.str()?, mode: d.u32()?, umask: d.u32()?, uid: d.u32()?, gid: d.u32()?, ino: d.u64()? },
            3 => Op::Mknod { parent: d.u64()?, name: d.str()?, mode: d.u32()?, umask: d.u32()?, rdev: d.u32()?, uid: d.u32()?, gid: d.u32()?, ino: d.u64()? },
            4 => Op::Symlink { parent: d.u64()?, name: d.str()?, target: d.str()?, uid: d.u32()?, gid: d.u32()?, ino: d.u64()? },
            5 => Op::Link { ino: d.u64()?, newparent: d.u64()?, newname: d.str()? },
            6 => Op::Unlink { parent: d.u64()?, name: d.str()? },
            7 => Op::Rmdir { parent: d.u64()?, name: d.str()? },
            8 => Op::Rename { parent: d.u64()?, name: d.str()?, newparent: d.u64()?, newname: d.str()?, flags: d.u32()? },
            9 => Op::Setattr {
                ino: d.u64()?,
                mode: d.opt(|d| d.u32())?,
                uid: d.opt(|d| d.u32())?,
                gid: d.opt(|d| d.u32())?,
                size: d.opt(|d| d.u64())?,
                atime: d.opt(|d| d.time())?,
                mtime: d.opt(|d| d.time())?,
            },
            10 => Op::Setxattr { ino: d.u64()?, name: d.str()?, value: d.bytes()? },
            11 => Op::Removexattr { ino: d.u64()?, name: d.str()? },
            12 => Op::Write { ino: d.u64()?, offset: d.u64()?, data: d.bytes()? },
            13 => Op::Truncate { ino: d.u64()? },
            14 => Op::Release { ino: d.u64()? },
            15 => Op::Flush { ino: d.u64()? },
            _ => return None,
        };
        if !d.0.is_empty() {
            return None;
        }
        Some(Record { time, op })
    }
}

// ─── replay ─────────────────────────────────────────────────────────────────

/// Outcome of a replay.
#[derive(Debug, Default)]
pub struct ReplayStats {
    pub applied: usize,
    /// Writes to an inode that was already reclaimed (unlinked while open,
    /// and the handle that kept it is not in the log).
    pub skipped: usize,
    /// The journal position of the last record that the replay read (a
    /// request), for `DictMetadataStore::note_replayed`.
    pub last: Option<metadata::wal::JournalLsn>,
}

/// The error of a replay ([`replay_log_typed`]). It prints the text of the
/// failed step (the record, its kind, the errno and the inode, and the
/// reason of a give-up, D-11). When the replay gave up because the store
/// made no progress for the stall limit, its source is `MetaError::Busy`
/// with that limit, so a caller tells "the store is busy, try again" from a
/// real failure (owner answer Q2 of Phase 71: exit code 75). A stop has no
/// busy source.
#[derive(Debug)]
pub struct ReplayError {
    text: String,
    busy: Option<MetaError>,
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for ReplayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.busy.as_ref().map(|e| e as &(dyn std::error::Error + 'static))
    }
}

impl From<String> for ReplayError {
    /// An error that is not busy.
    fn from(text: String) -> ReplayError {
        ReplayError { text, busy: None }
    }
}

/// Replay the write log (the journal of the branch) on `fs`, which holds the
/// last committed head: what a mount does before it commits.
///
/// It streams the journal: each record is applied before the next is read,
/// so memory does not grow with the log (#106). After it the write log of `fs`
/// covers the records that it read (`DictMetadataStore::note_replayed`).
/// [`replay_log_typed`] gives the error with its type.
pub fn replay_log(fs: &SliceFsFilesystem, log: &storage_engine::BranchLog) -> Result<ReplayStats, String> {
    replay_log_typed(fs, log).map_err(|e| e.to_string())
}

/// [`replay_log`] with a typed error: a give-up on a busy store keeps
/// `MetaError::Busy` as the source of its [`ReplayError`]. The text is the
/// same as the text of [`replay_log`].
pub fn replay_log_typed(fs: &SliceFsFilesystem, log: &storage_engine::BranchLog) -> Result<ReplayStats, ReplayError> {
    use metadata::wal::Record as Journal;
    let mut replayer = Replayer::new(fs);
    let mut failed = None;
    let r = metadata::wal::replay(log, &mut |rec| match rec {
        Journal::Op(bytes) => replayer.feed(bytes).map_err(|e| {
            let text = e.text.clone();
            failed = Some(e);
            metadata::wal::WalError::Io(std::io::Error::other(text))
        }),
    });
    if let Some(e) = failed {
        return Err(e);
    }
    let last = r.map_err(|e| format!("failed to read the write log: {e}"))?;
    let mut stats = replayer.finish()?;
    stats.last = last;
    // Every record up to `last` was applied and every replay handle was
    // released: the next commit covers them, so they are not replayed a
    // second time.
    fs.meta().note_replayed(last);
    Ok(stats)
}

/// Replay `records` (encoded) on `fs`, which holds the last committed root.
/// Logging is off while it runs. Every replay handle is released at the end;
/// a release that fails is an error of the replay. The caller commits
/// afterwards.
///
/// Errors name the position of the record that did not apply: such a
/// mismatch means the log and the root do not belong together.
pub fn replay(fs: &SliceFsFilesystem, records: &[Vec<u8>]) -> Result<ReplayStats, String> {
    replay_stream(fs, records.iter().map(|r| Ok(r.as_slice())))
}

/// [`replay`] of records that come one at a time; the first error of
/// `records` stops the replay.
pub fn replay_stream<B: AsRef<[u8]>>(
    fs: &SliceFsFilesystem,
    records: impl IntoIterator<Item = Result<B, String>>,
) -> Result<ReplayStats, String> {
    let mut replayer = Replayer::new(fs);
    for bytes in records {
        replayer.feed(bytes?.as_ref()).map_err(|e| e.to_string())?;
    }
    replayer.finish().map_err(|e| e.to_string())
}

/// The state of a replay between two records: the replay handles, the counts
/// and the guard that keeps the file system from logging the replay again.
struct Replayer<'a> {
    fs: &'a SliceFsFilesystem,
    stats: ReplayStats,
    /// ino -> fh
    handles: HashMap<u64, u64>,
    /// The number of the next record.
    i: usize,
    _quiet: crate::filesystem::ReplayGuard<'a>,
}

impl<'a> Replayer<'a> {
    fn new(fs: &'a SliceFsFilesystem) -> Self {
        Replayer { fs, stats: ReplayStats::default(), handles: HashMap::new(), i: 0, _quiet: fs.replay_guard() }
    }

    /// Applies the next record.
    fn feed(&mut self, bytes: &[u8]) -> Result<(), ReplayError> {
        let r = self.step(bytes);
        self.i += 1;
        r
    }

    /// Releases every replay handle and gives the counts. A release that
    /// fails (a store error, or a busy store with no progress for the stall
    /// limit, D-10) fails the replay: the bytes of that file are then only in
    /// RAM, and the commit after the replay does not store them, so the log
    /// must stay (#792). After the first failure the other handles are only
    /// detached: the replay fails anyway and commits nothing, and a store
    /// with no progress then costs one stall limit, not one for each handle.
    fn finish(mut self) -> Result<ReplayStats, ReplayError> {
        let mut failed = None;
        for (ino, fh) in std::mem::take(&mut self.handles) {
            if failed.is_some() {
                self.fs.release_detach(fh);
                continue;
            }
            if let Err(f) = release(self.fs, fh) {
                failed = Some(failed_error(self.fs, |e| format!("the release of inode {ino} at the end of the write log did not replay: errno {e}"), f));
            }
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(self.stats),
        }
    }

    fn step(&mut self, bytes: &[u8]) -> Result<(), ReplayError> {
        let (fs, i) = (self.fs, self.i);
        let rec = Record::decode(bytes).ok_or_else(|| format!("write log record {i}: cannot decode"))?;
        let _clock = Clock::freeze_at(rec.time);
        // The error names the record, its kind, the errno and the inode
        // (#846 review WR-02).
        let bad = |what: &str, e: i32| format!("write log record {i} ({what}) did not replay: errno {e}: {}", brief(&rec.op));
        // A step on the blocking retry that failed (D-11).
        let fail = |what: &str, f: Failed| failed_error(fs, |e| bad(what, e), f);
        match &rec.op {
            // A create takes the inode number it logged (D-08): records of
            // creates in different directories can be in any inode order,
            // and a number that a failed request used up has no record. An
            // inode that exists already fails the create (AlreadyExists).
            Op::Create { parent, name, mode, umask, uid, gid, flags, ino } => {
                match handlers::handle_create_at(fs, *parent, name, *mode, *umask, *uid, *gid, *flags, Some(*ino)) {
                    handlers::CreateResult::Ok(_, fh, _) => { self.handles.insert(*ino, fh); }
                    handlers::CreateResult::Error(e) => return Err(bad("create", e).into()),
                }
            }
            Op::Mkdir { parent, name, mode, umask, uid, gid, ino } => {
                if let Some(e) = handlers::handle_mkdir_at(fs, *parent, name, *mode, *umask, *uid, *gid, Some(*ino)).errno() {
                    return Err(bad("mkdir", e).into());
                }
            }
            Op::Mknod { parent, name, mode, umask, rdev, uid, gid, ino } => {
                if let Some(e) = handlers::handle_mknod_at(fs, *parent, name, *mode, *umask, *rdev, *uid, *gid, Some(*ino)).errno() {
                    return Err(bad("mknod", e).into());
                }
            }
            Op::Symlink { parent, name, target, uid, gid, ino } => {
                // The target is stored like file content (a chunk and a
                // manifest page), so the symlink can meet a busy store. The
                // puts come before the entry (#830): a busy try made no
                // entry, so it can run again (D-10).
                match handlers::retry_busy(fs, "replay symlink", || handlers::handle_symlink_at(fs, *parent, name, target, *uid, *gid, Some(*ino)), |r| r.errno().is_some()) {
                    handlers::Retried::Done(r) => {
                        if let Some(e) = r.errno() {
                            return Err(bad("symlink", e).into());
                        }
                    }
                    handlers::Retried::GaveUp { last, why, .. } => return Err(fail("symlink", (last.errno().unwrap_or(libc::EIO), Some(why)))),
                }
            }
            Op::Link { ino, newparent, newname } => {
                if let Some(e) = handlers::handle_link(fs, *ino, *newparent, newname).errno() {
                    return Err(bad("link", e).into());
                }
            }
            Op::Unlink { parent, name } => {
                if let Some(e) = handlers::handle_unlink(fs, *parent, name).errno() {
                    return Err(bad("unlink", e).into());
                }
            }
            Op::Rmdir { parent, name } => {
                if let Some(e) = handlers::handle_rmdir(fs, *parent, name).errno() {
                    return Err(bad("rmdir", e).into());
                }
            }
            Op::Rename { parent, name, newparent, newname, flags } => {
                if let Some(e) = handlers::handle_rename(fs, *parent, name, *newparent, newname, *flags).errno() {
                    return Err(bad("rename", e).into());
                }
            }
            Op::Setattr { ino, mode, uid, gid, size, atime, mtime } => {
                // A size change puts the new tail chunk (D-10 check 2).
                let fh = self.handles.get(ino).copied();
                if !change(fs, "setattr", *ino, &bad, || handlers::handle_setattr(fs, *ino, *mode, *uid, *gid, *size, fh, *atime, *mtime))? {
                    self.stats.skipped += 1;
                    return Ok(());
                }
            }
            Op::Setxattr { ino, name, value } => {
                // A large value is stored like file content (`xattr::spill`).
                if !change(fs, "setxattr", *ino, &bad, || handlers::handle_setxattr(fs, *ino, name, value))? {
                    self.stats.skipped += 1;
                    return Ok(());
                }
            }
            Op::Removexattr { ino, name } => {
                if !change(fs, "removexattr", *ino, &bad, || handlers::handle_removexattr(fs, *ino, name))? {
                    self.stats.skipped += 1;
                    return Ok(());
                }
            }
            Op::Write { ino, offset, data } => {
                // The open makes no put (no `O_TRUNC`), but its read of the
                // inode can be busy (`open_logged` sets the busy mark), so it
                // runs on the retry too (owner decision 3).
                let open = || handlers::handle_open(fs, *ino, libc::O_RDWR);
                let fh = match self.handles.get(ino) {
                    Some(&fh) => fh,
                    None => match handlers::retry_busy(fs, "replay open", open, |r| r.errno().is_some()) {
                        handlers::Retried::Done(r) => match r {
                            handlers::OpenResult::Ok(fh, _) => { self.handles.insert(*ino, fh); fh }
                            // A gone inode (replay reclaimed it) is skipped.
                            // Any other error (a store read error is EIO)
                            // stops the replay: the bytes must not be
                            // dropped (WR-03).
                            handlers::OpenResult::Error(libc::ENOENT) => { self.stats.skipped += 1; return Ok(()); }
                            handlers::OpenResult::Error(e) => return Err(bad("write", e).into()),
                        },
                        handlers::Retried::GaveUp { last, why, .. } => return Err(fail("write", (last.errno().unwrap_or(libc::EIO), Some(why)))),
                    },
                };
                // The write runs on the retry: a busy write applied nothing,
                // so it can run again (`handlers::handle_write_retrying`, in
                // its typed form for the give-up text).
                match handlers::write_retried(fs, "replay write", || handlers::handle_write(fs, fh, *offset, data)) {
                    handlers::Retried::Done(r) => {
                        if let Some(e) = r.errno() {
                            return Err(bad("write", e).into());
                        }
                    }
                    handlers::Retried::GaveUp { last, why, .. } => return Err(fail("write", (last.errno().unwrap_or(libc::EIO), Some(why)))),
                }
            }
            Op::Flush { ino } => {
                // The retry of `handle_flush` (`busy_retrying`), typed, so a
                // give-up names the reason (owner decision 2, D-11). A flush
                // can run again: a failed try leaves the stream and the
                // manifest as they were.
                if let Some(&fh) = self.handles.get(ino) {
                    match handlers::retry_busy(fs, "replay flush", || handlers::flush_once(fs, *ino, fh), |r| matches!(r, handlers::EmptyResult::Error(libc::EIO))) {
                        handlers::Retried::Done(r) => {
                            if let Some(e) = r.errno() {
                                return Err(bad("flush", e).into());
                            }
                        }
                        handlers::Retried::GaveUp { last, why, .. } => return Err(fail("flush", (last.errno().unwrap_or(libc::EIO), Some(why)))),
                    }
                }
            }
            Op::Release { ino } => {
                if let Some(fh) = self.handles.remove(ino)
                    && let Err(f) = release(fs, fh)
                {
                    return Err(fail("release", f));
                }
            }
            Op::Truncate { ino } => {
                if let Some(fh) = self.handles.remove(ino)
                    && let Err(f) = release(fs, fh)
                {
                    return Err(fail("truncate", f));
                }
                // The open with `O_TRUNC` puts the empty manifest page, so
                // it can meet a busy store: it runs on the retry while the
                // store makes progress (D-10 check 1).
                let open = || match handlers::handle_open(fs, *ino, libc::O_RDWR | libc::O_TRUNC) {
                    handlers::OpenResult::Ok(fh, _) => Truncated::Open(fh),
                    handlers::OpenResult::Error(e) => match fs.test_getattr(*ino) {
                        // An inode that replay has already reclaimed is
                        // skipped. Only `NotFound` says that.
                        Err(MetaError::NotFound(_)) => Truncated::Gone,
                        // A busy read of the inode is a busy store: the
                        // retry keys on the busy mark (Plan 71-04).
                        Err(MetaError::Busy { .. }) => {
                            chunk_store::mark_store_busy();
                            Truncated::Failed(e)
                        }
                        _ => Truncated::Failed(e),
                    },
                };
                match handlers::retry_busy(fs, "replay truncate", open, |t| matches!(t, Truncated::Failed(_))) {
                    handlers::Retried::Done(Truncated::Open(fh)) => { self.handles.insert(*ino, fh); }
                    handlers::Retried::Done(Truncated::Gone) => {
                        self.stats.skipped += 1;
                        return Ok(());
                    }
                    // The truncate did not replay (a store error, or a busy
                    // store with no progress for the stall limit). Later
                    // writes would go on the old bytes, and the commit after
                    // the replay covers the log: stop the replay, so the log
                    // stays (#847).
                    handlers::Retried::Done(Truncated::Failed(e)) => return Err(bad("truncate", e).into()),
                    handlers::Retried::GaveUp { last, why, .. } => {
                        let e = match last {
                            Truncated::Failed(e) => e,
                            Truncated::Open(_) | Truncated::Gone => libc::EIO,
                        };
                        return Err(fail("truncate", (e, Some(why))));
                    }
                }
            }
        }
        self.stats.applied += 1;
        Ok(())
    }
}

/// One try of the open with `O_TRUNC` of a `Truncate` record.
enum Truncated {
    /// The open worked: the replay handle.
    Open(u64),
    /// The inode is gone (replay reclaimed it).
    Gone,
    /// The open failed with this errno, and the inode is there or its read
    /// failed.
    Failed(i32),
}

/// One try of a change of an inode (`Setattr`, `Setxattr`, `Removexattr`).
enum Change<R> {
    /// The inode is gone: the change is skipped.
    Gone,
    /// The read of the inode failed (not `NotFound`).
    Read(MetaError),
    /// The handler ran with this result.
    Ran(R),
}

/// A change of the inode `ino` in replay: the read of the inode
/// (`222152d3`) and `handler` run as one attempt of the blocking retry
/// (D-10), so a busy read and a busy handler (a size change, a large xattr
/// value) are tried again while the store makes progress. A change of an
/// inode that replay has already reclaimed (an orphan whose open is not in
/// the log) is skipped, as a write of a gone inode is: the setattr and xattr
/// calls refuse a missing inode. Only `NotFound` says that the inode is gone
/// (false); another read error (the store) stops the replay at once, so the
/// log stays (#846 review WR-03). True when the change applied.
fn change<R: Errno>(fs: &SliceFsFilesystem, what: &str, ino: u64, bad: &dyn Fn(&str, i32) -> String, mut handler: impl FnMut() -> R) -> Result<bool, ReplayError> {
    let attempt = || match fs.test_getattr(ino) {
        Ok(_) => Change::Ran(handler()),
        Err(MetaError::NotFound(_)) => Change::Gone,
        Err(e) => {
            // A busy store (owner answer Q1 of Phase 71) is not a gone
            // inode. The retry keys on the busy mark of the thread, so the
            // read sets it (Plan 71-04).
            if matches!(e, MetaError::Busy { .. }) {
                chunk_store::mark_store_busy();
            }
            Change::Read(e)
        }
    };
    let failed = |c: &Change<R>| match c {
        Change::Gone => false,
        Change::Read(_) => true,
        Change::Ran(r) => r.errno().is_some(),
    };
    let errno = crate::filesystem::meta_error_to_errno;
    let text = |c: &Change<R>| match c {
        Change::Read(e @ MetaError::Busy { .. }) => format!("{}; the store is busy at the read of inode {ino}: {e}", bad(what, errno(e))),
        Change::Read(e) => format!("{}; the read of inode {ino} failed: {e}", bad(what, errno(e))),
        Change::Ran(r) => bad(what, r.errno().unwrap_or(libc::EIO)),
        Change::Gone => bad(what, libc::ENOENT),
    };
    match handlers::retry_busy(fs, &format!("replay {what}"), attempt, failed) {
        handlers::Retried::Done(Change::Gone) => Ok(false),
        handlers::Retried::Done(c) if !failed(&c) => Ok(true),
        handlers::Retried::Done(c) => Err(text(&c).into()),
        handlers::Retried::GaveUp { last, why, .. } => Err(failed_error(fs, |_| text(&last), (libc::EIO, Some(why)))),
    }
}

/// A replay step that did not work: its errno, and why the blocking retry
/// gave up on a busy store (`None`: an error that is not busy, which the
/// retry gives back at once).
type Failed = (i32, Option<handlers::GiveUp>);

/// The release of a replay handle (D-10): step 1 (`release_detach`) runs
/// once, step 2 (`finalize_released`) runs on the blocking retry while the
/// store makes progress (a failed step 2 keeps the dirty cell, so it can run
/// again). A handle that is not in the table, or that is not a write handle,
/// has nothing to store. A store error is EIO, as in `handle_release`.
fn release(fs: &SliceFsFilesystem, fh: u64) -> Result<(), Failed> {
    let Some(crate::filesystem::Detached { ino, write: true }) = fs.release_detach(fh) else { return Ok(()) };
    match handlers::retry_busy(fs, "replay release", || fs.finalize_released(ino, None), |r| r.0.is_err()) {
        handlers::Retried::Done((Ok(()), _)) => Ok(()),
        handlers::Retried::Done((Err(_), _)) => Err((libc::EIO, None)),
        handlers::Retried::GaveUp { why, .. } => Err((libc::EIO, Some(why))),
    }
}

/// The error of a replay step that failed (D-11). `text` gives the text of
/// the step from its errno: the record, its kind and its inode (`brief`),
/// or the release of an inode at the end of the log. An error that is not
/// busy has only that text. A give-up of the retry adds the reason, so the
/// text names the inode and why the replay did not wait longer. A give-up
/// at the stall (no store progress for the stall limit) has
/// `MetaError::Busy` with that limit as its source (owner answer Q2); the
/// other reasons (a stop, a shutdown) are not busy.
fn failed_error(fs: &SliceFsFilesystem, text: impl FnOnce(i32) -> String, (e, why): Failed) -> ReplayError {
    let Some(why) = why else { return text(e).into() };
    let busy = matches!(why, handlers::GiveUp::Stalled).then(|| MetaError::busy(Some(fs.stall_limit()), None));
    let reason = match why {
        handlers::GiveUp::Stalled => format!("the store made no progress for {}", crate::filesystem::limit_words(fs.stall_limit())),
        handlers::GiveUp::Stopped => "the replay was stopped; the write log replays at the next mount".to_owned(),
        // The replay runs in no request, so it has no deadline.
        handlers::GiveUp::Deadline => "the deadline of the request passed".to_owned(),
        handlers::GiveUp::ShutDown => "the file system shut down".to_owned(),
    };
    ReplayError { text: format!("{}; {reason}", text(e)), busy }
}

/// A short text of a record for an error: a write shows the length of its
/// bytes, not the bytes.
fn brief(op: &Op) -> String {
    match op {
        Op::Write { ino, offset, data } => format!("Write {{ ino: {ino}, offset: {offset}, len: {} }}", data.len()),
        op => format!("{op:?}"),
    }
}

/// The errno of a handler result that failed; `None` when it worked.
trait Errno {
    fn errno(&self) -> Option<i32>;
}

macro_rules! errno_of {
    ($($t:ident),*) => {$(
        impl Errno for handlers::$t {
            fn errno(&self) -> Option<i32> {
                match self {
                    handlers::$t::Error(e) => Some(*e),
                    _ => None,
                }
            }
        }
    )*};
}

errno_of!(EntryResult, EmptyResult, AttrResult, WriteResult, OpenResult);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_write_matches_replay_format() {
        for data in [vec![], vec![0, 255, 1], vec![42; 131072]] {
            let time = (-2, 123);
            let offset = 1u64 << 40;
            let bytes = encode_write(time, 17, offset, &data);
            let record = Record { time, op: Op::Write { ino: 17, offset, data } };
            assert_eq!(bytes, record.encode());
            assert_eq!(Record::decode(&bytes), Some(record));
        }
    }

    #[test]
    fn every_op_round_trips_through_the_encoding() {
        let ops = vec![
            Op::Create { parent: 1, name: "a".into(), mode: 0o100644, umask: 0o22, uid: 501, gid: 20, flags: 0x201, ino: 7 },
            Op::Mkdir { parent: 1, name: "d".into(), mode: 0o40755, umask: 0, uid: 1, gid: 2, ino: 8 },
            Op::Mknod { parent: 8, name: "f".into(), mode: 0o10644, umask: 0, rdev: 0, uid: 1, gid: 2, ino: 9 },
            Op::Symlink { parent: 1, name: "l".into(), target: "a".into(), uid: 1, gid: 2, ino: 10 },
            Op::Link { ino: 7, newparent: 8, newname: "b".into() },
            Op::Unlink { parent: 8, name: "b".into() },
            Op::Rmdir { parent: 1, name: "d".into() },
            Op::Rename { parent: 1, name: "a".into(), newparent: 1, newname: "c".into(), flags: 0 },
            Op::Setattr { ino: 7, mode: Some(0o600), uid: None, gid: Some(3), size: Some(0), atime: None, mtime: Some((5, 6)) },
            Op::Setxattr { ino: 7, name: "user.k".into(), value: vec![1, 2] },
            Op::Removexattr { ino: 7, name: "user.k".into() },
            Op::Write { ino: 7, offset: 4096, data: vec![9; 100] },
            Op::Truncate { ino: 7 },
            Op::Release { ino: 7 },
            Op::Flush { ino: 7 },
        ];
        for op in ops {
            let rec = Record { time: (1_700_000_000, 123), op };
            assert_eq!(Record::decode(&rec.encode()), Some(rec.clone()));
            let mut cut = rec.encode();
            cut.pop();
            assert_eq!(Record::decode(&cut), None, "a short record must not decode");
        }
    }

    /// A file system on an empty store (only the root, inode 1).
    fn empty_fs() -> (SliceFsFilesystem, tempfile::TempDir) {
        use std::sync::{Arc, Mutex};
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(metadata::store_io::StoreIo::open(dir.path()).unwrap()));
        let meta = metadata::store::DictMetadataStore::new(io.clone());
        (SliceFsFilesystem::new(meta, io, None), dir)
    }

    fn replay_one(op: Op) -> Result<ReplayStats, String> {
        let (fs, _dir) = empty_fs();
        replay(&fs, &[Record { time: (1_700_000_000, 0), op }.encode()])
    }

    /// A record that does not apply to the root (the log and the root do not
    /// belong together) stops the replay with an error that names the record
    /// and its kind. Inode 1 is the root directory; 99 does not exist.
    #[test]
    fn a_record_that_does_not_apply_is_an_error() {
        let long = "n".repeat(300);
        let cases = [
            ("create", Op::Create { parent: 99, name: "a".into(), mode: 0o100644, umask: 0, uid: 0, gid: 0, flags: 0, ino: 7 }),
            ("mkdir", Op::Mkdir { parent: 99, name: "d".into(), mode: 0o40755, umask: 0, uid: 0, gid: 0, ino: 8 }),
            ("mknod", Op::Mknod { parent: 99, name: "f".into(), mode: 0o10644, umask: 0, rdev: 0, uid: 0, gid: 0, ino: 9 }),
            ("symlink", Op::Symlink { parent: 99, name: "l".into(), target: "a".into(), uid: 0, gid: 0, ino: 10 }),
            ("link", Op::Link { ino: 99, newparent: 1, newname: "b".into() }),
            ("unlink", Op::Unlink { parent: 1, name: "missing".into() }),
            ("rmdir", Op::Rmdir { parent: 1, name: "missing".into() }),
            ("rename", Op::Rename { parent: 1, name: "missing".into(), newparent: 1, newname: "c".into(), flags: 0 }),
            ("setxattr", Op::Setxattr { ino: 1, name: long.clone(), value: vec![1] }),
            ("removexattr", Op::Removexattr { ino: 1, name: "user.missing".into() }),
        ];
        for (what, op) in cases {
            let err = replay_one(op).expect_err(what);
            assert!(err.starts_with(&format!("write log record 0 ({what}) did not replay")), "{what}: {err}");
        }
    }

    /// A setattr that the file system refuses: a size past the largest file.
    #[test]
    fn a_setattr_that_does_not_apply_is_an_error() {
        let (fs, _dir) = empty_fs();
        let recs = [
            Op::Create { parent: 1, name: "a".into(), mode: 0o100644, umask: 0, uid: 0, gid: 0, flags: libc::O_RDWR, ino: 7 },
            Op::Setattr { ino: 7, mode: None, uid: None, gid: None, size: Some(u64::MAX), atime: None, mtime: None },
        ]
        .map(|op| Record { time: (1_700_000_000, 0), op }.encode());
        let err = replay(&fs, &recs).unwrap_err();
        assert!(err.starts_with("write log record 1 (setattr) did not replay"), "{err}");
    }

    /// #847: a truncate of an inode that is there, whose open with
    /// `O_TRUNC` fails, stops the replay: the later writes would go on the
    /// old bytes, and the commit after the replay covers the log. Here the
    /// open fails because the file system refuses changes (the busy store of
    /// the integration test `a_busy_truncate_in_a_replay_fails_the_replay`
    /// gives the same failed open).
    #[test]
    fn a_truncate_that_does_not_apply_is_an_error() {
        let (mut fs, _dir) = empty_fs();
        let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(&fs, 1, "t", 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
            panic!("create t")
        };
        assert!(matches!(handlers::handle_write(&fs, fh, 0, &[5; 100]), handlers::WriteResult::Ok(100)));
        assert!(matches!(handlers::handle_release(&fs, ino, fh), handlers::EmptyResult::Ok));
        fs.set_read_only(true);
        let err = replay(&fs, &[Record { time: (1_700_000_000, 0), op: Op::Truncate { ino } }.encode()]).unwrap_err();
        // WR-02: the error names the errno of the open and the inode.
        assert_eq!(err, format!("write log record 0 (truncate) did not replay: errno {}: Truncate {{ ino: {ino} }}", libc::EROFS));
    }

    /// A file `t` with content, released, and its inode.
    fn file_with_content(fs: &SliceFsFilesystem) -> u64 {
        let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(fs, 1, "t", 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
            panic!("create t")
        };
        assert!(matches!(handlers::handle_write(fs, fh, 0, &[5; 100]), handlers::WriteResult::Ok(100)));
        assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok));
        ino
    }

    /// CR-02 of the #846 review: a truncate of an inode that is there, whose
    /// inode reads fail for a short time (a store read error: the open and
    /// the check of a gone inode both fail, then the reads work again), is
    /// not a gone inode. It stops the replay, so the log stays. Before the
    /// fix any read error counted as a gone inode: the truncate was skipped,
    /// and the later writes went on the old bytes (#847).
    #[test]
    fn a_truncate_whose_inode_read_fails_is_an_error() {
        let (fs, _dir) = empty_fs();
        let ino = file_with_content(&fs);
        fs.meta().test_fail_inode_reads(ino, 2);
        let got = replay(&fs, &[Record { time: (1_700_000_000, 0), op: Op::Truncate { ino } }.encode()]);
        assert!(fs.test_getattr(ino).is_ok(), "the reads work again: the inode is there");
        let err = got.expect_err("a truncate whose inode read failed must fail the replay");
        assert!(err.starts_with(&format!("write log record 0 (truncate) did not replay: errno {}", libc::EIO)), "{err}");
        // The log stays: the next replay, with reads that work, truncates the
        // file, and the write after it gives the new size and bytes.
        let log = [Op::Truncate { ino }, Op::Write { ino, offset: 0, data: vec![9; 10] }, Op::Release { ino }]
            .map(|op| Record { time: (1_700_000_000, 0), op }.encode());
        replay(&fs, &log).expect("the replay of the kept log");
        assert_eq!(fs.test_read(ino, 0, 4096), Ok(vec![9; 10]), "the truncate and the write applied");
    }

    /// WR-03 of the #846 review: a write to an inode that is there, whose
    /// inode read fails one time (a store read error), is not a gone
    /// inode. The open of the arm fails with EIO, not ENOENT, and the replay
    /// stops, so the log stays. Before the fix the open gave ENOENT for any
    /// read error, and the arm dropped the written bytes as "skipped".
    #[test]
    fn a_write_whose_inode_read_fails_is_an_error() {
        let (fs, _dir) = empty_fs();
        let ino = file_with_content(&fs);
        fs.meta().test_fail_inode_reads(ino, 1);
        let got = replay(&fs, &[Record { time: (1_700_000_000, 0), op: Op::Write { ino, offset: 0, data: vec![1, 2, 3] } }.encode()]);
        assert!(fs.test_getattr(ino).is_ok(), "the reads work again: the inode is there");
        let err = got.expect_err("a write whose inode read failed must fail the replay");
        // The error shows the length of the bytes, not the bytes (WR-02).
        assert_eq!(err, format!("write log record 0 (write) did not replay: errno {}: Write {{ ino: {ino}, offset: 0, len: 3 }}", libc::EIO));
        // The log stays: the next replay, with reads that work, writes the bytes.
        let log = [Op::Write { ino, offset: 0, data: vec![1, 2, 3] }, Op::Release { ino }].map(|op| Record { time: (1_700_000_000, 0), op }.encode());
        replay(&fs, &log).expect("the replay of the kept log");
        let mut want = vec![5u8; 100];
        want[..3].copy_from_slice(&[1, 2, 3]);
        assert_eq!(fs.test_read(ino, 0, 4096), Ok(want), "the write applied");
    }

    /// WR-03 of the #846 review: a setattr or xattr change of an inode that
    /// is there, whose inode read fails one time, stops the replay. Before
    /// the fix the check of a gone inode counted any read error as gone,
    /// and the change was dropped as "skipped".
    #[test]
    fn a_setattr_whose_inode_read_fails_is_an_error() {
        for (what, op) in [
            ("setattr", Op::Setattr { ino: 0, mode: Some(0o600), uid: None, gid: None, size: None, atime: None, mtime: None }),
            ("setxattr", Op::Setxattr { ino: 0, name: "user.k".into(), value: vec![1] }),
            ("removexattr", Op::Removexattr { ino: 0, name: "user.k".into() }),
        ] {
            let (fs, _dir) = empty_fs();
            let ino = file_with_content(&fs);
            // The removexattr of the kept log needs the name.
            assert!(matches!(handlers::handle_setxattr(&fs, ino, "user.k", &[0]), handlers::EmptyResult::Ok));
            let op = match op {
                Op::Setattr { mode, uid, gid, size, atime, mtime, .. } => Op::Setattr { ino, mode, uid, gid, size, atime, mtime },
                Op::Setxattr { name, value, .. } => Op::Setxattr { ino, name, value },
                Op::Removexattr { name, .. } => Op::Removexattr { ino, name },
                _ => unreachable!(),
            };
            fs.meta().test_fail_inode_reads(ino, 1);
            let rec = Record { time: (1_700_000_000, 0), op }.encode();
            let err = replay(&fs, std::slice::from_ref(&rec)).expect_err(what);
            assert!(err.starts_with(&format!("write log record 0 ({what}) did not replay")), "{what}: {err}");
            // The log stays: the next replay, with reads that work, applies it.
            let stats = replay(&fs, &[rec]).unwrap_or_else(|e| panic!("{what}: the replay of the kept log: {e}"));
            assert_eq!((stats.applied, stats.skipped), (1, 0), "{what}");
        }
    }

    /// A file system on an empty store on `clock` (only the root, inode 1),
    /// with the stall limit `limit`: the pauses of the replay retry are on
    /// the clock of the test.
    fn manual_fs(limit: std::time::Duration) -> (SliceFsFilesystem, std::sync::Arc<storage_engine::ManualClock>, tempfile::TempDir) {
        use std::sync::{Arc, Mutex};
        let dir = tempfile::tempdir().unwrap();
        let clock = storage_engine::ManualClock::new();
        let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
        store.clock = clock.clone();
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(dir.path(), Arc::new(cs))));
        let fs = SliceFsFilesystem::new(metadata::store::DictMetadataStore::new(io.clone()), io, None);
        fs.test_set_stall_limit(limit);
        (fs, clock, dir)
    }

    /// The step of the drive pump of the retry tests.
    const STEP: std::time::Duration = std::time::Duration::from_millis(50);

    /// The records of a change of `ino` for each kind of change (the
    /// removexattr needs the xattr `user.k`).
    fn changes(ino: u64) -> [(&'static str, Op); 3] {
        [
            ("setattr", Op::Setattr { ino, mode: Some(0o600), uid: None, gid: None, size: None, atime: None, mtime: None }),
            ("setxattr", Op::Setxattr { ino, name: "user.n".into(), value: vec![1] }),
            ("removexattr", Op::Removexattr { ino, name: "user.k".into() }),
        ]
    }

    /// Owner answer Q1 of Phase 71 and D-10: a busy read of the inode before
    /// a change is a busy store, not a gone inode. The read and the change
    /// run as one attempt of the retry: after three busy reads the record
    /// applies (it is not skipped), with no error.
    #[test]
    fn a_change_whose_inode_read_is_busy_is_tried_again_and_applies() {
        for what in ["setattr", "setxattr", "removexattr"] {
            let (fs, clock, _dir) = manual_fs(std::time::Duration::from_secs(60));
            let ino = clock.drive(STEP, std::time::Duration::from_secs(60), || file_with_content(&fs));
            // The removexattr needs the name.
            assert!(matches!(handlers::handle_setxattr(&fs, ino, "user.k", &[0]), handlers::EmptyResult::Ok));
            let op = changes(ino).into_iter().find(|(w, _)| *w == what).unwrap().1;
            fs.meta().test_busy_inode_reads(ino, 3);
            let rec = Record { time: (1_700_000_000, 0), op }.encode();
            let stats = clock.drive(STEP, std::time::Duration::from_secs(60), || replay(&fs, std::slice::from_ref(&rec)));
            let stats = stats.unwrap_or_else(|e| panic!("{what}: the busy read must be tried again: {e}"));
            assert_eq!((stats.applied, stats.skipped), (1, 0), "{what}");
        }
    }

    /// D-11: a read of the inode before a change that stays busy with no
    /// store progress gives up at the stall limit (2 s here). The text keeps
    /// the record, its kind and the busy read, and adds the reason.
    #[test]
    fn a_change_whose_inode_read_stays_busy_gives_up_at_the_stall_limit() {
        for what in ["setattr", "setxattr", "removexattr"] {
            let limit = std::time::Duration::from_secs(2);
            let (fs, clock, _dir) = manual_fs(limit);
            let ino = clock.drive(STEP, std::time::Duration::from_secs(60), || file_with_content(&fs));
            assert!(matches!(handlers::handle_setxattr(&fs, ino, "user.k", &[0]), handlers::EmptyResult::Ok));
            let op = changes(ino).into_iter().find(|(w, _)| *w == what).unwrap().1;
            fs.meta().test_busy_inode_reads(ino, u64::MAX);
            let rec = Record { time: (1_700_000_000, 0), op }.encode();
            let start = storage_engine::Clock::now(&*clock);
            let err = clock.drive(STEP, std::time::Duration::from_secs(60), || replay(&fs, std::slice::from_ref(&rec))).expect_err(what);
            let waited = storage_engine::Clock::now(&*clock) - start;
            assert!(err.starts_with(&format!("write log record 0 ({what}) did not replay: errno {}", libc::EIO)), "{what}: {err}");
            assert!(err.contains(&format!("the store is busy at the read of inode {ino}")), "{what}: {err}");
            assert!(err.ends_with("; the store made no progress for 2 s"), "{what}: {err}");
            assert!(waited >= limit && waited < limit + crate::retry::PAUSE_MAX, "{what}: gave up after {waited:?}");
        }
    }

    /// D-11, D-12 (pitfall 5): a stop of the store ends the retry of a busy
    /// change at once, and the text says that the log replays at the next
    /// mount. The stop is set before the replay: the first attempt runs,
    /// then the retry gives up with no pause.
    #[test]
    fn a_stop_ends_the_retry_of_a_busy_change_at_once() {
        let (fs, clock, _dir) = manual_fs(std::time::Duration::from_secs(60));
        let ino = clock.drive(STEP, std::time::Duration::from_secs(60), || file_with_content(&fs));
        fs.meta().test_busy_inode_reads(ino, u64::MAX);
        fs.stop_flag().stop_own();
        let rec = Record { time: (1_700_000_000, 0), op: changes(ino)[0].1.clone() }.encode();
        let start = storage_engine::Clock::now(&*clock);
        let err = clock.drive(STEP, std::time::Duration::from_secs(60), || replay(&fs, std::slice::from_ref(&rec))).expect_err("a stopped retry");
        assert_eq!(storage_engine::Clock::now(&*clock), start, "the stop must end the retry with no pause");
        assert!(err.starts_with("write log record 0 (setattr) did not replay"), "{err}");
        assert!(err.contains("; the replay was stopped; the write log replays"), "{err}");
    }

    /// D-10: a store read error of the inode before a change is not busy:
    /// the retry gives it back at once (no pause), with the text of the base
    /// (`222152d3`).
    #[test]
    fn a_change_whose_inode_read_fails_is_not_tried_again() {
        let (fs, clock, _dir) = manual_fs(std::time::Duration::from_secs(60));
        let ino = clock.drive(STEP, std::time::Duration::from_secs(60), || file_with_content(&fs));
        fs.meta().test_fail_inode_reads(ino, 1);
        let rec = Record { time: (1_700_000_000, 0), op: changes(ino)[0].1.clone() }.encode();
        let start = storage_engine::Clock::now(&*clock);
        let err = clock.drive(STEP, std::time::Duration::from_secs(60), || replay(&fs, std::slice::from_ref(&rec))).expect_err("a read error");
        assert_eq!(storage_engine::Clock::now(&*clock), start, "a read error is not busy: no pause");
        assert!(err.contains(&format!("; the read of inode {ino} failed: ")), "{err}");
        assert!(!err.contains("made no progress"), "{err}");
    }

    /// Owner answer Q1 of Phase 71: a size change of a closed file whose
    /// read of the inode is busy gives EIO, not ENOENT (a gone inode). The
    /// next size change, with reads that work, applies.
    #[test]
    fn a_size_change_of_a_closed_file_whose_inode_read_is_busy_is_eio_not_enoent() {
        let (fs, _dir) = empty_fs();
        let ino = file_with_content(&fs);
        fs.meta().test_busy_inode_reads(ino, 1);
        assert_eq!(fs.test_setattr_size(ino, None, 3), Err(libc::EIO));
        assert_eq!(fs.test_setattr_size(ino, None, 3), Ok(()));
    }

    /// D-11: the text of a failed step. With no give-up it is the text of
    /// the step alone (the #850 tests assert it exactly). Each reason of a
    /// give-up adds its own words.
    #[test]
    fn the_text_of_a_failed_step_names_the_reason_of_a_give_up() {
        let (fs, _clock, _dir) = manual_fs(std::time::Duration::from_secs(7));
        let text = |e: i32| format!("step: errno {e}");
        assert_eq!(failed_error(&fs, text, (5, None)).to_string(), "step: errno 5");
        for (why, reason) in [
            (handlers::GiveUp::Stalled, "the store made no progress for 7 s"),
            (handlers::GiveUp::Stopped, "the replay was stopped; the write log"),
            (handlers::GiveUp::Deadline, "the deadline of the request passed"),
            (handlers::GiveUp::ShutDown, "the file system shut down"),
        ] {
            let got = failed_error(&fs, text, (5, Some(why))).to_string();
            assert!(got.starts_with("step: errno 5; ") && got.contains(reason), "{why:?}: {got}");
        }
    }

    /// Owner answer Q2, T-71-21: only a give-up at the stall is busy. Its
    /// error has `MetaError::Busy` with the stall limit as its source (so
    /// the CLI exits 75); a stop, a shutdown, a deadline and an error with no
    /// give-up have no source.
    #[test]
    fn only_a_give_up_at_the_stall_is_a_busy_replay_error() {
        use std::error::Error as _;
        let (fs, _clock, _dir) = manual_fs(std::time::Duration::from_secs(7));
        let text = |e: i32| format!("step: errno {e}");
        let stalled = failed_error(&fs, text, (5, Some(handlers::GiveUp::Stalled)));
        match stalled.source().and_then(|s| s.downcast_ref::<MetaError>()) {
            Some(MetaError::Busy { stall, .. }) => assert_eq!(*stall, Some(std::time::Duration::from_secs(7))),
            other => panic!("the source of a stall give-up is not MetaError::Busy: {other:?}"),
        }
        assert!(crate::is_busy_error(&stalled));
        for why in [None, Some(handlers::GiveUp::Stopped), Some(handlers::GiveUp::ShutDown), Some(handlers::GiveUp::Deadline)] {
            let e = failed_error(&fs, text, (5, why));
            assert!(e.source().is_none() && !crate::is_busy_error(&e), "{why:?} is not busy: {e:?}");
        }
    }

    /// D-10 check 1: a busy read of the inode in a try of a truncate (the
    /// read of the open, then the check of a gone inode) is a busy store.
    /// The try sets the busy mark, the retry tries again, and the truncate
    /// and the write after it apply.
    #[test]
    fn a_truncate_whose_inode_read_is_busy_is_tried_again() {
        let (fs, clock, _dir) = manual_fs(std::time::Duration::from_secs(60));
        let ino = clock.drive(STEP, std::time::Duration::from_secs(60), || file_with_content(&fs));
        fs.meta().test_busy_inode_reads(ino, 2);
        let log = [Op::Truncate { ino }, Op::Write { ino, offset: 0, data: vec![9; 10] }, Op::Release { ino }]
            .map(|op| Record { time: (1_700_000_000, 0), op }.encode());
        let stats = clock.drive(STEP, std::time::Duration::from_secs(60), || replay(&fs, &log));
        let stats = stats.unwrap_or_else(|e| panic!("the busy read of the truncate must be tried again: {e}"));
        assert_eq!((stats.applied, stats.skipped), (3, 0));
        assert_eq!(fs.test_read(ino, 0, 4096), Ok(vec![9; 10]), "the truncate and the write applied");
    }

    /// D-10 (owner decision 3): a busy read of the inode in the open of a
    /// `Write` record is a busy store, not a failed open. The open sets the
    /// busy mark, the retry tries again, and the write applies.
    #[test]
    fn a_write_whose_inode_read_is_busy_is_tried_again() {
        let (fs, clock, _dir) = manual_fs(std::time::Duration::from_secs(60));
        let ino = clock.drive(STEP, std::time::Duration::from_secs(60), || file_with_content(&fs));
        fs.meta().test_busy_inode_reads(ino, 1);
        let log = [Op::Write { ino, offset: 0, data: vec![1, 2, 3] }, Op::Release { ino }].map(|op| Record { time: (1_700_000_000, 0), op }.encode());
        let stats = clock.drive(STEP, std::time::Duration::from_secs(60), || replay(&fs, &log));
        let stats = stats.unwrap_or_else(|e| panic!("the busy read of the open must be tried again: {e}"));
        assert_eq!((stats.applied, stats.skipped), (2, 0));
        let mut want = vec![5u8; 100];
        want[..3].copy_from_slice(&[1, 2, 3]);
        assert_eq!(fs.test_read(ino, 0, 4096), Ok(want), "the write applied");
    }

    /// Records of an inode that replay cannot open or that is gone are
    /// skipped, not errors: a write and a truncate of a missing inode, and a
    /// setattr or xattr change of one.
    #[test]
    fn records_of_a_gone_inode_are_skipped() {
        for op in [
            Op::Write { ino: 99, offset: 0, data: vec![1, 2, 3] },
            Op::Truncate { ino: 99 },
            Op::Setattr { ino: 99, mode: Some(0o600), uid: None, gid: None, size: None, atime: None, mtime: None },
            Op::Setxattr { ino: 99, name: "user.k".into(), value: vec![1] },
            Op::Removexattr { ino: 99, name: "user.k".into() },
        ] {
            let stats = replay_one(op.clone()).unwrap_or_else(|e| panic!("{op:?}: {e}"));
            assert_eq!((stats.applied, stats.skipped), (0, 1), "{op:?}");
        }
        // A flush or release with no replay handle of the inode does nothing.
        for op in [Op::Flush { ino: 99 }, Op::Release { ino: 99 }] {
            let stats = replay_one(op).unwrap();
            assert_eq!((stats.applied, stats.skipped), (1, 0));
        }
    }

    /// Bytes that are not a record: an unknown op tag, and a record with
    /// bytes after its end. The replay names the record.
    #[test]
    fn bytes_that_are_not_a_record_do_not_decode() {
        let mut unknown = Record { time: (1, 2), op: Op::Flush { ino: 7 } }.encode();
        let tag = unknown.len() - 9; // the tag byte comes before the u64 ino
        unknown[tag] = 200;
        assert_eq!(Record::decode(&unknown), None);
        let mut long = Record { time: (1, 2), op: Op::Flush { ino: 7 } }.encode();
        long.push(0);
        assert_eq!(Record::decode(&long), None, "a record with bytes after its end");
        let (fs, _dir) = empty_fs();
        let err = replay(&fs, &[long]).unwrap_err();
        assert_eq!(err, "write log record 0: cannot decode");
    }

    #[test]
    fn the_clock_freeze_nests_and_ends() {
        assert_eq!(frozen_now(), None);
        {
            let _a = Clock::freeze_at((1, 2));
            assert_eq!(frozen_now(), Some((1, 2)));
            {
                let _b = Clock::freeze_at((3, 4));
                assert_eq!(frozen_now(), Some((3, 4)));
            }
            assert_eq!(frozen_now(), Some((1, 2)));
        }
        assert_eq!(frozen_now(), None);
    }
}
