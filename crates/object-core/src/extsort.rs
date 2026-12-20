//! External sort of fixed-size records in bounded RAM: the keys of the GC
//! mark walk (`ChunkStore::gc_sorter`, #207), the mark of a collect round,
//! the scrub walk, and the level walk and the pack-table join of a snapshot
//! object (`snap_make`).
//!
//! Records go into a buffer of at most `SortCfg::chunk_records`; a full
//! buffer is sorted, deduplicated and written to a run file. `finish` merges
//! the runs, at most `SortCfg::fan_in` at a time (each input through a
//! [`READ_BUF`] reader), pass after pass, until one sorted file without
//! duplicates is left. RAM: one buffer, or `fan_in` read buffers, never the
//! record count. The files live in a [`TmpDir`], removed on drop (and at a
//! writable open of the store after a crash).
//!
//! No file is made before the first spill: if every record fits in the
//! buffer, `finish` sorts it in RAM and gives a [`SortedFile`] in RAM, and
//! the temp directory is never made (#207).

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Default bytes of records in the sort buffer (4 MiB).
pub const SORT_CHUNK_BYTES: usize = 4 << 20;

/// Default most runs that one merge reads at a time (open files).
pub const MERGE_FAN_IN: usize = 32;

/// The read buffer of each merge input, and the write buffer of a run.
pub const READ_BUF: usize = 64 << 10;

/// The sizes of an external sort.
#[derive(Clone, Copy, Debug)]
pub struct SortCfg {
    /// Records in the sort buffer (at least 1).
    pub chunk_records: usize,
    /// Most runs in one merge (at least 2).
    pub fan_in: usize,
}

/// Checks, before a sorter writes `bytes` more bytes of temp files, that
/// the file system has space for them; an error stops the sort.
pub type SpaceCheck = Arc<dyn Fn(u64) -> io::Result<()> + Send + Sync>;

/// How many records a merge writes between two asks of its stop.
const STOP_EVERY: u64 = 1 << 14;

/// A directory for temp files, removed with its files on drop. It is made
/// at the first [`TmpDir::path`], not at [`TmpDir::new`]: a sort that fits
/// in RAM makes no directory.
pub struct TmpDir {
    path: PathBuf,
    made: Mutex<bool>,
}

impl TmpDir {
    /// A new directory below `parent`; `parent` and the directory are made
    /// (empty) at the first [`TmpDir::path`].
    pub fn new(parent: &Path) -> io::Result<TmpDir> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = parent.join(format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        Ok(TmpDir { path, made: Mutex::new(false) })
    }

    /// The directory, made (empty) at the first call.
    pub fn path(&self) -> io::Result<&Path> {
        let mut made = self.made.lock().unwrap_or_else(|p| p.into_inner());
        if !*made {
            if let Some(parent) = self.path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let _ = std::fs::remove_dir_all(&self.path);
            std::fs::create_dir(&self.path)?;
            *made = true;
        }
        Ok(&self.path)
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        if *self.made.get_mut().unwrap_or_else(|p| p.into_inner()) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// An external sorter of `N`-byte records (ordered as bytes).
pub struct Sorter<const N: usize> {
    dir: Arc<TmpDir>,
    /// Temp dirs of absorbed sorters (their runs live there).
    keep: Vec<Arc<TmpDir>>,
    name: &'static str,
    cfg: SortCfg,
    buf: Vec<[u8; N]>,
    runs: Vec<PathBuf>,
    next: u64,
    space: Option<SpaceCheck>,
}

impl<const N: usize> Sorter<N> {
    pub fn new(dir: Arc<TmpDir>, name: &'static str, cfg: SortCfg) -> Self {
        let cfg = SortCfg { chunk_records: cfg.chunk_records.max(1), fan_in: cfg.fan_in.max(2) };
        Sorter { dir, keep: Vec::new(), name, cfg, buf: Vec::new(), runs: Vec::new(), next: 0, space: None }
    }

    /// Call `check` before each write of a run or of a merge output, with
    /// the most bytes that the write adds.
    pub fn with_space_check(mut self, check: SpaceCheck) -> Self {
        self.space = Some(check);
        self
    }

    fn new_path(&mut self) -> io::Result<PathBuf> {
        self.next += 1;
        Ok(self.dir.path()?.join(format!("{}-{:06}", self.name, self.next)))
    }

    fn check_space(&self, bytes: u64) -> io::Result<()> {
        match &self.space {
            Some(check) => check(bytes),
            None => Ok(()),
        }
    }

    /// The records in the buffer now: the records of this sort in RAM.
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    pub fn push(&mut self, r: [u8; N]) -> io::Result<()> {
        self.buf.push(r);
        if self.buf.len() >= self.cfg.chunk_records {
            self.spill()?;
        }
        Ok(())
    }

    /// Sort the buffer and write it as a run.
    fn spill(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        self.buf.sort_unstable();
        self.buf.dedup();
        self.check_space((self.buf.len() * N) as u64)?;
        let path = self.new_path()?;
        let mut w = BufWriter::with_capacity(READ_BUF, File::create(&path)?);
        for r in &self.buf {
            w.write_all(r)?;
        }
        w.into_inner().map_err(|e| e.into_error())?;
        self.runs.push(path);
        self.buf.clear();
        Ok(())
    }

    /// Take the records of `other` (its runs stay where they are; the
    /// records of its buffer go to the buffer of this sorter).
    pub fn absorb(&mut self, mut other: Sorter<N>) -> io::Result<()> {
        for r in std::mem::take(&mut other.buf) {
            self.push(r)?;
        }
        self.runs.append(&mut other.runs);
        self.keep.push(Arc::clone(&other.dir));
        self.keep.append(&mut other.keep);
        Ok(())
    }

    /// One sorted file of every record pushed, without duplicates (in RAM
    /// if nothing was spilled).
    pub fn finish(self) -> io::Result<SortedFile<N>> {
        self.finish_or_stop(&|| false)?.ok_or_else(|| io::Error::other("the sort stopped"))
    }

    /// [`Sorter::finish`], but `Ok(None)` (the temp files removed) as soon
    /// as `stop` gives true. It is asked before each merge and every
    /// [`STOP_EVERY`] records of a merge, so a stop does not wait for the
    /// merge passes.
    pub fn finish_or_stop(mut self, stop: &dyn Fn() -> bool) -> io::Result<Option<SortedFile<N>>> {
        let mut keep = std::mem::take(&mut self.keep);
        keep.push(Arc::clone(&self.dir));
        if self.runs.is_empty() {
            // Everything fits in the buffer: sorted in RAM, no file.
            let mut buf = std::mem::take(&mut self.buf);
            buf.sort_unstable();
            buf.dedup();
            let len = buf.len() as u64;
            return Ok(Some(SortedFile { src: Backing::Mem(buf.into()), len, passes: 0, _dirs: keep }));
        }
        self.spill()?;
        let mut passes = 0;
        while self.runs.len() > 1 {
            let inputs = std::mem::take(&mut self.runs);
            for group in inputs.chunks(self.cfg.fan_in) {
                if group.len() == 1 {
                    self.runs.push(group[0].clone());
                    continue;
                }
                if stop() {
                    return Ok(None);
                }
                let mut bytes = 0u64;
                for p in group {
                    bytes += std::fs::metadata(p)?.len();
                }
                self.check_space(bytes)?;
                let out = self.new_path()?;
                if !merge::<N>(group, &out, stop)? {
                    return Ok(None);
                }
                for p in group {
                    let _ = std::fs::remove_file(p);
                }
                self.runs.push(out);
            }
            passes += 1;
        }
        let Some(path) = self.runs.pop() else {
            return Err(io::Error::other("the sort has no run"));
        };
        let len = std::fs::metadata(&path)?.len() / N as u64;
        Ok(Some(SortedFile { src: Backing::Disk { file: File::open(&path)?, path }, len, passes, _dirs: keep }))
    }
}

/// Merge the sorted runs `inputs` into `out`, without duplicates. False if
/// `stop` gave true first (asked every [`STOP_EVERY`] records).
fn merge<const N: usize>(inputs: &[PathBuf], out: &Path, stop: &dyn Fn() -> bool) -> io::Result<bool> {
    let mut readers = Vec::with_capacity(inputs.len());
    for p in inputs {
        let f = File::open(p)?;
        let n = f.metadata()?.len() / N as u64;
        readers.push(RecReader::<N> { src: Src::File(BufReader::with_capacity(READ_BUF, f)), left: n });
    }
    let mut heap = BinaryHeap::with_capacity(readers.len());
    for (i, r) in readers.iter_mut().enumerate() {
        if let Some(rec) = r.next_rec()? {
            heap.push(Reverse((rec, i)));
        }
    }
    let mut w = BufWriter::with_capacity(READ_BUF, File::create(out)?);
    let mut last: Option<[u8; N]> = None;
    let mut n = 0u64;
    while let Some(Reverse((rec, i))) = heap.pop() {
        n += 1;
        if n.is_multiple_of(STOP_EVERY) && stop() {
            return Ok(false);
        }
        if last != Some(rec) {
            w.write_all(&rec)?;
            last = Some(rec);
        }
        if let Some(next) = readers[i].next_rec()? {
            heap.push(Reverse((next, i)));
        }
    }
    w.into_inner().map_err(|e| e.into_error())?;
    Ok(true)
}

/// Where the records of a [`SortedFile`] are.
enum Backing<const N: usize> {
    Disk { path: PathBuf, file: File },
    /// The sort fit in its buffer.
    Mem(Arc<[[u8; N]]>),
}

/// A sorted file of distinct `N`-byte records (removed with its temp dir),
/// or the same records in RAM when the sort never spilled.
pub struct SortedFile<const N: usize> {
    src: Backing<N>,
    len: u64,
    passes: u32,
    _dirs: Vec<Arc<TmpDir>>,
}

impl<const N: usize> SortedFile<N> {
    /// The records.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// True when the file has no record.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The merge passes that made the file.
    pub fn passes(&self) -> u32 {
        self.passes
    }

    /// A stream of the records in order.
    pub fn reader(&self) -> io::Result<RecReader<N>> {
        let src = match &self.src {
            Backing::Disk { path, .. } => Src::File(BufReader::with_capacity(READ_BUF, File::open(path)?)),
            Backing::Mem(recs) => Src::Mem(Arc::clone(recs), 0),
        };
        Ok(RecReader { src, left: self.len })
    }

    /// Is `r` in the file? A binary search with one read per step.
    pub fn contains(&self, r: &[u8; N]) -> io::Result<bool> {
        let file = match &self.src {
            Backing::Disk { file, .. } => file,
            Backing::Mem(recs) => return Ok(recs.binary_search(r).is_ok()),
        };
        let (mut lo, mut hi) = (0u64, self.len);
        let mut rec = [0u8; N];
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            file.read_exact_at(&mut rec, mid * N as u64)?;
            match rec.cmp(r) {
                std::cmp::Ordering::Equal => return Ok(true),
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        Ok(false)
    }
}

/// Reads the records of a run in order.
pub struct RecReader<const N: usize> {
    src: Src<N>,
    left: u64,
}

/// The source of a [`RecReader`].
enum Src<const N: usize> {
    File(BufReader<File>),
    /// The records and the index of the next one.
    Mem(Arc<[[u8; N]]>, usize),
}

impl<const N: usize> RecReader<N> {
    pub fn next_rec(&mut self) -> io::Result<Option<[u8; N]>> {
        if self.left == 0 {
            return Ok(None);
        }
        let rec = match &mut self.src {
            Src::File(r) => {
                let mut rec = [0u8; N];
                r.read_exact(&mut rec)?;
                rec
            }
            Src::Mem(recs, i) => {
                let Some(rec) = recs.get(*i) else { return Ok(None) };
                *i += 1;
                *rec
            }
        };
        self.left -= 1;
        Ok(Some(rec))
    }
}

/// A position in a sorted stream, for a merge join with another sorted
/// stream.
pub struct Cursor<const N: usize> {
    r: RecReader<N>,
    cur: Option<[u8; N]>,
}

impl<const N: usize> Cursor<N> {
    pub fn new(mut r: RecReader<N>) -> io::Result<Self> {
        let cur = r.next_rec()?;
        Ok(Cursor { r, cur })
    }

    /// The current record (`None` at the end).
    pub fn peek(&self) -> Option<&[u8; N]> {
        self.cur.as_ref()
    }

    pub fn advance(&mut self) -> io::Result<()> {
        self.cur = self.r.next_rec()?;
        Ok(())
    }

    /// Move past the records less than `key`; true if the next one is `key`.
    /// The keys of the calls must not go down.
    pub fn seek(&mut self, key: &[u8; N]) -> io::Result<bool> {
        while matches!(&self.cur, Some(c) if c < key) {
            self.advance()?;
        }
        Ok(self.cur.as_ref() == Some(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(i: u64) -> [u8; 8] {
        // A scrambled order, with duplicates.
        (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) % 500).to_be_bytes()
    }

    #[test]
    fn tiny_chunks_and_fan_in_take_several_merge_passes() {
        let parent = tempfile::TempDir::new().unwrap();
        let dir = Arc::new(TmpDir::new(parent.path()).unwrap());
        let mut s = Sorter::<8>::new(dir, "t", SortCfg { chunk_records: 4, fan_in: 2 });
        for i in 0..2000 {
            s.push(rec(i)).unwrap();
        }
        let f = s.finish().unwrap();
        // 500 runs at fan-in 2: 9 passes.
        assert!(f.passes() >= 2, "{} passes", f.passes());
        let mut want: Vec<_> = (0..2000).map(rec).collect();
        want.sort_unstable();
        want.dedup();
        let mut r = f.reader().unwrap();
        let mut got = Vec::new();
        while let Some(x) = r.next_rec().unwrap() {
            got.push(x);
        }
        assert_eq!(got, want);
        assert!(want.iter().all(|w| f.contains(w).unwrap()));
        assert!(!f.contains(&600u64.to_be_bytes()).unwrap());
        // Only the result is left; the runs of the passes are gone.
        let tmp = std::fs::read_dir(parent.path()).unwrap().next().unwrap().unwrap().path();
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 1);
        drop(f);
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0, "the temp dir is removed");
    }

    #[test]
    fn a_sort_that_fits_in_the_buffer_makes_no_file() {
        let parent = tempfile::TempDir::new().unwrap();
        let tmp = parent.path().join("gc-tmp");
        let dir = Arc::new(TmpDir::new(&tmp).unwrap());
        let mut s = Sorter::<8>::new(dir, "t", SortCfg { chunk_records: 1000, fan_in: 2 });
        for i in 0..900 {
            s.push(rec(i)).unwrap();
        }
        let f = s.finish().unwrap();
        assert!(!tmp.exists(), "no temp directory");
        assert_eq!(f.passes(), 0);
        let mut want: Vec<_> = (0..900).map(rec).collect();
        want.sort_unstable();
        want.dedup();
        assert_eq!(f.len(), want.len() as u64);
        let mut c = Cursor::new(f.reader().unwrap()).unwrap();
        for w in &want {
            assert!(c.seek(w).unwrap() && f.contains(w).unwrap());
        }
        c.advance().unwrap();
        assert!(c.peek().is_none());
        assert!(!f.contains(&600u64.to_be_bytes()).unwrap());
    }

    #[test]
    fn a_space_check_error_stops_the_sort_and_leaves_no_file() {
        let parent = tempfile::TempDir::new().unwrap();
        let asked = Arc::new(AtomicU64::new(0));
        let a = Arc::clone(&asked);
        let full: SpaceCheck = Arc::new(move |bytes| {
            a.fetch_add(bytes, Ordering::Relaxed);
            Err(io::Error::new(io::ErrorKind::StorageFull, "no space"))
        });
        let dir = Arc::new(TmpDir::new(parent.path()).unwrap());
        let mut s = Sorter::<8>::new(dir, "t", SortCfg { chunk_records: 4, fan_in: 2 }).with_space_check(full);
        let mut err = None;
        for i in 0..100 {
            if let Err(e) = s.push(rec(i)) {
                err = Some(e);
                break;
            }
        }
        assert_eq!(err.map(|e| e.kind()), Some(io::ErrorKind::StorageFull));
        assert_eq!(asked.load(Ordering::Relaxed), 32, "asked for the first run (4 records of 8 bytes)");
        drop(s);
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0, "no file was written");
    }

    #[test]
    fn a_stop_in_the_merge_passes_ends_the_sort_and_removes_its_files() {
        let parent = tempfile::TempDir::new().unwrap();
        for at in [1, 3, 10] {
            let dir = Arc::new(TmpDir::new(parent.path()).unwrap());
            let mut s = Sorter::<8>::new(dir, "t", SortCfg { chunk_records: 4, fan_in: 2 });
            for i in 0..2000 {
                s.push(rec(i)).unwrap();
            }
            let asked = std::cell::Cell::new(0);
            let stop = || {
                asked.set(asked.get() + 1);
                asked.get() >= at
            };
            assert!(s.finish_or_stop(&stop).unwrap().is_none(), "stop at ask {at}");
            assert_eq!(asked.get(), at);
            assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0, "files left after a stop at {at}");
        }
        // A merge long enough to ask inside it.
        let dir = Arc::new(TmpDir::new(parent.path()).unwrap());
        let mut s = Sorter::<8>::new(dir, "t", SortCfg { chunk_records: 1 << 14, fan_in: 2 });
        for i in 0..(3u64 << 14) {
            s.push(i.wrapping_mul(0x9E37_79B9_7F4A_7C15).to_be_bytes()).unwrap();
        }
        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() >= 2
        };
        assert!(s.finish_or_stop(&stop).unwrap().is_none());
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_absorbed_sorter_joins_and_a_cursor_seeks() {
        let parent = tempfile::TempDir::new().unwrap();
        let cfg = SortCfg { chunk_records: 3, fan_in: 3 };
        let mut a = Sorter::<8>::new(Arc::new(TmpDir::new(parent.path()).unwrap()), "a", cfg);
        let mut b = Sorter::<8>::new(Arc::new(TmpDir::new(parent.path()).unwrap()), "b", cfg);
        for i in (0..40u64).step_by(2) {
            a.push(i.to_be_bytes()).unwrap();
        }
        for i in (1..40u64).step_by(4) {
            b.push(i.to_be_bytes()).unwrap();
        }
        a.absorb(b).unwrap();
        let f = a.finish().unwrap();
        assert_eq!(f.len(), 30);
        let mut c = Cursor::new(f.reader().unwrap()).unwrap();
        for i in 0..40u64 {
            assert_eq!(c.seek(&i.to_be_bytes()).unwrap(), i % 2 == 0 || i % 4 == 1, "{i}");
        }
        drop(f);
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0);
    }
}
