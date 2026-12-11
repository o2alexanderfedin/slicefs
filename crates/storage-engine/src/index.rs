//! The index: id to place. New entries are in a map in RAM; a full map
//! becomes a sorted run in a scratch file. The index is made again from the
//! pack tables at each open, so nothing of it must survive.
//!
//! RAM for a run in a file: 10 bits per id (a bloom filter) and one id per
//! block of [`BLOCK`] entries.

use crate::pack::{ID, Loc, corrupt, id_at, short_hash, u32_at, u64_at};
use object_core::ObjectId;
use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use storage::{ErrorKind, Result, Scratch};

const ENTRY: usize = ID + 21;
/// The entries of a block.
const BLOCK: usize = 64;
const HASH: usize = 16;
const FULL: usize = BLOCK * ENTRY + HASH;
/// The bytes of one write of a run.
const WRITE: usize = 256 << 10;
const BITS: u64 = 10;
const PROBES: usize = 7;

/// The RAM margin of #227 (an owner value; Phase 47 research flag): the
/// structural peak of the index at 10 times the ids is at most this times
/// the peak at 1 times. `tests/index_memory.rs` and `index-bench --compare`
/// read it from here; there is no copy of the value. The recommended default
/// stays until the owner sets it.
#[cfg_attr(not(feature = "index-internals"), allow(dead_code, reason = "used by index-bench and the tests through the feature"))]
pub const INDEX_RAM_MARGIN: f64 = 1.25;
/// The lookup margin of #227 (an owner value; Phase 47 research flag): a
/// warm lookup of the new index takes at most this times the ns of the
/// baseline. `index-bench --compare` reads it from here; there is no copy of
/// the value. The recommended default stays until the owner sets it.
#[cfg_attr(not(feature = "index-internals"), allow(dead_code, reason = "used by index-bench and the tests through the feature"))]
pub const INDEX_LOOKUP_MARGIN: f64 = 2.0;
/// The bytes of one entry of a map in RAM: an estimate, which index-bench
/// checks against the heap.
const MEM_ENTRY: usize = 96;
/// The bytes of one run besides its buffers: an estimate, which index-bench
/// checks against the heap.
const RUN_FIXED: usize = 192;

/// Makes scratch names that no other session of this process takes.
static NAMES: AtomicU64 = AtomicU64::new(0);

/// Makes a new scratch file.
pub fn new_file(scratch: &dyn Scratch, kind: &str) -> Result<String> {
    loop {
        let n = NAMES.fetch_add(1, Ordering::Relaxed);
        let name = format!("{kind}-{n:08x}");
        match scratch.create(&name) {
            // Another process has it.
            Err(e) if e.kind == ErrorKind::AlreadyExists => {}
            r => return r.map(|()| name),
        }
    }
}

struct Bloom(Vec<u64>);

impl Bloom {
    fn new(ids: u64) -> Self {
        Bloom(vec![0; (ids * BITS).div_ceil(64).max(1) as usize])
    }

    /// The bits of an id. An id is a hash, so its own bytes are random.
    fn bits(&self, id: &ObjectId) -> impl Iterator<Item = (usize, u64)> + use<> {
        let n = self.0.len() as u64 * 64;
        let (a, b) = (u64_at(&id.0, 1), u64_at(&id.0, 9) | 1);
        (0..PROBES as u64).map(move |i| {
            let bit = a.wrapping_add(b.wrapping_mul(i)) % n;
            ((bit / 64) as usize, 1 << (bit % 64))
        })
    }

    fn add(&mut self, id: &ObjectId) {
        for (w, bit) in self.bits(id) {
            self.0[w] |= bit;
        }
    }

    fn may_have(&self, id: &ObjectId) -> bool {
        self.bits(id).all(|(w, bit)| self.0[w] & bit != 0)
    }
}

/// A sorted run in a scratch file, which is removed with it.
pub struct FileRun {
    scratch: Arc<dyn Scratch>,
    name: String,
    count: u64,
    /// The first id of each block.
    first: Vec<ObjectId>,
    bloom: Bloom,
}

impl Drop for FileRun {
    fn drop(&mut self) {
        // The next open as Writer removes what stays.
        let _ = self.scratch.remove(&self.name);
    }
}

impl FileRun {
    /// The bytes of the filter and of the first ids.
    fn held_bytes(&self) -> usize {
        self.bloom.0.capacity() * 8 + self.first.capacity() * size_of::<ObjectId>()
    }

    fn block(&self, b: usize) -> Result<Vec<(ObjectId, Loc)>> {
        let n = (self.count - (b * BLOCK) as u64).min(BLOCK as u64) as usize;
        let mut buf = vec![0; n * ENTRY + HASH];
        self.scratch.read(&self.name, (b * FULL) as u64, &mut buf)?;
        let (data, hash) = buf.split_at(n * ENTRY);
        if short_hash(data) != *hash {
            return Err(corrupt("index.block"));
        }
        Ok(data
            .as_chunks::<ENTRY>()
            .0
            .iter()
            .map(|e| {
                let loc = Loc {
                    pack: u64_at(e, ID),
                    off: u32_at(e, ID + 8),
                    stored: u32_at(e, ID + 12),
                    raw: u32_at(e, ID + 16),
                    kind: e[ID + 20],
                };
                (id_at(e, 0), loc)
            })
            .collect())
    }

    /// The block that can have the id.
    fn block_of(&self, id: &ObjectId) -> Option<usize> {
        if !self.bloom.may_have(id) {
            return None;
        }
        self.first.partition_point(|f| f <= id).checked_sub(1)
    }
}

/// Sorted entries that do not change.
pub enum Run {
    Mem(BTreeMap<ObjectId, Loc>),
    File(FileRun),
}

pub type Runs = Vec<Arc<Run>>;

impl Run {
    /// The bytes that the run holds in RAM.
    fn held_bytes(&self) -> usize {
        RUN_FIXED
            + match self {
                Run::Mem(m) => m.len() * MEM_ENTRY,
                Run::File(f) => f.held_bytes(),
            }
    }

    pub fn count(&self) -> u64 {
        match self {
            Run::Mem(m) => m.len() as u64,
            Run::File(f) => f.count,
        }
    }

    pub fn find(&self, id: &ObjectId) -> Result<Option<Loc>> {
        match self {
            Run::Mem(m) => Ok(m.get(id).copied()),
            Run::File(f) => {
                let Some(b) = f.block_of(id) else {
                    return Ok(None);
                };
                let block = f.block(b)?;
                let at = block.binary_search_by(|(i, _)| i.cmp(id));
                Ok(at.ok().map(|i| block[i].1))
            }
        }
    }
}

/// Looks in the newest run first.
pub fn find(runs: &[Arc<Run>], id: &ObjectId) -> Result<Option<Loc>> {
    for r in runs.iter().rev() {
        if let Some(l) = r.find(id)? {
            return Ok(Some(l));
        }
    }
    Ok(None)
}

/// An index that grows.
pub struct Index {
    scratch: Arc<dyn Scratch>,
    in_ram: usize,
    mem: BTreeMap<ObjectId, Loc>,
    runs: Runs,
    /// The most bytes held since `new` or `reset_peak`, with the merges.
    #[cfg_attr(not(feature = "index-internals"), allow(dead_code, reason = "read by index-bench and the tests through the feature"))]
    peak: usize,
}

impl Index {
    pub fn new(scratch: Arc<dyn Scratch>, in_ram: usize) -> Self {
        Index {
            scratch,
            in_ram,
            mem: BTreeMap::new(),
            runs: Vec::new(),
            peak: 0,
        }
    }

    /// Adds an object. Of two places the newer one counts.
    pub fn add(&mut self, id: ObjectId, loc: Loc) -> Result<()> {
        self.mem.insert(id, loc);
        if self.mem.len() >= self.in_ram {
            let full = std::mem::take(&mut self.mem);
            self.runs.push(Arc::new(Run::Mem(full)));
            let peak = settle(&self.scratch, &mut self.runs)?;
            self.peak = self.peak.max(peak);
        }
        Ok(())
    }

    pub fn find(&self, id: &ObjectId) -> Result<Option<Loc>> {
        match self.mem.get(id) {
            Some(l) => Ok(Some(*l)),
            None => find(&self.runs, id),
        }
    }
}

/// What the index holds in RAM, for index-bench and the tests. A model of
/// the structures, not a heap count.
#[doc(hidden)]
#[cfg_attr(not(feature = "index-internals"), allow(dead_code, reason = "used by index-bench and the tests through the feature"))]
impl Index {
    /// The map entries, and for each run its fixed bytes, its filter and its
    /// first ids. The cache bytes are 0: today there is no cache.
    pub fn held_bytes(&self) -> usize {
        self.mem.len() * MEM_ENTRY + runs_bytes(&self.runs)
    }

    /// The most of `held_bytes` since `new` or `reset_peak`, with the bytes
    /// that a merge holds while it runs.
    pub fn peak_bytes(&self) -> usize {
        self.peak.max(self.held_bytes())
    }

    pub fn reset_peak(&mut self) {
        self.peak = self.held_bytes();
    }

    /// Today there is no cache, so this does nothing. From plan 47-03 on it
    /// empties the page cache.
    pub fn clear_cache(&self) {}

    pub fn run_count(&self) -> usize {
        self.runs.len()
    }
}

/// Walks one run. It holds one block.
struct Cursor {
    run: Arc<Run>,
    /// For a map: give ids after this one.
    after: Option<ObjectId>,
    block: std::vec::IntoIter<(ObjectId, Loc)>,
    /// The bytes of the block that it holds.
    block_bytes: usize,
    next_block: usize,
    now: Option<(ObjectId, Loc)>,
}

impl Cursor {
    fn new(run: &Arc<Run>, after: Option<ObjectId>) -> Result<Self> {
        let next_block = match (&**run, &after) {
            (Run::File(f), Some(id)) => {
                let b = f.first.partition_point(|x| x <= id);
                b.saturating_sub(1)
            }
            _ => 0,
        };
        let mut c = Cursor {
            run: run.clone(),
            after,
            block: Vec::new().into_iter(),
            block_bytes: 0,
            next_block,
            now: None,
        };
        c.step()?;
        while c.now.is_some_and(|(id, _)| after.is_some_and(|a| id <= a)) {
            c.step()?;
        }
        Ok(c)
    }

    fn step(&mut self) -> Result<()> {
        match &*self.run {
            Run::Mem(m) => {
                let from = self.after.map_or(Bound::Unbounded, Bound::Excluded);
                let next = m.range((from, Bound::Unbounded)).next();
                self.now = next.map(|(id, l)| (*id, *l));
                self.after = self.now.map(|(id, _)| id).or(self.after);
            }
            Run::File(f) => {
                self.now = self.block.next();
                if self.now.is_none() && self.next_block < f.first.len() {
                    let block = f.block(self.next_block)?;
                    self.block_bytes = block.capacity() * size_of::<(ObjectId, Loc)>();
                    self.block = block.into_iter();
                    self.next_block += 1;
                    self.now = self.block.next();
                }
            }
        }
        Ok(())
    }
}

/// Walks many runs in the order of the ids. Of two entries with one id the
/// one of the newer run comes, once.
pub struct Merge {
    /// From the oldest to the newest.
    cursors: Vec<Cursor>,
}

impl Merge {
    pub fn new(runs: &[Arc<Run>], after: Option<ObjectId>) -> Result<Self> {
        let cursors = runs.iter().map(|r| Cursor::new(r, after));
        Ok(Merge {
            cursors: cursors.collect::<Result<_>>()?,
        })
    }

    /// The bytes of the blocks that the cursors hold.
    fn held_bytes(&self) -> usize {
        self.cursors.iter().map(|c| c.block_bytes).sum()
    }

    #[allow(clippy::should_implement_trait, reason = "a fallible step, not an Iterator; the lint fires when index-internals makes the module public")]
    pub fn next(&mut self) -> Result<Option<(ObjectId, Loc)>> {
        let Some(least) = self.cursors.iter().filter_map(|c| c.now).map(|e| e.0).min() else {
            return Ok(None);
        };
        let mut found = None;
        for c in &mut self.cursors {
            if let Some((id, l)) = c.now
                && id == least
            {
                found = Some((id, l));
                c.step()?;
            }
        }
        Ok(found)
    }
}

/// Makes a run of entries that come in order. A small run stays in RAM.
pub struct Builder {
    scratch: Arc<dyn Scratch>,
    /// The most entries that stay in RAM.
    in_ram: usize,
    ram: BTreeMap<ObjectId, Loc>,
    file: Option<FileRun>,
    /// Bytes that are not written yet.
    buf: Vec<u8>,
    written: u64,
    block_at: usize,
    /// How many entries can come at the most.
    most: u64,
}

impl Builder {
    pub fn new(scratch: &Arc<dyn Scratch>, in_ram: usize, most: u64) -> Self {
        Builder {
            scratch: scratch.clone(),
            in_ram,
            ram: BTreeMap::new(),
            file: None,
            buf: Vec::new(),
            written: 0,
            block_at: 0,
            most,
        }
    }

    /// The bytes that the builder holds: its buffer, its map, and the filter
    /// and the first ids of its run.
    fn held_bytes(&self) -> usize {
        self.buf.capacity() + self.ram.len() * MEM_ENTRY + self.file.as_ref().map_or(0, FileRun::held_bytes)
    }

    pub fn add(&mut self, id: ObjectId, loc: Loc) -> Result<()> {
        if self.file.is_none() {
            self.ram.insert(id, loc);
            if self.ram.len() <= self.in_ram {
                return Ok(());
            }
            self.file = Some(FileRun {
                scratch: self.scratch.clone(),
                name: new_file(&*self.scratch, "run")?,
                count: 0,
                first: Vec::new(),
                bloom: Bloom::new(self.most),
            });
            for (id, loc) in std::mem::take(&mut self.ram) {
                self.write_entry(id, loc)?;
            }
            return Ok(());
        }
        self.write_entry(id, loc)
    }

    fn write_entry(&mut self, id: ObjectId, l: Loc) -> Result<()> {
        let Some(f) = &mut self.file else {
            return Ok(());
        };
        if f.count.is_multiple_of(BLOCK as u64) {
            f.first.push(id);
            self.block_at = self.buf.len();
        }
        f.count += 1;
        f.bloom.add(&id);
        self.buf.extend_from_slice(&id.0);
        self.buf.extend_from_slice(&l.pack.to_le_bytes());
        for n in [l.off, l.stored, l.raw] {
            self.buf.extend_from_slice(&n.to_le_bytes());
        }
        self.buf.push(l.kind);
        if f.count.is_multiple_of(BLOCK as u64) {
            self.end_block();
            if self.buf.len() >= WRITE {
                self.write()?;
            }
        }
        Ok(())
    }

    fn end_block(&mut self) {
        let hash = short_hash(&self.buf[self.block_at..]);
        self.buf.extend_from_slice(&hash);
    }

    fn write(&mut self) -> Result<()> {
        if let Some(f) = &self.file {
            self.scratch.write(&f.name, self.written, &self.buf)?;
        }
        self.written += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }

    pub fn finish(mut self) -> Result<Run> {
        if let Some(f) = &self.file {
            if !f.count.is_multiple_of(BLOCK as u64) {
                self.end_block();
            }
            if !self.buf.is_empty() {
                self.write()?;
            }
        }
        Ok(match self.file {
            Some(f) => Run::File(f),
            None => Run::Mem(self.ram),
        })
    }
}

fn runs_bytes(runs: &[Arc<Run>]) -> usize {
    runs.iter().map(|r| r.held_bytes()).sum()
}

/// Moves maps to files and puts small files together. Gives the most bytes
/// that the runs and the merges held.
pub fn settle(scratch: &Arc<dyn Scratch>, runs: &mut Runs) -> Result<usize> {
    let mut peak = runs_bytes(runs);
    while let Some(at) = unsettled(runs) {
        let (new, merging) = merged_peak(scratch, &runs[at.clone()])?;
        peak = peak.max(runs_bytes(runs) + merging);
        runs.splice(at, [Arc::new(new)]);
        peak = peak.max(runs_bytes(runs));
    }
    Ok(peak)
}

/// The runs that become one run next.
pub fn unsettled(runs: &[Arc<Run>]) -> Option<std::ops::Range<usize>> {
    if let Some(i) = runs.iter().position(|r| matches!(&**r, Run::Mem(_))) {
        return Some(i..i + 1);
    }
    // The sizes of the files at least halve from one to the next.
    let pair = (1..runs.len()).find(|i| runs[i - 1].count() < 2 * runs[*i].count());
    pair.map(|i| i - 1..i + 1)
}

/// Puts runs together. The newer ones are later in the list.
#[cfg_attr(not(feature = "index-internals"), allow(dead_code, reason = "settle uses merged_peak; the tests use this through the feature"))]
pub fn merged(scratch: &Arc<dyn Scratch>, runs: &[Arc<Run>]) -> Result<Run> {
    merged_peak(scratch, runs).map(|(run, _)| run)
}

/// Like [`merged`], and gives the most bytes that the merge held besides
/// its runs, seen at each block end.
fn merged_peak(scratch: &Arc<dyn Scratch>, runs: &[Arc<Run>]) -> Result<(Run, usize)> {
    let most = runs.iter().map(|r| r.count()).sum();
    let mut b = Builder::new(scratch, 0, most);
    let mut m = Merge::new(runs, None)?;
    let (mut n, mut peak) = (0usize, 0);
    while let Some((id, l)) = m.next()? {
        b.add(id, l)?;
        n += 1;
        if n.is_multiple_of(BLOCK) {
            peak = peak.max(b.held_bytes() + m.held_bytes());
        }
    }
    peak = peak.max(b.held_bytes() + m.held_bytes());
    Ok((b.finish()?, peak))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::object_id;
    use storage::TempScratch;

    /// A scratch that counts its reads.
    struct CountReads {
        inner: TempScratch,
        reads: AtomicU64,
    }

    impl Scratch for CountReads {
        fn create(&self, name: &str) -> Result<()> {
            self.inner.create(name)
        }

        fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
            self.inner.write(name, off, data)
        }

        fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.inner.read(name, off, buf)
        }

        fn remove(&self, name: &str) -> Result<()> {
            self.inner.remove(name)
        }
    }

    /// An index with one file run of 20,000 ids: 313 blocks, so 2 levels of
    /// fences.
    fn two_levels(s: Arc<dyn Scratch>, cache: usize) -> Index {
        let mut ix = Index::new(s, 20_000, cache);
        for n in 0..20_000 {
            let (id, l) = entry(n, 1);
            ix.add(id, l).unwrap();
        }
        assert_eq!(ix.run_count(), 1);
        let Run::File(f) = &*ix.runs[0] else { panic!("a file") };
        assert_eq!(f.depth(), 2);
        ix
    }

    fn entry(n: u64, pack: u64) -> (ObjectId, Loc) {
        let loc = Loc {
            pack,
            off: n as u32,
            stored: 1,
            raw: 2,
            kind: 0,
        };
        (object_id(&n.to_le_bytes()), loc)
    }

    /// The newest place of an object counts, in RAM and in files.
    #[test]
    fn the_newest_place_counts() {
        let dir = tempfile::tempdir().unwrap();
        for in_ram in [1, 7, 10_000] {
            let mut ix = Index::new(Arc::new(TempScratch::new(dir.path())), in_ram, DEFAULT_CACHE);
            let mut want = BTreeMap::new();
            for (pack, range) in [(1, 0..500u64), (2, 300..431), (3, 900..901)] {
                for n in range {
                    let (id, l) = entry(n, pack);
                    ix.add(id, l).unwrap();
                    want.insert(id, l);
                }
            }
            for n in 0..1000 {
                let (id, _) = entry(n, 0);
                assert_eq!(ix.find(&id).unwrap(), want.get(&id).copied());
            }
        }
        // No file has a name.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_damaged_run_is_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let s: Arc<dyn Scratch> = Arc::new(TempScratch::new(dir.path()));
        let map = (0..200).map(|n| entry(n, 1)).collect();
        let cache = Arc::new(PageCache::new(DEFAULT_CACHE));
        let run = merged(&s, &cache, &[Arc::new(Run::Mem(map))]).unwrap();
        let Run::File(f) = &run else { panic!("a file") };
        s.write(&f.name, 5, b"x").unwrap();
        let e = (0..200).find_map(|n| run.find(&entry(n, 1).0).err());
        assert_eq!(e.unwrap().kind, ErrorKind::Corrupt);
    }

    /// The bytes that the index reports cover what it holds.
    #[test]
    fn the_peak_holds_what_the_index_holds() {
        let dir = tempfile::tempdir().unwrap();
        let mut ix = Index::new(Arc::new(TempScratch::new(dir.path())), 64, DEFAULT_CACHE);
        for n in 0..5_000 {
            let (id, l) = entry(n, 1);
            ix.add(id, l).unwrap();
        }
        assert!(ix.run_count() >= 1);
        assert!(ix.held_bytes() > 0);
        assert!(ix.peak_bytes() >= ix.held_bytes());
        ix.reset_peak();
        assert_eq!(ix.peak_bytes(), ix.held_bytes());
        let (id, l) = entry(4_321, 1);
        assert_eq!(ix.find(&id).unwrap(), Some(l));
        ix.clear_cache();
        assert_eq!(ix.find(&id).unwrap(), Some(l));
    }

    #[test]
    fn a_two_level_fence_tree_finds_every_id() {
        let dir = tempfile::tempdir().unwrap();
        let ix = two_levels(Arc::new(TempScratch::new(dir.path())), 1 << 20);
        for n in 0..20_000 {
            let (id, l) = entry(n, 1);
            assert_eq!(ix.find(&id).unwrap(), Some(l));
        }
        for n in 20_000..21_000 {
            assert_eq!(ix.find(&entry(n, 1).0).unwrap(), None);
        }
        // At the edge of a level: 123 blocks have 1 level, 124 blocks have 2.
        let s: Arc<dyn Scratch> = Arc::new(TempScratch::new(dir.path()));
        let cache = Arc::new(PageCache::new(DEFAULT_CACHE));
        for (count, depth) in [(123 * 64, 1), (123 * 64 + 1, 2)] {
            let map = (0..count).map(|n| entry(n, 1)).collect();
            let run = merged(&s, &cache, &[Arc::new(Run::Mem(map))]).unwrap();
            let Run::File(f) = &run else { panic!("a file") };
            assert_eq!(f.depth(), depth);
            for n in 0..count {
                let (id, l) = entry(n, 1);
                assert_eq!(run.find(&id).unwrap(), Some(l));
            }
        }
    }

    /// A warm hit reads the block only; a cold hit also reads the fence
    /// pages, one for each level.
    #[test]
    fn a_warm_hit_reads_one_block() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(CountReads {
            inner: TempScratch::new(dir.path()),
            reads: AtomicU64::new(0),
        });
        let ix = two_levels(s.clone(), 1 << 20);
        let ids: Vec<_> = (0..20_000).map(|n| entry(n, 1).0).collect();
        for id in &ids {
            assert!(ix.find(id).unwrap().is_some());
        }
        let before = s.reads.load(Ordering::Relaxed);
        for id in &ids {
            assert!(ix.find(id).unwrap().is_some());
        }
        assert_eq!(s.reads.load(Ordering::Relaxed) - before, 20_000);
        ix.clear_cache();
        let before = s.reads.load(Ordering::Relaxed);
        assert!(ix.find(&ids[0]).unwrap().is_some());
        assert_eq!(s.reads.load(Ordering::Relaxed) - before, 3);
    }

    #[test]
    fn a_zero_budget_still_finds() {
        let dir = tempfile::tempdir().unwrap();
        let ix = two_levels(Arc::new(TempScratch::new(dir.path())), 0);
        let held = ix.held_bytes();
        for n in 0..20_000 {
            let (id, l) = entry(n, 1);
            assert_eq!(ix.find(&id).unwrap(), Some(l));
        }
        assert_eq!(ix.held_bytes(), held);
    }
}
