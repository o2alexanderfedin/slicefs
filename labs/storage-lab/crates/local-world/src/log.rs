//! The log space.
//!
//! The records are in segment files. The name of a segment is the position
//! of its first record. A position is the number of a record. When a segment
//! is full it is synced, and only then the next one gets its name. So only
//! the last segment can have a torn tail.
//!
//! A record has a checksum over its header and one over its payload. The
//! header also says up to which position the log was synced. The open reads
//! the last segment. At a record that is wrong it looks for a later record
//! which says that the wrong one was synced. If there is one, the open gives
//! Corrupt. If not, this is the torn tail of a crash, and the open cuts it.
//! So damage of a synced record in the last segment is taken for a torn tail
//! when no record came after that sync.
//!
//! The file `floor` has the position of `drop_before`. A dropped record costs
//! space until its whole segment is dropped.

use crate::disk::{Cx, Synced, check_sum, io_err, missing, read_full};
use crate::name::last;
use lab_facade::{ErrorKind, LogSpace, Lsn, Result, StoreError, names};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const MAGIC: &[u8; 8] = b"LWSEG001";
const SALT: usize = 16;
/// The bytes before the first record of a segment.
const START: u64 = (8 + SALT + 8 + 8) as u64;
const REC: &[u8; 4] = b"LWR1";
/// The bytes of the header of a record.
const HEAD: usize = 4 + 4 + 8 + 8 + 8 + 8;
/// The largest record.
pub(crate) const MAX_RECORD: usize = 64 << 20;
/// A segment of this length is full.
const SEGMENT: u64 = 8 << 20;
/// The bytes that a read takes from the file at one time, or one record.
const CHUNK: usize = 64 << 10;

/// A segment that is open.
#[derive(Clone)]
struct Segment {
    file: Arc<Synced>,
    salt: [u8; SALT],
}

struct State {
    /// The first positions of all segments, in order.
    firsts: Vec<u64>,
    /// The last segment. `None`: the next append makes one.
    last: Option<Segment>,
    /// The bytes of the last segment.
    end: u64,
    /// The position of the next record.
    next: u64,
    /// Every record below is durable.
    synced: u64,
    /// Every record below is dropped.
    floor: u64,
    /// The end of the last segment is not known.
    failed: bool,
}

pub(crate) struct Log {
    dir: PathBuf,
    names: Synced,
    state: Mutex<State>,
    /// One sync at a time. The others wait, and then often have no work.
    syncing: Mutex<()>,
    /// One drop at a time.
    dropping: Mutex<()>,
}

/// The header of a record.
struct Head {
    len: usize,
    at: u64,
    synced: u64,
    payload: [u8; 8],
}

impl Head {
    fn encode(&self, salt: &[u8; SALT]) -> [u8; HEAD] {
        let mut h = [0; HEAD];
        h[..4].copy_from_slice(REC);
        h[4..8].copy_from_slice(&(self.len as u32).to_le_bytes());
        h[8..16].copy_from_slice(&self.at.to_le_bytes());
        h[16..24].copy_from_slice(&self.synced.to_le_bytes());
        h[24..32].copy_from_slice(&self.payload);
        let sum = check_sum(&[salt, &h[..32]]);
        h[32..].copy_from_slice(&sum);
        h
    }

    fn decode(h: &[u8], salt: &[u8; SALT]) -> Option<Head> {
        if h.len() != HEAD || h[..4] != *REC || check_sum(&[salt, &h[..32]]) != h[32..] {
            return None;
        }
        let number = |a: usize| u64::from_le_bytes(h[a..a + 8].try_into().expect("8 bytes"));
        let len = u32::from_le_bytes(h[4..8].try_into().expect("4 bytes")) as usize;
        Some(Head {
            len,
            at: number(8),
            synced: number(16),
            payload: h[24..32].try_into().expect("8 bytes"),
        })
        .filter(|h| h.len <= MAX_RECORD)
    }
}

fn segment_name(first: u64) -> String {
    format!("{first:020}")
}

fn corrupt(why: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Corrupt, "log", why)
}

fn segment_start(salt: &[u8; SALT], first: u64) -> Vec<u8> {
    let mut h = MAGIC.to_vec();
    h.extend(salt);
    h.extend(first.to_le_bytes());
    h.extend(check_sum(&[&h]));
    h
}

/// The salt of a segment.
fn read_start(f: &File, first: u64) -> Result<[u8; SALT]> {
    let mut h = [0; START as usize];
    let n = read_full(f, 0, &mut h).map_err(io_err("log"))?;
    let salt: [u8; SALT] = h[8..8 + SALT].try_into().expect("16 bytes");
    if n < h.len() || segment_start(&salt, first) != h {
        return Err(corrupt("the start of a segment is wrong"));
    }
    Ok(salt)
}

/// Reads a segment in order with one small buffer.
struct Reader {
    file: Arc<Synced>,
    salt: [u8; SALT],
    /// The position and the offset of the next record.
    at: u64,
    off: u64,
    buf: Vec<u8>,
    /// Where the buffer starts in the file.
    buf_off: u64,
}

impl Reader {
    fn new(s: Segment, first: u64) -> Self {
        Reader {
            file: s.file,
            salt: s.salt,
            at: first,
            off: START,
            buf: Vec::new(),
            buf_off: 0,
        }
    }

    /// `len` bytes at `off`, or `None` when they go past `end`.
    fn bytes(&mut self, off: u64, len: usize, end: u64) -> io::Result<Option<&[u8]>> {
        if off.checked_add(len as u64).is_none_or(|e| e > end) {
            return Ok(None);
        }
        let have = self.buf_off..self.buf_off + self.buf.len() as u64;
        if !(have.contains(&off) && off + len as u64 <= have.end) {
            let n = (end - off).min(len.max(CHUNK) as u64) as usize;
            self.buf.resize(n, 0);
            self.buf.shrink_to(CHUNK);
            self.buf_off = off;
            if read_full(&self.file.file, off, &mut self.buf)? < n {
                self.buf.clear();
                return Ok(None);
            }
        }
        let a = (off - self.buf_off) as usize;
        Ok(Some(&self.buf[a..a + len]))
    }

    /// Steps over the next record and gives its payload, or `None` when the
    /// record is not whole and right. `look` false: the payload is not read.
    fn next(&mut self, end: u64, look: bool) -> io::Result<Option<&[u8]>> {
        let (salt, off) = (self.salt, self.off);
        let Some(head) = self.bytes(off, HEAD, end)? else {
            return Ok(None);
        };
        let Some(head) = Head::decode(head, &salt).filter(|h| h.at == self.at) else {
            return Ok(None);
        };
        let body = off + HEAD as u64;
        let after = body + head.len as u64;
        if after > end {
            return Ok(None);
        }
        if look {
            let Some(data) = self.bytes(body, head.len, end)? else {
                return Ok(None);
            };
            if check_sum(&[data]) != head.payload {
                return Ok(None);
            }
        }
        self.off = after;
        self.at += 1;
        if !look {
            return Ok(Some(&[]));
        }
        self.bytes(body, head.len, end)
    }

    /// True when a record from `self.off` on says that the record `self.at`
    /// was synced.
    fn was_synced(&mut self, end: u64) -> io::Result<bool> {
        let (salt, at) = (self.salt, self.at);
        let mut off = self.off;
        while let Some(n) = end.checked_sub(off).filter(|n| *n >= HEAD as u64) {
            let n = n.min(CHUNK as u64) as usize;
            let Some(part) = self.bytes(off, n, end)? else {
                return Ok(false);
            };
            for w in part.windows(HEAD) {
                if w[..4] == *REC && Head::decode(w, &salt).is_some_and(|h| h.synced > at) {
                    return Ok(true);
                }
            }
            off += (n - HEAD + 1) as u64;
        }
        Ok(false)
    }
}

impl Log {
    /// Opens the log and cuts a torn tail.
    pub fn open(cx: Cx<'_>, dir: PathBuf) -> Result<Self> {
        let io = io_err("log");
        let floor = match fs::read(dir.join("floor")) {
            Err(e) if missing(&e) => 0,
            Err(e) => return Err(io(e)),
            Ok(b) => {
                let at = b
                    .first_chunk::<8>()
                    .filter(|at| b[8..] == check_sum(&[*at]));
                u64::from_le_bytes(*at.ok_or_else(|| corrupt("the floor file is wrong"))?)
            }
        };
        let mut firsts = Vec::new();
        for e in fs::read_dir(&dir).map_err(&io)? {
            let path = e.map_err(&io)?.path();
            let name = last(&path);
            firsts.extend(name.parse().ok().filter(|f| segment_name(*f) == name));
        }
        firsts.sort_unstable();
        let mut state = State {
            firsts,
            last: None,
            end: 0,
            next: floor,
            synced: floor,
            floor,
            failed: false,
        };
        let log = Log {
            names: Synced::dir(&dir).map_err(&io)?,
            dir,
            state: Mutex::new(State {
                firsts: Vec::new(),
                last: None,
                ..state
            }),
            syncing: Mutex::new(()),
            dropping: Mutex::new(()),
        };
        log.purge(&mut state, false).map_err(&io)?;
        if let Some(first) = state.firsts.last().copied() {
            if state.firsts[0] > floor {
                return Err(corrupt("a segment is missing"));
            }
            let seg = log.segment(first)?;
            let end = seg.file.file.metadata().map_err(&io)?.len();
            let mut r = Reader::new(seg.clone(), first);
            while {
                let look = r.at >= floor;
                r.next(end, look).map_err(&io)?.is_some()
            } {}
            if r.off < end {
                if r.was_synced(end).map_err(&io)? {
                    return Err(corrupt("a record that was synced is wrong"));
                }
                seg.file.file.set_len(r.off).map_err(&io)?;
            }
            // What is there now is what the log starts with, also when the
            // last process ended with no sync.
            seg.file.sync(cx).map_err(&io)?;
            state.end = r.off;
            state.next = r.at;
            state.last = Some(seg);
            if r.at < floor {
                state.next = floor;
                state.last = None;
                log.purge(&mut state, true).map_err(&io)?;
            }
            state.synced = state.next;
        }
        log.names.sync(cx).map_err(&io)?;
        *log.state.lock().unwrap() = state;
        Ok(log)
    }

    fn segment(&self, first: u64) -> Result<Segment> {
        let path = self.dir.join(segment_name(first));
        let file = crate::disk::open_rw(&path, false).map_err(io_err("log"))?;
        Ok(Segment {
            salt: read_start(&file, first)?,
            file: Arc::new(Synced::new(file)),
        })
    }

    /// Removes the segments whose records are all dropped, or all segments. A
    /// segment that a crash brings back goes at the next open.
    fn purge(&self, s: &mut State, all: bool) -> io::Result<()> {
        while let Some(first) = s.firsts.first()
            && (all || s.firsts.get(1).is_some_and(|next| *next <= s.floor))
        {
            match fs::remove_file(self.dir.join(segment_name(*first))) {
                Err(e) if missing(&e) => {}
                r => r?,
            }
            s.firsts.remove(0);
        }
        Ok(())
    }

    /// Makes the next segment.
    fn grow(&self, cx: Cx<'_>, s: &mut State) -> io::Result<()> {
        if let Some(full) = &s.last {
            full.file.sync(cx)?;
            s.synced = s.next;
        }
        let first = s.next;
        let mut salt = [0; SALT];
        salt.copy_from_slice(&cx.disk.version()[8..]);
        let path = self.dir.join(segment_name(first));
        cx.replace(&path, &[&segment_start(&salt, first)])?;
        self.names.sync(cx)?;
        let file = crate::disk::open_rw(&path, false)?;
        s.last = Some(Segment {
            file: Arc::new(Synced::new(file)),
            salt,
        });
        s.end = START;
        s.firsts.push(first);
        Ok(())
    }

    pub fn append(&self, cx: Cx<'_>, rec: &[u8]) -> Result<Lsn> {
        let op = "append";
        if rec.len() > MAX_RECORD {
            let why = "the record is too long";
            return Err(StoreError::with(ErrorKind::Unsupported, op, why));
        }
        let payload = check_sum(&[rec]);
        let mut s = self.state.lock().unwrap();
        if s.failed {
            return Err(StoreError::with(ErrorKind::Io, op, "the log has failed"));
        }
        if s.last.is_none() || s.end >= SEGMENT {
            self.grow(cx, &mut s).map_err(io_err(op))?;
        }
        let seg = s.last.clone().expect("grow made it");
        let head = Head {
            len: rec.len(),
            at: s.next,
            synced: s.synced,
            payload,
        };
        let mut bytes = Vec::with_capacity(HEAD + rec.len());
        bytes.extend(head.encode(&seg.salt));
        bytes.extend(rec);
        if let Err(e) = seg.file.file.write_all_at(&bytes, s.end) {
            // A part can be there. The next record must not come after it.
            s.failed = seg.file.file.set_len(s.end).is_err();
            return Err(io_err(op)(e));
        }
        s.end += bytes.len() as u64;
        s.next += 1;
        Ok(Lsn(head.at))
    }

    pub fn sync(&self, cx: Cx<'_>) -> Result<()> {
        let _one = self.syncing.lock().unwrap();
        let (seg, next) = {
            let s = self.state.lock().unwrap();
            let bad = || StoreError::with(ErrorKind::Io, "sync", "the log has failed");
            if s.failed {
                return Err(bad());
            }
            match &s.last {
                Some(seg) if s.synced < s.next => (seg.clone(), s.next),
                _ => return Ok(()),
            }
        };
        // The file says no for good after one failure.
        let done = seg.file.sync(cx);
        let mut s = self.state.lock().unwrap();
        match done {
            Ok(()) => s.synced = s.synced.max(next),
            Err(_) => s.failed = true,
        }
        done.map_err(io_err("sync"))
    }

    pub fn read(
        &self,
        cx: Cx<'_>,
        from: Lsn,
        f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>,
    ) -> Result<()> {
        let io = io_err("read");
        let wrong = || StoreError::with(ErrorKind::Corrupt, "read", "a record is wrong");
        let mut from = from.0;
        let mut now: Option<(u64, Reader)> = None;
        loop {
            // `f` runs with no lock, so it may call the space.
            let (first, last, end, next) = {
                let s = self.state.lock().unwrap();
                from = from.max(s.floor);
                if from >= s.next {
                    return Ok(());
                }
                let i = s.firsts.partition_point(|a| *a <= from);
                let first = *i
                    .checked_sub(1)
                    .and_then(|i| s.firsts.get(i))
                    .ok_or_else(wrong)?;
                match s.firsts.get(i) {
                    Some(next) => (first, None, u64::MAX, *next),
                    None => (first, s.last.clone(), s.end, s.next),
                }
            };
            let mut r = match now.take() {
                Some((a, r)) if a == first => r,
                _ => {
                    let seg = match last {
                        Some(seg) => seg,
                        None => match self.segment(first) {
                            // It was dropped just now.
                            Err(_) if self.state.lock().unwrap().floor > from => continue,
                            seg => seg?,
                        },
                    };
                    Reader::new(seg, first)
                }
            };
            let end = match end {
                u64::MAX => r.file.file.metadata().map_err(&io)?.len(),
                end => end,
            };
            debug_assert!(from < next);
            while r.at < from {
                r.next(end, false).map_err(&io)?.ok_or_else(wrong)?;
            }
            let data = r.next(end, true).map_err(&io)?.ok_or_else(wrong)?;
            cx.meter.add(names::READ_BYTES, data.len() as u64);
            cx.meter.max(names::MAX_CALL_BYTES, data.len() as u64);
            if !f(Lsn(from), data)? {
                return Ok(());
            }
            from += 1;
            now = Some((first, r));
        }
    }

    pub fn drop_before(&self, cx: Cx<'_>, l: Lsn) -> Result<()> {
        let io = io_err("drop_before");
        let _one = self.dropping.lock().unwrap();
        if l.0 <= self.state.lock().unwrap().floor {
            return Ok(());
        }
        let at = l.0.to_le_bytes();
        cx.replace(&self.dir.join("floor"), &[&at, &check_sum(&[&at])])
            .map_err(&io)?;
        self.names.sync(cx).map_err(&io)?;
        let mut s = self.state.lock().unwrap();
        s.floor = l.0;
        let past = l.0 > s.next;
        if past {
            s.next = l.0;
            s.synced = l.0;
            s.last = None;
        }
        self.purge(&mut s, past).map_err(&io)
    }
}

impl LogSpace for crate::LocalWorld {
    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        let at = self.shared.log.append(self.cx(), rec)?;
        self.wrote(rec.len());
        Ok(at)
    }

    fn sync(&self) -> Result<()> {
        self.meter.add(names::SYNCS, 1);
        self.shared.log.sync(self.cx())
    }

    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        self.shared.log.read(self.cx(), from, f)
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        self.shared.log.drop_before(self.cx(), l)
    }
}
