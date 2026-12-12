//! A map of fixed-size keys to fixed-size values in bounded RAM.
//!
//! The canonical tar walk (plan 49-08) keeps the first path of each inode
//! that has more than one link, and the seed (plan 49-11) keeps the inodes
//! it saw. Neither map may have a count limit: a tree of 1B+ files must not
//! need a RAM size that grows with it. So [`SpillMap`] keeps records in RAM
//! up to a byte budget; past the budget it writes them, sorted by key, to a
//! run file in a scratch folder (host scratch), and starts again with an
//! empty RAM map.
//!
//! - The first value of a key wins: [`SpillMap::insert`] of a key that is in
//!   the map (in RAM or in a run) keeps the value it has.
//! - A lookup looks in RAM, then in each run whose key range holds the key,
//!   by a binary search with positional reads of the run file. RAM holds
//!   only the lowest and the highest key of each run.
//! - Runs have levels. A spill makes a run of level 0. When a level has more
//!   than [`MAX_RUNS`] runs, they merge into one run of the next level. Thus
//!   the run count grows with the logarithm of the record count, and each
//!   record is written again once for each level.
//! - The run files are anonymous temp files: they go away when the map is
//!   dropped, also after a crash.
//!
//! When keys come in about increasing order (the inodes of a seeded tree,
//! which a seed makes in walk order), the key ranges of the runs do not
//! overlap, and a lookup reads at most one run.

use std::collections::{BTreeMap, BinaryHeap};
use std::cmp::Reverse;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;

/// A level with more runs than this merges into one run of the next level.
pub const MAX_RUNS: usize = 8;

/// RED stub switch (plan 49-08 Task 2): the map keeps nothing yet.
const STUB: bool = true;

/// The write buffer of a run file.
const RUN_BUF: usize = 64 << 10;

/// The read buffer of each input of a merge.
const MERGE_READ_BUF: usize = 8 << 10;

/// One sorted run file: records of key and value, in key order, no key twice.
struct Run {
    file: File,
    records: u64,
    level: u32,
}

/// The counts of a [`SpillMap`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpillStats {
    /// Records in the map.
    pub records: u64,
    /// Runs written from RAM.
    pub spills: u64,
    /// Merges of runs.
    pub merges: u64,
    /// The most bytes of records that RAM held at once (at most the budget).
    pub ram_high_water: usize,
    /// The most runs that existed at once.
    pub most_runs: usize,
}

/// A map of `K`-byte keys to `V`-byte values: RAM up to a byte budget, then
/// sorted runs in scratch files. See the module text.
pub struct SpillMap<const K: usize, const V: usize> {
    ram: BTreeMap<[u8; K], [u8; V]>,
    /// The most records RAM holds (from the budget; at least 1).
    ram_records: usize,
    scratch: PathBuf,
    /// The runs, oldest first, each with its lowest and highest key.
    runs: Vec<(Run, [u8; K], [u8; K])>,
    stats: SpillStats,
}

impl<const K: usize, const V: usize> SpillMap<K, V> {
    /// The bytes of one record.
    pub const RECORD: usize = K + V;

    /// A map that keeps at most `budget` bytes of records in RAM (at least
    /// one record) and writes its runs to new temp files in `scratch`. The
    /// folder is made at the first spill.
    pub fn new(scratch: impl Into<PathBuf>, budget: usize) -> Self {
        SpillMap {
            ram: BTreeMap::new(),
            ram_records: (budget / Self::RECORD).max(1),
            scratch: scratch.into(),
            runs: Vec::new(),
            stats: SpillStats::default(),
        }
    }

    /// The value of `key`, from RAM or from a run.
    pub fn get(&self, key: &[u8; K]) -> io::Result<Option<[u8; V]>> {
        if STUB {
            return Ok(None);
        }
        if let Some(v) = self.ram.get(key) {
            return Ok(Some(*v));
        }
        for (run, lo, hi) in self.runs.iter().rev() {
            if key < lo || key > hi {
                continue;
            }
            if let Some(v) = find(run, key)? {
                return Ok(Some(v));
            }
        }
        Ok(None)
    }

    /// Adds `key` with `value` when the map does not hold `key`; gives true.
    /// When it holds `key`, the first value stays and it gives false.
    pub fn insert(&mut self, key: [u8; K], value: [u8; V]) -> io::Result<bool> {
        if STUB {
            return Ok(true);
        }
        if self.get(&key)?.is_some() {
            return Ok(false);
        }
        if self.ram.len() >= self.ram_records {
            self.spill()?;
        }
        self.ram.insert(key, value);
        self.stats.records += 1;
        self.stats.ram_high_water = self.stats.ram_high_water.max(self.ram.len() * Self::RECORD);
        Ok(true)
    }

    /// The number of records.
    pub fn len(&self) -> u64 {
        self.stats.records
    }

    /// True when the map has no record.
    pub fn is_empty(&self) -> bool {
        self.stats.records == 0
    }

    /// The number of runs now.
    pub fn runs(&self) -> usize {
        self.runs.len()
    }

    /// The counts of the map.
    pub fn stats(&self) -> SpillStats {
        self.stats
    }

    /// Writes the RAM records to a new run of level 0, then merges full
    /// levels.
    fn spill(&mut self) -> io::Result<()> {
        let ram = std::mem::take(&mut self.ram);
        let (Some((&lo, _)), Some((&hi, _))) = (ram.first_key_value(), ram.last_key_value()) else {
            return Ok(());
        };
        let file = self.new_file()?;
        let mut w = BufWriter::with_capacity(RUN_BUF, &file);
        for (k, v) in &ram {
            w.write_all(k)?;
            w.write_all(v)?;
        }
        w.flush()?;
        drop(w);
        self.runs.push((Run { file, records: ram.len() as u64, level: 0 }, lo, hi));
        self.stats.spills += 1;
        self.merge_full_levels()?;
        self.stats.most_runs = self.stats.most_runs.max(self.runs.len());
        Ok(())
    }

    /// A new anonymous temp file in the scratch folder.
    fn new_file(&self) -> io::Result<File> {
        std::fs::create_dir_all(&self.scratch)?;
        tempfile::tempfile_in(&self.scratch)
    }

    /// While a level has more than [`MAX_RUNS`] runs, merges its runs into
    /// one run of the next level.
    fn merge_full_levels(&mut self) -> io::Result<()> {
        loop {
            self.stats.most_runs = self.stats.most_runs.max(self.runs.len());
            let mut full = None;
            for level in self.runs.iter().map(|r| r.0.level) {
                if self.runs.iter().filter(|r| r.0.level == level).count() > MAX_RUNS {
                    full = Some(level);
                    break;
                }
            }
            let Some(level) = full else { return Ok(()) };
            let (inputs, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.runs).into_iter().partition(|r| r.0.level == level);
            self.runs = keep;
            let merged = self.merge(inputs, level + 1)?;
            self.runs.push(merged);
            self.stats.merges += 1;
        }
    }

    /// One run of `level` from the sorted runs `inputs` (oldest first). Of
    /// one key in two inputs (not made by `insert`), the older value stays.
    fn merge(&self, inputs: Vec<(Run, [u8; K], [u8; K])>, level: u32) -> io::Result<(Run, [u8; K], [u8; K])> {
        let lo = inputs.iter().map(|r| r.1).min().expect("a merge has inputs");
        let hi = inputs.iter().map(|r| r.2).max().expect("a merge has inputs");
        let mut readers = Vec::with_capacity(inputs.len());
        let mut left = Vec::with_capacity(inputs.len());
        let mut values = vec![[0u8; V]; inputs.len()];
        let mut heap = BinaryHeap::with_capacity(inputs.len());
        for (i, (run, _, _)) in inputs.iter().enumerate() {
            let mut r = BufReader::with_capacity(MERGE_READ_BUF, &run.file);
            let mut n = run.records;
            if n > 0 {
                let mut k = [0u8; K];
                r.read_exact(&mut k)?;
                r.read_exact(&mut values[i])?;
                n -= 1;
                heap.push(Reverse((k, i)));
            }
            readers.push(r);
            left.push(n);
        }
        let file = self.new_file()?;
        let mut w = BufWriter::with_capacity(RUN_BUF, &file);
        let mut records = 0u64;
        let mut last: Option<[u8; K]> = None;
        while let Some(Reverse((k, i))) = heap.pop() {
            if last != Some(k) {
                w.write_all(&k)?;
                w.write_all(&values[i])?;
                records += 1;
                last = Some(k);
            }
            if left[i] > 0 {
                let mut next = [0u8; K];
                readers[i].read_exact(&mut next)?;
                readers[i].read_exact(&mut values[i])?;
                left[i] -= 1;
                heap.push(Reverse((next, i)));
            }
        }
        w.flush()?;
        drop(w);
        Ok((Run { file, records, level }, lo, hi))
    }
}

/// The value of `key` in `run`: a binary search with positional reads.
fn find<const K: usize, const V: usize>(run: &Run, key: &[u8; K]) -> io::Result<Option<[u8; V]>> {
    let record = (K + V) as u64;
    let (mut lo, mut hi) = (0u64, run.records);
    let mut k = [0u8; K];
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        run.file.read_exact_at(&mut k, mid * record)?;
        match k.cmp(key) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                let mut v = [0u8; V];
                run.file.read_exact_at(&mut v, mid * record + K as u64)?;
                return Ok(Some(v));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(i: u64) -> [u8; 8] {
        i.to_be_bytes()
    }

    fn value(i: u64) -> [u8; 16] {
        let mut v = [0u8; 16];
        v[..8].copy_from_slice(&(i * 7).to_be_bytes());
        v[8..].copy_from_slice(&(!i).to_be_bytes());
        v
    }

    /// A second insert of a key keeps the first value: in RAM, after the key
    /// went to a run, and after its run merged.
    #[test]
    fn spill_map_first_value_wins() {
        let dir = tempfile::tempdir().unwrap();
        // Three records in RAM.
        let mut m = SpillMap::<8, 16>::new(dir.path(), 3 * 24);
        assert!(m.insert(key(5), value(1)).unwrap());
        assert!(!m.insert(key(5), value(2)).unwrap(), "in RAM");
        assert_eq!(m.get(&key(5)).unwrap(), Some(value(1)));
        for i in 100..104 {
            m.insert(key(i), value(i)).unwrap();
        }
        assert!(m.stats().spills >= 1, "{:?}", m.stats());
        assert!(!m.insert(key(5), value(3)).unwrap(), "in a run");
        assert_eq!(m.get(&key(5)).unwrap(), Some(value(1)));
        // Enough spills to merge level 0 (more than MAX_RUNS runs).
        for i in 200..(200 + 3 * 3 * MAX_RUNS as u64) {
            m.insert(key(i), value(i)).unwrap();
        }
        assert!(m.stats().merges >= 1, "{:?}", m.stats());
        assert!(!m.insert(key(5), value(4)).unwrap(), "in a merged run");
        assert_eq!(m.get(&key(5)).unwrap(), Some(value(1)));
        assert_eq!(m.get(&key(6)).unwrap(), None);
    }

    /// 200,000 inserts with a RAM budget of 4 KiB spill to runs and merge;
    /// every key is found with its value; RAM stays in the budget; the runs
    /// stay few.
    #[test]
    fn spill_map_many_inserts_stay_in_the_budget() {
        let dir = tempfile::tempdir().unwrap();
        let budget = 4 << 10;
        let mut m = SpillMap::<8, 16>::new(dir.path(), budget);
        let n = 200_000u64;
        for i in 0..n {
            // Every third number, so the numbers between are misses.
            assert!(m.insert(key(3 * i), value(i)).unwrap());
        }
        let s = m.stats();
        assert_eq!(s.records, n);
        assert!(s.spills >= n * 24 / budget as u64, "{s:?}");
        assert!(s.merges > 0, "{s:?}");
        assert!(s.ram_high_water <= budget, "{s:?}");
        // Spills of 170 records: levels 0 to 3; at most MAX_RUNS + 1 runs
        // of each level at once.
        assert!(s.most_runs <= 4 * (MAX_RUNS + 1), "{s:?}");
        for i in 0..n {
            assert_eq!(m.get(&key(3 * i)).unwrap(), Some(value(i)), "key {}", 3 * i);
        }
        for i in [1, 2, 3 * n, 3 * n / 2 + 1] {
            assert_eq!(m.get(&key(i)).unwrap(), None);
        }
    }

    /// Keys in no order: the key ranges of the runs overlap, and a lookup
    /// searches each run.
    #[test]
    fn spill_map_keys_in_no_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = SpillMap::<8, 16>::new(dir.path(), 1 << 10);
        // A permutation of 0..5,000 (5,003 is prime, 2 a generator mod it is
        // not needed: multiply by a unit).
        let n = 5_000u64;
        let order: Vec<u64> = (0..n).map(|i| (i * 2_741) % n).collect();
        for &i in &order {
            assert!(m.insert(key(i), value(i)).unwrap());
        }
        for &i in &order[..100] {
            assert!(!m.insert(key(i), value(i + 1)).unwrap());
        }
        assert!(m.stats().merges > 0, "{:?}", m.stats());
        for i in 0..n {
            assert_eq!(m.get(&key(i)).unwrap(), Some(value(i)), "key {i}");
        }
        assert_eq!(m.get(&key(n)).unwrap(), None);
    }
}
