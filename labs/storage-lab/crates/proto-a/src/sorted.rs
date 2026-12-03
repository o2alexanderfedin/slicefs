//! Files of sorted records of one size. An Idx file, a run of the index and
//! a temporary list of a GC have this form.
//!
//! A file is a list of pages. A page is up to `per_page` records and a check
//! of 16 bytes. Only the last page can be short, and its check says that it
//! is the last one: a file that was cut at a page is found. Nothing holds
//! more than a few pages of a file in RAM.

use crate::files::{FileKey, FileStore, Ns, read_one};
use lab_facade::{ErrorKind, ObjId, Result, StoreError};

/// The most record bytes of a page.
const PAGE: usize = 3648;
const CHECK: usize = 16;
/// The pages of one append.
const OUT_PAGES: usize = 32;
/// How often a page with a wrong check is read.
const READS: usize = 3;

fn per_page(rec: usize) -> usize {
    PAGE / rec
}

fn check(ns: Ns, page: u64, last: bool, data: &[u8]) -> [u8; CHECK] {
    let mut h = blake3::Hasher::new();
    h.update(ns.name().as_bytes());
    h.update(&page.to_le_bytes());
    h.update(&[u8::from(last)]);
    h.update(data);
    let mut out = [0; CHECK];
    out.copy_from_slice(&h.finalize().as_bytes()[..CHECK]);
    out
}

/// Adds pages to `out`. `first` is the number of the first page. With `end`
/// the last one is the last page of the file.
fn encode(ns: Ns, first: u64, rec: usize, recs: &[u8], end: bool, out: &mut Vec<u8>) {
    let size = per_page(rec) * rec;
    for (i, page) in recs.chunks(size).enumerate() {
        let last = end && (i + 1) * size >= recs.len();
        out.extend_from_slice(page);
        out.extend_from_slice(&check(ns, first + i as u64, last, page));
    }
}

/// A whole file in memory, for a small list.
pub fn encode_all(key: FileKey, rec: usize, recs: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(recs.len() + recs.len() / PAGE * CHECK + 2 * CHECK);
    encode(key.ns, 0, rec, recs, true, &mut out);
    out
}

/// Writes a file. After an error of a call the same call can come again.
pub struct Writer {
    key: FileKey,
    rec: usize,
    tail: Vec<u8>,
    pages: u64,
    count: u64,
}

impl Writer {
    pub fn new(key: FileKey, rec: usize) -> Self {
        Writer {
            key,
            rec,
            tail: Vec::new(),
            pages: 0,
            count: 0,
        }
    }

    /// Adds records. One call has at most 256 KiB. After an error nothing
    /// was added.
    pub fn push(&mut self, fs: &dyn FileStore, recs: &[u8]) -> Result<()> {
        let old = self.tail.len();
        self.tail.extend_from_slice(recs);
        let page = per_page(self.rec) * self.rec;
        if self.tail.len() >= OUT_PAGES * page {
            // One record at least is for the last page.
            let whole = (self.tail.len() - 1) / page * page;
            if let Err(e) = self.out(fs, whole, false) {
                self.tail.truncate(old);
                return Err(e);
            }
        }
        self.count += (recs.len() / self.rec) as u64;
        Ok(())
    }

    fn out(&mut self, fs: &dyn FileStore, n: usize, end: bool) -> Result<()> {
        let mut out = Vec::with_capacity(n + n / PAGE * CHECK + 2 * CHECK);
        let recs = &self.tail[..n];
        encode(self.key.ns, self.pages, self.rec, recs, end, &mut out);
        fs.append(self.key, &out)?;
        self.pages += n.div_ceil(per_page(self.rec) * self.rec) as u64;
        self.tail.drain(..n);
        Ok(())
    }

    /// Ends the file. It is not durable yet.
    pub fn finish(&mut self, fs: &dyn FileStore) -> Result<Sorted> {
        if !self.tail.is_empty() {
            self.out(fs, self.tail.len(), true)?;
        }
        Ok(Sorted {
            key: self.key,
            rec: self.rec,
            count: self.count,
        })
    }
}

/// A file.
#[derive(Clone, Copy, Debug)]
pub struct Sorted {
    pub key: FileKey,
    rec: usize,
    pub count: u64,
}

impl Sorted {
    /// Opens a file by its length.
    pub fn open(fs: &dyn FileStore, key: FileKey, rec: usize) -> Result<Option<Sorted>> {
        let Some(len) = fs.len(key)? else {
            return Ok(None);
        };
        let full = (per_page(rec) * rec + CHECK) as u64;
        let rest = len % full;
        let rest = if rest == 0 && len > 0 {
            0
        } else {
            rest.checked_sub(CHECK as u64)
                .filter(|r| r.is_multiple_of(rec as u64))
                .ok_or(StoreError::new(ErrorKind::Corrupt, "sorted.open"))?
        };
        Ok(Some(Sorted {
            key,
            rec,
            count: len / full * per_page(rec) as u64 + rest / rec as u64,
        }))
    }

    fn pages(&self) -> u64 {
        self.count.div_ceil(per_page(self.rec) as u64)
    }

    /// The records of a page.
    fn page(&self, fs: &dyn FileStore, i: u64) -> Result<Vec<u8>> {
        let per = per_page(self.rec) as u64;
        let recs = (self.count - i * per).min(per) as usize * self.rec;
        let off = i * (per * self.rec as u64 + CHECK as u64);
        for _ in 0..READS {
            let got = read_one(fs, self.key, off, (recs + CHECK) as u32)?;
            let Some(mut d) = got else {
                return Err(StoreError::new(ErrorKind::NotFound, "sorted.page"));
            };
            let last = i + 1 == self.pages();
            if d[recs..] == check(self.key.ns, i, last, &d[..recs]) {
                d.truncate(recs);
                return Ok(d);
            }
        }
        Err(StoreError::new(ErrorKind::Corrupt, "sorted.page"))
    }

    /// The page that has the first record whose start is `>= key`.
    fn seek(&self, fs: &dyn FileStore, key: &[u8]) -> Result<Option<(u64, Vec<u8>)>> {
        // Pages below `lo` end before the key; pages from `hi` on start at it
        // or after it.
        let (mut lo, mut hi) = (0, self.pages());
        let mut at_hi = None;
        // The ids are evenly spread, so the first steps guess by the value.
        let (mut low, mut high) = (0u64, u64::MAX);
        let want = spread(key);
        let mut steps = 0;
        while lo < hi {
            let mid = if steps < 4 && low < high {
                let part = u128::from(want.clamp(low, high) - low) * u128::from(hi - lo);
                lo + ((part / (u128::from(high - low) + 1)) as u64).min(hi - lo - 1)
            } else {
                lo + (hi - lo) / 2
            };
            steps += 1;
            let d = self.page(fs, mid)?;
            let (first, last) = (&d[..self.rec], &d[d.len() - self.rec..]);
            if &first[..key.len()] >= key {
                high = spread(first);
                hi = mid;
                at_hi = Some(d);
            } else if &last[..key.len()] >= key {
                return Ok(Some((mid, d)));
            } else {
                low = spread(last);
                lo = mid + 1;
            }
        }
        Ok(at_hi.map(|d| (hi, d)))
    }

    /// The first record that starts with `key`.
    pub fn get(&self, fs: &dyn FileStore, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let Some((_, d)) = self.seek(fs, key)? else {
            return Ok(None);
        };
        let recs = d.chunks_exact(self.rec);
        let mut hits = recs.filter(|r| &r[..key.len()] == key);
        Ok(hits.next().map(<[u8]>::to_vec))
    }

    /// The records from `key` on, or all of them.
    pub fn cursor<'a>(&self, fs: &'a dyn FileStore, key: Option<&[u8]>) -> Result<Cursor<'a>> {
        let mut c = Cursor {
            fs,
            file: *self,
            page: 0,
            data: Vec::new(),
            at: 0,
        };
        if let Some(key) = key {
            match self.seek(fs, key)? {
                None => c.page = self.pages(),
                Some((page, data)) => {
                    let n = data
                        .chunks_exact(self.rec)
                        .take_while(|r| &r[..key.len()] < key)
                        .count();
                    (c.page, c.data, c.at) = (page + 1, data, n * self.rec);
                }
            }
        }
        c.fill()?;
        Ok(c)
    }
}

/// The eight bytes after the tag byte of an id, as a number.
fn spread(key: &[u8]) -> u64 {
    let mut b = [0; 8];
    let part = key.get(1..9).unwrap_or(&[]);
    b[..part.len()].copy_from_slice(part);
    u64::from_be_bytes(b)
}

/// Reads records in order. It holds one page.
pub struct Cursor<'a> {
    fs: &'a dyn FileStore,
    file: Sorted,
    /// The next page.
    page: u64,
    data: Vec<u8>,
    at: usize,
}

impl Cursor<'_> {
    fn fill(&mut self) -> Result<()> {
        while self.at >= self.data.len() && self.page < self.file.pages() {
            self.data = self.file.page(self.fs, self.page)?;
            self.page += 1;
            self.at = 0;
        }
        Ok(())
    }

    /// The record here, or `None` at the end.
    pub fn peek(&self) -> Option<&[u8]> {
        self.data.get(self.at..self.at + self.file.rec)
    }

    /// Goes to the next record.
    pub fn step(&mut self) -> Result<()> {
        self.at += self.file.rec;
        self.fill()
    }
}

/// Merges cursors. The records come in order; of two records with the same
/// first `key` bytes, the one of the earlier cursor comes first.
pub struct Merge<'a> {
    from: Vec<Cursor<'a>>,
    key: usize,
}

impl<'a> Merge<'a> {
    pub fn new(from: Vec<Cursor<'a>>, key: usize) -> Self {
        Merge { from, key }
    }

    fn least(&self) -> Option<usize> {
        let key = self.key;
        let all = self.from.iter().enumerate();
        all.filter_map(|(i, c)| c.peek().map(|r| (&r[..key], i)))
            .min()
            .map(|(_, i)| i)
    }

    /// The next record. It stays until `step`.
    pub fn peek(&self) -> Option<&[u8]> {
        self.least().and_then(|i| self.from[i].peek())
    }

    pub fn step(&mut self) -> Result<()> {
        match self.least() {
            Some(i) => self.from[i].step(),
            None => Ok(()),
        }
    }
}

/// The bytes of an id.
pub const ID: usize = 33;
/// The bytes of an index entry.
pub const ENTRY: usize = ID + 8 + 8 + 4 + 4;
/// The bytes of the place in an entry: pack and offset.
pub const PLACE: usize = 16;

/// Where an object is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Loc {
    pub pack: u64,
    pub off: u64,
    /// The bytes of the record in the pack.
    pub stored: u32,
    /// The bytes of the object.
    pub raw: u32,
}

/// An index entry. It sorts by id.
pub fn entry(id: &ObjId, l: &Loc) -> [u8; ENTRY] {
    let mut e = [0; ENTRY];
    e[..ID].copy_from_slice(&id.0);
    e[ID..ID + 8].copy_from_slice(&l.pack.to_be_bytes());
    e[ID + 8..ID + 16].copy_from_slice(&l.off.to_be_bytes());
    e[ID + 16..ID + 20].copy_from_slice(&l.stored.to_be_bytes());
    e[ID + 20..].copy_from_slice(&l.raw.to_be_bytes());
    e
}

/// The id and the place of an entry.
pub fn parse(e: &[u8]) -> (ObjId, Loc) {
    let mut id = [0; ID];
    id.copy_from_slice(&e[..ID]);
    let long = |at: usize| {
        let mut b = [0; 8];
        b.copy_from_slice(&e[at..at + 8]);
        u64::from_be_bytes(b)
    };
    let pair = long(ID + 16);
    let loc = Loc {
        pack: long(ID),
        off: long(ID + 8),
        stored: (pair >> 32) as u32,
        raw: pair as u32,
    };
    (ObjId(id), loc)
}

/// An entry that sorts by its place: the place comes before the id.
pub fn by_place(e: &[u8]) -> [u8; ENTRY] {
    let mut out = [0; ENTRY];
    out[..PLACE].copy_from_slice(&e[ID..ID + PLACE]);
    out[PLACE..PLACE + ID].copy_from_slice(&e[..ID]);
    out[PLACE + ID..].copy_from_slice(&e[ID + PLACE..]);
    out
}

/// The entry that `by_place` was made from.
pub fn from_place(e: &[u8]) -> [u8; ENTRY] {
    let mut out = [0; ENTRY];
    out[..ID].copy_from_slice(&e[PLACE..PLACE + ID]);
    out[ID..ID + PLACE].copy_from_slice(&e[..PLACE]);
    out[ID + PLACE..].copy_from_slice(&e[ID + PLACE..]);
    out
}

/// The pack and the offset of an entry that sorts by place.
pub fn place(e: &[u8]) -> (u64, u64) {
    let mut a = [0; 8];
    a.copy_from_slice(&e[..8]);
    let mut b = [0; 8];
    b.copy_from_slice(&e[8..PLACE]);
    (u64::from_be_bytes(a), u64::from_be_bytes(b))
}
