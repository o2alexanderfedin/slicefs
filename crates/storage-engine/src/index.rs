//! The index: id to place. New entries are in a map in RAM; a full map
//! becomes a sorted run in a scratch file. The index is made again from the
//! pack tables at each open, so nothing of it must survive.
//!
//! A run in a file has three regions, and all their offsets come from the
//! most entries that the run can get:
//!
//! - The data: blocks of [`BLOCK`] entries, block `b` at `b * FULL`.
//! - The filter: `parts(most)` pages of a bloom filter, from the side base
//!   `blocks(most) * FULL`. The part of an id is a range of its first digest
//!   bytes, and its 7 bits are in that part.
//! - The fences: a static tree of pages after the filter. Level 1 holds the
//!   first id of each block, level L+1 the first id of each page of level L.
//!
//! A lookup reads the filter part of the id; when the part says "maybe", it
//! goes down the tree and reads the block. It reads the filter parts and the
//! fence pages through a page cache with a byte budget, which each index
//! owns. So the RAM of an index is its map in RAM, its cache budget, and a
//! few numbers for each run in a file. The bound is for each index, not for
//! the process.

use crate::pack::{ID, Loc, corrupt, id_at, short_hash, u32_at, u64_at};
use object_core::ObjectId;
use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasherDefault;
use std::ops::Bound;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use storage::{ErrorKind, Result, Scratch};

const ENTRY: usize = ID + 21;
/// The entries of a block.
const BLOCK: usize = 64;
pub(crate) const HASH: usize = 16;
const FULL: usize = BLOCK * ENTRY + HASH;
/// The bytes of one write of a run.
const WRITE: usize = 256 << 10;
/// The bytes of a fence page: its ids, zeros, and the hash of the bytes
/// before the hash.
pub(crate) const PAGE: usize = 4096;
/// The ids of a fence page.
const FAN: usize = (PAGE - HASH) / ID;
/// The bits of the filter for each id that a run can get.
pub(crate) const BITS: u64 = 10;
pub(crate) const PROBES: u64 = 7;
/// The bits of a filter part: the bytes of a page before its hash.
pub(crate) const PART_BITS: u64 = ((PAGE - HASH) * 8) as u64;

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

/// The default budget of the page cache of one index: about the RAM of the
/// index before the fence tree at 9.5 million ids.
pub const DEFAULT_CACHE: usize = 16 << 20;

/// Makes scratch names that no other session of this process takes.
static NAMES: AtomicU64 = AtomicU64::new(0);

/// Makes a new scratch file. Gives its name and the number in the name,
/// which no other file of this process gets.
pub fn new_file(scratch: &dyn Scratch, kind: &str) -> Result<(String, u64)> {
    loop {
        let n = NAMES.fetch_add(1, Ordering::Relaxed);
        let name = format!("{kind}-{n:08x}");
        match scratch.create(&name) {
            // Another process has it.
            Err(e) if e.kind == ErrorKind::AlreadyExists => {}
            r => return r.map(|()| (name, n)),
        }
    }
}

/// The blocks of `n` entries.
fn blocks(n: u64) -> u64 {
    n.div_ceil(BLOCK as u64)
}

/// The units of level `l` over `blocks` blocks: the blocks at level 0, the
/// pages above.
fn units(blocks: u64, l: usize) -> u64 {
    (0..l).fold(blocks, |u, _| u.div_ceil(FAN as u64))
}

/// The levels of fences over `blocks` blocks: the top level has one page.
fn depth(blocks: u64) -> usize {
    (1..).find(|&d| units(blocks, d) <= 1).expect("a level")
}

/// The offset of the side region of a run of at most `most` entries: the
/// first filter part. It comes after the blocks.
fn side_base(most: u64) -> u64 {
    blocks(most) * FULL as u64
}

/// The filter parts of a run of at most `most` entries.
fn parts(most: u64) -> u64 {
    (most * BITS).div_ceil(PART_BITS).max(1)
}

/// The filter part of an id: a range of its first 8 digest bytes, read as a
/// big-endian number. The ids of a run come in order, so for ids of one tag
/// the part never goes down.
pub(crate) fn part_of(id: &ObjectId, parts: u64) -> u64 {
    let prefix = u64::from_be_bytes(id.0[1..9].try_into().expect("8 bytes"));
    ((u128::from(prefix) * u128::from(parts)) >> 64) as u64
}

/// The bits of an id in its filter part: the byte and the mask. Double
/// hashing on other bytes than those of the part. An id is a hash, so its
/// own bytes are random.
pub(crate) fn probes(id: &ObjectId) -> impl Iterator<Item = (usize, u8)> + use<> {
    let (a, b) = (u64_at(&id.0, 9), u64_at(&id.0, 17) | 1);
    (0..PROBES).map(move |i| {
        let bit = a.wrapping_add(b.wrapping_mul(i)) % PART_BITS;
        ((bit / 8) as usize, 1 << (bit % 8))
    })
}

/// Reads a page of a run file and checks its hash.
fn read_page(scratch: &dyn Scratch, name: &str, off: u64, op: &'static str) -> Result<Vec<u8>> {
    let mut buf = vec![0; PAGE];
    scratch.read(name, off, &mut buf)?;
    let (data, hash) = buf.split_at(PAGE - HASH);
    if short_hash(data) != *hash {
        return Err(corrupt(op));
    }
    Ok(buf)
}

/// The offset of the first page of each level, from level 1 up, for a run of
/// at most `most` entries. The levels come after the filter parts.
fn level_bases(most: u64) -> Vec<u64> {
    let b = blocks(most);
    let mut at = side_base(most) + parts(most) * PAGE as u64;
    (1..=depth(b))
        .map(|l| {
            let base = at;
            at += units(b, l) * PAGE as u64;
            base
        })
        .collect()
}

/// Pages read from scratch files, at most `budget` bytes. The page that was
/// used least recently goes first. There is no read under the lock.
///
/// A warm lookup reads its pages under the lock and does not clone them, and
/// the use order is a list in a slab, so a hit takes one lock, one hash
/// lookup and a few index writes (#496).
pub struct PageCache {
    budget: usize,
    pages: Mutex<Pages>,
}

/// A page in the cache: the run and the offset of the page in its file.
type Key = (u64, u64);

/// No slot.
const NIL: usize = usize::MAX;

/// Mixes the words of a key. A fixed hash: the keys come from this process,
/// not from a peer. The offsets are multiples of [`PAGE`], so `finish` mixes
/// all bits into the low bits.
#[derive(Default)]
struct KeyHasher(u64);

impl std::hash::Hasher for KeyHasher {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(u64::from(*b));
        }
    }

    fn write_u64(&mut self, x: u64) {
        self.0 = (self.0.rotate_left(29) ^ x).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }

    fn finish(&self) -> u64 {
        // The finish of murmur3.
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        h ^ (h >> 33)
    }
}

/// A page and its place in the use order.
struct Slot {
    key: Key,
    /// None when the slot is free.
    page: Option<Arc<[u8]>>,
    /// The slot used before this one.
    prev: usize,
    /// The next slot in use order, or in the free list when vacant.
    next: usize,
}

/// The pages, and their use order as a list through the slots. The slots
/// are at most the pages that the budget holds at one time.
struct Pages {
    map: HashMap<Key, usize, BuildHasherDefault<KeyHasher>>,
    slots: Vec<Slot>,
    /// Head of the free list, threaded through vacant slots.
    free: usize,
    /// The slot used least recently.
    head: usize,
    /// The slot used last.
    tail: usize,
    bytes: usize,
}

impl Default for Pages {
    fn default() -> Self {
        Pages {
            map: HashMap::default(),
            slots: Vec::new(),
            free: NIL,
            head: NIL,
            tail: NIL,
            bytes: 0,
        }
    }
}

impl Pages {
    /// Takes a slot out of the use order.
    fn unlink(&mut self, i: usize) {
        let (prev, next) = (self.slots[i].prev, self.slots[i].next);
        match prev {
            NIL => self.head = next,
            p => self.slots[p].next = next,
        }
        match next {
            NIL => self.tail = prev,
            n => self.slots[n].prev = prev,
        }
    }

    /// Puts a slot at the end of the use order.
    fn push_back(&mut self, i: usize) {
        self.slots[i].prev = self.tail;
        self.slots[i].next = NIL;
        match self.tail {
            NIL => self.head = i,
            t => self.slots[t].next = i,
        }
        self.tail = i;
    }

    /// The page of a key, which becomes the page used last.
    fn get(&mut self, key: Key) -> Option<&[u8]> {
        let i = *self.map.get(&key)?;
        if self.tail != i {
            self.unlink(i);
            self.push_back(i);
        }
        self.slots[i].page.as_deref()
    }

    fn insert(&mut self, key: Key, page: Arc<[u8]>) {
        self.bytes += page.len();
        let slot = Slot { key, page: Some(page), prev: NIL, next: NIL };
        let i = if self.free == NIL {
            self.slots.push(slot);
            self.slots.len() - 1
        } else {
            let i = self.free;
            self.free = self.slots[i].next;
            self.slots[i] = slot;
            i
        };
        self.push_back(i);
        self.map.insert(key, i);
    }

    fn remove(&mut self, key: Key) {
        if let Some(i) = self.map.remove(&key) {
            self.unlink(i);
            let page = self.slots[i].page.take().expect("a used slot has a page");
            self.bytes -= page.len();
            self.slots[i].prev = NIL;
            self.slots[i].next = self.free;
            self.free = i;
        }
    }
}

impl PageCache {
    pub fn new(budget: usize) -> Self {
        PageCache {
            budget,
            pages: Mutex::default(),
        }
    }

    /// Gives `f` of the page at an offset of a run. On a hit `f` runs under
    /// the lock. On a miss `load` reads the page with no lock held, and `f`
    /// runs after the page is in the cache. A page that is larger than the
    /// budget is not kept.
    pub(crate) fn with<R>(&self, key: Key, load: impl FnOnce() -> Result<Arc<[u8]>>, f: impl FnOnce(&[u8]) -> R) -> Result<R> {
        let mut p = self.pages.lock().unwrap();
        if let Some(page) = p.get(key) {
            return Ok(f(page));
        }
        drop(p);
        let page = load()?;
        if page.len() <= self.budget {
            let mut p = self.pages.lock().unwrap();
            // Another thread can have loaded it.
            p.remove(key);
            // Room first, so the slots are at most the pages of the budget.
            while p.bytes + page.len() > self.budget {
                let old = p.head;
                if old == NIL {
                    break;
                }
                let k = p.slots[old].key;
                p.remove(k);
            }
            p.insert(key, page.clone());
        }
        Ok(f(&page))
    }

    /// Removes the pages of a run.
    fn remove_run(&self, run: u64) {
        let mut p = self.pages.lock().unwrap();
        let mut i = p.head;
        while i != NIL {
            let key = p.slots[i].key;
            // Save the successor before remove threads the slot into the
            // free list. Surviving pages keep their LRU order.
            let next = p.slots[i].next;
            if key.0 == run {
                p.remove(key);
            }
            i = next;
        }
    }

    fn clear(&self) {
        *self.pages.lock().unwrap() = Pages::default();
    }

    /// The bytes of the pages that the cache holds.
    pub(crate) fn bytes(&self) -> usize {
        self.pages.lock().unwrap().bytes
    }
}

/// A sorted run in a scratch file, which is removed with it.
pub struct FileRun {
    scratch: Arc<dyn Scratch>,
    name: String,
    /// The number in the name: the key of its pages in the cache.
    id: u64,
    count: u64,
    /// The offset of the first page of each level of fences, from level 1 up.
    bases: Vec<u64>,
    /// The levels of fences: the root is the one page of the top level.
    depth: usize,
    /// The offset of the first filter part.
    side: u64,
    /// The filter parts.
    parts: u64,
    cache: Arc<PageCache>,
}

impl Drop for FileRun {
    fn drop(&mut self) {
        // The pages first: a page of the file must not outlive it.
        self.cache.remove_run(self.id);
        // The next open as Writer removes what stays.
        let _ = self.scratch.remove(&self.name);
    }
}

impl FileRun {
    /// The bytes of the level offsets: a few numbers.
    fn held_bytes(&self) -> usize {
        self.bases.capacity() * 8
    }

    /// Gives `f` of the page at an offset of the side region, from the cache
    /// or from the file.
    fn cached<R>(&self, off: u64, op: &'static str, f: impl FnOnce(&[u8]) -> R) -> Result<R> {
        let load = || read_page(&*self.scratch, &self.name, off, op).map(Into::into);
        self.cache.with((self.id, off), load, f)
    }

    /// False when the run does not have the id: its filter part says so.
    fn may_have(&self, id: &ObjectId) -> Result<bool> {
        let off = self.side + part_of(id, self.parts) * PAGE as u64;
        self.cached(off, "index.filter", |part| probes(id).all(|(byte, mask)| part[byte] & mask != 0))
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

    /// The block that can have the id: down the tree from the root.
    fn block_of(&self, id: &ObjectId) -> Result<Option<usize>> {
        if !self.may_have(id)? {
            return Ok(None);
        }
        let b = blocks(self.count);
        let mut at = 0;
        for l in (1..=self.depth).rev() {
            let n = (units(b, l - 1) - at * FAN as u64).min(FAN as u64) as usize;
            // Page `at` of fence level `l`.
            let off = self.bases[l - 1] + at * PAGE as u64;
            let below = self.cached(off, "index.fence", |page| {
                let fences = page[..n * ID].as_chunks::<ID>().0;
                fences.partition_point(|f| f <= &id.0)
            })?;
            // None at the root: the id is below the run.
            let Some(i) = below.checked_sub(1) else {
                return Ok(None);
            };
            at = at * FAN as u64 + i as u64;
        }
        Ok(Some(at as usize))
    }
}

#[cfg(test)]
impl FileRun {
    fn depth(&self) -> usize {
        self.depth
    }

    fn bases(&self) -> &[u64] {
        &self.bases
    }

    /// The offset of the filter part of an id.
    fn part_at(&self, id: &ObjectId) -> u64 {
        self.side + part_of(id, self.parts) * PAGE as u64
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
                let Some(b) = f.block_of(id)? else {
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
    /// The filter parts and the fence pages of the runs.
    cache: Arc<PageCache>,
    mem: BTreeMap<ObjectId, Loc>,
    runs: Runs,
    /// The most bytes held since `new` or `reset_peak`, with the merges.
    #[cfg_attr(not(feature = "index-internals"), allow(dead_code, reason = "read by index-bench and the tests through the feature"))]
    peak: usize,
}

impl Index {
    /// `cache_bytes` is the budget of the page cache of this index.
    pub fn new(scratch: Arc<dyn Scratch>, in_ram: usize, cache_bytes: usize) -> Self {
        Index {
            scratch,
            in_ram,
            cache: Arc::new(PageCache::new(cache_bytes)),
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
            // A merge reads no page, so the cache does not grow while it runs.
            let cache = self.cache.bytes();
            let peak = settle(&self.scratch, &self.cache, &mut self.runs)?;
            self.peak = self.peak.max(peak + cache);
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
    /// The pages of the cache, the map entries, and for each run its fixed
    /// bytes and its level offsets.
    pub fn held_bytes(&self) -> usize {
        self.cache.bytes() + self.mem.len() * MEM_ENTRY + runs_bytes(&self.runs)
    }

    /// The most of `held_bytes` since `new` or `reset_peak`, with the bytes
    /// that a merge holds while it runs.
    pub fn peak_bytes(&self) -> usize {
        self.peak.max(self.held_bytes())
    }

    pub fn reset_peak(&mut self) {
        self.peak = self.held_bytes();
    }

    /// Empties the page cache.
    pub fn clear_cache(&self) {
        self.cache.clear();
    }

    pub fn run_count(&self) -> usize {
        self.runs.len()
    }

    /// The most levels of fences of a run in a file; 0 when there is none.
    pub fn max_depth(&self) -> usize {
        let depth = |r: &Arc<Run>| match &**r {
            Run::File(f) => f.depth,
            Run::Mem(_) => 0,
        };
        self.runs.iter().map(depth).max().unwrap_or(0)
    }
}

/// Walks one run. It holds one block.
struct Cursor {
    run: Arc<Run>,
    /// For a map: the last id it gave.
    after: Option<ObjectId>,
    block: std::vec::IntoIter<(ObjectId, Loc)>,
    /// The bytes of the block that it holds.
    block_bytes: usize,
    next_block: usize,
    now: Option<(ObjectId, Loc)>,
}

impl Cursor {
    fn new(run: &Arc<Run>) -> Result<Self> {
        let mut c = Cursor {
            run: run.clone(),
            after: None,
            block: Vec::new().into_iter(),
            block_bytes: 0,
            next_block: 0,
            now: None,
        };
        c.step()?;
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
                if self.now.is_none() && (self.next_block as u64) < blocks(f.count) {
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
    pub fn new(runs: &[Arc<Run>]) -> Result<Self> {
        let cursors = runs.iter().map(Cursor::new);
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

/// Makes a run in a file of entries that come in order. The filter and the
/// fence tree are written while the entries come: the builder holds one
/// filter part and one page of each level of fences.
pub struct Builder {
    scratch: Arc<dyn Scratch>,
    cache: Arc<PageCache>,
    /// Made at the first entry: a builder with no entry makes no file.
    file: Option<FileRun>,
    /// Bytes that are not written yet.
    buf: Vec<u8>,
    written: u64,
    block_at: usize,
    /// The open page of each level of fences, from level 1 up: its ids.
    open: Vec<Vec<u8>>,
    /// The pages written at each level.
    pages: Vec<u64>,
    /// The bits of the open filter part.
    part: Vec<u8>,
    /// The number of the open filter part.
    part_no: u64,
    /// The filter parts before this one are in the file.
    parts_done: u64,
    /// How many entries can come at the most.
    most: u64,
}

impl Builder {
    pub fn new(scratch: &Arc<dyn Scratch>, cache: &Arc<PageCache>, most: u64) -> Self {
        Builder {
            scratch: scratch.clone(),
            cache: cache.clone(),
            file: None,
            buf: Vec::new(),
            written: 0,
            block_at: 0,
            open: Vec::new(),
            pages: Vec::new(),
            part: Vec::new(),
            part_no: 0,
            parts_done: 0,
            most,
        }
    }

    /// The bytes that the builder holds: its buffer, its open pages, its
    /// filter part, and the numbers of its run.
    fn held_bytes(&self) -> usize {
        let open: usize = self.open.iter().map(Vec::capacity).sum();
        self.buf.capacity() + open + self.part.capacity() + self.file.as_ref().map_or(0, FileRun::held_bytes)
    }

    pub fn add(&mut self, id: ObjectId, l: Loc) -> Result<()> {
        if self.file.is_none() {
            let (name, n) = new_file(&*self.scratch, "run")?;
            self.file = Some(FileRun {
                scratch: self.scratch.clone(),
                name,
                id: n,
                count: 0,
                bases: level_bases(self.most),
                depth: 0,
                side: side_base(self.most),
                parts: parts(self.most),
                cache: self.cache.clone(),
            });
            self.part = vec![0; PAGE - HASH];
        }
        self.filter(&id)?;
        let f = self.file.as_mut().expect("a file");
        let new_block = f.count.is_multiple_of(BLOCK as u64);
        f.count += 1;
        let full = f.count.is_multiple_of(BLOCK as u64);
        if new_block {
            self.fence(0, &id.0)?;
            self.block_at = self.buf.len();
        }
        self.buf.extend_from_slice(&id.0);
        self.buf.extend_from_slice(&l.pack.to_le_bytes());
        for n in [l.off, l.stored, l.raw] {
            self.buf.extend_from_slice(&n.to_le_bytes());
        }
        self.buf.push(l.kind);
        if full {
            self.end_block();
            if self.buf.len() >= WRITE {
                self.write()?;
            }
        }
        Ok(())
    }

    /// Sets the bits of an id in its filter part. When the id is in another
    /// part than the open one, the open part goes to the file first.
    fn filter(&mut self, id: &ObjectId) -> Result<()> {
        let f = self.file.as_ref().expect("a file");
        let (side, p) = (f.side, part_of(id, f.parts));
        if p != self.part_no {
            self.write_part()?;
            self.empty_parts(p)?;
            if p < self.parts_done {
                // The part went down: the ids have another tag now. The part
                // is in the file; its bits stay.
                let f = self.file.as_ref().expect("a file");
                let mut page = read_page(&*self.scratch, &f.name, side + p * PAGE as u64, "index.filter")?;
                page.truncate(PAGE - HASH);
                self.part = page;
            }
            self.part_no = p;
        }
        for (byte, mask) in probes(id) {
            self.part[byte] |= mask;
        }
        Ok(())
    }

    /// Writes the open filter part with its hash, and empties the buffer.
    fn write_part(&mut self) -> Result<()> {
        let f = self.file.as_ref().expect("a file");
        let mut page = std::mem::take(&mut self.part);
        let hash = short_hash(&page);
        page.extend_from_slice(&hash);
        self.scratch.write(&f.name, f.side + self.part_no * PAGE as u64, &page)?;
        page.truncate(PAGE - HASH);
        page.fill(0);
        self.part = page;
        self.parts_done = self.parts_done.max(self.part_no + 1);
        Ok(())
    }

    /// Writes empty filter parts from the first part that is not in the file
    /// up to part `end`. A lookup must never read a part that is not written:
    /// past the end of the file, a read fails.
    fn empty_parts(&mut self, end: u64) -> Result<()> {
        if self.parts_done >= end {
            return Ok(());
        }
        let f = self.file.as_ref().expect("a file");
        let mut empty = vec![0; PAGE - HASH];
        let hash = short_hash(&empty);
        empty.extend_from_slice(&hash);
        for p in self.parts_done..end {
            self.scratch.write(&f.name, f.side + p * PAGE as u64, &empty)?;
        }
        self.parts_done = end;
        Ok(())
    }

    /// Adds the first id of a unit to the open page of level `l + 1`.
    fn fence(&mut self, l: usize, id: &[u8]) -> Result<()> {
        if self.open.len() == l {
            self.open.push(Vec::with_capacity(PAGE));
            self.pages.push(0);
        }
        self.open[l].extend_from_slice(id);
        if self.open[l].len() == FAN * ID {
            self.write_page(l)?;
        }
        Ok(())
    }

    /// Writes the open page of level `l + 1` and gives its first id to the
    /// level above. Above the root that id is not used.
    fn write_page(&mut self, l: usize) -> Result<()> {
        let Some(f) = &self.file else {
            return Ok(());
        };
        let mut page = std::mem::take(&mut self.open[l]);
        page.resize(PAGE - HASH, 0);
        let hash = short_hash(&page);
        page.extend_from_slice(&hash);
        let off = f.bases[l] + self.pages[l] * PAGE as u64;
        self.scratch.write(&f.name, off, &page)?;
        self.pages[l] += 1;
        let first = page[..ID].to_vec();
        page.clear();
        self.open[l] = page;
        self.fence(l + 1, &first)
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
        let Some(count) = self.file.as_ref().map(|f| f.count) else {
            return Ok(Run::Mem(BTreeMap::new()));
        };
        if !count.is_multiple_of(BLOCK as u64) {
            self.end_block();
        }
        if !self.buf.is_empty() {
            self.write()?;
        }
        // The open filter part, and every part after it.
        self.write_part()?;
        let parts = self.file.as_ref().map_or(0, |f| f.parts);
        self.empty_parts(parts)?;
        // The open pages up to the root; a full page is written already.
        let depth = depth(blocks(count));
        for l in 0..depth {
            if self.open.get(l).is_some_and(|p| !p.is_empty()) {
                self.write_page(l)?;
            }
        }
        let mut f = self.file.take().expect("a file");
        f.depth = depth;
        Ok(Run::File(f))
    }
}

fn runs_bytes(runs: &[Arc<Run>]) -> usize {
    runs.iter().map(|r| r.held_bytes()).sum()
}

/// Moves maps to files and puts small files together. Gives the most bytes
/// that the runs and the merges held.
pub fn settle(scratch: &Arc<dyn Scratch>, cache: &Arc<PageCache>, runs: &mut Runs) -> Result<usize> {
    let mut peak = runs_bytes(runs);
    while let Some(at) = unsettled(runs) {
        let (new, merging) = merged_peak(scratch, cache, &runs[at.clone()])?;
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
pub fn merged(scratch: &Arc<dyn Scratch>, cache: &Arc<PageCache>, runs: &[Arc<Run>]) -> Result<Run> {
    merged_peak(scratch, cache, runs).map(|(run, _)| run)
}

/// Like [`merged`], and gives the most bytes that the merge held besides
/// its runs, seen at each block end.
fn merged_peak(scratch: &Arc<dyn Scratch>, cache: &Arc<PageCache>, runs: &[Arc<Run>]) -> Result<(Run, usize)> {
    let most = runs.iter().map(|r| r.count()).sum();
    let mut b = Builder::new(scratch, cache, most);
    let mut m = Merge::new(runs)?;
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

    /// A warm hit reads the block only; a cold hit also reads the filter part
    /// and the fence pages, one for each level.
    #[test]
    fn a_warm_hit_reads_one_block() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(CountReads {
            inner: TempScratch::new(dir.path()),
            reads: AtomicU64::new(0),
        });
        let ix = two_levels(s.clone(), 1 << 20);
        // The ids of one tag come in the order of their filter parts, so the
        // builder never reads a part back.
        assert_eq!(s.reads.load(Ordering::Relaxed), 0);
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
        assert_eq!(s.reads.load(Ordering::Relaxed) - before, 4);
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

    /// The scratch and an index of 20,000 ids (2 levels of fences) with an
    /// empty cache, after `damage` wrote into its run.
    fn damaged(damage: impl Fn(&Arc<dyn Scratch>, &FileRun)) -> (tempfile::TempDir, Index) {
        let dir = tempfile::tempdir().unwrap();
        let s: Arc<dyn Scratch> = Arc::new(TempScratch::new(dir.path()));
        let ix = two_levels(s.clone(), 1 << 20);
        let Run::File(f) = &*ix.runs[0] else { panic!("a file") };
        damage(&s, f);
        (dir, ix)
    }

    #[test]
    fn a_damaged_fence_page_is_corrupt() {
        // The first page of level 1: the first id of the run goes through it.
        let (_dir, ix) = damaged(|s, f| s.write(&f.name, f.bases()[0] + 5, b"x").unwrap());
        let first = (0..20_000).map(|n| entry(n, 1).0).min().unwrap();
        assert_eq!(ix.find(&first).unwrap_err().kind, ErrorKind::Corrupt);
    }

    #[test]
    fn a_damaged_root_is_corrupt() {
        let (_dir, ix) = damaged(|s, f| s.write(&f.name, f.bases()[f.depth() - 1] + 5, b"x").unwrap());
        for n in [0, 9_999, 19_999] {
            assert_eq!(ix.find(&entry(n, 1).0).unwrap_err().kind, ErrorKind::Corrupt);
        }
    }

    #[test]
    fn a_damaged_filter_part_is_corrupt() {
        let first = entry(0, 1).0;
        let (_dir, ix) = damaged(|s, f| {
            // A byte with other bits: the damage cannot write what is there.
            let at = f.part_at(&first) + 5;
            let mut byte = [0];
            s.read(&f.name, at, &mut byte).unwrap();
            s.write(&f.name, at, &[!byte[0]]).unwrap();
        });
        assert_eq!(ix.find(&first).unwrap_err().kind, ErrorKind::Corrupt);
    }

    /// Two runs with the same ids merge into a run with `count < most`. Its
    /// ids are all in the middle filter part, so no id writes the first part
    /// or the last part: the builder must write them as empty parts.
    #[test]
    fn a_short_run_writes_every_filter_part() {
        let dir = tempfile::tempdir().unwrap();
        let s: Arc<dyn Scratch> = Arc::new(TempScratch::new(dir.path()));
        let cache = Arc::new(PageCache::new(DEFAULT_CACHE));
        let (count, most) = (3_300, 6_600);
        assert_eq!(parts(most), 3);
        let ns: Vec<u64> = (0..).filter(|n| part_of(&entry(*n, 1).0, 3) == 1).take(count).collect();
        let map = |pack| ns.iter().map(|n| entry(*n, pack)).collect();
        let runs = [Arc::new(Run::Mem(map(1))), Arc::new(Run::Mem(map(2)))];
        let run = merged(&s, &cache, &runs).unwrap();
        let Run::File(f) = &run else { panic!("a file") };
        assert_eq!((f.count, f.parts), (count as u64, 3));
        for n in &ns {
            cache.clear();
            let (id, l) = entry(*n, 2);
            assert_eq!(run.find(&id).unwrap(), Some(l));
        }
        assert!(ns.iter().all(|n| *n < 1_000_000));
        let mut in_part = [0; 3];
        for n in 1_000_000..1_003_000 {
            cache.clear();
            let id = entry(n, 1).0;
            in_part[part_of(&id, 3) as usize] += 1;
            assert_eq!(run.find(&id).unwrap(), None);
        }
        // The absent ids read every part.
        assert!(in_part.iter().all(|&n| n > 0), "{in_part:?}");
    }

    /// The ids of a run sort by their tag first, so at a new tag the part
    /// number goes down. The builder keeps the bits of the parts that it
    /// wrote.
    #[test]
    fn ids_of_two_tags_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let s: Arc<dyn Scratch> = Arc::new(TempScratch::new(dir.path()));
        let cache = Arc::new(PageCache::new(DEFAULT_CACHE));
        let id = |n: u64, tag: u8| {
            let digest = entry(n, 1).0.0[1..].try_into().unwrap();
            ObjectId::new(tag, digest)
        };
        let tag = entry(0, 1).0.tag();
        let mut map = BTreeMap::new();
        for n in 0..8_000 {
            let (_, l) = entry(n, 1);
            map.insert(id(n, if n % 2 == 0 { tag } else { tag ^ 1 }), l);
        }
        let run = merged(&s, &cache, &[Arc::new(Run::Mem(map.clone()))]).unwrap();
        let Run::File(f) = &run else { panic!("a file") };
        assert!(f.parts >= 3);
        for (id, l) in &map {
            cache.clear();
            assert_eq!(run.find(id).unwrap(), Some(*l));
        }
    }

    /// A run in a file holds a few numbers in RAM, not bits for each id.
    #[test]
    fn a_run_in_a_file_holds_few_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let ix = two_levels(Arc::new(TempScratch::new(dir.path())), 0);
        assert!(ix.held_bytes() < 4096 + ix.mem.len() * MEM_ENTRY, "{}", ix.held_bytes());
        assert_eq!(ix.max_depth(), 2);
    }

    /// The cache drops the page used least recently, keeps its budget, uses
    /// its free slots again, and drops all pages of a run (#496).
    #[test]
    fn the_cache_drops_the_page_used_least_recently() {
        let cache = PageCache::new(3 * PAGE);
        let loads = std::cell::Cell::new(0);
        let get = |run: u64, p: u64| {
            let load = || {
                loads.set(loads.get() + 1);
                Ok(Arc::from(vec![p as u8; PAGE]))
            };
            cache.with((run, p * PAGE as u64), load, |page| page[0]).unwrap()
        };
        for p in 0..3 {
            assert_eq!(get(1, p), p as u8);
        }
        // Page 0 is used again, so page 1 is the one used least recently.
        get(1, 0);
        get(2, 3);
        assert_eq!((loads.get(), cache.bytes()), (4, 3 * PAGE));
        get(1, 0);
        get(1, 2);
        assert_eq!(loads.get(), 4, "pages 0 and 2 stay");
        get(1, 1);
        assert_eq!(loads.get(), 5, "page 1 was dropped");
        cache.remove_run(1);
        assert_eq!(cache.bytes(), 0, "page 3 of run 2 was dropped for page 1");
        let p = cache.pages.lock().unwrap();
        assert!(p.map.is_empty() && p.head == NIL && p.tail == NIL);
        assert_eq!(p.slots.len(), 3, "the slots stay at the budget");
        check_page_slots(&p);
    }

    /// Each slot belongs to exactly one list, with the map and byte total
    /// agreeing with the active list.
    fn check_page_slots(p: &Pages) {
        let mut seen = vec![false; p.slots.len()];
        let (mut i, mut prev, mut count, mut bytes) = (p.head, NIL, 0, 0);
        while i != NIL {
            assert!(!seen[i], "duplicate or cyclic active slot");
            seen[i] = true;
            let slot = &p.slots[i];
            assert_eq!(slot.prev, prev);
            assert_eq!(p.map.get(&slot.key), Some(&i));
            bytes += slot.page.as_ref().unwrap().len();
            count += 1;
            prev = i;
            i = slot.next;
        }
        assert_eq!((prev, count, bytes), (p.tail, p.map.len(), p.bytes));
        i = p.free;
        while i != NIL {
            assert!(!seen[i], "free list overlaps or cycles");
            seen[i] = true;
            assert!(p.slots[i].page.is_none());
            assert_eq!(p.slots[i].prev, NIL);
            i = p.slots[i].next;
        }
        assert!(seen.into_iter().all(|s| s));
    }

    #[test]
    fn run_reclamation_reuses_slots_and_keeps_other_runs_in_order() {
        let cache = PageCache::new(6 * PAGE);
        let retained: Arc<[u8]> = Arc::from(vec![1; PAGE]);
        for offset in 0..6 {
            let key = (offset % 2, offset);
            cache.with(key, || Ok(retained.clone()), |_| ()).unwrap();
        }
        cache.remove_run(7); // no matching entries
        cache.remove_run(0);
        {
            let p = cache.pages.lock().unwrap();
            check_page_slots(&p);
            assert_eq!(p.bytes, 3 * PAGE);
            let mut i = p.head;
            for offset in [1, 3, 5] {
                assert_eq!(p.slots[i].key, (1, offset));
                i = p.slots[i].next;
            }
            assert_eq!(i, NIL);
        }
        assert_eq!(Arc::strong_count(&retained), 4);
        for offset in 6..9 {
            cache.with((2, offset), || Ok(retained.clone()), |_| ()).unwrap();
        }
        {
            let p = cache.pages.lock().unwrap();
            check_page_slots(&p);
            assert_eq!(p.slots.len(), 6);
            assert_eq!(p.free, NIL);
        }
        cache.remove_run(1);
        cache.remove_run(2);
        assert_eq!(Arc::strong_count(&retained), 1);
        check_page_slots(&cache.pages.lock().unwrap());
        cache.clear();
        check_page_slots(&cache.pages.lock().unwrap());
    }

}
