//! The journal as one append file.
//!
//! The file starts with a magic text, the floor (the position of the first
//! record) and a CRC. Then come the records, each with a CRC, its length and
//! its position. The positions are numbers with no gap.
//!
//! - An open cuts the file at the first record that is not right. A crash can
//!   leave such a record only after the last sync. (A record that was synced
//!   and got damaged later is cut too, as in the write log.)
//! - `drop_before` copies what stays to a new file and renames it.
//! - After a failed sync each call that changes the journal fails until the
//!   next open.
//! - One disk sync runs at a time, with no lock on the state: `append` and
//!   `read` go on during it. A `sync` call that comes during a disk sync waits
//!   for it, and the next disk sync covers all callers that still need one
//!   (group commit). A `sync` whose records are durable already returns at
//!   once.
//! - `drop_before` can put a new file in place during a disk sync of the old
//!   file. The new file is durable as a whole, so the result of the old disk
//!   sync changes nothing: not the durable position and not the broken flag.
//! - A disk sync that panics breaks the journal. Each `sync` call that waits
//!   for it gets an error.
//! - Before a disk sync starts, it can wait a short time for the callers that
//!   the last disk sync let go (see [`Gather`]). In a tight loop of append
//!   and sync, these callers append again some microseconds after the end of
//!   a sync. With no wait, they miss the next sync and wait for two.
//! - One process at a time has the journal.

use crate::error::io_err;
use crate::local::{make_dir_with, FileSync};
use crate::{ErrorKind, Journal, Lsn, Result, StoreError};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

const MAGIC: &[u8; 8] = b"slfsjrn1";
/// The bytes before the first record: magic, floor, CRC.
const START: u64 = 20;
/// The bytes before the data of a record: CRC, length, position.
const HEAD: usize = 16;
/// The most bytes of a record.
const MAX_RECORD: usize = 16 << 20;
/// The bytes that a copy holds.
const WINDOW: u64 = 64 << 10;

struct State {
    /// A reader keeps its file when a drop puts a new one in place.
    file: Arc<File>,
    floor: u64,
    /// The position of the next record.
    next: u64,
    /// The end of the last record.
    end: u64,
    broken: bool,
    checkpoints: bool,
    /// The records below this position are durable.
    durable: u64,
    /// One more each time `drop_before` puts a new file in place.
    gen: u64,
    /// True while a disk sync runs, or while a `sync` call waits to start
    /// one (see `gathering`).
    syncing: bool,
    /// The record that each waiting `sync` call needs (its `next`).
    waiters: Vec<u64>,
    /// True while a `sync` call waits for the callers of the last disk sync
    /// to append, before it starts the next disk sync.
    gathering: bool,
    /// How many `sync` calls the last disk sync let go. Zero after a failed
    /// disk sync, after a disk sync of a file that a drop replaced, and
    /// before the first disk sync. Only a hint for the wait.
    cohort: usize,
    /// `next` at the end of the last disk sync.
    end_next: u64,
    /// The time of the clock at the end of the last disk sync.
    ended_at: Duration,
    /// The moving mean of the time of a disk sync. `None` before the first.
    mean: Option<Duration>,
    /// The cohort of the last disk sync is back when its records come by this
    /// time. `None` when no cohort is watched or it is back.
    back_by: Option<Duration>,
    /// True when the cohort of the last disk sync is watched (see `back_by`).
    watched: bool,
    /// True when the watched cohort came back by `back_by`.
    back_soon: bool,
    /// How many watched cohorts in a row came back in time, at most
    /// `Gather::arm_after`. A wait is on when it is at `arm_after`.
    soon: u32,
    /// How many times a `sync` call waited for a cohort (for the tests).
    gathers: u64,
}

/// Time for the wait before a disk sync. It only goes up.
pub trait JournalClock: Send + Sync {
    fn now(&self) -> Duration;

    /// Starts one wait for a cohort. The journal keeps the value until the
    /// wait ends, and gets from it the real time of each condvar wait.
    fn wait(&self) -> Box<dyn JournalWait + '_> {
        Box::new(WholeWait)
    }
}

/// One wait for a cohort (see [`JournalClock::wait`]).
pub trait JournalWait {
    /// The real time that one condvar wait may block while `left` of the time
    /// of the clock is left. The journal reads [`JournalClock::now`] again
    /// after each condvar wait, so a clock that a test moves can give less.
    fn slice(&self, left: Duration) -> Duration;
}

/// A wait on a clock of real time: one condvar wait for all the time left.
struct WholeWait;

impl JournalWait for WholeWait {
    fn slice(&self, left: Duration) -> Duration {
        left
    }
}

/// The system clock (monotonic).
pub struct SystemJournalClock(Instant);

impl Default for SystemJournalClock {
    fn default() -> Self {
        SystemJournalClock(Instant::now())
    }
}

impl JournalClock for SystemJournalClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

/// The wait before a disk sync (like an adaptive `commit_delay` of
/// PostgreSQL).
///
/// When a disk sync ends, the journal keeps how many `sync` calls it let go
/// (the cohort). The next disk sync waits until that many records came after
/// the end of the last sync, or until `limit` after that end, whichever is
/// first. `limit` is the mean time of a disk sync divided by `divisor`, but
/// not more than `cap`. A caller that comes later than that never waits, and
/// one client never waits: its own record is the whole cohort.
///
/// The wait is on only after `arm_after` cohorts in a row came back within
/// the limit (with or without a wait). A cohort that does not come back in
/// time (a wait that times out) turns the wait off until that is true again.
/// So clients that come at random times, which rarely come back together,
/// rarely wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gather {
    /// The most time of a wait. Zero: no wait.
    pub cap: Duration,
    /// The wait is at most the mean disk sync time divided by this. Zero: no
    /// wait.
    pub divisor: u32,
    /// How many cohorts in a row must come back in time before a wait. Zero:
    /// always wait.
    pub arm_after: u32,
}

impl Gather {
    /// No wait: a disk sync starts at once.
    pub const OFF: Gather = Gather { cap: Duration::ZERO, divisor: 8, arm_after: 1 };

    fn limit(&self, mean: Duration) -> Duration {
        match self.divisor {
            0 => Duration::ZERO,
            d => (mean / d).min(self.cap),
        }
    }
}

impl Default for Gather {
    /// At most 2 ms and at most 1/8 of the mean disk sync time, after one
    /// cohort that came back in time.
    fn default() -> Gather {
        Gather { cap: Duration::from_millis(2), divisor: 8, arm_after: 1 }
    }
}

/// A disk sync of the data of a file.
type DataSync = Box<dyn Fn(&File) -> io::Result<()> + Send + Sync>;

/// The journal of a directory.
pub struct FileJournal {
    dir: PathBuf,
    /// How the journal makes its file durable.
    sync: FileSync,
    /// The disk sync of `sync` (a test can put another in place).
    data_sync: DataSync,
    /// Tells the waiting `sync` calls that a disk sync ended.
    synced: Condvar,
    /// Tells a `sync` call that waits for a cohort that the journal changed.
    gathered: Condvar,
    gather: Gather,
    /// The clock of the wait and of the time of a disk sync.
    clock: Arc<dyn JournalClock>,
    /// Held while the journal is open.
    _lock: File,
    state: Mutex<State>,
}

fn start(floor: u64) -> [u8; START as usize] {
    let mut b = [0; START as usize];
    b[..8].copy_from_slice(MAGIC);
    b[8..16].copy_from_slice(&floor.to_le_bytes());
    let c = crc32c::crc32c(&b[..16]);
    b[16..].copy_from_slice(&c.to_le_bytes());
    b
}

fn head(lsn: u64, data: &[u8]) -> [u8; HEAD] {
    let mut b = [0; HEAD];
    b[4..8].copy_from_slice(&(data.len() as u32).to_le_bytes());
    b[8..].copy_from_slice(&lsn.to_le_bytes());
    let c = crc32c::crc32c_append(crc32c::crc32c(&b[4..]), data);
    b[..4].copy_from_slice(&c.to_le_bytes());
    b
}

/// The record `lsn` at `off`, and where it ends. `None` when it is not there
/// as a whole.
fn record(
    file: &File,
    off: u64,
    end: u64,
    lsn: u64,
    data: &mut Vec<u8>,
) -> io::Result<Option<u64>> {
    if end - off < HEAD as u64 {
        return Ok(None);
    }
    let mut h = [0; HEAD];
    file.read_exact_at(&mut h, off)?;
    let len = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
    let at = off + HEAD as u64;
    if len > MAX_RECORD || len as u64 > end - at {
        return Ok(None);
    }
    data.resize(len, 0);
    file.read_exact_at(data, at)?;
    Ok((h == head(lsn, data)).then_some(at + len as u64))
}

/// Puts a new file in place: the floor and a range of an older file.
fn install(dir: &Path, floor: u64, from: Option<(&File, u64, u64)>, sync: FileSync) -> io::Result<File> {
    install_with_note(dir, floor, from, sync, None)
}

fn install_with_note(dir: &Path, floor: u64, from: Option<(&File, u64, u64)>, sync: FileSync, note: Option<&[u8]>) -> io::Result<File> {
    let temp = dir.join("journal.new");
    let mut how = File::options();
    let how = how.read(true).write(true).create(true).truncate(true);
    let file = how.open(&temp)?;
    file.write_all_at(&start(floor), 0)?;
    if let Some((old, mut off, end)) = from {
        let mut to = START;
        let mut buf = vec![0; WINDOW as usize];
        while off < end {
            let n = (end - off).min(WINDOW) as usize;
            old.read_exact_at(&mut buf[..n], off)?;
            file.write_all_at(&buf[..n], to)?;
            off += n as u64;
            to += n as u64;
        }
    }
    if let Some(bytes) = note {
        append_record(&file, START, &head(floor, bytes), bytes)?;
    }
    sync.all(&file)?;
    fs::rename(temp, dir.join("journal"))?;
    sync.all(&File::open(dir)?)?;
    Ok(file)
}

/// Takes the exclusive lock of `file` with no wait, except for a short time
/// (at most 200 ms) while another handle has it. A process that starts a child
/// copies its open files into the child until the child runs its program, and
/// a lock that the parent just gave back stays held by that copy for that
/// short time: a try that fails at once would be wrong in that window.
pub fn try_lock_brief(file: &File) -> std::result::Result<(), fs::TryLockError> {
    let mut tries = 0;
    loop {
        match file.try_lock() {
            Err(fs::TryLockError::WouldBlock) if tries < 40 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            r => return r,
        }
    }
}

/// Ends a disk sync that panics: the journal is broken, and each waiting
/// `sync` call gets an error and does not wait forever. A disk sync that
/// returns forgets it.
struct PanicGuard<'a>(&'a FileJournal);

impl Drop for PanicGuard<'_> {
    fn drop(&mut self) {
        let mut s = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.syncing = false;
        s.broken = true;
        drop(s);
        self.0.synced.notify_all();
    }
}

impl FileJournal {
    /// Opens or makes the journal of a directory. Io when another process or
    /// another handle has it (after a wait of at most 200 ms, see
    /// [`try_lock_brief`]).
    pub fn open(dir: &Path) -> Result<Self> {
        Self::open_with(dir, FileSync::Full)
    }

    /// [`FileJournal::open`] with the sync `sync` (`FileSync::Skip` only for
    /// a test in a temporary folder).
    pub fn open_with(dir: &Path, sync: FileSync) -> Result<Self> {
        let clock = Arc::new(SystemJournalClock::default());
        Self::open_tuned(dir, sync, Gather::default(), clock)
    }

    /// [`FileJournal::open_with`] with the wait before a disk sync `gather`
    /// on the clock `clock`.
    pub fn open_tuned(
        dir: &Path,
        sync: FileSync,
        gather: Gather,
        clock: Arc<dyn JournalClock>,
    ) -> Result<Self> {
        let op = "journal.open";
        make_dir_with(dir, sync.all_fn()).map_err(io_err(op))?;
        let lock = File::create(dir.join("journal.lock")).map_err(io_err(op))?;
        try_lock_brief(&lock).map_err(|_| StoreError::with(ErrorKind::Io, op, "the journal is in use"))?;
        let path = dir.join("journal");
        let file = match File::options().read(true).write(true).open(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => install(dir, 0, None, sync),
            f => f,
        }
        .map_err(io_err(op))?;
        let corrupt = || StoreError::with(ErrorKind::Corrupt, op, "the start is wrong");
        let mut b = [0; START as usize];
        file.read_exact_at(&mut b, 0).map_err(|_| corrupt())?;
        let floor = u64::from_le_bytes(b[8..16].try_into().expect("8 bytes"));
        if b != start(floor) {
            return Err(corrupt());
        }
        let len = file.metadata().map_err(io_err(op))?.len();
        let (mut end, mut next, mut data) = (START, floor, Vec::new());
        while let Some(e) = record(&file, end, len, next, &mut data).map_err(io_err(op))? {
            end = e;
            next += 1;
        }
        if end < len {
            file.set_len(end).map_err(io_err(op))?;
        }
        // What a reader sees now must not go away later.
        sync.all(&file).map_err(io_err(op))?;
        Ok(FileJournal {
            dir: dir.to_path_buf(),
            sync,
            data_sync: Box::new(move |f| sync.data(f)),
            synced: Condvar::new(),
            gathered: Condvar::new(),
            gather,
            clock,
            _lock: lock,
            state: Mutex::new(State {
                file: Arc::new(file),
                floor,
                next,
                end,
                broken: false,
                checkpoints: false,
                durable: next,
                gen: 0,
                syncing: false,
                waiters: Vec::new(),
                gathering: false,
                cohort: 0,
                end_next: next,
                ended_at: Duration::ZERO,
                mean: None,
                back_by: None,
                watched: false,
                back_soon: false,
                soon: 0,
                gathers: 0,
            }),
        })
    }

    /// Runs a change. The state can say that it is broken after it.
    fn change<T>(
        &self,
        op: &'static str,
        f: impl FnOnce(&mut State) -> io::Result<T>,
    ) -> Result<T> {
        let mut s = self.state.lock().unwrap();
        if s.broken {
            return Err(StoreError::with(ErrorKind::Io, op, "the journal is broken"));
        }
        let r = f(&mut s).map_err(io_err(op));
        if s.gathering {
            // A record more, a new file or a broken journal.
            self.gathered.notify_one();
        }
        r
    }

    /// Waits until the cohort of the last disk sync appended, or until the
    /// limit after the end of that sync. The caller holds `syncing`. Gives
    /// back the lock.
    fn gather<'a>(
        &self,
        mut s: std::sync::MutexGuard<'a, State>,
        target: u64,
    ) -> std::sync::MutexGuard<'a, State> {
        let limit = match s.mean {
            Some(mean) if s.cohort > 0 && s.soon >= self.gather.arm_after => {
                self.gather.limit(mean)
            }
            _ => return s,
        };
        if limit.is_zero() {
            return s;
        }
        let deadline = s.ended_at + limit;
        let clock = &self.clock;
        let wait = clock.wait();
        let mut waited = false;
        loop {
            let done = s.broken
                || s.durable >= target
                || s.next.saturating_sub(s.end_next) >= s.cohort as u64;
            let now = clock.now();
            if done || now >= deadline {
                break;
            }
            waited = true;
            s.gathering = true;
            let slice = wait.slice(deadline - now);
            s = self.gathered.wait_timeout(s, slice).unwrap().0;
        }
        s.gathering = false;
        s.gathers += u64::from(waited);
        s
    }
}

// A long zero suffix needs no blocks. Only use this on a clean EOF:
// open repairs torn suffixes, append rolls back short writes and install
// starts a fresh file. Never skip bytes on an in-place overwrite.
fn append_record(file: &File, off: u64, header: &[u8; HEAD], data: &[u8]) -> io::Result<()> {
    // Keep a small prefix for the branch, WAL, and operation headers.
    // The quick probe makes the normal incompressible case constant work.
    if data.len() >= 32 * 1024 && data[128..136] == [0; 8]
        && data[128..].iter().all(|&b| b == 0)
    {
        write_frame(file, off, header, &data[..128])?;
        return file.set_len(off + HEAD as u64 + data.len() as u64);
    }
    write_frame(file, off, header, data)
}

fn write_frame(file: &File, off: u64, header: &[u8; HEAD], data: &[u8]) -> io::Result<()> {
    #[cfg(all(target_os = "linux", target_pointer_width = "64", not(miri)))]
    {
        use std::os::fd::AsRawFd;
        let parts = [header.as_slice(), data].map(|s| libc::iovec {
            iov_base: s.as_ptr().cast_mut().cast(),
            iov_len: s.len(),
        });
        let pos = i64::try_from(off).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: pwritev only reads these two live slices, the descriptor
        // is borrowed for the call and the record size was checked by append.
        let n = unsafe { libc::pwritev(file.as_raw_fd(), parts.as_ptr(), 2, pos) };
        if n == (HEAD + data.len()) as isize {
            return Ok(());
        }
        if n < 0 {
            let e = io::Error::last_os_error();
            if !matches!(e.raw_os_error(), Some(libc::EINTR | libc::ENOSYS | libc::EOPNOTSUPP)) {
                return Err(e);
            }
        }
        // Short write or unsupported syscall. The append lock is still
        // held and no reader can see this record yet. Rewrite at the same
        // offsets using the portable exact-write path.
    }
    file.write_all_at(header, off)?;
    file.write_all_at(data, off + HEAD as u64)
}

// Start background writeback of completed extents while later records
// arrive. Never wait for it or advance durable here. Only sync() can
// acknowledge a fence, including when this optional hint is unsupported.
#[cfg(all(target_os = "linux", target_pointer_width = "64", not(miri)))]
fn start_writeback(file: &File, old: u64, end: u64) {
    use std::os::fd::AsRawFd;
    const STRIDE: u64 = 8 << 20;
    let start = old / STRIDE * STRIDE;
    let stop = end / STRIDE * STRIDE;
    if stop > start {
        // SAFETY: the descriptor remains open for the synchronous syscall.
        // WRITE alone has no wait or completion/error-consumption flags.
        unsafe {
            libc::sync_file_range(file.as_raw_fd(), start as i64, (stop - start) as i64,
                libc::SYNC_FILE_RANGE_WRITE);
        }
    }
}

impl Journal for FileJournal {
    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        let op = "append";
        if rec.len() > MAX_RECORD {
            return Err(StoreError::unsupported(op, "the record is too long"));
        }
        self.change(op, |s| {
            let at = s.end + HEAD as u64;
            let wrote = append_record(&s.file, s.end, &head(s.next, rec), rec);
            if let Err(e) = wrote {
                // A part of the record can be there.
                s.broken = s.file.set_len(s.end).is_err();
                return Err(e);
            }
            #[cfg(all(target_os = "linux", target_pointer_width = "64", not(miri)))]
            // In checkpoint mode give the first 256 MiB a chance to be
            // retired. Kernel pressure and dirty timers still apply.
            if self.sync == FileSync::Full && (!s.checkpoints || s.end >= 256 << 20) {
                start_writeback(&s.file, s.end, at + rec.len() as u64);
            }
            s.end = at + rec.len() as u64;
            s.next += 1;
            if let Some(by) = s.back_by {
                if s.next - s.end_next >= s.cohort as u64 {
                    // The cohort of the last disk sync is back.
                    // In time as in `gather`: before the limit.
                    s.back_soon = self.clock.now() < by;
                    s.back_by = None;
                }
            }
            Ok(Lsn(s.next - 1))
        })
    }

    fn sync(&self) -> Result<()> {
        let op = "sync";
        let mut s = self.state.lock().unwrap();
        // The records that this call must make durable.
        let target = s.next;
        loop {
            if s.broken {
                return Err(StoreError::with(ErrorKind::Io, op, "the journal is broken"));
            }
            if s.durable >= target {
                return Ok(());
            }
            if !s.syncing {
                break;
            }
            s.waiters.push(target);
            s = self.synced.wait(s).unwrap();
            let at = s.waiters.iter().position(|&t| t == target).expect("a waiter");
            s.waiters.swap_remove(at);
        }
        s.syncing = true;
        let mut s = self.gather(s, target);
        // A drop during the wait can make the records durable, and a failure
        // can break the journal.
        if s.broken || s.durable >= target {
            s.syncing = false;
            let broken = s.broken;
            drop(s);
            self.synced.notify_all();
            return match broken {
                true => Err(StoreError::with(ErrorKind::Io, op, "the journal is broken")),
                false => Ok(()),
            };
        }
        // A disk sync covers only the records that are in the file now.
        let (file, next, gen) = (s.file.clone(), s.next, s.gen);
        drop(s);
        let clock = &self.clock;
        let began = clock.now();
        let guard = PanicGuard(self);
        let done = (self.data_sync)(&file);
        std::mem::forget(guard);
        let ended = clock.now();
        let took = ended.saturating_sub(began);
        let mut s = self.state.lock().unwrap();
        s.syncing = false;
        s.mean = Some(match s.mean {
            None => took,
            Some(m) => m - m / 8 + took / 8,
        });
        // Did the cohort of the sync before come back in time? A cohort that
        // is not back yet is late.
        if s.watched {
            s.soon = match s.back_soon {
                true => (s.soon + 1).min(self.gather.arm_after),
                false => 0,
            };
        }
        s.cohort = 0;
        // After a new file came in place, the result is of a file that is
        // not in use. The new file holds all records, and it is durable.
        if s.gen == gen {
            match &done {
                Ok(()) => {
                    s.durable = s.durable.max(next);
                    // This call and the waiters that this sync covers.
                    s.cohort = 1 + s.waiters.iter().filter(|&&t| t <= next).count();
                }
                // The system can have dropped the bytes, and a later sync
                // does not show that.
                Err(_) => s.broken = true,
            }
        }
        s.end_next = s.next;
        s.ended_at = ended;
        // Watch the new cohort.
        let limit = self.gather.limit(s.mean.unwrap_or_default());
        s.watched = s.cohort > 0 && !limit.is_zero();
        s.back_by = s.watched.then_some(ended + limit);
        s.back_soon = false;
        let gen_now = s.gen;
        drop(s);
        self.synced.notify_all();
        match done {
            Err(e) if gen_now == gen => Err(io_err(op)(e)),
            _ => Ok(()),
        }
    }

    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        let op = "journal.read";
        // `f` can call the journal.
        let (file, mut lsn, end) = {
            let s = self.state.lock().unwrap();
            (s.file.clone(), s.floor, s.end)
        };
        let (mut off, mut data) = (START, Vec::new());
        while off < end {
            let got = record(&file, off, end, lsn, &mut data).map_err(io_err(op))?;
            off = got.ok_or_else(|| StoreError::with(ErrorKind::Corrupt, op, "a wrong record"))?;
            if lsn >= from.0 && !f(Lsn(lsn), &data)? {
                break;
            }
            lsn += 1;
        }
        Ok(())
    }

    fn enable_checkpoints(&self) {
        self.state.lock().unwrap().checkpoints = true;
    }

    fn checkpoint_due(&self) -> bool {
        let s = self.state.lock().unwrap();
        s.checkpoints && !s.broken && s.end >= 8 << 20 && s.durable < s.next
    }

    fn checkpoint_covers(&self, end: Lsn) -> bool {
        let s = self.state.lock().unwrap();
        s.checkpoints && !s.broken && !s.syncing && s.next == end.0
    }

    fn retire_covered(&self, end: Lsn, note: &[u8], recover: bool) -> Result<bool> {
        self.change("drop_before", |s| {
            // After a power cut the head can cover more than survived in
            // the old file. Never reuse any of those positions on reopen.
            if s.syncing || s.next > end.0 || (if recover { s.next == end.0 } else { !s.checkpoints || s.next != end.0 }) {
                return Ok(false);
            }
            let next = end.0.checked_add(1).ok_or_else(|| io::Error::other("journal position exhausted"))?;
            if note.len() > MAX_RECORD {
                return Err(io::Error::other("journal note too long"));
            }
            // A rename failure can leave the pathname ambiguous. As with
            // drop_before, reject further mutations until the next open.
            s.broken = true;
            let file = install_with_note(&self.dir, end.0, None, self.sync, Some(note))?;
            s.file = Arc::new(file);
            s.floor = end.0;
            s.next = next;
            s.end = START + HEAD as u64 + note.len() as u64;
            s.durable = next;
            s.end_next = next;
            s.cohort = 0;
            s.back_by = None;
            s.watched = false;
            s.soon = 0;
            s.gen += 1;
            s.broken = false;
            Ok(true)
        })
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        self.change("drop_before", |s| {
            if l.0 <= s.floor {
                return Ok(());
            }
            let (mut off, mut lsn, mut data) = (START, s.floor, Vec::new());
            while off < s.end && lsn < l.0 {
                let got = record(&s.file, off, s.end, lsn, &mut data)?;
                off = got.ok_or_else(|| io::Error::other("a wrong record"))?;
                lsn += 1;
            }
            // After a failure nobody knows which file has the name.
            s.broken = true;
            let file = install(&self.dir, l.0, Some((&s.file, off, s.end)), self.sync)?;
            // `install` made the new file durable as a whole. A disk sync of
            // the old file that still runs changes nothing (see `gen`).
            s.file = Arc::new(file);
            s.floor = l.0;
            s.next = s.next.max(l.0);
            s.end = START + (s.end - off);
            s.broken = false;
            s.durable = s.next;
            s.gen += 1;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(j: &FileJournal) -> Vec<(u64, Vec<u8>)> {
        let mut out = Vec::new();
        j.read(Lsn(0), &mut |l, d| {
            out.push((l.0, d.to_vec()));
            Ok(true)
        })
        .unwrap();
        out
    }

    #[test]
    fn checkpoint_requires_exact_cover_and_preserves_a_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        j.append(b"first").unwrap();
        assert!(!j.checkpoint_covers(Lsn(1)));
        j.enable_checkpoints();
        assert!(j.checkpoint_covers(Lsn(1)));
        j.append(b"relogged").unwrap();
        assert!(!j.checkpoint_covers(Lsn(1)));
        assert!(!j.retire_covered(Lsn(1), b"owner", false).unwrap());
        assert!(!j.retire_covered(Lsn(1), b"owner", true).unwrap());
        assert_eq!(all(&j).len(), 2);
        assert!(j.retire_covered(Lsn(2), b"owner", false).unwrap());
        drop(j);
        let j = FileJournal::open(dir.path()).unwrap();
        assert_eq!(all(&j), [(2, b"owner".to_vec())]);
        assert_eq!(j.append(b"after").unwrap(), Lsn(3));
    }

    #[test]
    fn recovery_fences_a_short_old_file_even_without_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        j.append(b"old note").unwrap();
        assert!(j.retire_covered(Lsn(100), b"owner", true).unwrap());
        drop(j);
        let j = FileJournal::open(dir.path()).unwrap();
        assert_eq!(all(&j), [(100, b"owner".to_vec())]);
        assert_eq!(j.append(b"new").unwrap(), Lsn(101));
    }

    #[test]
    fn checkpoint_install_failure_blocks_changes_until_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        j.enable_checkpoints();
        j.append(b"first").unwrap();
        fs::create_dir(dir.path().join("journal.new")).unwrap();
        assert!(j.retire_covered(Lsn(1), b"note", false).is_err());
        assert!(j.append(b"new").is_err());
        assert!(j.sync().is_err());
        drop(j);
        assert_eq!(all(&FileJournal::open(dir.path()).unwrap()), [(0, b"first".to_vec())]);
    }

    #[test]
    fn sparse_and_dense_records_reopen_and_survive_a_cut() {
        let dir = tempfile::tempdir().unwrap();
        let mut zero = vec![0; 128 << 10];
        zero[..128].fill(7);
        let mut almost = zero.clone();
        *almost.last_mut().unwrap() = 1;
        let j = FileJournal::open(dir.path()).unwrap();
        j.append(b"prefix").unwrap();
        j.append(&zero).unwrap();
        j.append(&almost).unwrap();
        j.append(&zero).unwrap();
        j.sync().unwrap();
        drop(j);
        let j = FileJournal::open(dir.path()).unwrap();
        assert_eq!(all(&j)[1..], [(1, zero.clone()), (2, almost.clone()), (3, zero.clone())]);
        j.drop_before(Lsn(1)).unwrap();
        drop(j);
        let j = FileJournal::open(dir.path()).unwrap();
        assert_eq!(all(&j), [(1, zero.clone()), (2, almost), (3, zero)]);
    }

    #[test]
    fn torn_sparse_tail_is_cut_before_reusing_the_offset() {
        let dir = tempfile::tempdir().unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        j.append(b"ok").unwrap();
        j.sync().unwrap();
        j.append(&vec![0; 128 << 10]).unwrap();
        drop(j);
        let path = dir.path().join("journal");
        let f = File::options().write(true).open(path).unwrap();
        f.set_len(f.metadata().unwrap().len() - 1).unwrap();
        drop(f);
        let j = FileJournal::open(dir.path()).unwrap();
        assert_eq!(j.append(b"new").unwrap(), Lsn(1));
        assert_eq!(all(&j), [(0, b"ok".to_vec()), (1, b"new".to_vec())]);
    }

    #[test]
    fn a_cut_at_any_byte_leaves_the_whole_records_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal");
        let j = FileJournal::open(dir.path()).unwrap();
        let recs: Vec<Vec<u8>> = (0..3u8).map(|i| vec![i + 1; 10]).collect();
        for r in &recs {
            j.append(r).unwrap();
        }
        drop(j);
        let bytes = fs::read(&path).unwrap();
        for cut in START as usize..=bytes.len() {
            for flip in [false, true] {
                // A cut, or zeros that the file system did not fill.
                let mut b = bytes.clone();
                match flip {
                    false => b.truncate(cut),
                    true => b[cut..].fill(0),
                }
                fs::write(&path, &b).unwrap();
                let j = FileJournal::open(dir.path()).unwrap();
                let whole = (cut - START as usize) / (HEAD + 10);
                let got = all(&j);
                assert_eq!(got.len(), whole, "cut {cut}");
                assert_eq!(j.append(b"next").unwrap(), Lsn(whole as u64));
            }
        }
        fs::write(&path, &bytes[..5]).unwrap();
        let e = FileJournal::open(dir.path()).err().unwrap();
        assert_eq!(e.kind, ErrorKind::Corrupt);
        fs::write(&path, [1; 64]).unwrap();
        let e = FileJournal::open(dir.path()).err().unwrap();
        assert_eq!(e.kind, ErrorKind::Corrupt);
    }

    #[test]
    fn a_broken_journal_takes_no_change() {
        let dir = tempfile::tempdir().unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        j.append(b"a").unwrap();
        // The directory has no place for the new file.
        fs::create_dir(dir.path().join("journal.new")).unwrap();
        j.drop_before(Lsn(1)).unwrap_err();
        for e in [
            j.append(b"b").err(),
            j.sync().err(),
            j.drop_before(Lsn(1)).err(),
        ] {
            assert_eq!(e.unwrap().kind, ErrorKind::Io);
        }
        assert_eq!(all(&j).len(), 1);
    }

    #[test]
    fn a_failed_append_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        // A file that cannot be written.
        let path = dir.path().join("journal");
        j.state.lock().unwrap().file = Arc::new(File::open(&path).unwrap());
        j.append(b"a").unwrap_err();
        let e = j.sync().unwrap_err();
        assert_eq!(e.kind, ErrorKind::Io, "the cut failed too");
    }

    #[test]
    fn bytes_that_change_under_a_reader_are_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        j.append(b"abc").unwrap();
        let path = dir.path().join("journal");
        let file = File::options().write(true).open(path).unwrap();
        file.write_all_at(b"X", START + HEAD as u64).unwrap();
        let e = j.read(Lsn(0), &mut |_, _| Ok(true)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Corrupt);
        j.drop_before(Lsn(1)).unwrap_err();
    }

    #[test]
    fn one_handle_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        assert!(FileJournal::open(dir.path()).is_err());
        drop(j);
        FileJournal::open(dir.path()).unwrap();
    }

    // The tests of the shared sync (#716). A test double takes the place of
    // the disk sync. No test sleeps: channels and the `waiting` count set the
    // order. A time bound is there only to stop a hang.

    use std::os::unix::fs::MetadataExt;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::{Duration, Instant};

    const BOUND: Duration = Duration::from_secs(20);

    /// A journal with no wait before a disk sync (the tests of the wait use
    /// [`tuned`]).
    fn quick(dir: &Path) -> FileJournal {
        let clock = Arc::new(SystemJournalClock::default());
        FileJournal::open_tuned(dir, FileSync::Skip, Gather::OFF, clock).unwrap()
    }

    /// A disk sync that only counts.
    fn counted(j: &mut FileJournal) -> Arc<AtomicUsize> {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        j.data_sync = Box::new(move |_| {
            c.fetch_add(1, SeqCst);
            Ok(())
        });
        calls
    }

    /// A disk sync that the test drives. Each call sends the inode of its
    /// file on `started`, then waits for the result on `go`.
    struct Gate {
        started: Receiver<u64>,
        go: Sender<io::Result<()>>,
        calls: Arc<AtomicUsize>,
    }

    impl Gate {
        fn new(j: &mut FileJournal) -> Gate {
            let (started_tx, started) = mpsc::channel();
            let (go, go_rx) = mpsc::channel();
            let (started_tx, go_rx) = (Mutex::new(started_tx), Mutex::new(go_rx));
            let calls = Arc::new(AtomicUsize::new(0));
            let c = calls.clone();
            j.data_sync = Box::new(move |f| {
                c.fetch_add(1, SeqCst);
                started_tx.lock().unwrap().send(f.metadata()?.ino()).unwrap();
                go_rx.lock().unwrap().recv_timeout(BOUND).expect("no result")
            });
            Gate { started, go, calls }
        }

        /// Waits until a disk sync runs, and gives the inode of its file.
        fn running(&self) -> u64 {
            self.started.recv_timeout(BOUND).expect("no disk sync started")
        }

        fn end(&self, r: io::Result<()>) {
            self.go.send(r).unwrap();
        }

        fn calls(&self) -> usize {
            self.calls.load(SeqCst)
        }
    }

    fn fail() -> io::Result<()> {
        Err(io::Error::other("the disk failed"))
    }

    /// Waits until `n` calls of `sync` wait for a disk sync.
    fn waiting(j: &FileJournal, n: usize) {
        let until = Instant::now() + BOUND;
        while j.state.lock().unwrap().waiters.len() != n {
            assert!(Instant::now() < until, "not {n} waiting");
            std::thread::yield_now();
        }
    }

    fn durable(j: &FileJournal) -> u64 {
        j.state.lock().unwrap().durable
    }

    fn ino(dir: &Path) -> u64 {
        fs::metadata(dir.join("journal")).unwrap().ino()
    }

    #[test]
    fn one_caller_makes_one_disk_sync_and_none_with_nothing_new() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = quick(dir.path());
        let calls = counted(&mut j);
        j.sync().unwrap();
        assert_eq!(calls.load(SeqCst), 0, "an empty journal is durable");
        j.append(b"a").unwrap();
        j.sync().unwrap();
        assert_eq!(calls.load(SeqCst), 1);
        j.sync().unwrap();
        assert_eq!(calls.load(SeqCst), 1, "no new record, no disk sync");
        j.append(b"b").unwrap();
        j.sync().unwrap();
        assert_eq!(calls.load(SeqCst), 2);
        assert_eq!(durable(&j), 2);
    }

    #[test]
    fn callers_that_come_during_a_sync_share_it_or_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = quick(dir.path());
        let gate = Gate::new(&mut j);
        j.append(b"r0").unwrap();
        std::thread::scope(|sc| {
            let first = sc.spawn(|| j.sync());
            gate.running();
            // These records are in the running sync.
            let covered: Vec<_> = (0..3).map(|_| sc.spawn(|| j.sync())).collect();
            waiting(&j, 3);
            // These records come after the start of the sync.
            j.append(b"r1").unwrap();
            j.append(b"r2").unwrap();
            let late: Vec<_> = (0..2).map(|_| sc.spawn(|| j.sync())).collect();
            waiting(&j, 5);
            gate.end(Ok(()));
            first.join().unwrap().unwrap();
            for t in covered {
                t.join().unwrap().unwrap();
            }
            assert_eq!(durable(&j), 1, "the first sync did not cover r1 and r2");
            // One late caller makes the next disk sync for both.
            gate.running();
            assert_eq!(gate.calls(), 2);
            gate.end(Ok(()));
            for t in late {
                t.join().unwrap().unwrap();
            }
        });
        assert_eq!(gate.calls(), 2, "6 callers, 2 disk syncs");
        assert_eq!(durable(&j), 3);
    }

    #[test]
    fn append_and_read_go_on_while_a_sync_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = quick(dir.path());
        let gate = Gate::new(&mut j);
        j.append(b"a").unwrap();
        std::thread::scope(|sc| {
            let first = sc.spawn(|| j.sync());
            gate.running();
            for i in 0..10u8 {
                assert_eq!(j.append(&[i]).unwrap(), Lsn(1 + i as u64));
            }
            assert_eq!(all(&j).len(), 11);
            gate.end(Ok(()));
            first.join().unwrap().unwrap();
        });
        // The records that came during the sync are not durable by it.
        assert_eq!(durable(&j), 1);
        std::thread::scope(|sc| {
            let next = sc.spawn(|| j.sync());
            gate.running();
            gate.end(Ok(()));
            next.join().unwrap().unwrap();
        });
        assert_eq!((durable(&j), gate.calls()), (11, 2));
    }

    #[test]
    fn a_failed_sync_fails_each_caller_that_waits_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = quick(dir.path());
        let gate = Gate::new(&mut j);
        j.append(b"a").unwrap();
        std::thread::scope(|sc| {
            let first = sc.spawn(|| j.sync());
            gate.running();
            let waiters: Vec<_> = (0..3).map(|_| sc.spawn(|| j.sync())).collect();
            waiting(&j, 3);
            gate.end(fail());
            assert_eq!(first.join().unwrap().unwrap_err().kind, ErrorKind::Io);
            for t in waiters {
                assert_eq!(t.join().unwrap().unwrap_err().kind, ErrorKind::Io);
            }
        });
        assert_eq!(gate.calls(), 1);
        assert!(j.state.lock().unwrap().broken);
        assert_eq!(durable(&j), 0, "nothing is durable after the failure");
        for e in [j.append(b"b").err(), j.sync().err(), j.drop_before(Lsn(1)).err()] {
            assert_eq!(e.unwrap().kind, ErrorKind::Io);
        }
        assert_eq!(gate.calls(), 1, "a broken journal makes no disk sync");
    }

    #[test]
    fn a_sync_that_starts_while_another_fails_gets_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = quick(dir.path());
        let gate = Gate::new(&mut j);
        j.append(b"a").unwrap();
        std::thread::scope(|sc| {
            let first = sc.spawn(|| j.sync());
            gate.running();
            // Its record is not in the failing sync: it needs the next one.
            j.append(b"b").unwrap();
            let second = sc.spawn(|| j.sync());
            waiting(&j, 1);
            gate.end(fail());
            first.join().unwrap().unwrap_err();
            assert_eq!(second.join().unwrap().unwrap_err().kind, ErrorKind::Io);
        });
        assert_eq!(gate.calls(), 1, "no disk sync after the failure");
    }

    #[test]
    fn a_disk_sync_that_panics_fails_each_waiter() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = quick(dir.path());
        let (started_tx, started) = mpsc::channel();
        let (go, go_rx) = mpsc::channel::<()>();
        let (started_tx, go_rx) = (Mutex::new(started_tx), Mutex::new(go_rx));
        j.data_sync = Box::new(move |_| {
            started_tx.lock().unwrap().send(()).unwrap();
            go_rx.lock().unwrap().recv_timeout(BOUND).expect("no go");
            panic!("the disk sync panics");
        });
        j.append(b"a").unwrap();
        std::thread::scope(|sc| {
            let first = sc.spawn(|| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| j.sync())).is_err()
            });
            started.recv_timeout(BOUND).expect("no disk sync started");
            let waiters: Vec<_> = (0..3).map(|_| sc.spawn(|| j.sync())).collect();
            waiting(&j, 3);
            go.send(()).unwrap();
            assert!(first.join().unwrap(), "the panic goes to the caller");
            for t in waiters {
                assert_eq!(t.join().unwrap().unwrap_err().kind, ErrorKind::Io);
            }
        });
        let s = j.state.lock().unwrap();
        assert!(s.broken && !s.syncing && s.waiters.is_empty());
        assert_eq!(s.durable, 0);
        drop(s);
        assert_eq!(j.sync().unwrap_err().kind, ErrorKind::Io);
        assert_eq!(j.append(b"b").unwrap_err().kind, ErrorKind::Io);
    }

    /// A drop puts a new file in place while the old file has a disk sync.
    fn drop_during_a_sync(old: io::Result<()>) {
        let dir = tempfile::tempdir().unwrap();
        let mut j = quick(dir.path());
        let gate = Gate::new(&mut j);
        for r in [b"r0", b"r1", b"r2"] {
            j.append(r).unwrap();
        }
        let old_ino = ino(dir.path());
        std::thread::scope(|sc| {
            let first = sc.spawn(|| j.sync());
            assert_eq!(gate.running(), old_ino);
            let waiter = sc.spawn(|| j.sync());
            waiting(&j, 1);
            j.drop_before(Lsn(1)).unwrap();
            // The new file is durable as a whole.
            assert_eq!(durable(&j), 3);
            assert_eq!(j.append(b"r3").unwrap(), Lsn(3));
            gate.end(old);
            // Their records are in the new file, and it is durable.
            first.join().unwrap().unwrap();
            waiter.join().unwrap().unwrap();
        });
        let s = j.state.lock().unwrap();
        assert!(!s.broken, "the old file does not break the new one");
        assert_eq!((s.durable, s.gen), (3, 1), "the old sync did not publish");
        drop(s);
        std::thread::scope(|sc| {
            let next = sc.spawn(|| j.sync());
            assert_eq!(gate.running(), ino(dir.path()), "a sync of the new file");
            gate.end(Ok(()));
            next.join().unwrap().unwrap();
        });
        assert_eq!((durable(&j), gate.calls()), (4, 2));
        let want: Vec<_> = (1..4u64).map(|l| (l, format!("r{l}").into_bytes())).collect();
        assert_eq!(all(&j), want);
        drop(j);
        assert_eq!(all(&quick(dir.path())), want);
    }

    #[test]
    fn a_drop_during_a_sync_that_ends_well() {
        drop_during_a_sync(Ok(()));
    }

    #[test]
    fn a_drop_during_a_sync_that_fails() {
        drop_during_a_sync(fail());
    }

    /// A small random source with a seed.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    /// Threads append, sync, drop and read in a random order. After each Ok
    /// of `sync`, the last record of the caller is durable. The wait before
    /// a disk sync is on, with a clock that each read moves. Gives the count
    /// of the waits for a cohort.
    fn stress(seed: u64, threads: u64, steps: usize) -> u64 {
        let dir = tempfile::tempdir().unwrap();
        let clock = TestClock::new(Duration::from_micros(10));
        let mut j = tuned(dir.path(), &clock, Gather::default());
        let disk = Arc::new(AtomicUsize::new(0));
        let d = disk.clone();
        let mixer = AtomicU64::new(seed | 1);
        let c = clock.clone();
        j.data_sync = Box::new(move |_| {
            d.fetch_add(1, SeqCst);
            c.add(Duration::from_millis(1));
            // Let other threads run during some disk syncs.
            let mut r = Rng(mixer.fetch_add(0x9e37_79b9, SeqCst) | 1);
            for _ in 0..r.below(4) {
                std::thread::yield_now();
            }
            Ok(())
        });
        let calls = AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for t in 0..threads {
                let (j, calls) = (&j, &calls);
                sc.spawn(move || {
                    let mut rng = Rng(seed.wrapping_mul(t + 1).wrapping_add(t) | 1);
                    let mut mine = None;
                    for _ in 0..steps {
                        match rng.below(100) {
                            0..=44 => mine = Some(j.append(&t.to_le_bytes()).unwrap().0),
                            45..=89 => {
                                calls.fetch_add(1, SeqCst);
                                j.sync().unwrap();
                                if let Some(l) = mine {
                                    assert!(durable(j) > l, "seed {seed}: record {l} is not durable");
                                }
                            }
                            90..=92 => {
                                let next = j.state.lock().unwrap().next;
                                j.drop_before(Lsn(rng.below(next + 1))).unwrap();
                            }
                            93..=95 => {
                                let mut at = None;
                                j.read(Lsn(0), &mut |l, _| {
                                    assert!(at.is_none_or(|a| l.0 == a + 1), "a gap");
                                    at = Some(l.0);
                                    Ok(true)
                                })
                                .unwrap();
                            }
                            _ => std::thread::yield_now(),
                        }
                    }
                });
            }
        });
        let (disk, calls) = (disk.load(SeqCst), calls.load(SeqCst));
        assert!(disk <= calls, "seed {seed}: {disk} disk syncs for {calls} calls");
        j.sync().unwrap();
        let s = j.state.lock().unwrap();
        assert_eq!(s.durable, s.next, "seed {seed}");
        assert!(!s.broken && !s.syncing && !s.gathering && s.waiters.is_empty(), "seed {seed}");
        s.gathers
    }

    #[test]
    fn stress_with_a_fixed_seed() {
        assert!(stress(0x716, 8, 2000) > 0, "no sync waited for a cohort");
    }

    #[test]
    fn stress_with_more_seeds() {
        for seed in 1..=16u64 {
            stress(seed.wrapping_mul(0x2545_f491_4f6c_dd1d), 6, 400);
        }
    }

    /// After a crash the file keeps only what a disk sync covered. Each record
    /// with an Ok of `sync` is there after an open.
    #[test]
    fn records_with_an_ok_survive_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = quick(dir.path());
        // The longest file that a disk sync saw.
        let synced = Arc::new(AtomicU64::new(0));
        let s = synced.clone();
        j.data_sync = Box::new(move |f| {
            s.fetch_max(f.metadata()?.len(), SeqCst);
            Ok(())
        });
        let acked: Vec<(u64, Vec<u8>)> = std::thread::scope(|sc| {
            let ts: Vec<_> = (0..6u8)
                .map(|t| {
                    let j = &j;
                    sc.spawn(move || {
                        let mut acked = Vec::new();
                        for i in 0..50u8 {
                            let rec = vec![t, i, 7];
                            let l = j.append(&rec).unwrap();
                            // Some records get no sync.
                            if i % 3 != 2 {
                                j.sync().unwrap();
                                acked.push((l.0, rec));
                            }
                        }
                        acked
                    })
                })
                .collect();
            ts.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        drop(j);
        let path = dir.path().join("journal");
        let file = File::options().write(true).open(&path).unwrap();
        file.set_len(synced.load(SeqCst)).unwrap();
        let got: std::collections::HashMap<_, _> = all(&quick(dir.path())).into_iter().collect();
        for (l, rec) in &acked {
            assert_eq!(got.get(l), Some(rec), "record {l} has an Ok but is gone");
        }
        // The same on a real disk, with the real sync.
        drop(file);
        fs::remove_file(&path).unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        std::thread::scope(|sc| {
            for t in 0..4u8 {
                let j = &j;
                sc.spawn(move || {
                    for i in 0..3u8 {
                        j.append(&[t, i]).unwrap();
                        j.sync().unwrap();
                    }
                });
            }
        });
        drop(j);
        assert_eq!(all(&FileJournal::open(dir.path()).unwrap()).len(), 12);
    }


    // The tests of the wait before a disk sync (#716 follow-up). A test clock
    // takes the place of the time: no test sleeps or waits for real time.

    /// A clock that a test moves. With a step, each read moves it by the
    /// step, and a wait does not block.
    struct TestClock {
        nanos: AtomicU64,
        step: u64,
        reads: AtomicUsize,
    }

    impl TestClock {
        fn new(step: Duration) -> Arc<TestClock> {
            let step = step.as_nanos() as u64;
            Arc::new(TestClock { nanos: AtomicU64::new(0), step, reads: AtomicUsize::new(0) })
        }

        fn add(&self, d: Duration) {
            self.nanos.fetch_add(d.as_nanos() as u64, SeqCst);
        }

        fn reads(&self) -> usize {
            self.reads.load(SeqCst)
        }
    }

    impl JournalClock for TestClock {
        fn now(&self) -> Duration {
            self.reads.fetch_add(1, SeqCst);
            Duration::from_nanos(self.nanos.fetch_add(self.step, SeqCst))
        }

        fn wait(&self) -> Box<dyn JournalWait + '_> {
            Box::new(TestWait(self.step))
        }
    }

    /// A wait on a [`TestClock`] with this step.
    struct TestWait(u64);

    impl JournalWait for TestWait {
        fn slice(&self, _: Duration) -> Duration {
            // A clock with no step moves only by the test, which then wakes
            // the wait (see `wake`).
            match self.0 {
                0 => BOUND,
                _ => Duration::ZERO,
            }
        }
    }

    /// A journal with the wait `gather` on the clock `clock`.
    fn tuned(dir: &Path, clock: &Arc<TestClock>, gather: Gather) -> FileJournal {
        FileJournal::open_tuned(dir, FileSync::Skip, gather, clock.clone()).unwrap()
    }

    /// Wakes a wait for a cohort after the test moved the clock. With the
    /// lock, the wait reads the new time or gets the wake.
    fn wake(j: &FileJournal) {
        let _s = j.state.lock().unwrap();
        j.gathered.notify_all();
    }

    /// Waits until a `sync` call waits for a cohort.
    fn gathering(j: &FileJournal) {
        let until = Instant::now() + BOUND;
        while !j.state.lock().unwrap().gathering {
            assert!(Instant::now() < until, "no wait for a cohort");
            std::thread::yield_now();
        }
    }

    /// The time of each disk sync in these tests: the limit is 16 / 8 = 2 ms.
    const DISK: Duration = Duration::from_millis(16);
    const LIMIT: Duration = Duration::from_millis(2);
    /// The wait with no history: a wait each time a cohort is not back.
    const ALWAYS: Gather = Gather { cap: LIMIT, divisor: 8, arm_after: 0 };

    /// One disk sync of 16 ms lets 3 callers go: the caller and 2 waiters.
    fn cohort_of_3(j: &FileJournal, gate: &Gate, clock: &TestClock) {
        j.append(b"r0").unwrap();
        std::thread::scope(|sc| {
            let first = sc.spawn(|| j.sync());
            gate.running();
            clock.add(DISK);
            let waiters: Vec<_> = (0..2).map(|_| sc.spawn(|| j.sync())).collect();
            waiting(j, 2);
            gate.end(Ok(()));
            first.join().unwrap().unwrap();
            for t in waiters {
                t.join().unwrap().unwrap();
            }
        });
        let s = j.state.lock().unwrap();
        assert_eq!((s.cohort, s.mean, s.end_next, s.durable), (3, Some(DISK), 1, 1));
    }

    /// A journal with the default wait, after a cohort of 3.
    fn after_a_cohort(dir: &Path, gather: Gather) -> (FileJournal, Gate, Arc<TestClock>) {
        let clock = TestClock::new(Duration::ZERO);
        let mut j = tuned(dir, &clock, gather);
        let gate = Gate::new(&mut j);
        cohort_of_3(&j, &gate, &clock);
        (j, gate, clock)
    }

    fn gathers(j: &FileJournal) -> u64 {
        j.state.lock().unwrap().gathers
    }

    #[test]
    fn one_client_never_waits_for_a_cohort() {
        let dir = tempfile::tempdir().unwrap();
        let clock = TestClock::new(Duration::ZERO);
        let mut j = tuned(dir.path(), &clock, Gather::default());
        let calls = Arc::new(AtomicUsize::new(0));
        let (c, k) = (calls.clone(), clock.clone());
        j.data_sync = Box::new(move |_| {
            c.fetch_add(1, SeqCst);
            k.add(DISK);
            Ok(())
        });
        for i in 0..5u8 {
            j.append(&[i]).unwrap();
            j.sync().unwrap();
            j.sync().unwrap();
        }
        assert_eq!(calls.load(SeqCst), 5, "one disk sync for each record");
        let s = j.state.lock().unwrap();
        assert_eq!((s.gathers, s.cohort, s.mean), (0, 1, Some(DISK)));
    }

    #[test]
    fn a_cohort_that_comes_back_shares_one_disk_sync() {
        let dir = tempfile::tempdir().unwrap();
        let (j, gate, _clock) = after_a_cohort(dir.path(), ALWAYS);
        std::thread::scope(|sc| {
            let a = sc.spawn(|| j.append(b"a").and_then(|_| j.sync()));
            gathering(&j);
            let b = sc.spawn(|| j.append(b"b").and_then(|_| j.sync()));
            waiting(&j, 1);
            assert!(j.state.lock().unwrap().gathering, "2 of 3 records: the wait goes on");
            assert_eq!(gate.calls(), 1);
            // The third record ends the wait.
            let c = sc.spawn(|| j.append(b"c").and_then(|_| j.sync()));
            gate.running();
            assert_eq!(gate.calls(), 2);
            gate.end(Ok(()));
            for t in [a, b, c] {
                t.join().unwrap().unwrap();
            }
        });
        assert_eq!((gate.calls(), durable(&j), gathers(&j)), (2, 4, 1), "one disk sync for 3");
    }

    #[test]
    fn a_cohort_that_does_not_come_back_waits_until_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let (j, gate, clock) = after_a_cohort(dir.path(), ALWAYS);
        std::thread::scope(|sc| {
            let a = sc.spawn(|| j.append(b"a").and_then(|_| j.sync()));
            gathering(&j);
            // 1 ns before the limit after the end of the last sync.
            clock.add(LIMIT - Duration::from_nanos(1));
            let reads = clock.reads();
            wake(&j);
            let until = Instant::now() + BOUND;
            while clock.reads() == reads {
                assert!(Instant::now() < until, "the wait did not read the clock");
                std::thread::yield_now();
            }
            // With the lock, the wait read the time and waits again.
            assert!(j.state.lock().unwrap().gathering, "the sync started before the limit");
            assert_eq!(gate.calls(), 1);
            clock.add(Duration::from_nanos(1));
            wake(&j);
            gate.running();
            gate.end(Ok(()));
            a.join().unwrap().unwrap();
        });
        let s = j.state.lock().unwrap();
        assert_eq!((gate.calls(), s.durable, s.gathers, s.cohort), (2, 2, 1, 1));
    }

    #[test]
    fn a_caller_after_the_limit_does_not_wait() {
        let dir = tempfile::tempdir().unwrap();
        let (j, gate, clock) = after_a_cohort(dir.path(), ALWAYS);
        // The limit counts from the end of the last sync.
        clock.add(LIMIT);
        std::thread::scope(|sc| {
            let a = sc.spawn(|| j.append(b"a").and_then(|_| j.sync()));
            gate.running();
            gate.end(Ok(()));
            a.join().unwrap().unwrap();
        });
        assert_eq!((gate.calls(), gathers(&j)), (2, 0));
    }

    #[test]
    fn a_limit_of_zero_starts_the_sync_at_once() {
        let off = [
            Gather::OFF,
            Gather { divisor: 0, ..ALWAYS },
        ];
        for gather in off {
            let dir = tempfile::tempdir().unwrap();
            let (j, gate, _clock) = after_a_cohort(dir.path(), gather);
            std::thread::scope(|sc| {
                let a = sc.spawn(|| j.append(b"a").and_then(|_| j.sync()));
                gate.running();
                gate.end(Ok(()));
                a.join().unwrap().unwrap();
            });
            assert_eq!((gate.calls(), gathers(&j)), (2, 0));
        }
    }

    #[test]
    fn a_failed_sync_after_a_wait_fails_each_caller() {
        let dir = tempfile::tempdir().unwrap();
        let (j, gate, _clock) = after_a_cohort(dir.path(), ALWAYS);
        std::thread::scope(|sc| {
            let a = sc.spawn(|| j.append(b"a").and_then(|_| j.sync()));
            gathering(&j);
            let b = sc.spawn(|| j.append(b"b").and_then(|_| j.sync()));
            waiting(&j, 1);
            let c = sc.spawn(|| j.append(b"c").and_then(|_| j.sync()));
            gate.running();
            gate.end(fail());
            for t in [a, b, c] {
                assert_eq!(t.join().unwrap().unwrap_err().kind, ErrorKind::Io);
            }
        });
        let s = j.state.lock().unwrap();
        assert!(s.broken && !s.syncing && !s.gathering && s.waiters.is_empty());
        assert_eq!((s.durable, s.cohort, gate.calls()), (1, 0, 2));
    }

    #[test]
    fn a_drop_during_a_wait_makes_the_records_durable() {
        let dir = tempfile::tempdir().unwrap();
        let (j, gate, _clock) = after_a_cohort(dir.path(), ALWAYS);
        std::thread::scope(|sc| {
            let a = sc.spawn(|| j.append(b"a").and_then(|_| j.sync()));
            gathering(&j);
            let b = sc.spawn(|| j.append(b"b").and_then(|_| j.sync()));
            waiting(&j, 1);
            // The new file is durable as a whole: no disk sync after the wait.
            j.drop_before(Lsn(1)).unwrap();
            a.join().unwrap().unwrap();
            b.join().unwrap().unwrap();
        });
        let s = j.state.lock().unwrap();
        assert!(!s.broken && !s.syncing && !s.gathering && s.waiters.is_empty());
        assert_eq!((s.durable, s.gen, s.gathers, gate.calls()), (3, 1, 1, 1));
        drop(s);
        let want: Vec<_> = [(1, b"a"), (2, b"b")].map(|(l, r)| (l, r.to_vec())).into();
        assert_eq!(all(&j), want);
    }

    #[test]
    fn a_failed_drop_during_a_wait_fails_each_caller() {
        let dir = tempfile::tempdir().unwrap();
        let (j, gate, _clock) = after_a_cohort(dir.path(), ALWAYS);
        std::thread::scope(|sc| {
            let a = sc.spawn(|| j.append(b"a").and_then(|_| j.sync()));
            gathering(&j);
            let b = sc.spawn(|| j.append(b"b").and_then(|_| j.sync()));
            waiting(&j, 1);
            // The directory has no place for the new file.
            fs::create_dir(dir.path().join("journal.new")).unwrap();
            j.drop_before(Lsn(1)).unwrap_err();
            for t in [a, b] {
                assert_eq!(t.join().unwrap().unwrap_err().kind, ErrorKind::Io);
            }
        });
        let s = j.state.lock().unwrap();
        assert!(s.broken && !s.syncing && !s.gathering && s.waiters.is_empty());
        assert_eq!(gate.calls(), 1, "no disk sync after the failure");
    }

    /// The default wait turns off after a wait that times out, and on again
    /// after a cohort that comes back in time.
    #[test]
    fn the_wait_is_on_only_after_a_cohort_that_came_back_in_time() {
        let dir = tempfile::tempdir().unwrap();
        // A new journal: no cohort came back yet, so no wait.
        let (j, gate, clock) = after_a_cohort(dir.path(), Gather::default());
        let soon = || j.state.lock().unwrap().soon;
        assert_eq!(soon(), 0);
        let sync = |run: &dyn Fn(), mid: &dyn Fn()| {
            std::thread::scope(|sc| {
                let t = sc.spawn(|| j.sync());
                run();
                gate.running();
                mid();
                clock.add(DISK);
                gate.end(Ok(()));
                t.join().unwrap().unwrap();
            });
        };
        // The cohort of 3 comes back within the limit, during a sync that
        // started at once.
        j.append(b"a").unwrap();
        sync(&|| (), &|| {
            j.append(b"b").unwrap();
            j.append(b"c").unwrap();
        });
        assert_eq!((soon(), gathers(&j), durable(&j)), (1, 0, 2));
        // Now the wait is on. Its cohort (1) does not come back: it times out.
        sync(
            &|| {
                gathering(&j);
                clock.add(LIMIT);
                wake(&j);
            },
            &|| {
                j.append(b"d").unwrap();
            },
        );
        assert_eq!((soon(), gathers(&j), durable(&j)), (0, 1, 4));
        // (a) After the time-out the next sync starts at once: its record
        // came before the end of the last sync, so no record of the cohort
        // came after it. A wait that is on would wait here.
        sync(&|| (), &|| {
            j.append(b"e").unwrap();
        });
        assert_eq!((soon(), gathers(&j), durable(&j)), (1, 1, 5));
        // (b) That cohort came back in time, so the wait is on again.
        sync(
            &|| {
                gathering(&j);
                j.append(b"f").unwrap();
            },
            &|| (),
        );
        assert_eq!((soon(), gathers(&j), durable(&j), gate.calls()), (1, 2, 7, 5));
    }

    #[test]
    fn the_system_clock_waits_for_the_time_that_is_left() {
        let clock = SystemJournalClock::default();
        assert_eq!(clock.wait().slice(LIMIT), LIMIT);
        assert!(clock.now() <= clock.now());
    }

    #[test]
    fn a_drop_survives_a_new_open() {
        let dir = tempfile::tempdir().unwrap();
        let j = FileJournal::open(dir.path()).unwrap();
        for i in 0..4u8 {
            j.append(&vec![i; 70_000]).unwrap();
        }
        j.drop_before(Lsn(2)).unwrap();
        let before = all(&j);
        drop(j);
        let j = FileJournal::open(dir.path()).unwrap();
        assert_eq!(all(&j), before);
        assert_eq!(before.iter().map(|r| r.0).collect::<Vec<_>>(), [2, 3]);
        j.drop_before(Lsn(9)).unwrap();
        drop(j);
        let j = FileJournal::open(dir.path()).unwrap();
        assert_eq!(j.append(b"x").unwrap(), Lsn(9));
    }
}
