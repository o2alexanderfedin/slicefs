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

use crate::error::{Error, Result, corrupt};
use crate::snapshot::SnapshotReader;
use crate::store::{Store, Tuning};
use object_core::ObjectId;
use std::collections::HashMap;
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
    /// [`DedupMap::unread`]); other errors of the store are errors.
    pub fn build(store: &Store, snaps: &[SnapName], t: &Tuning) -> Result<DedupMap> {
        let mut map = DedupMap::empty();
        let budget = t.dedup_map_bytes;
        for name in snaps.iter().take(t.dedup_snapshots) {
            let before = (map.entries.len(), map.packs.len(), map.dropped);
            match map.add(store, *name, t.small_object_max, budget) {
                Ok(()) => {}
                Err(e) if gone_or_damaged(&e) => {
                    // Nothing of a part read.
                    map.entries.truncate(before.0);
                    map.packs.truncate(before.1);
                    map.dropped = before.2;
                    map.unread += 1;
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
    fn add(&mut self, store: &Store, name: SnapName, small: usize, budget: usize) -> Result<()> {
        let read = |off: u64, buf: &mut [u8]| -> Result<()> {
            let n = store.again(|| store.packs.snap_read(name, off, buf))?;
            if n != buf.len() {
                return Err(corrupt(format_args!("the snapshot object {name} is short")));
            }
            Ok(())
        };
        let r = SnapshotReader::open(read, name.len, store.hasher)?;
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
