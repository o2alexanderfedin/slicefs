//! The write log: segment files on the host disk.
//!
//! A segment starts with the number of its log. A host has one log: it is the
//! epoch of the first writer on that disk. The head has one covered position
//! for each log, so a host never uses the position of another one.
//!
//! An open takes the log over. It renames each segment, so that a late write
//! of an older session fails. Then it writes the records that no head covers
//! again, to a new segment, and syncs that: a sync that failed before can
//! have lost them. So there is one segment at least, and only records of it
//! count.

use crate::files::{FileKey, FileStore, Ns, epoch_of, list_all};
use crate::pack::{MAX_LOG, frame, scan};
use lab_facade::{ErrorKind, Lsn, Result, StoreError};
use std::collections::{BTreeMap, BTreeSet};

/// The first byte of a frame, and then a number.
const HEADER: u8 = 0;
const RECORD: u8 = 1;
/// The bytes of one write when an open copies records.
const COPY: usize = 1 << 20;
/// How often an open looks for segments of older sessions.
const CLAIMS: usize = 100;

/// A segment and the position of its first record.
#[derive(Clone, Copy)]
struct Segment {
    num: u64,
    first: u64,
    len: u64,
}

/// The covered position of each log.
pub type Covers = BTreeMap<u64, u64>;

pub struct Journal {
    /// The number of the log.
    pub log: u64,
    /// The last segment takes appends.
    segments: Vec<Segment>,
    pub next: u64,
}

fn key(num: u64) -> FileKey {
    FileKey::new(Ns::Segment, num)
}

fn corrupt(why: &'static str) -> StoreError {
    StoreError::new(ErrorKind::Corrupt, why)
}

/// The kind of a frame, its number, and the rest.
fn split(body: &[u8]) -> Result<(u8, u64, &[u8])> {
    let bad = || corrupt("journal");
    let (kind, rest) = body.split_first().ok_or_else(bad)?;
    let (num, rec) = rest.split_first_chunk::<8>().ok_or_else(bad)?;
    Ok((*kind, u64::from_le_bytes(*num), rec))
}

/// Takes every segment of an older session away from it.
fn claim(fs: &dyn FileStore, epoch: u64, number: &dyn Fn() -> u64) -> Result<BTreeSet<u64>> {
    let mut mine = BTreeSet::new();
    for _ in 0..CLAIMS {
        let mut older = false;
        for num in list_all(fs, Ns::Segment)? {
            if epoch_of(num) > epoch {
                return Err(StoreError::new(ErrorKind::CasConflict, "journal"));
            }
            if epoch_of(num) == epoch {
                mine.insert(num);
                continue;
            }
            older = true;
            let to = number();
            if fs.rename(key(num), key(to))? {
                mine.insert(to);
            }
        }
        if !older {
            return Ok(mine);
        }
    }
    Err(StoreError::new(ErrorKind::Transient, "journal"))
}

/// The log of some segments, and the ones with records, in their order. A
/// segment with no good header was cut by a crash in its open, before anyone
/// used it.
fn order(fs: &dyn FileStore, nums: impl Iterator<Item = u64>) -> Result<Option<(u64, Vec<u64>)>> {
    let mut found = Vec::new();
    for num in nums {
        let (mut log, mut first) = (None, None);
        scan(fs, key(num), &mut |_, _, body| {
            match split(body)? {
                (HEADER, n, _) => log = log.or(Some(n)),
                (_, pos, _) => first = first.or(Some(pos)),
            }
            Ok(())
        })?;
        if let Some(log) = log {
            found.push((first, num, log));
        }
    }
    // Two first writers at once: the fenced one has no record.
    let newest = found.iter().max_by_key(|(f, num, _)| (f.is_some(), *num));
    let Some(log) = newest.map(|f| f.2) else {
        return Ok(None);
    };
    found.retain(|(first, _, l)| first.is_some() && *l == log);
    found.sort_unstable();
    Ok(Some((log, found.into_iter().map(|f| f.1).collect())))
}

/// Gets the position of a record, the record, and the body of its frame.
type RecordSink<'a> = dyn FnMut(u64, &[u8], &[u8]) -> Result<()> + 'a;

/// Gives the records from `next` on. A record can be in two segments, when a
/// crash came while an open copied it.
fn records(fs: &dyn FileStore, nums: &[u64], mut next: u64, f: &mut RecordSink<'_>) -> Result<u64> {
    for num in nums {
        scan(fs, key(*num), &mut |_, _, body| {
            let (kind, pos, rec) = split(body)?;
            if kind != RECORD || pos < next {
                return Ok(());
            }
            if pos > next {
                return Err(corrupt("journal: gap"));
            }
            next += 1;
            f(pos, rec, body)
        })?;
    }
    Ok(next)
}

impl Journal {
    /// The log of a session that has none.
    pub fn none() -> Journal {
        Journal {
            log: 0,
            segments: Vec::new(),
            next: 0,
        }
    }

    /// Takes the log of this host over for a Writer.
    pub fn open(
        fs: &dyn FileStore,
        epoch: u64,
        covers: &Covers,
        number: &dyn Fn() -> u64,
    ) -> Result<Journal> {
        let old = claim(fs, epoch, number)?;
        let (log, nums) = order(fs, old.iter().copied())?.unwrap_or((epoch, Vec::new()));
        let covered = covers.get(&log).copied().unwrap_or(0);
        let mut j = Journal {
            log,
            segments: Vec::new(),
            next: covered,
        };
        j.start(fs, number)?;
        let mut buf = Vec::new();
        let mut count = 0;
        records(fs, &nums, covered, &mut |_, _, body| {
            frame(&[body], &mut buf);
            count += 1;
            if buf.len() >= COPY {
                j.write(fs, &buf, count, number)?;
                (count, buf) = (0, Vec::new());
            }
            Ok(())
        })?;
        j.write(fs, &buf, count, number)?;
        fs.barrier(Ns::Segment)?;
        let old: Vec<FileKey> = old.into_iter().map(key).collect();
        fs.remove(&old)?;
        Ok(j)
    }

    /// Starts a segment.
    fn start(&mut self, fs: &dyn FileStore, number: &dyn Fn() -> u64) -> Result<()> {
        let mut d = Vec::new();
        frame(&[&[HEADER], &self.log.to_le_bytes()], &mut d);
        let num = number();
        fs.append(key(num), &d)?;
        self.segments.push(Segment {
            num,
            first: self.next,
            len: d.len() as u64,
        });
        Ok(())
    }

    /// Makes room for records in the last segment.
    fn room(&mut self, fs: &dyn FileStore, number: &dyn Fn() -> u64) -> Result<()> {
        let full = fs.info(Ns::Segment).seal_bytes;
        match self.segments.last() {
            Some(s) if s.len < full => Ok(()),
            Some(s) => {
                fs.seal(key(s.num))?;
                self.start(fs, number)
            }
            None => self.start(fs, number),
        }
    }

    fn write(
        &mut self,
        fs: &dyn FileStore,
        d: &[u8],
        count: u64,
        number: &dyn Fn() -> u64,
    ) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        self.room(fs, number)?;
        if let Some(s) = self.segments.last_mut() {
            fs.append(key(s.num), d)?;
            s.len += d.len() as u64;
        }
        self.next += count;
        Ok(())
    }

    /// Adds a record. The fence comes after the segment is there: a newer
    /// session that opened before the fence stops this call, and one that
    /// opens after it finds the segment and takes it away. Then the write
    /// fails, or the newer session sees the record.
    pub fn append(
        &mut self,
        fs: &dyn FileStore,
        rec: &[u8],
        number: &dyn Fn() -> u64,
        fence: &dyn Fn() -> Result<()>,
    ) -> Result<Lsn> {
        if rec.len() > MAX_LOG {
            return Err(StoreError::new(ErrorKind::Unsupported, "log_append"));
        }
        let mut d = Vec::with_capacity(rec.len() + 32);
        frame(&[&[RECORD], &self.next.to_le_bytes(), rec], &mut d);
        self.room(fs, number)?;
        fence()?;
        let pos = self.next;
        self.write(fs, &d, 1, number)?;
        Ok(Lsn(pos))
    }

    /// Takes the segments that only have records below `covered` out of the
    /// list and gives their names. The last one stays: it has the number of
    /// the log.
    pub fn drop_before(&mut self, covered: u64) -> Vec<FileKey> {
        let mut out = Vec::new();
        while self.segments.len() > 1 && self.segments[1].first <= covered {
            out.push(key(self.segments.remove(0).num));
        }
        out
    }

    /// What a replay of the Writer reads.
    pub fn view(&self, covers: &Covers) -> View {
        View {
            nums: self.segments.iter().map(|s| s.num).collect(),
            covered: covers.get(&self.log).copied().unwrap_or(0),
            end: Some(self.next),
        }
    }
}

pub struct View {
    nums: Vec<u64>,
    covered: u64,
    /// A Reader takes what is there.
    end: Option<u64>,
}

impl View {
    /// What a replay of a Reader reads.
    pub fn of_reader(fs: &dyn FileStore, covers: &Covers) -> Result<View> {
        let nums = list_all(fs, Ns::Segment)?;
        let found = order(fs, nums.into_iter())?;
        let (log, nums) = found.unwrap_or((0, Vec::new()));
        Ok(View {
            nums,
            covered: covers.get(&log).copied().unwrap_or(0),
            end: None,
        })
    }

    pub fn replay(
        &self,
        fs: &dyn FileStore,
        f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let end = self.end.unwrap_or(u64::MAX);
        let next = records(fs, &self.nums, self.covered, &mut |pos, rec, _| {
            if pos < end { f(Lsn(pos), rec) } else { Ok(()) }
        })?;
        if self.end.is_some_and(|end| next < end) {
            return Err(corrupt("replay: the log is short"));
        }
        Ok(())
    }
}
