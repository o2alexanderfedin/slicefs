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
//! - One process at a time has the journal.

use crate::error::io_err;
use crate::local::{make_dir_with, FileSync};
use crate::{ErrorKind, Journal, Lsn, Result, StoreError};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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
}

/// The journal of a directory.
pub struct FileJournal {
    dir: PathBuf,
    /// How the journal makes its file durable.
    sync: FileSync,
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
            _lock: lock,
            state: Mutex::new(State {
                file: Arc::new(file),
                floor,
                next,
                end,
                broken: false,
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
        self.change("sync", |s| {
            let done = self.sync.data(&s.file);
            // The system can have dropped the bytes, and a later sync does
            // not show that.
            s.broken = done.is_err();
            done
        })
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
            *s = State {
                file: Arc::new(file),
                floor: l.0,
                next: s.next.max(l.0),
                end: START + (s.end - off),
                broken: false,
            };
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
