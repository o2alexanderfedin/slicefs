//! The write log: segment files on the host disk.
//!
//! A frame holds the position of the record and its bytes. A new session
//! starts a new segment, so it never writes after a torn end.

use crate::files::{FileKey, FileStore, Ns, list_all};
use crate::pack::{MAX_LOG, frame, scan};
use lab_facade::{ErrorKind, Lsn, Result, StoreError};

/// The bytes of a position.
const POS: usize = 8;

/// A segment and the position of its first record.
#[derive(Clone, Copy)]
struct Segment {
    num: u64,
    first: u64,
    len: u64,
}

pub struct Journal {
    segments: Vec<Segment>,
    /// The last segment takes appends.
    open: bool,
    pub next: u64,
    /// The number of the next new segment.
    next_num: u64,
}

fn key(num: u64) -> FileKey {
    FileKey::new(Ns::Segment, num)
}

fn split(body: &[u8]) -> Result<(u64, &[u8])> {
    let (pos, rec) = body
        .split_first_chunk::<POS>()
        .ok_or(StoreError::new(ErrorKind::Corrupt, "journal"))?;
    Ok((u64::from_le_bytes(*pos), rec))
}

impl Journal {
    /// Finds the records after a restart. `own`: the numbers from here on
    /// are for this session. With `keep` every segment is made durable: a
    /// record that the caller sees must not be lost later.
    pub fn open(fs: &dyn FileStore, covered: u64, own: u64, keep: bool) -> Result<Journal> {
        let mut segments = Vec::new();
        let mut next: Option<u64> = None;
        for num in list_all(fs, Ns::Segment)? {
            let (mut first, mut len) = (None, 0);
            if keep {
                fs.seal(key(num))?;
            }
            scan(fs, key(num), &mut |off, n, body| {
                let (pos, _) = split(body)?;
                first.get_or_insert(pos);
                len = off + u64::from(n);
                // A gap is only right below the covered position.
                if next.is_some_and(|p| pos != p) && pos > covered {
                    return Err(StoreError::new(ErrorKind::Corrupt, "journal: gap"));
                }
                next = Some(pos + 1);
                Ok(())
            })?;
            segments.push(Segment {
                num,
                first: first.unwrap_or(next.unwrap_or(covered)),
                len,
            });
        }
        let next = next.unwrap_or(0).max(covered);
        Ok(Journal {
            segments,
            open: false,
            next,
            next_num: own,
        })
    }

    pub fn append(&mut self, fs: &dyn FileStore, rec: &[u8]) -> Result<Lsn> {
        if rec.len() > MAX_LOG {
            return Err(StoreError::new(ErrorKind::Unsupported, "log_append"));
        }
        let mut d = Vec::with_capacity(rec.len() + 32);
        frame(&[&self.next.to_le_bytes(), rec], &mut d);
        let full = fs.info(Ns::Segment).seal_bytes;
        if self.open && self.segments.last().is_some_and(|s| s.len >= full) {
            fs.seal(key(self.segments[self.segments.len() - 1].num))?;
            self.open = false;
        }
        if !self.open {
            self.segments.push(Segment {
                num: self.next_num,
                first: self.next,
                len: 0,
            });
            self.next_num += 1;
            self.open = true;
        }
        let last = self.segments.len() - 1;
        let s = &mut self.segments[last];
        fs.append(key(s.num), &d)?;
        s.len += d.len() as u64;
        let pos = self.next;
        self.next += 1;
        Ok(Lsn(pos))
    }

    /// Takes the segments that only have records below `covered` out of the
    /// list and gives their names.
    pub fn drop_before(&mut self, covered: u64) -> Vec<FileKey> {
        let mut out = Vec::new();
        while let Some(s) = self.segments.first() {
            let end = self.segments.get(1).map_or(self.next, |n| n.first);
            if end > covered {
                break;
            }
            out.push(key(s.num));
            self.segments.remove(0);
        }
        if self.segments.is_empty() {
            self.open = false;
        }
        out
    }

    /// What a replay reads: the names and lengths of the segments, and the
    /// end.
    pub fn view(&self) -> View {
        View {
            segments: self.segments.iter().map(|s| (s.num, s.len)).collect(),
            end: self.next,
        }
    }
}

pub struct View {
    segments: Vec<(u64, u64)>,
    end: u64,
}

impl View {
    /// Gives the records from `covered` on.
    pub fn replay(
        &self,
        fs: &dyn FileStore,
        covered: u64,
        f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut next = covered;
        for (num, len) in &self.segments {
            scan(fs, key(*num), &mut |off, _, body| {
                let (pos, rec) = split(body)?;
                if off >= *len || pos < covered || pos >= self.end {
                    return Ok(());
                }
                if pos != next {
                    return Err(StoreError::new(ErrorKind::Corrupt, "replay: gap"));
                }
                next += 1;
                f(Lsn(pos), rec)
            })?;
        }
        if next < self.end {
            return Err(StoreError::new(
                ErrorKind::Corrupt,
                "replay: the log is short",
            ));
        }
        Ok(())
    }
}
