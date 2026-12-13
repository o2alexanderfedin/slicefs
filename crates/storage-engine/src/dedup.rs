//! The advisory dedup map (OBJ-03, D-11).
//!
//! A writer that reads no pack table at its open has no index of the packs
//! that are there. This map tells such a writer in which pack a small object
//! of a recent snapshot is. It is made from the location tables of snapshot
//! objects that the caller gives, newest first.
//!
//! - **Advisory.** A hit of the map is only a pack to look at. The writer
//!   reads the table of that pack one time (which also proves that the pack is
//!   there after its lease), and the hit then goes through the same rules as
//!   a hit of the index. A wrong or missing entry only stores a duplicate; it
//!   never gives wrong bytes.
//! - **Bounded.** The map never grows past [`Tuning::dedup_map_bytes`]. An
//!   entry that does not fit is dropped and counted. The build reads one page
//!   of a snapshot object at a time.
//!
//! The map holds only small objects. [`BaseLookup`] finds the objects of
//! every size (D-9 of Phase 49): on a miss of the map, a lean writer looks
//! the object up in the location tables of its base snapshots, one page at a
//! time, with the same advisory rules.

use crate::error::{Error, Result, corrupt};
use crate::snap_file::SnapFile;
use crate::snapshot::SnapshotReader;
use crate::store::{Store, Tuning};
use object_core::ObjectId;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use storage::{ErrorKind, PackKey, PackName, SnapName};

/// One entry: an object id, and the place of its pack in [`DedupMap::packs`].
#[derive(Clone, Copy)]
struct Entry {
    id: ObjectId,
    pack: u32,
}

/// The bytes of one entry of the map.
pub const ENTRY_BYTES: usize = size_of::<Entry>();

/// The bytes that one pack of the map costs: its name, and (during the build
/// of one snapshot) its place in a hash map from the dictionary index.
pub const PACK_BYTES: usize = size_of::<PackName>() + 32;

/// Small objects of recent snapshots, and their packs. Sorted by id, so a
/// lookup is a binary search with no lock.
pub struct DedupMap {
    entries: Vec<Entry>,
    packs: Vec<PackName>,
    dropped: u64,
    unread: u64,
}

impl DedupMap {
    /// A map with no entry.
    pub fn empty() -> DedupMap {
        DedupMap { entries: Vec::new(), packs: Vec::new(), dropped: 0, unread: 0 }
    }

    /// Reads the location tables of the first `t.dedup_snapshots` objects of
    /// `snaps` (the caller gives them newest first). It keeps the entries of
    /// objects whose raw size is below `t.small_object_max`, until
    /// `t.dedup_map_bytes` is full; it drops and counts the others. A snapshot
    /// object that is gone or damaged gives no entry and is counted (see
    /// [`DedupMap::unread`]); other errors of the store are errors. A budget
    /// of 0 reads nothing.
    pub fn build(store: &Store, snaps: &[SnapName], t: &Tuning) -> Result<DedupMap> {
        let first = &snaps[..snaps.len().min(map_snapshots(t))];
        let bases = BaseLookup::open(store, first, t)?;
        DedupMap::of_bases(&bases, t)
    }

    /// [`DedupMap::build`] from the open readers of `bases`: the first
    /// `t.dedup_snapshots` of them. A base that is gone or damaged is
    /// counted; a base that the walk finds damaged is dropped from `bases`
    /// too.
    pub(crate) fn of_bases(bases: &BaseLookup, t: &Tuning) -> Result<DedupMap> {
        let mut map = DedupMap::empty();
        let budget = t.dedup_map_bytes;
        for base in bases.bases.iter().take(map_snapshots(t)) {
            let Some(b) = base.as_ref().filter(|b| !b.dropped.load(Ordering::Relaxed)) else {
                map.unread += 1;
                continue;
            };
            let before = (map.entries.len(), map.packs.len(), map.dropped);
            match map.add(&b.file.reader, b.name, t.small_object_max, budget) {
                Ok(()) => {}
                Err(e) if gone_or_damaged(&e) => {
                    // Nothing of a part read.
                    map.entries.truncate(before.0);
                    map.packs.truncate(before.1);
                    map.dropped = before.2;
                    map.unread += 1;
                    bases.drop_base(b);
                }
                Err(e) => return Err(e),
            }
        }
        // Two snapshots can have the same object: one entry is enough. The
        // packs get their places in the order of the list, so the first entry
        // of an id is that of the newest snapshot.
        map.entries.sort_unstable_by_key(|e| (e.id, e.pack));
        map.entries.dedup_by(|a, b| a.id == b.id);
        Ok(map)
    }

    /// Adds the small objects of one snapshot object.
    fn add<R: Fn(u64, &mut [u8]) -> Result<()>>(&mut self, r: &SnapshotReader<R>, name: SnapName, small: usize, budget: usize) -> Result<()> {
        // The dictionary index of each pack that an entry uses, and its place
        // in `packs`. Only the packs of kept entries: the dictionary of a
        // snapshot grows with the store.
        let mut slots: HashMap<u32, u32> = HashMap::new();
        let first = self.packs.len();
        let unnamed = PackName { key: PackKey([0; storage::PACK_KEY]), len: 0 };
        r.each_location(|id, loc| {
            if loc.raw as usize >= small {
                return;
            }
            // Room for the entry first: a pack with no entry is no use.
            if !self.room(budget, false) {
                self.dropped += 1;
                return;
            }
            let index = loc.pack as u32;
            let slot = match slots.get(&index) {
                Some(s) => Some(*s),
                None if self.room(budget, true) => {
                    self.packs.push(unnamed);
                    let s = (self.packs.len() - 1) as u32;
                    slots.insert(index, s);
                    Some(s)
                }
                None => None,
            };
            match slot {
                Some(pack) => self.entries.push(Entry { id: *id, pack }),
                None => self.dropped += 1,
            }
        })?;
        let mut named = 0;
        r.packs(|index, key, len| {
            if let Some(slot) = slots.get(&index) {
                self.packs[*slot as usize] = PackName { key: PackKey(key.0), len };
                named += 1;
            }
        })?;
        if named != slots.len() || self.packs.len() - first != named {
            return Err(corrupt(format_args!("the snapshot object {name} has a place in no pack of its dictionary")));
        }
        Ok(())
    }

    /// Makes room for one more entry (or pack, with `pack`) when the budget
    /// has it. The capacity grows two times at most, and never past the
    /// budget, so [`DedupMap::bytes`] is never more than the budget.
    fn room(&mut self, budget: usize, pack: bool) -> bool {
        let free = budget.saturating_sub(self.bytes());
        if pack {
            grow(&mut self.packs, free / PACK_BYTES)
        } else {
            grow(&mut self.entries, free / ENTRY_BYTES)
        }
    }

    /// The pack that has the object, when the map knows it. Only a pack to
    /// look at: the writer reads its table before a hit counts.
    pub fn find(&self, id: &ObjectId) -> Option<PackName> {
        let i = self.entries.binary_search_by(|e| e.id.cmp(id)).ok()?;
        Some(self.packs[self.entries[i].pack as usize])
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The map has no entry.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The number of packs that the entries name.
    pub fn pack_count(&self) -> usize {
        self.packs.len()
    }

    /// The RAM of the map: the capacity of its entries and of its packs
    /// ([`PACK_BYTES`] each, with the hash map of a build). It is never more
    /// than `dedup_map_bytes`.
    pub fn bytes(&self) -> usize {
        self.entries.capacity() * ENTRY_BYTES + self.packs.capacity() * PACK_BYTES
    }

    /// The small objects that did not fit in the budget.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The snapshot objects that were gone or damaged.
    pub fn unread(&self) -> u64 {
        self.unread
    }
}

/// The snapshot objects that the map reads: none when its budget is 0.
fn map_snapshots(t: &Tuning) -> usize {
    if t.dedup_map_bytes == 0 { 0 } else { t.dedup_snapshots }
}

/// One base snapshot object of a [`BaseLookup`].
struct Base {
    name: SnapName,
    file: SnapFile,
    /// The object was gone or damaged at a lookup: it gives no more entries.
    dropped: AtomicBool,
}

/// The location tables of the base snapshots of a lean writer (D-9 of Phase
/// 49): the snapshot objects of `seed --dedup-from`, newest first. A writer
/// asks it for an object that its index and its [`DedupMap`] do not have.
///
/// - **Every size.** The map holds only small objects; a base lookup finds
///   the objects of each size class, also the one-entry packs of objects of
///   1 MiB and more.
/// - **Advisory.** A found pack is only a pack to look at, as a hit of the
///   map is: the writer reads the table of that pack one time after its
///   lease (A7), and the table decides the hit. A base that is gone or
///   damaged gives no entry and is counted ([`BaseLookup::unread`]); a miss
///   only stores a copy, never wrong bytes.
/// - **Bounded.** Each base is a reader of its snapshot object: a base of at
///   most [`Tuning::snapshot_whole_max`] bytes is one read into a local
///   scratch file, a bigger one is read page by page. A lookup reads one
///   page of the location table (and of the dictionary) at a time. The
///   pages stay in a cache of at most [`Tuning::base_page_cache_bytes`] for
///   all bases; the lookup never holds a whole location table.
/// - **No lock.** Many threads look up at the same time; no lock is held
///   over a read of the backend.
pub struct BaseLookup {
    /// The bases in the order of the caller; `None`: gone or damaged at the
    /// open.
    bases: Vec<Option<Base>>,
    unread: AtomicU64,
    reads: Arc<AtomicU64>,
    found: AtomicU64,
    cache_peak: AtomicUsize,
}

/// The counts of a [`BaseLookup`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BaseCounts {
    /// The reads of the base snapshot objects from the backend (on S3, the
    /// GETs): see [`BaseLookup::reads`].
    pub reads: u64,
    /// The bases that were gone or damaged.
    pub unread: u64,
    /// The lookups that found a pack.
    pub found: u64,
}

impl BaseLookup {
    /// Opens a reader of each of `snaps` (newest first). Each base gets an
    /// equal part of `t.base_page_cache_bytes` for its page cache. A base
    /// that is gone or damaged is counted and gives no entry; other errors
    /// of the store are errors.
    pub fn open(store: &Store, snaps: &[SnapName], t: &Tuning) -> Result<BaseLookup> {
        let reads = Arc::new(AtomicU64::new(0));
        let cache = t.base_page_cache_bytes / snaps.len().max(1);
        let mut bases = Vec::with_capacity(snaps.len());
        let mut unread = 0;
        for name in snaps {
            match SnapFile::open_with(store, *name, cache, Some(Arc::clone(&reads))) {
                Ok(file) => bases.push(Some(Base { name: *name, file, dropped: AtomicBool::new(false) })),
                Err(e) if gone_or_damaged(&e) => {
                    unread += 1;
                    bases.push(None);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(BaseLookup { bases, unread: AtomicU64::new(unread), reads, found: AtomicU64::new(0), cache_peak: AtomicUsize::new(0) })
    }

    /// The pack that has the object in the first base that has it. Only a
    /// pack to look at: the writer reads its table before a hit counts. A
    /// base that is gone or damaged is dropped and counted, and the lookup
    /// goes on with the next base.
    pub fn find(&self, id: &ObjectId) -> Result<Option<PackName>> {
        let mut found = None;
        for b in self.bases.iter().flatten() {
            if b.dropped.load(Ordering::Relaxed) {
                continue;
            }
            match b.file.reader.location(id) {
                Ok(Some((key, len, _))) => {
                    found = Some(PackName { key: PackKey(key.0), len });
                    break;
                }
                Ok(None) => {}
                Err(e) if gone_or_damaged(&e) => self.drop_base(b),
                Err(e) => return Err(e),
            }
        }
        self.cache_peak.fetch_max(self.cache_bytes(), Ordering::Relaxed);
        if found.is_some() {
            self.found.fetch_add(1, Ordering::Relaxed);
        }
        Ok(found)
    }

    /// Drops a base that is gone or damaged, and counts it one time.
    fn drop_base(&self, b: &Base) {
        if !b.dropped.swap(true, Ordering::Relaxed) {
            self.unread.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The bases that the caller gave.
    pub fn len(&self) -> usize {
        self.bases.len()
    }

    /// The caller gave no base.
    pub fn is_empty(&self) -> bool {
        self.bases.is_empty()
    }

    /// The bases that were gone or damaged, at the open or at a lookup. They
    /// give no entries.
    pub fn unread(&self) -> u64 {
        self.unread.load(Ordering::Relaxed)
    }

    /// The reads of the base snapshot objects from the backend: one for each
    /// whole copy, one for each ranged read of a page (on S3, each is a
    /// GET). The build of a [`DedupMap`] from the same bases counts here too.
    pub fn reads(&self) -> u64 {
        self.reads.load(Ordering::Relaxed)
    }

    /// The lookups that found a pack.
    pub fn found(&self) -> u64 {
        self.found.load(Ordering::Relaxed)
    }

    /// The counts of the lookup, for a report (`seed` prints them).
    pub fn counts(&self) -> BaseCounts {
        BaseCounts { reads: self.reads(), unread: self.unread(), found: self.found() }
    }

    /// The bytes of the pages in the caches of all bases now.
    pub fn cache_bytes(&self) -> usize {
        self.bases.iter().flatten().map(|b| b.file.reader.cache_bytes()).sum()
    }

    /// The most bytes of the page caches that a lookup saw. It is never more
    /// than [`Tuning::base_page_cache_bytes`].
    pub fn cache_peak(&self) -> usize {
        self.cache_peak.load(Ordering::Relaxed)
    }
}

/// A gone or damaged snapshot object: it gives no entry, and the map is still
/// good.
fn gone_or_damaged(e: &Error) -> bool {
    match e {
        Error::Corrupt(_) => true,
        Error::Store(s) => matches!(s.kind, ErrorKind::Corrupt | ErrorKind::NotFound),
        _ => false,
    }
}

/// Room for one more item: there is free capacity, or it grows by its
/// capacity (at least 64), but by at most `most` items. False when `most` is
/// 0 and the vector is full.
fn grow<T>(v: &mut Vec<T>, most: usize) -> bool {
    if v.len() < v.capacity() {
        return true;
    }
    let more = v.capacity().max(64).min(most);
    if more == 0 {
        return false;
    }
    v.reserve_exact(more);
    true
}
