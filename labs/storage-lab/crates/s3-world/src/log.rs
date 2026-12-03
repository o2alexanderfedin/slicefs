//! The log: one append file in the local directory of the host.
//!
//! The file starts with a magic text, the floor (the position of the first
//! record) and a CRC. Then come the records, each with its length, a CRC and
//! its position. The positions are numbers with no gap.
//!
//! - A crash can leave a part of the last record. The next open cuts it off.
//!   A wrong record with more bytes after it is Corrupt, and nothing is cut.
//! - `drop_before` copies what stays to a new file and renames it.
//! - After a failed sync, and when it is not clear which file is the log,
//!   every call fails until `World::crash` or a new process.
//! - One process at a time has the log.

use crate::{S3World, io};
use lab_facade::{ErrorKind, LogSpace, Lsn, Result, StoreError, names};
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAGIC: &[u8; 8] = b"lablog01";
/// The bytes before the first record: magic, floor, CRC.
const START: u64 = 20;
/// The bytes before the data of a record: length, CRC, position.
const HEAD: u64 = 16;
/// The most bytes of a record.
const MAX_RECORD: usize = 16 << 20;
/// The bytes that a copy holds.
const WINDOW: usize = 64 << 10;

struct Open {
    file: File,
    /// Held while the log is open.
    _lock: File,
    floor: u64,
    /// The position of the next record.
    next: u64,
    /// The end of the last record.
    end: u64,
    /// Each new file has a new number.
    generation: u64,
    broken: bool,
}

pub(crate) struct Log {
    dir: PathBuf,
    open: Mutex<Option<Open>>,
}

/// A record that was found.
struct Found {
    lsn: u64,
    data: Vec<u8>,
    /// Where the next look starts: the number of the file and the offset.
    after: (u64, u64),
}

fn word(b: &[u8]) -> u64 {
    let mut w = [0; 8];
    w[..b.len()].copy_from_slice(b);
    u64::from_le_bytes(w)
}

fn crc(len: &[u8], lsn: &[u8], data: &[u8]) -> u32 {
    crc32c::crc32c_append(crc32c::crc32c_append(crc32c::crc32c(len), lsn), data)
}

/// The start of a file.
fn start(floor: u64) -> [u8; START as usize] {
    let mut b = [0; START as usize];
    b[..8].copy_from_slice(MAGIC);
    b[8..16].copy_from_slice(&floor.to_le_bytes());
    let c = crc32c::crc32c(&b[..16]);
    b[16..].copy_from_slice(&c.to_le_bytes());
    b
}

/// The head of a record. Only `fits` checks it.
struct Head([u8; HEAD as usize]);

impl Head {
    fn at(file: &File, off: u64) -> std::io::Result<Head> {
        let mut b = [0; HEAD as usize];
        file.read_exact_at(&mut b, off)?;
        Ok(Head(b))
    }

    fn len(&self) -> u64 {
        word(&self.0[..4])
    }

    fn lsn(&self) -> u64 {
        word(&self.0[8..])
    }

    fn fits(&self, data: &[u8]) -> bool {
        word(&self.0[4..8]) == u64::from(crc(&self.0[..4], &self.0[8..], data))
    }
}

fn corrupt(op: &'static str, why: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Corrupt, op, why)
}

fn write_error(op: &'static str) -> impl Fn(std::io::Error) -> StoreError {
    move |e| {
        let kind = match e.kind() {
            std::io::ErrorKind::StorageFull => ErrorKind::NoSpace,
            _ => ErrorKind::Io,
        };
        StoreError::with(kind, op, e)
    }
}

fn open_file(dir: &Path, op: &'static str) -> Result<File> {
    File::options()
        .read(true)
        .write(true)
        .open(dir.join("log"))
        .map_err(io(op))
}

/// Writes a whole new file under another name: the floor, and the bytes of an
/// older file from one offset to another.
fn write_new(
    dir: &Path,
    floor: u64,
    from: Option<(&File, u64, u64)>,
    op: &'static str,
) -> Result<()> {
    let file = File::create(dir.join("log.new")).map_err(write_error(op))?;
    file.write_all_at(&start(floor), 0)
        .map_err(write_error(op))?;
    if let Some((old, mut at, end)) = from {
        let mut to = START;
        let mut buf = vec![0; WINDOW];
        while at < end {
            let n = (end - at).min(WINDOW as u64) as usize;
            old.read_exact_at(&mut buf[..n], at).map_err(io(op))?;
            file.write_all_at(&buf[..n], to).map_err(write_error(op))?;
            at += n as u64;
            to += n as u64;
        }
    }
    file.sync_all().map_err(write_error(op))
}

/// Gives the new file its name.
fn publish(dir: &Path, op: &'static str) -> Result<()> {
    fs::rename(dir.join("log.new"), dir.join("log")).map_err(io(op))?;
    File::open(dir).and_then(|d| d.sync_all()).map_err(io(op))
}

impl Open {
    fn load(dir: &Path, op: &'static str) -> Result<Open> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("log.lock"))
            .map_err(io(op))?;
        lock.try_lock()
            .map_err(|_| StoreError::with(ErrorKind::Io, op, "the log is in use"))?;
        if !dir.join("log").try_exists().map_err(io(op))? {
            write_new(dir, 0, None, op)?;
            publish(dir, op)?;
        }
        let file = open_file(dir, op)?;
        let len = file.metadata().map_err(io(op))?.len();
        if len < START {
            return Err(corrupt(op, "the log has no start"));
        }
        let mut b = [0; START as usize];
        file.read_exact_at(&mut b, 0).map_err(io(op))?;
        let floor = word(&b[8..16]);
        if b != start(floor) {
            return Err(corrupt(op, "the start of the log is wrong"));
        }
        let mut log = Open {
            file,
            _lock: lock,
            floor,
            next: floor,
            end: START,
            generation: 0,
            broken: false,
        };
        let mut data = Vec::new();
        while log.end + HEAD <= len {
            let head = Head::at(&log.file, log.end).map_err(io(op))?;
            let end = log.end + HEAD + head.len();
            if end > len || head.len() > MAX_RECORD as u64 {
                break;
            }
            data.resize(head.len() as usize, 0);
            log.file
                .read_exact_at(&mut data, log.end + HEAD)
                .map_err(io(op))?;
            if head.lsn() != log.next || !head.fits(&data) {
                if end == len {
                    break;
                }
                return Err(corrupt(op, "a wrong record is not the last one"));
            }
            log.end = end;
            log.next += 1;
        }
        if log.end < len {
            log.file.set_len(log.end).map_err(io(op))?;
        }
        // What a reader sees now must not go away later.
        log.file.sync_all().map_err(io(op))?;
        Ok(log)
    }
}

impl Log {
    pub fn new(dir: &Path) -> Log {
        Log {
            dir: dir.to_path_buf(),
            open: Mutex::new(None),
        }
    }

    pub fn close(&self) {
        *self.open.lock().unwrap() = None;
    }

    /// Runs `f` on the log. The first call opens it.
    fn with<T>(&self, op: &'static str, f: impl FnOnce(&mut Open) -> Result<T>) -> Result<T> {
        let mut open = self.open.lock().unwrap();
        let log = match &mut *open {
            Some(log) => log,
            none => none.insert(Open::load(&self.dir, op)?),
        };
        if log.broken {
            return Err(StoreError::with(ErrorKind::Io, op, "the log is broken"));
        }
        f(log)
    }

    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        let op = "append";
        if rec.len() > MAX_RECORD {
            return Err(StoreError::with(
                ErrorKind::Unsupported,
                op,
                "the record is too large",
            ));
        }
        self.with(op, |log| {
            let len = (rec.len() as u32).to_le_bytes();
            let lsn = log.next.to_le_bytes();
            let mut b = Vec::with_capacity(HEAD as usize + rec.len());
            b.extend_from_slice(&len);
            b.extend_from_slice(&crc(&len, &lsn, rec).to_le_bytes());
            b.extend_from_slice(&lsn);
            b.extend_from_slice(rec);
            if let Err(e) = log.file.write_all_at(&b, log.end) {
                // A part of the record can be there.
                log.broken = log.file.set_len(log.end).is_err();
                return Err(write_error(op)(e));
            }
            log.end += b.len() as u64;
            log.next += 1;
            Ok(Lsn(log.next - 1))
        })
    }

    fn sync(&self) -> Result<()> {
        self.with("sync", |log| {
            let synced = log.file.sync_data();
            // The system can have dropped the bytes. A later sync would not
            // show that.
            log.broken = synced.is_err();
            synced.map_err(io("sync"))
        })
    }

    /// The first record at or after a position. `after` is where an earlier
    /// look ended.
    fn find(
        &self,
        op: &'static str,
        from: u64,
        after: Option<(u64, u64)>,
    ) -> Result<Option<Found>> {
        self.with(op, |log| {
            let mut off = match after {
                Some((generation, off)) if generation == log.generation => off,
                _ => START,
            };
            while off < log.end {
                let head = Head::at(&log.file, off).map_err(io(op))?;
                let end = off + HEAD + head.len();
                if head.len() > MAX_RECORD as u64 || end > log.end {
                    return Err(corrupt(op, "the length of a record is wrong"));
                }
                if head.lsn() >= from {
                    let mut data = vec![0; head.len() as usize];
                    log.file
                        .read_exact_at(&mut data, off + HEAD)
                        .map_err(io(op))?;
                    if !head.fits(&data) {
                        return Err(corrupt(op, "a record is wrong"));
                    }
                    return Ok(Some(Found {
                        lsn: head.lsn(),
                        data,
                        after: (log.generation, end),
                    }));
                }
                off = end;
            }
            Ok(None)
        })
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        let op = "drop_before";
        self.with(op, |log| {
            if l.0 <= log.floor {
                return Ok(());
            }
            // Where the records that stay begin.
            let mut off = if l.0 >= log.next { log.end } else { START };
            while off < log.end {
                let head = Head::at(&log.file, off).map_err(io(op))?;
                if head.lsn() >= l.0 {
                    break;
                }
                off += HEAD + head.len();
            }
            if off > log.end {
                return Err(corrupt(op, "the length of a record is wrong"));
            }
            write_new(&self.dir, l.0, Some((&log.file, off, log.end)), op)?;
            // After an error here the name can be of either file.
            log.broken = true;
            publish(&self.dir, op)?;
            log.file = open_file(&self.dir, op)?;
            log.broken = false;
            log.end = START + (log.end - off);
            log.floor = l.0;
            log.next = log.next.max(l.0);
            log.generation += 1;
            Ok(())
        })
    }
}

impl LogSpace for S3World {
    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        let lsn = self.log.append(rec)?;
        self.count_written(rec.len());
        Ok(lsn)
    }

    fn sync(&self) -> Result<()> {
        self.meter.add(names::SYNCS, 1);
        self.log.sync()
    }

    /// Holds one record at a time. `f` runs with no lock.
    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        let (mut from, mut after) = (from.0, None);
        while let Some(r) = self.log.find("read", from, after)? {
            self.count_read(r.data.len());
            if !f(Lsn(r.lsn), &r.data)? {
                break;
            }
            (from, after) = (r.lsn + 1, Some(r.after));
        }
        Ok(())
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        self.log.drop_before(l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(log: &Log, from: u64) -> Result<Vec<(u64, Vec<u8>)>> {
        let (mut out, mut from, mut after) = (Vec::new(), from, None);
        while let Some(r) = log.find("read", from, after)? {
            (from, after) = (r.lsn + 1, Some(r.after));
            out.push((r.lsn, r.data));
        }
        Ok(out)
    }

    fn rec(n: u64) -> Vec<u8> {
        vec![n as u8; n as usize * 100]
    }

    fn want(range: std::ops::Range<u64>) -> Vec<(u64, Vec<u8>)> {
        range.map(|n| (n, rec(n))).collect()
    }

    /// A log with the records 0 to 4. The first one is empty.
    fn five() -> (tempfile::TempDir, Log) {
        let dir = tempfile::tempdir().unwrap();
        let log = Log::new(dir.path());
        for n in 0..5 {
            assert_eq!(log.append(&rec(n)).unwrap(), Lsn(n));
        }
        log.sync().unwrap();
        (dir, log)
    }

    #[test]
    fn records_come_back_after_a_crash() {
        let (dir, log) = five();
        assert_eq!(all(&log, 0).unwrap(), want(0..5));
        assert_eq!(all(&log, 3).unwrap(), want(3..5));
        assert!(all(&log, 5).unwrap().is_empty());
        log.close();
        assert_eq!(all(&log, 0).unwrap(), want(0..5));
        assert_eq!(log.append(&rec(5)).unwrap(), Lsn(5));
        drop(log);
        assert_eq!(all(&Log::new(dir.path()), 0).unwrap(), want(0..6));
    }

    #[test]
    fn a_crash_in_the_middle_of_a_record_loses_only_that_record() {
        let (dir, log) = five();
        log.close();
        let path = dir.path().join("log");
        let whole = fs::read(&path).unwrap();
        // The last record has 416 bytes. The cuts are in its data and in its
        // head.
        for cut in [1, 200, 400, 401, 415, 416] {
            fs::write(&path, &whole[..whole.len() - cut]).unwrap();
            assert_eq!(all(&log, 0).unwrap(), want(0..4), "cut {cut}");
            assert_eq!(log.append(&rec(4)).unwrap(), Lsn(4));
            log.close();
            assert_eq!(all(&log, 0).unwrap(), want(0..5), "cut {cut}");
            log.close();
        }
        // The length is there, but a byte of the data is not.
        let mut torn = whole;
        *torn.last_mut().unwrap() ^= 1;
        fs::write(&path, &torn).unwrap();
        assert_eq!(all(&log, 0).unwrap(), want(0..4));
        // Nothing of the torn record stays, so nothing can come back.
        let len = fs::metadata(&path).unwrap().len();
        assert_eq!(len as usize, torn.len() - 416);
    }

    #[test]
    fn a_wrong_record_in_the_middle_is_not_cut() {
        let (dir, log) = five();
        log.close();
        let path = dir.path().join("log");
        let mut b = fs::read(&path).unwrap();
        // In the data of record 1. Record 0 has only a head.
        b[(START + HEAD + HEAD + 5) as usize] ^= 1;
        fs::write(&path, &b).unwrap();
        assert_eq!(all(&log, 0).unwrap_err().kind, ErrorKind::Corrupt);
        assert_eq!(fs::read(&path).unwrap(), b);
        // In the floor.
        b[10] ^= 1;
        fs::write(&path, &b).unwrap();
        assert_eq!(all(&log, 0).unwrap_err().kind, ErrorKind::Corrupt);
    }

    #[test]
    fn damage_while_the_log_is_open_is_found() {
        let (dir, log) = five();
        let file = open_file(dir.path(), "t").unwrap();
        file.write_all_at(b"x", START + 2 * HEAD + 50).unwrap();
        assert_eq!(all(&log, 1).unwrap_err().kind, ErrorKind::Corrupt);
    }

    #[test]
    fn a_drop_frees_the_file_and_holds_after_a_crash() {
        let (dir, log) = five();
        let len = || fs::metadata(dir.path().join("log")).unwrap().len();
        let before = len();
        log.drop_before(Lsn(3)).unwrap();
        assert!(len() < before);
        assert_eq!(all(&log, 0).unwrap(), want(3..5));
        log.drop_before(Lsn(1)).unwrap();
        log.close();
        assert_eq!(all(&log, 0).unwrap(), want(3..5));
        // Past the end: no later record is below.
        log.drop_before(Lsn(9)).unwrap();
        assert!(all(&log, 0).unwrap().is_empty());
        assert_eq!(len(), START);
        assert_eq!(log.append(&rec(9)).unwrap(), Lsn(9));
        log.drop_before(Lsn(20)).unwrap();
        log.close();
        assert_eq!(log.append(&rec(20)).unwrap(), Lsn(20));
        assert_eq!(all(&log, 0).unwrap(), want(20..21));
    }

    #[test]
    fn a_reader_goes_on_after_a_drop() {
        let (_dir, log) = five();
        let first = log.find("read", 0, None).unwrap().unwrap();
        assert_eq!(first.lsn, 0);
        log.drop_before(Lsn(2)).unwrap();
        let next = log.find("read", 1, Some(first.after)).unwrap().unwrap();
        assert_eq!((next.lsn, next.data), (2, rec(2)));
    }

    #[test]
    fn a_half_made_file_is_not_used() {
        let (dir, log) = five();
        log.close();
        fs::write(dir.path().join("log.new"), b"half").unwrap();
        assert_eq!(all(&log, 0).unwrap(), want(0..5));
        log.drop_before(Lsn(4)).unwrap();
        assert_eq!(all(&log, 0).unwrap(), want(4..5));
    }

    #[test]
    fn one_at_a_time_has_the_log() {
        let (dir, log) = five();
        let other = Log::new(dir.path());
        assert_eq!(other.append(b"x").unwrap_err().kind, ErrorKind::Io);
        log.close();
        assert_eq!(other.append(b"x").unwrap(), Lsn(5));
    }

    #[test]
    fn a_record_that_is_too_large_is_refused() {
        let (_dir, log) = five();
        let e = log.append(&vec![0; MAX_RECORD + 1]).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Unsupported);
        assert_eq!(all(&log, 0).unwrap(), want(0..5));
    }
}
