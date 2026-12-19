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
//! - One process at a time has the journal.

use crate::error::io_err;
use crate::local::{make_dir_with, FileSync};
use crate::{ErrorKind, Journal, Lsn, Result, StoreError};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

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
    /// The records below this position are durable.
    durable: u64,
    /// One more each time `drop_before` puts a new file in place.
    gen: u64,
    /// True while a disk sync runs.
    syncing: bool,
    /// The `sync` calls that wait for a disk sync.
    waiting: usize,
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
            _lock: lock,
            state: Mutex::new(State {
                file: Arc::new(file),
                floor,
                next,
                end,
                broken: false,
                durable: next,
                gen: 0,
                syncing: false,
                waiting: 0,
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
        f(&mut s).map_err(io_err(op))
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
            let wrote = s
                .file
                .write_all_at(&head(s.next, rec), s.end)
                .and_then(|()| s.file.write_all_at(rec, at));
            if let Err(e) = wrote {
                // A part of the record can be there.
                s.broken = s.file.set_len(s.end).is_err();
                return Err(e);
            }
            s.end = at + rec.len() as u64;
            s.next += 1;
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
            s.waiting += 1;
            s = self.synced.wait(s).unwrap();
            s.waiting -= 1;
        }
        // A disk sync covers only the records that are in the file now.
        s.syncing = true;
        let (file, next, gen) = (s.file.clone(), s.next, s.gen);
        drop(s);
        let guard = PanicGuard(self);
        let done = (self.data_sync)(&file);
        std::mem::forget(guard);
        let mut s = self.state.lock().unwrap();
        s.syncing = false;
        // After a new file came in place, the result is of a file that is
        // not in use. The new file holds all records, and it is durable.
        if s.gen == gen {
            match &done {
                Ok(()) => s.durable = s.durable.max(next),
                // The system can have dropped the bytes, and a later sync
                // does not show that.
                Err(_) => s.broken = true,
            }
        }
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

    fn quick(dir: &Path) -> FileJournal {
        FileJournal::open_with(dir, FileSync::Skip).unwrap()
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
        while j.state.lock().unwrap().waiting != n {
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
        assert!(s.broken && !s.syncing && s.waiting == 0);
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
    /// of `sync`, the last record of the caller is durable.
    fn stress(seed: u64, threads: u64, steps: usize) {
        let dir = tempfile::tempdir().unwrap();
        let mut j = quick(dir.path());
        let disk = Arc::new(AtomicUsize::new(0));
        let d = disk.clone();
        let mixer = AtomicU64::new(seed | 1);
        j.data_sync = Box::new(move |_| {
            d.fetch_add(1, SeqCst);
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
        assert!(!s.broken && !s.syncing && s.waiting == 0, "seed {seed}");
    }

    #[test]
    fn stress_with_a_fixed_seed() {
        stress(0x716, 8, 2000);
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
