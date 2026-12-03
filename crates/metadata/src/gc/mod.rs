//! Mark-and-sweep GC engine for SliceFS.
//!
//! This module provides:
//! - [`live_objects_exact`]: the GC mark. Metadata nodes and file content are
//!   both in the chunk store, so the mark is one set of `ObjectId`s, in temp
//!   files, and the sweep is `ChunkStore::gc_finish_exact` (or
//!   `gc_finish_full`).
//! - [`run_partitioned`]: the GC for a disk with no room for those temp
//!   files: an exact mark in RAM (a perfect hash vector), in parts of the
//!   ID space if it does not fit.
//! - `OnlineGc`: the mark on a mounted store
//! - [`scrub_objects`]: the verify pass of `slicefs scrub`, on the walk of
//!   the mark

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use chunk_store::{ChunkStore, ExactMark, GcPacer, NoPacer, ObjectId, ID_LEN};
use slicefs_traits::key::{ObjectKey, KEY_BYTES};
use slicefs_traits::metadata::MetaError;

use crate::store::{for_each_referenced, for_each_referenced_lenient, for_each_referenced_skipping, referenced_estimate, Ref};
use crate::store_io::{to_id, NodeReader};

/// The roots of a GC or a scrub (GC-01): one list of metadata roots (the tree
/// of each commit that a ref or the mounted head names) and one of file roots
/// (the commit objects themselves, which are file values). The only source is
/// `Registry::gc_roots`; a commit's parents are not in either list (CMT-03).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GcRoots {
    pub meta_roots: Vec<ObjectKey>,
    pub file_roots: Vec<ObjectKey>,
}

impl GcRoots {
    /// Add a commit and its tree; a key that is already in its list stays once.
    pub fn push_commit(&mut self, commit: ObjectKey, tree: ObjectKey) {
        if !self.file_roots.contains(&commit) {
            self.file_roots.push(commit);
        }
        if !self.meta_roots.contains(&tree) {
            self.meta_roots.push(tree);
        }
    }
}

/// The GC mark: every chunk-store object that the metadata roots
/// `meta_roots` (the trees of the commits that refs name) reach, through their
/// nodes and file content, and the objects of the file contents
/// `file_roots` (open write handles). `Ok(None)` if `stop` was set first.
///
/// The mark is exact, in sorted temp files of the chunk store
/// (`ChunkStore::exact_mark`), so its RAM does not grow with the object
/// count (#207). Give it to `ChunkStore::gc_finish_exact` or
/// `ChunkStore::gc_finish_full`. With no room for the temp files (an I/O
/// error of kind `StorageFull`, nothing deleted), run a partitioned GC
/// ([`run_partitioned`]).
///
/// Fails if a reachable object is missing: then the caller must not sweep,
/// because the live set is not complete.
pub fn live_objects_exact(
    cs: &Arc<ChunkStore>,
    meta_roots: &[ObjectKey],
    file_roots: &[ObjectKey],
    stop: &AtomicBool,
) -> Result<Option<ExactMark>, MetaError> {
    live_objects_exact_paced(cs, meta_roots, file_roots, stop, &NoPacer)
}

/// [`live_objects_exact`], with `pacer` called between roots and between
/// files (no lock held then).
pub fn live_objects_exact_paced(
    cs: &Arc<ChunkStore>,
    meta_roots: &[ObjectKey],
    file_roots: &[ObjectKey],
    stop: &AtomicBool,
    pacer: &dyn GcPacer,
) -> Result<Option<ExactMark>, MetaError> {
    check_temp_space(cs, meta_roots, file_roots, true)?;
    let mut live = cs.exact_mark().map_err(tmp_err)?;
    let stop = || stop.load(Ordering::Relaxed);
    let done = mark(cs, meta_roots, file_roots, &stop, pacer, &mut |id| live.insert(&id).map_err(tmp_err))?;
    Ok(done.then_some(live))
}

/// More keys that one more root adds to the sorter, in the estimate of the
/// temp space ([`temp_keys`]), while its leaves fit in the visited set
/// ([`Seen`], see [`extra_roots_keys`]). An estimate from the tree shape, not a
/// measurement: a root that shares a state with another walks only its
/// changed path, so the sorter gets about the entries of one changed
/// manifest leaf per changed path (about 165 entries, two keys each), with
/// slack.
const EXTRA_ROOT_KEYS: u64 = 1 << 12;

/// More keys that one more root adds when its leaves do not fit in the
/// visited set ([`SEEN_LEAVES`], see [`extra_roots_keys`]): the leaves not in the set
/// are read again, so a changed path costs the entries under its level-1
/// node. In the manifest map that is about 145 leaves of about 165 entries,
/// two keys each (`docs/design/store-format.md`, scale at 1B inodes); in the
/// xattr map about the same leaves, at most one spilled value per entry.
/// About 72,000 keys; with slack.
const LEVEL1_ROOT_KEYS: u64 = 1 << 17;

/// The leaves that the visited set of a mark holds at most: a quarter of
/// its entries (see [`Seen::insert`]).
const SEEN_LEAVES: u64 = (SEEN_CAP_BYTES / SEEN_ENTRY_BYTES / 4) as u64;

/// Sorter keys of a root for each leaf of its five maps, rounded down (so
/// the leaf count of the estimate is high). Measured: the 1,000,000-file
/// state of `docs/research/ref-scale.md` has about 2.1M keys and 30,290
/// objects, nearly all prolly nodes, so about 69 keys per leaf.
const KEYS_PER_LEAF: u64 = 64;

/// The new leaves that one more root adds to the visited set when it
/// shares a state: about one leaf in each map that its changes reach.
/// From the measured run of `docs/research/ref-scale.md` (one file edit
/// for each ref): the marked objects grow from 30,296 at 1 ref to 140,317
/// at 10,000 refs, about 11 for each extra root. That is about one leaf and
/// two internal nodes in each of three maps, plus the new value. No slack
/// (unlike [`EXTRA_ROOT_KEYS`]): with 4, the 10,000 refs of that run would
/// fill the quota in the estimate, and their full GC would be refused.
const EXTRA_ROOT_LEAVES: u64 = 3;

/// The keys that the `extra` roots after the largest add ([`temp_keys`]).
/// All roots of one mark share the leaf quota of the visited set
/// ([`SEEN_LEAVES`]): the largest root takes about `largest /
/// KEYS_PER_LEAF` leaves, each other root about [`EXTRA_ROOT_LEAVES`] more.
/// The extra roots that fit in what is left cost their changed path
/// ([`EXTRA_ROOT_KEYS`]), the others one level-1 subtree
/// ([`LEVEL1_ROOT_KEYS`]). So one more root adds one of the two amounts,
/// never a jump for all roots. When the largest root alone fills the quota
/// (about 4.2M keys, a store of about 2M files), every extra root costs a
/// level-1 subtree. At 2.1M keys (1M files) 10,908 extra roots fit.
/// Saturating.
fn extra_roots_keys(largest: u64, extra: u64) -> u64 {
    let room = SEEN_LEAVES.saturating_sub(largest / KEYS_PER_LEAF);
    let fit = (room / EXTRA_ROOT_LEAVES).min(extra);
    fit.saturating_mul(EXTRA_ROOT_KEYS).saturating_add((extra - fit).saturating_mul(LEVEL1_ROOT_KEYS))
}

/// The keys the mark gives to its sorter, from the estimate of each root
/// (`referenced_estimate`) and the number of file roots: the largest root
/// whole, plus [`extra_roots_keys`] for the other roots, and never more
/// than the sum of the estimates. Saturating.
fn temp_keys(estimates: impl IntoIterator<Item = u64>, file_roots: u64) -> u64 {
    let (mut sum, mut largest, mut roots) = (0u64, 0u64, 0u64);
    for e in estimates {
        sum = sum.saturating_add(e);
        largest = largest.max(e);
        roots += 1;
    }
    let shared = largest.saturating_add(extra_roots_keys(largest, roots.saturating_sub(1)));
    file_roots.saturating_add(sum.min(shared))
}

/// Before the walk of a mark: error (an I/O error of kind `StorageFull`,
/// nothing deleted) if the temp files of the mark may not fit on the file
/// system of the store (`ChunkStore::gc_temp_space_check`). The estimate:
/// the keys of the roots ([`temp_keys`]: the largest root whole and a fixed
/// amount for each other root, because the visited set walks shared subtrees
/// once; a larger amount for the roots past the leaves the set can hold,
/// which all roots share) at `KEY_BYTES`
/// each, twice
/// (the last merge has its inputs and its output), and for a full GC
/// (`exact`) the IDs of the exact mark at `ID_LEN` each, twice. A sort that
/// fits in RAM (`ChunkStore::gc_sort_chunk_records`) needs nothing. The
/// estimate can be low (a file with many extents, roots that share little);
/// each write of a temp file checks the space again, so the mark stops
/// before the disk is full.
fn check_temp_space(
    cs: &Arc<ChunkStore>,
    meta_roots: &[ObjectKey],
    file_roots: &[ObjectKey],
    exact: bool,
) -> Result<(), MetaError> {
    let mut io = NodeReader(Arc::clone(cs));
    let estimates = meta_roots.iter().map(|root| referenced_estimate(&mut io, root)).collect::<Result<Vec<_>, _>>()?;
    let keys = temp_keys(estimates, file_roots.len() as u64);
    let ram = cs.gc_sort_chunk_records() as u64;
    let objects = cs.stats().objects;
    let mut need = 0u64;
    if keys > ram {
        need = need.saturating_add((KEY_BYTES as u64).saturating_mul(keys.saturating_add(keys.min(objects))));
    }
    if exact && objects > ram {
        need = need.saturating_add((ID_LEN as u64).saturating_mul(objects).saturating_mul(2));
    }
    cs.gc_temp_space_check(need).map_err(tmp_err)
}

/// An error of the temp files of the mark: an I/O error stays one (a full
/// disk, a removed or read-only `gc-tmp` is not damaged metadata).
fn tmp_err(e: chunk_store::Error) -> MetaError {
    match e {
        chunk_store::Error::Io(e) => MetaError::Io(e),
        e => MetaError::Corrupted(format!("GC mark: temp file: {e}")),
    }
}

/// The RAM of the visited set of one mark ([`Seen`]), total over the five
/// maps, counted at [`SEEN_ENTRY_BYTES`] for each entry. At 1B files the
/// internal nodes are about 150,000 and fit in the three quarters that
/// leaves cannot take; the leaves fit only up to about 2M files
/// ([`SEEN_LEAVES`]), and all roots of a mark share that quota. Past it an
/// extra root reads again the leaves under its changed level-1 nodes
/// ([`LEVEL1_ROOT_KEYS`], [`extra_roots_keys`]).
pub(crate) const SEEN_CAP_BYTES: usize = 16 << 20;

/// What one entry of [`Seen`] is counted at: an `ObjectId` of `ID_LEN` bytes
/// plus its hash-table slot and growth slack. The real cost is higher: a
/// std `HashSet` of 33-byte IDs takes 34 bytes per bucket and up to twice
/// the buckets of its entries, so a full set (most entries in one map) takes
/// about 18 MiB, and up to about 27 MiB for a short time while a table grows
/// (the old and the new table exist together). Still a fixed bound.
const SEEN_ENTRY_BYTES: usize = 64;

/// The visited set of one strict mark walk (GC-03): the prolly nodes
/// (internal nodes and leaves) of each of the five maps that this call has
/// loaded and walked, one set per map. Roots that share most of their trees
/// then cost one walk plus their changed paths, not one walk each. A node
/// that is in the set is skipped before it is loaded: the walk that put it
/// there already gave the mark its node and every entry key.
///
/// It is exact (a hit is a node seen, never a guess) and bounded: it holds
/// at most `max` entries, of which leaves hold at most a quarter, so leaves
/// never crowd out internal nodes. Past a cap it stops inserting; a miss
/// only walks the node again, so the marked set does not change and the
/// cost degrades toward one walk per root. It grows on demand (nothing is
/// reserved up front). Make one per mark call and drop it with the call;
/// scrub never uses one.
pub(crate) struct Seen {
    maps: [HashSet<ObjectId>; 5],
    len: usize,
    leaves: usize,
    max: usize,
}

impl Seen {
    /// An empty set that holds at most `max` entries.
    pub(crate) fn new(max: usize) -> Seen {
        Seen { maps: Default::default(), len: 0, leaves: 0, max }
    }

    /// A set with the default cap of [`SEEN_CAP_BYTES`].
    pub(crate) fn with_default_cap() -> Seen {
        Seen::new(SEEN_CAP_BYTES / SEEN_ENTRY_BYTES)
    }

    /// Whether the node `id` of map `map` was visited.
    pub(crate) fn contains(&self, map: usize, id: &ObjectId) -> bool {
        self.maps[map].contains(id)
    }

    /// Records the node `id` of map `map` (a leaf if `leaf`), unless a cap
    /// is reached.
    pub(crate) fn insert(&mut self, map: usize, id: ObjectId, leaf: bool) {
        if self.len >= self.max || (leaf && self.leaves >= self.max / 4) {
            return;
        }
        if self.maps[map].insert(id) {
            self.len += 1;
            self.leaves += usize::from(leaf);
        }
    }
}

/// Keys of the walk of one root between two asks of the stop of the mark.
const WALK_STOP_EVERY: u64 = 1 << 12;

/// The walk of a mark: calls `add` with every live object (an object can
/// come more than once). False if `stop` gave true first: it is asked
/// before each root, every [`WALK_STOP_EVERY`] keys of a root's walk, in
/// the merge passes of the key sort (`Sorter::finish_or_stop`), and before
/// each value of the read-back, so a stop (unmount) does not wait for the
/// sort of a large store. `pacer` runs before each root and each value (safe points: nothing is deleted during the
/// mark, and the objects put or read meanwhile go to the touched set).
///
/// The nodes of the map trees (`Ref::Tree`) go to `add` at once: each is
/// one object, and the read-back opens file values only (a tree node is
/// not one). They bypass the sorter; the walk holds one path of each tree.
///
/// A prolly node that an earlier root's walk of the same call loaded is
/// skipped (the [`Seen`] set, capped, exact): roots that share most of their
/// trees cost one walk plus their changed paths, not one walk each.
///
/// RAM does not grow with the file or root count (#207): every other key of
/// the walk (each root can give the same keys again) goes to an external sorter
/// in `<store>/gc-tmp` (`ChunkStore::gc_sorter`), and the sorted keys
/// without duplicates are read back one at a time. Up to
/// `ChunkStore::gc_sort_chunk_records` keys (4 MiB) the sort stays in RAM and
/// makes no file. Disk above that: 33 bytes per key per root, at the last
/// merge up to twice that; removed at the end, also on an error or a stop.
fn mark(
    cs: &Arc<ChunkStore>,
    meta_roots: &[ObjectKey],
    file_roots: &[ObjectKey],
    stop: &dyn Fn() -> bool,
    pacer: &dyn GcPacer,
    add: &mut dyn FnMut(ObjectId) -> Result<(), MetaError>,
) -> Result<bool, MetaError> {
    mark_with(cs, meta_roots, file_roots, stop, pacer, add, SEEN_CAP_BYTES / SEEN_ENTRY_BYTES)
}

/// [`mark`] with the cap of its visited set given in entries (tests).
fn mark_with(
    cs: &Arc<ChunkStore>,
    meta_roots: &[ObjectKey],
    file_roots: &[ObjectKey],
    stop: &dyn Fn() -> bool,
    pacer: &dyn GcPacer,
    add: &mut dyn FnMut(ObjectId) -> Result<(), MetaError>,
    seen_max: usize,
) -> Result<bool, MetaError> {
    let mut seen = Seen::new(seen_max);
    let mut keys = cs
        .gc_sorter::<KEY_BYTES>("keys")
        .map_err(tmp_err)?;
    for k in file_roots {
        keys.push(k.0).map_err(MetaError::Io)?;
    }
    let mut io = NodeReader(Arc::clone(cs));
    for root in meta_roots {
        pacer.at_safe_point();
        if stop() {
            return Ok(false);
        }
        let (mut n, mut stopped) = (0u64, false);
        let walked = for_each_referenced_skipping(&mut io, root, &mut seen, &mut |r, k| {
            n += 1;
            if n.is_multiple_of(WALK_STOP_EVERY) && stop() {
                stopped = true;
                return Err(MetaError::Io(std::io::Error::other("GC stopped")));
            }
            match r {
                Ref::Tree => add(to_id(&k)),
                Ref::Node | Ref::Content => keys.push(k.0).map_err(MetaError::Io),
            }
        });
        if stopped {
            return Ok(false);
        }
        walked?;
    }
    let Some(sorted) = keys.finish_or_stop(stop).map_err(MetaError::Io)? else {
        return Ok(false);
    };
    let mut values = sorted.reader().map_err(MetaError::Io)?;
    while let Some(rec) = values.next_rec().map_err(MetaError::Io)? {
        let v = ObjectKey(rec);
        pacer.at_safe_point();
        if stop() {
            return Ok(false);
        }
        let mut failed = None;
        chunk_store::file::for_each_file_object(cs, to_id(&v), |id| {
            if failed.is_none()
                && let Err(e) = add(id)
            {
                failed = Some(e);
            }
        })
        .map_err(|e| MetaError::Corrupted(format!("GC mark: object {v:?}: {e}")))?;
        if let Some(e) = failed {
            return Err(e);
        }
    }
    Ok(true)
}

/// The closure check of a raw-hash ref (protocol C step 3, phase 32): every
/// object that a GC mark of `commit` would keep exists. That is the commit
/// object, each node of the five map trees, each manifest, spilled value and
/// content object, and each chunk those list (checked with
/// `ChunkStore::try_contains`: a read of the leaf chunks is not needed and would
/// not show a missing one). An error names the missing object and its value.
/// A read I/O error stays `MetaError::Io` (the walk keeps it too), also an
/// index read error of the chunk check (`ChunkStore::try_contains`).
///
/// It streams as the mark does: one path of nodes at a time, no list of keys,
/// no sorter, so RAM does not grow with the state. It does not touch: no GC
/// may run while its answer is trusted (`put_ref` rechecks `gc_state` under
/// `commit_lock` before it publishes).
pub(crate) fn verify_closure(cs: &Arc<ChunkStore>, commit: &ObjectKey, tree: &ObjectKey) -> Result<(), MetaError> {
    check_value(cs, commit)?;
    check_tree(cs, tree)
}

/// The walk of [`verify_closure`] on the root record `tree`.
fn check_tree(cs: &Arc<ChunkStore>, tree: &ObjectKey) -> Result<(), MetaError> {
    // A manifest or content key often repeats on the next entry.
    let mut last: Option<ObjectKey> = None;
    for_each_referenced(&mut NodeReader(Arc::clone(cs)), tree, &mut |r, k| match r {
        // The walk loaded this node, so it exists.
        Ref::Tree => Ok(()),
        Ref::Node | Ref::Content => {
            if last == Some(k) {
                return Ok(());
            }
            check_value(cs, &k)?;
            last = Some(k);
            Ok(())
        }
    })
}

/// The objects of the file value `key` (its nodes and chunks) are all in the
/// store.
fn check_value(cs: &ChunkStore, key: &ObjectKey) -> Result<(), MetaError> {
    let mut missing = None;
    let mut failed = None;
    chunk_store::file::for_each_file_object(cs, to_id(key), |id| {
        if missing.is_some() || failed.is_some() {
            return;
        }
        match cs.try_contains(&id) {
            Ok(true) => {}
            Ok(false) => missing = Some(id),
            Err(e) => failed = Some(e),
        }
    })
    .and_then(|()| failed.map_or(Ok(()), Err))
    .map_err(|e| match e {
        // A read I/O error (or a store wait timeout), also one of the index,
        // is not a lost object.
        chunk_store::Error::Io(e) => MetaError::Io(e),
        e => MetaError::Corrupted(format!("object {}: {e}", key.to_hex())),
    })?;
    match missing {
        Some(id) => Err(MetaError::Corrupted(format!("object {id:?} of value {} is missing", key.to_hex()))),
        None => Ok(()),
    }
}

/// The most parts of a partitioned GC: each part walks every root again,
/// so more parts would take too long. A store that needs more (its vector
/// does not fit in [`partition_ram`] even so) is an error.
pub const MAX_PARTS: u32 = 64;

/// The RAM of the mark of one part of a partitioned GC: a quarter of the
/// RAM of the machine, at least 64 MiB, at most 4 GiB.
pub fn partition_ram() -> u64 {
    // SAFETY: sysconf reads two system constants; no pointer.
    let (pages, page) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
    let phys = if pages > 0 && page > 0 { (pages as u64).saturating_mul(page as u64) } else { 0 };
    (phys / 4).clamp(64 << 20, 4 << 30)
}

/// The part (of `parts`) of the ID space that `id` is in. BLAKE3 digests
/// are uniform, so the parts have about the same number of objects.
pub fn partition_of(id: &ObjectId, parts: u32) -> u32 {
    let d = id.digest();
    let x = u64::from_be_bytes(d[..8].try_into().expect("8 bytes"));
    ((u128::from(x) * u128::from(parts)) >> 64) as u32
}

/// The number of parts for a partitioned GC of `cs` with `ram` bytes for
/// the mark of a part: its live vector (`chunk_store::phv::live_vector_ram`
/// of the object count) over `ram`. Error if more than [`MAX_PARTS`].
pub fn partition_count(cs: &ChunkStore, ram: u64) -> Result<u32, String> {
    let objects = cs.stats().objects;
    let need = chunk_store::phv::live_vector_ram(objects);
    let parts = need.div_ceil(ram.max(1)).max(1);
    if parts > u64::from(MAX_PARTS) {
        return Err(format!(
            "GC: no room for the temp files of the mark, and its RAM mark of {objects} objects ({} MiB) needs {parts} \
             passes of {} MiB (at most {MAX_PARTS}); free disk space and run the GC again",
            need >> 20,
            ram >> 20
        ));
    }
    Ok(parts as u32)
}

/// The mark of part `part` of `parts` for a GC on a disk with no room for
/// the temp files of [`live_objects_exact`] (#207): a perfect hash vector in
/// RAM (`ChunkStore::live_vector`, about 4.7 bits for each object of the
/// part), exact, and no file. Make it after the roots are taken. The walk is
/// that of [`live_objects_exact`], but each file value is opened at once (no
/// sort of the keys); a value of this part that the vector has marked
/// already is not opened again (the vector is exact, so this skips only
/// what was seen). A value of another part is opened for each root that
/// has it. Each call keeps a [`Seen`] set, so a prolly node that an earlier
/// root of the call walked is not walked again. `Ok(None)` if `stop` was
/// set first. The caller runs one whole GC
/// (`gc_begin`, the roots, this mark, `gc_finish`) for each part.
pub fn live_objects_partition(
    cs: &Arc<ChunkStore>,
    meta_roots: &[ObjectKey],
    file_roots: &[ObjectKey],
    part: u32,
    parts: u32,
    stop: &AtomicBool,
    pacer: &dyn GcPacer,
) -> Result<Option<chunk_store::phv::LiveVector>, MetaError> {
    let filter: Box<dyn Fn(&ObjectId) -> bool + Send + Sync> = Box::new(move |id| partition_of(id, parts) == part);
    let mut live = cs.live_vector(filter).map_err(tmp_err)?;
    let stop = || stop.load(Ordering::Relaxed);
    let file = |live: &mut chunk_store::phv::LiveVector, k: &ObjectKey| -> Result<(), MetaError> {
        if live.contains(&to_id(k)) {
            return Ok(());
        }
        chunk_store::file::for_each_file_object(cs, to_id(k), |id| {
            live.insert(&id);
        })
        .map_err(|e| MetaError::Corrupted(format!("GC mark: object {k:?}: {e}")))
    };
    for k in file_roots {
        file(&mut live, k)?;
    }
    let mut io = NodeReader(Arc::clone(cs));
    let mut seen = Seen::with_default_cap();
    for root in meta_roots {
        pacer.at_safe_point();
        if stop() {
            return Ok(None);
        }
        let (mut n, mut stopped) = (0u64, false);
        let walked = for_each_referenced_skipping(&mut io, root, &mut seen, &mut |r, k| {
            n += 1;
            if n.is_multiple_of(WALK_STOP_EVERY) && stop() {
                stopped = true;
                return Err(MetaError::Io(std::io::Error::other("GC stopped")));
            }
            match r {
                Ref::Tree => {
                    live.insert(&to_id(&k));
                    Ok(())
                }
                Ref::Node | Ref::Content => file(&mut live, &k),
            }
        });
        if stopped {
            return Ok(None);
        }
        walked?;
    }
    Ok(Some(live))
}

/// The start of one GC of [`run_partitioned`]: begins it and gives the meta
/// roots, the file roots and the boundary.
pub type GcStart<'a> = dyn FnMut() -> Result<(Vec<ObjectKey>, Vec<ObjectKey>, u64), String> + 'a;

/// A partitioned GC: one whole GC for each part of the ID space, each with
/// [`live_objects_partition`] and `ChunkStore::gc_finish` (#207). For a
/// disk with no room for the temp files of an exact mark: it writes no
/// temp file, and its RAM is the vector of one part (at most
/// [`partition_ram`]). Usually one part does it all. `start` begins each GC
/// (`ChunkStore::gc_begin`, then the roots). Between the parts, `stop` is
/// asked. `Ok(None)` if `stop` was set first. The stats are the sums over
/// the parts (`kept_objects`: of the last part); `dead_left` is `None`.
pub fn run_partitioned(
    cs: &Arc<ChunkStore>,
    start: &mut GcStart<'_>,
    stop: &AtomicBool,
    mark_pacer: &dyn GcPacer,
    sweep_pacer: &dyn GcPacer,
) -> Result<Option<chunk_store::GcStats>, String> {
    let parts = partition_count(cs, partition_ram())?;
    run_partitioned_with(cs, parts, start, stop, mark_pacer, sweep_pacer)
}

/// [`run_partitioned`] with `parts` parts. For tests that force 2 or more
/// parts.
#[doc(hidden)]
pub fn run_partitioned_with(
    cs: &Arc<ChunkStore>,
    parts: u32,
    start: &mut GcStart<'_>,
    stop: &AtomicBool,
    mark_pacer: &dyn GcPacer,
    sweep_pacer: &dyn GcPacer,
) -> Result<Option<chunk_store::GcStats>, String> {
    let parts = parts.max(1);
    if parts > 1 {
        tracing::warn!("GC: a partitioned GC of {parts} passes (the mark of all parts does not fit in RAM)");
    }
    let mut total = chunk_store::GcStats::default();
    for part in 0..parts {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let (meta_roots, file_roots, boundary) = start()?;
        match live_objects_partition(cs, &meta_roots, &file_roots, part, parts, stop, mark_pacer) {
            Ok(Some(mark)) => {
                let st = cs.gc_finish_paced(&mark, boundary, sweep_pacer).map_err(|e| format!("GC failed: {e}"))?;
                add_stats(&mut total, &st);
            }
            Ok(None) => {
                cs.gc_abort();
                return Ok(None);
            }
            Err(e) => {
                cs.gc_abort();
                return Err(format!("GC mark failed, nothing deleted: {e}"));
            }
        }
    }
    Ok(Some(total))
}

fn add_stats(t: &mut chunk_store::GcStats, s: &chunk_store::GcStats) {
    // Each part counts the objects of the other parts as kept: the last
    // part's count is the one of the store.
    t.kept_objects = s.kept_objects;
    t.removed_objects += s.removed_objects;
    t.removed_bytes += s.removed_bytes;
    t.packs_deleted += s.packs_deleted;
    t.packs_compacted += s.packs_compacted;
    t.packs_punched += s.packs_punched;
    t.punched_bytes += s.punched_bytes;
}

/// True if `e` says that the disk has no room (an I/O error of kind
/// `StorageFull`): a GC with an exact mark that fails so has deleted
/// nothing in its mark, and a partitioned GC can run instead.
pub fn is_storage_full(e: &MetaError) -> bool {
    matches!(e, MetaError::Io(e) if e.kind() == std::io::ErrorKind::StorageFull)
}

/// A find of [`scrub_objects`]. Damage is a find, never an `Err`.
#[derive(Debug)]
pub enum ScrubFind {
    /// An object of the walk that a read refused (missing, damaged, an
    /// unknown hash tag, or an I/O error).
    Bad { id: ObjectId, error: chunk_store::Error },
    /// A walk that stopped: `key` is the root, or the file value, whose
    /// walk stopped (the node that failed is read again by the object
    /// pass, so a bad chunk-store object of it is a `Bad` find too).
    Walk { key: ObjectKey, error: MetaError },
}

/// The counts of [`scrub_objects`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScrubCounts {
    /// The unique file values opened (root records, manifest nodes,
    /// spilled xattr values, file contents).
    pub values: u64,
    /// The unique objects read with no error.
    pub objects: u64,
}

/// The verify pass of `slicefs scrub`: read each object that `roots` (the
/// trees and the commit objects of the registry roots) reach once, and give
/// each object that a read refuses, and each walk that stops, to `found`.
///
/// 1. The walk of each root (`for_each_referenced_lenient`, as the GC mark): the
///    file values go to a key sorter. The nodes of the map trees are read
///    and checked by the walk itself and go nowhere.
/// 2. The values, read back sorted and unique: the walk of each one
///    (`for_each_file_object`) gives every object ID (manifest nodes and
///    chunks) to an object sorter.
/// 3. The IDs, read back sorted and unique: `ChunkStore::read` of each
///    checks the record CRC and the hash that the tag of the ID names.
///
/// RAM does not grow with the object, file or root count: two external
/// sorters in `<store>/gc-tmp` (`ChunkStore::gc_sorter`; each keeps at
/// most `ChunkStore::gc_sort_chunk_records` records in RAM, then spills to
/// a temp file, removed when the sorter ends, also on an error) and one
/// node path of a walk. No list of all keys and no set of all objects.
///
/// `Err` only when scrub cannot run: an error of a sorter or of its temp
/// files. Bad data is a `Walk` find. The walk of a root goes on after a
/// bad manifest or a bad map tree (`for_each_referenced_lenient`), so one
/// bad node does not hide the rest of the root; a root record that cannot
/// be read ends the walk of that root. The walk of a value ends at its
/// first error.
pub fn scrub_objects(
    cs: &Arc<ChunkStore>,
    roots: &GcRoots,
    found: &mut dyn FnMut(ScrubFind),
) -> Result<ScrubCounts, MetaError> {
    let mut counts = ScrubCounts::default();
    let mut keys = cs.gc_sorter::<KEY_BYTES>("scrub-keys").map_err(tmp_err)?;
    // The commit objects are file values: they go through the same sorter.
    for k in &roots.file_roots {
        keys.push(k.0).map_err(MetaError::Io)?;
    }
    let mut io = NodeReader(Arc::clone(cs));
    for root in &roots.meta_roots {
        // A sorter error ends the walk: `bad` returns it while it is set.
        let sort_err = std::cell::RefCell::new(None);
        let walked = for_each_referenced_lenient(
            &mut io,
            root,
            &mut |r, k| match r {
                Ref::Tree => Ok(()),
                Ref::Node | Ref::Content => keys.push(k.0).map_err(|e| {
                    let msg = e.to_string();
                    *sort_err.borrow_mut() = Some(e);
                    MetaError::Io(std::io::Error::other(msg))
                }),
            },
            &mut |error| {
                if sort_err.borrow().is_some() {
                    return Err(error);
                }
                found(ScrubFind::Walk { key: *root, error });
                Ok(())
            },
        );
        if let Some(e) = sort_err.into_inner() {
            return Err(MetaError::Io(e));
        }
        if let Err(error) = walked {
            found(ScrubFind::Walk { key: *root, error });
        }
    }
    let sorted = keys.finish().map_err(MetaError::Io)?;
    let mut objects = cs.gc_sorter::<ID_LEN>("scrub-objects").map_err(tmp_err)?;
    let mut values = sorted.reader().map_err(MetaError::Io)?;
    while let Some(rec) = values.next_rec().map_err(MetaError::Io)? {
        let v = ObjectKey(rec);
        counts.values += 1;
        let mut sort_err = None;
        let walked = chunk_store::file::for_each_file_object(cs, to_id(&v), |id| {
            if sort_err.is_none()
                && let Err(e) = objects.push(id.0)
            {
                sort_err = Some(e);
            }
        });
        if let Some(e) = sort_err {
            return Err(MetaError::Io(e));
        }
        if let Err(e) = walked {
            found(ScrubFind::Walk { key: v, error: MetaError::Corrupted(format!("file value {}: {e}", &v.to_hex()[..16])) });
        }
    }
    drop(values);
    drop(sorted);
    let sorted = objects.finish().map_err(MetaError::Io)?;
    let mut ids = sorted.reader().map_err(MetaError::Io)?;
    while let Some(rec) = ids.next_rec().map_err(MetaError::Io)? {
        let id = ObjectId(rec);
        match cs.read(&id) {
            Ok(_) => counts.objects += 1,
            Err(error) => found(ScrubFind::Bad { id, error }),
        }
    }
    Ok(counts)
}

/// A GC run on a mounted store.
///
/// The caller first calls `ChunkStore::gc_begin` (from then on the chunk
/// store keeps each object that is put or read), then takes the roots (a
/// commit, and a root for each open streaming handle), then creates this
/// value, marks with [`OnlineGc::live`], and ends with
/// `ChunkStore::gc_finish` (or `gc_abort`).
pub struct OnlineGc {
    cs: Arc<ChunkStore>,
    meta_roots: Vec<ObjectKey>,
    file_roots: Vec<ObjectKey>,
}

impl OnlineGc {
    pub fn new(cs: Arc<ChunkStore>, meta_roots: Vec<ObjectKey>, file_roots: Vec<ObjectKey>) -> Self {
        OnlineGc { cs, meta_roots, file_roots }
    }

    /// The mark (see [`live_objects_exact`]). `Ok(None)` if `stop` was set
    /// first.
    pub fn live_exact(&self, stop: &AtomicBool) -> Result<Option<ExactMark>, MetaError> {
        live_objects_exact(&self.cs, &self.meta_roots, &self.file_roots, stop)
    }

    /// The meta roots and the file roots of the mark.
    pub fn into_roots(self) -> (Vec<ObjectKey>, Vec<ObjectKey>) {
        (self.meta_roots, self.file_roots)
    }

    /// [`OnlineGc::live_exact`], paced (see [`live_objects_exact_paced`]).
    pub fn live_exact_paced(&self, stop: &AtomicBool, pacer: &dyn GcPacer) -> Result<Option<ExactMark>, MetaError> {
        live_objects_exact_paced(&self.cs, &self.meta_roots, &self.file_roots, stop, pacer)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

    use chunk_store::file::file_objects;
    use chunk_store::{LiveSet, Options};
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};

    use super::*;
    use crate::store::{content_keys, referenced_roots, tree_nodes, DictMetadataStore};
    use crate::store_io::{put_value, StoreIo};

    /// A chunk store whose GC sorter spills every 3 keys and merges 2 runs
    /// at a time, so the mark makes many runs and merge passes.
    fn open(dir: &std::path::Path) -> Arc<ChunkStore> {
        let opts = Options { gc_sort_chunk_ids: 3, gc_merge_fan_in: 2, ..Options::default() };
        Arc::new(ChunkStore::open(dir, opts).unwrap())
    }

    fn add_file(m: &DictMetadataStore, cs: &ChunkStore, parent: u64, name: &str, bytes: &[u8]) {
        let ino = m.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
        m.link(parent, name, ino).unwrap();
        let key = put_value(cs, bytes).unwrap();
        m.set_manifest(ino, &[key]).unwrap();
        m.increment_refcount(&key);
    }

    /// Four roots (one twice) of one tree: shared values, a removed file, a
    /// changed file, an xattr. And a value that only a file root holds.
    fn build(cs: &Arc<ChunkStore>) -> (Vec<ObjectKey>, ObjectKey) {
        let m = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(cs)))));
        let r = m.root_ino();
        let sub = m.create_directory(r, "sub", &InodeMeta::new_directory(0, 0, 0, 0o40755)).unwrap();
        for i in 0..20 {
            let parent = if i % 2 == 0 { r } else { sub };
            add_file(&m, cs, parent, &format!("f{i}"), format!("shared {}", i % 5).as_bytes());
        }
        add_file(&m, cs, r, "big", &vec![7u8; 300 << 10]);
        let r1 = m.commit().unwrap();
        add_file(&m, cs, sub, "late", b"late bytes");
        m.unlink(r, "f0").unwrap();
        let r2 = m.commit().unwrap();
        add_file(&m, cs, r, "f0", b"new f0");
        m.set_xattr(r, "user.x", b"v").unwrap();
        let r3 = m.commit().unwrap();
        let open_file = put_value(cs, b"an open file, in no root").unwrap();
        (vec![r3, r1, r2, r1], open_file)
    }

    /// The distinct values of the per-root key lists (the mark before #207).
    fn values(cs: &Arc<ChunkStore>, roots: &[ObjectKey], files: &[ObjectKey]) -> BTreeSet<ObjectKey> {
        let mut io = NodeReader(Arc::clone(cs));
        let mut keys: BTreeSet<ObjectKey> = files.iter().copied().collect();
        for r in roots {
            keys.extend(referenced_roots(&mut io, r).unwrap());
            keys.extend(content_keys(&mut io, r).unwrap());
        }
        keys
    }

    fn tmp_entries(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir.join("gc-tmp")).map(|d| d.count()).unwrap_or(0)
    }

    /// Counts safe points; sets `stop` at the `at`-th one.
    struct StopAt<'a> {
        n: AtomicUsize,
        at: usize,
        stop: &'a AtomicBool,
    }

    impl GcPacer for StopAt<'_> {
        fn at_safe_point(&self) {
            if self.n.fetch_add(1, Ordering::Relaxed) + 1 == self.at {
                self.stop.store(true, Ordering::Relaxed);
            }
        }
    }

    #[test]
    fn the_streamed_mark_gives_the_live_set_of_the_key_lists() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, open_file) = build(&cs);
        let mut got = BTreeSet::new();
        let mut adds = 0u64;
        let stop = AtomicBool::new(false);
        let pacer = StopAt { n: AtomicUsize::new(0), at: usize::MAX, stop: &stop };
        let done = mark(&cs, &roots, &[open_file], &|| stop.load(Ordering::Relaxed), &pacer, &mut |id| {
            adds += 1;
            got.insert(id);
            Ok(())
        })
        .unwrap();
        assert!(done);
        let vals = values(&cs, &roots, &[open_file]);
        let mut want: BTreeSet<ObjectId> = vals.iter().flat_map(|k| file_objects(&cs, to_id(k)).unwrap()).collect();
        // The tree nodes of every root, added as they are walked (the visited
        // set skips a node that an earlier root walked, so each once).
        let mut io = NodeReader(Arc::clone(&cs));
        let trees: Vec<ObjectKey> = roots.iter().flat_map(|r| tree_nodes(&mut io, r).unwrap()).collect();
        want.extend(trees.iter().map(to_id));
        assert_eq!(got, want);
        assert!(got.len() > 50, "{} objects", got.len());
        // Each distinct value once: one safe point per root and per value.
        assert_eq!(pacer.n.load(Ordering::Relaxed), roots.len() + vals.len());
        let per_value: usize = vals.iter().map(|k| file_objects(&cs, to_id(k)).unwrap().len()).sum();
        let distinct_trees = trees.iter().collect::<BTreeSet<_>>().len();
        assert_eq!(adds, (per_value + distinct_trees) as u64, "no value is walked twice");
        assert_eq!(tmp_entries(dir.path()), 0, "the temp files are removed");
        // The public mark agrees.
        let exact = live_objects_exact(&cs, &roots, &[open_file], &stop).unwrap().unwrap();
        assert_eq!(exact.inserted(), adds);
        drop(exact);
        assert_eq!(tmp_entries(dir.path()), 0);
    }

    /// The live set of the mark walk (as in the test above).
    fn walked(cs: &Arc<ChunkStore>, roots: &[ObjectKey], files: &[ObjectKey]) -> BTreeSet<ObjectId> {
        let mut got = BTreeSet::new();
        assert!(mark(cs, roots, files, &|| false, &NoPacer, &mut |id| {
            got.insert(id);
            Ok(())
        })
        .unwrap());
        got
    }

    #[test]
    fn a_partitioned_mark_gives_the_live_set_in_parts_and_makes_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        // The sorter of this store spills every 3 keys: a walk through it
        // would make temp files.
        let cs = open(dir.path());
        let (roots, open_file) = build(&cs);
        let want = walked(&cs, &roots, &[open_file]);
        assert_eq!(tmp_entries(dir.path()), 0);
        let stop = AtomicBool::new(false);
        // Dead objects too: values that no root reaches.
        let dead: BTreeSet<ObjectId> = (0..20u32)
            .flat_map(|i| file_objects(&cs, to_id(&put_value(&cs, format!("dead {i}").as_bytes()).unwrap())).unwrap())
            .collect();
        assert!(dead.iter().all(|id| !want.contains(id)));
        let every: Vec<ObjectId> = want.iter().chain(&dead).copied().collect();
        for parts in [1u32, 2, 5] {
            for part in 0..parts {
                let m = live_objects_partition(&cs, &roots, &[open_file], part, parts, &stop, &NoPacer).unwrap().unwrap();
                // Exact in its part; every object of another part counts as
                // live.
                for id in &every {
                    let mine = partition_of(id, parts) == part;
                    assert_eq!(m.may_contain(id), !mine || want.contains(id), "{parts} parts, part {part}: {id:?}");
                }
                assert_eq!(tmp_entries(dir.path()), 0, "a temp file in a partitioned mark");
            }
        }
        let stopped = AtomicBool::new(true);
        assert!(live_objects_partition(&cs, &roots, &[open_file], 0, 2, &stopped, &NoPacer).unwrap().is_none());
    }

    #[test]
    fn a_partitioned_gc_frees_the_dead_objects_and_keeps_the_live_ones() {
        let dir = tempfile::tempdir().unwrap();
        let cs = Arc::new(ChunkStore::open(dir.path(), Options { pack_limit: 256 << 10, ..Options::default() }).unwrap());
        let (roots, open_file) = build(&cs);
        // Garbage: values that no root reaches.
        let dead: Vec<ObjectKey> = (0..40u32)
            .map(|i| {
                let bytes: Vec<u8> = (0..20_000u32).map(|j| (j.wrapping_mul(2_654_435_761) ^ i) as u8).collect();
                put_value(&cs, &bytes).unwrap()
            })
            .collect();
        let dead_ids: BTreeSet<ObjectId> = dead.iter().flat_map(|k| file_objects(&cs, to_id(k)).unwrap()).collect();
        let want = walked(&cs, &roots, &[open_file]);
        assert!(dead_ids.iter().all(|id| !want.contains(id)));
        let stop = AtomicBool::new(false);
        let starts = AtomicUsize::new(0);
        let mut start = || {
            starts.fetch_add(1, Ordering::Relaxed);
            let b = cs.gc_begin().map_err(|e| e.to_string())?;
            Ok((roots.clone(), vec![open_file], b))
        };
        let st = run_partitioned_with(&cs, 4, &mut start, &stop, &NoPacer, &NoPacer).unwrap().unwrap();
        assert_eq!(starts.load(Ordering::Relaxed), 4, "one GC for each part");
        assert!(st.removed_objects > 0, "{st:?}");
        assert!(want.iter().all(|id| cs.contains(id)), "a live object was lost: {st:?}");
        let left = dead_ids.iter().filter(|id| cs.contains(id)).count();
        assert!(left * 10 <= dead_ids.len(), "{left} of {} dead objects left: {st:?}", dead_ids.len());
        assert_eq!(tmp_entries(dir.path()), 0);
        // A stop before the first part: nothing happens.
        let stopped = AtomicBool::new(true);
        assert!(run_partitioned_with(&cs, 2, &mut start, &stopped, &NoPacer, &NoPacer).unwrap().is_none());
    }

    #[test]
    fn the_part_count_comes_from_the_vector_size_and_has_a_cap() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        build(&cs);
        let objects = cs.stats().objects;
        assert!(objects > 0);
        let need = chunk_store::phv::live_vector_ram(objects);
        assert_eq!(partition_count(&cs, need).unwrap(), 1);
        assert_eq!(partition_count(&cs, need.div_ceil(3)).unwrap(), 3);
        let e = partition_count(&cs, need / (u64::from(MAX_PARTS) + 1) - 1).unwrap_err();
        assert!(e.contains("free disk space"), "{e}");
        assert!((64 << 20..=4 << 30).contains(&partition_ram()));
    }

    #[test]
    fn a_mark_that_fits_in_ram_makes_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let cs = Arc::new(ChunkStore::open(dir.path(), Options::default()).unwrap());
        let (roots, open_file) = build(&cs);
        /// The most entries of `gc-tmp` at a safe point.
        struct Peek<'a>(&'a std::path::Path, AtomicUsize);
        impl GcPacer for Peek<'_> {
            fn at_safe_point(&self) {
                self.1.fetch_max(tmp_entries(self.0), Ordering::Relaxed);
            }
        }
        let stop = AtomicBool::new(false);
        let pacer = Peek(dir.path(), AtomicUsize::new(0));
        assert!(live_objects_exact_paced(&cs, &roots, &[open_file], &stop, &pacer).unwrap().is_some());
        assert_eq!(pacer.1.load(Ordering::Relaxed), 0, "a temp file during the mark");
        assert!(!dir.path().join("gc-tmp").exists(), "the temp directory was made");
    }

    /// 1 MiB free of 1 TiB: below the reserve.
    fn no_space(_: &std::path::Path) -> Option<(u64, u64)> {
        Some((1 << 20, 1 << 40))
    }

    fn plenty(_: &std::path::Path) -> Option<(u64, u64)> {
        Some((1 << 39, 1 << 40))
    }

    #[test]
    fn a_mark_without_space_for_its_temp_files_does_not_start() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, open_file) = build(&cs);
        cs.close().unwrap();
        drop(cs);
        let stop = AtomicBool::new(false);
        for (free, ok) in [(no_space as chunk_store::FreeSpaceFn, false), (plenty, true)] {
            // Spills every 3 keys, so the mark needs temp files.
            let opts = Options { gc_sort_chunk_ids: 3, gc_merge_fan_in: 2, gc_free_space: Some(free), ..Options::default() };
            let cs = Arc::new(ChunkStore::open(dir.path(), opts).unwrap());
            for exact in [false, true] {
                // The partitioned mark writes no temp file: it needs no space.
                let r = if exact {
                    live_objects_exact(&cs, &roots, &[open_file], &stop).map(|m| m.is_some())
                } else {
                    live_objects_partition(&cs, &roots, &[open_file], 0, 2, &stop, &NoPacer).map(|m| m.is_some())
                };
                match r {
                    Ok(done) => assert!((ok || !exact) && done, "exact {exact}"),
                    Err(MetaError::Io(e)) => {
                        assert!(!ok, "exact {exact}: {e}");
                        assert_eq!(e.kind(), std::io::ErrorKind::StorageFull);
                        assert!(e.to_string().contains("not enough free space for the GC temp files"), "{e}");
                    }
                    Err(e) => panic!("exact {exact}: {e}"),
                }
                assert_eq!(tmp_entries(dir.path()), 0, "temp files left");
            }
            cs.close().unwrap();
        }
    }

    /// A stop in the merge passes of the key sort (unmount): the mark ends
    /// there, removes its temp files, and the GC deletes nothing.
    #[test]
    fn a_stop_in_the_key_merge_ends_the_mark_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, _) = build(&cs);
        // Only the newest root: the older trees are garbage.
        let roots = &roots[..1];
        let before = cs.stats().objects;
        cs.gc_begin().unwrap();
        // Asked once before the root (and not in its short walk); the next
        // ask is the first of the merge passes.
        let asked = std::cell::Cell::new(0usize);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > roots.len()
        };
        let done = mark(&cs, roots, &[], &stop, &NoPacer, &mut |_| Ok(())).unwrap();
        assert!(!done, "the mark did not stop");
        assert_eq!(asked.get(), roots.len() + 1);
        cs.gc_abort();
        assert_eq!(tmp_entries(dir.path()), 0, "temp files left");
        assert_eq!(cs.stats().objects, before, "nothing is deleted");
        // The same GC without a stop frees the garbage.
        let stop = AtomicBool::new(false);
        let boundary = cs.gc_begin_full().unwrap();
        let live = live_objects_exact(&cs, roots, &[], &stop).unwrap().unwrap();
        let st = cs.gc_finish_exact(live, boundary).unwrap();
        assert!(st.removed_objects > 0, "{st:?}");
    }

    #[test]
    fn an_error_or_a_stop_removes_the_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, _) = build(&cs);
        let stop = AtomicBool::new(false);
        let missing = ObjectKey::example(9);
        // A missing file root: the error comes after the walk and the sort.
        assert!(live_objects_exact(&cs, &roots, &[missing], &stop).is_err());
        assert_eq!(tmp_entries(dir.path()), 0, "after an error");
        // A missing root record: the error comes inside the walk.
        assert!(live_objects_exact(&cs, &[roots[0], missing], &[], &stop).is_err());
        assert_eq!(tmp_entries(dir.path()), 0, "after an error in the walk");
        // A stop in the walk, and one in the read-back of the sorted keys.
        for at in [2, roots.len() + 5] {
            let stop = AtomicBool::new(false);
            let pacer = StopAt { n: AtomicUsize::new(0), at, stop: &stop };
            assert!(live_objects_exact_paced(&cs, &roots, &[], &stop, &pacer).unwrap().is_none(), "stop at {at}");
            assert_eq!(tmp_entries(dir.path()), 0, "after a stop at {at}");
        }
    }

    /// The distinct values that `scrub_objects` opens for `roots` (the
    /// values of every root, no file root), and their distinct objects.
    fn scrub_want(cs: &Arc<ChunkStore>, roots: &[ObjectKey]) -> (BTreeSet<ObjectKey>, BTreeSet<ObjectId>) {
        let vals = values(cs, roots, &[]);
        let objs = vals.iter().flat_map(|k| file_objects(cs, to_id(k)).unwrap()).collect();
        (vals, objs)
    }

    fn scrub_all(cs: &Arc<ChunkStore>, roots: &[ObjectKey]) -> (ScrubCounts, Vec<ScrubFind>) {
        let mut finds = Vec::new();
        let gc_roots = GcRoots { meta_roots: roots.to_vec(), file_roots: Vec::new() };
        let counts = scrub_objects(cs, &gc_roots, &mut |f| finds.push(f)).unwrap();
        (counts, finds)
    }

    /// Sorters that spill every 3 records: each distinct value is opened
    /// once and each distinct object is read once, and the temp files are
    /// removed.
    #[test]
    fn scrub_with_spilling_sorters_reads_each_object_once() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, _) = build(&cs);
        let (counts, finds) = scrub_all(&cs, &roots);
        assert!(finds.is_empty(), "{finds:?}");
        let (vals, objs) = scrub_want(&cs, &roots);
        // Many more than the 3 records a sorter keeps in RAM.
        assert!(objs.len() > 20, "{} objects", objs.len());
        assert_eq!(counts, ScrubCounts { values: vals.len() as u64, objects: objs.len() as u64 });
        assert!(dir.path().join("gc-tmp").exists(), "the sorters did not spill");
        assert_eq!(tmp_entries(dir.path()), 0, "the temp files are removed");
    }

    /// Sorters that keep every record in RAM: the same counts, and no temp
    /// directory is made.
    #[test]
    fn scrub_in_ram_gives_the_same_counts_and_makes_no_temp_dir() {
        let dir = tempfile::tempdir().unwrap();
        let cs = Arc::new(ChunkStore::open(dir.path(), Options::default()).unwrap());
        let (roots, _) = build(&cs);
        let (counts, finds) = scrub_all(&cs, &roots);
        assert!(finds.is_empty(), "{finds:?}");
        let (vals, objs) = scrub_want(&cs, &roots);
        assert_eq!(counts, ScrubCounts { values: vals.len() as u64, objects: objs.len() as u64 });
        assert!(!dir.path().join("gc-tmp").exists(), "the temp directory was made");
    }

    /// Flip the first payload byte of the record of `id` in the pack files
    /// of the store in `dir` (a write in place: the store stays open).
    fn damage_record(dir: &std::path::Path, id: &ObjectId) {
        use std::io::{Seek, SeekFrom, Write};
        for e in std::fs::read_dir(dir.join("packs")).unwrap() {
            let path = e.unwrap().path();
            if path.extension().is_none_or(|x| x != "pack") {
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let Some(at) = bytes.windows(ID_LEN).position(|w| w == id.0) else {
                continue;
            };
            // id, flags (1), raw length (4), stored length (4), payload.
            let at = at + ID_LEN + 9;
            let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            f.seek(SeekFrom::Start(at as u64)).unwrap();
            f.write_all(&[bytes[at] ^ 0x5a]).unwrap();
            f.sync_all().unwrap();
            return;
        }
        panic!("no record of {id:?}");
    }

    /// One flipped byte in one chunk record: exactly one `Bad` find with
    /// that ID, one object fewer, no `Err`.
    #[test]
    fn scrub_finds_one_damaged_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, _) = build(&cs);
        let (before, _) = scrub_all(&cs, &roots);
        // The chunk of a file value that the fixture holds (same bytes,
        // same key).
        let value = put_value(&cs, b"shared 3").unwrap();
        let objs = file_objects(&cs, to_id(&value)).unwrap();
        let chunk = *objs.iter().find(|id| **id != to_id(&value)).expect("a chunk of the value");
        damage_record(dir.path(), &chunk);
        assert!(matches!(cs.read(&chunk), Err(chunk_store::Error::Corrupt(_))), "{:?}", cs.read(&chunk).map(|b| b.len()));
        let (counts, finds) = scrub_all(&cs, &roots);
        assert_eq!(finds.len(), 1, "{finds:?}");
        match &finds[0] {
            ScrubFind::Bad { id, error: chunk_store::Error::Corrupt(_) } => assert_eq!(*id, chunk),
            other => panic!("{other:?}"),
        }
        assert_eq!(counts, ScrubCounts { values: before.values, objects: before.objects - 1 });
        assert_eq!(tmp_entries(dir.path()), 0, "the temp files are removed");
    }

    /// A bulk store of 3,000 files, opened with the default sorter sizes,
    /// and the roots of three states: the bulk root, then two commits that
    /// each change one manifest (so the states share all but one path).
    fn shared_states(dir: &std::path::Path) -> (Arc<ChunkStore>, Vec<ObjectKey>) {
        use crate::testkit::{self, BulkSpec};
        let io = Arc::new(Mutex::new(StoreIo::open(dir).unwrap()));
        let spec = BulkSpec { files: 3_000, dirs: 30, xattr_every: 10, refcounts_per_file: 1 };
        let r1 = testkit::bulk_store(&io, &spec).unwrap();
        let cs = Arc::clone(io.lock().unwrap().store());
        let store = DictMetadataStore::load_from_root(io, &r1).unwrap();
        let mut roots = vec![r1];
        for (i, v) in [(7u64, "second"), (2_900, "third")] {
            let key = put_value(&cs, format!("file {i} {v}").as_bytes()).unwrap();
            store.set_manifest(spec.file_ino(i), &[key]).unwrap();
            roots.push(store.commit().unwrap());
        }
        (cs, roots)
    }

    /// The visited set only skips: at every cap (none, a few nodes, no leaf,
    /// two leaves, the default) the mark gives the same objects, and the
    /// default cap gives fewer `add` calls than none.
    #[test]
    fn the_visited_set_marks_the_same_objects_at_every_cap() {
        let dir = tempfile::tempdir().unwrap();
        let (cs, states) = shared_states(dir.path());
        let roots = vec![states[0], states[1], states[2], states[0]];
        let run = |cap: usize| {
            let (mut got, mut adds) = (BTreeSet::new(), 0usize);
            assert!(mark_with(&cs, &roots, &[], &|| false, &NoPacer, &mut |id| {
                adds += 1;
                got.insert(id);
                Ok(())
            }, cap)
            .unwrap());
            (got, adds)
        };
        let (want, adds_none) = run(0);
        assert!(want.len() > 100);
        for cap in [1, 2, 4, 8, SEEN_CAP_BYTES / SEEN_ENTRY_BYTES] {
            let (got, adds) = run(cap);
            assert_eq!(got, want, "cap {cap}");
            assert!(adds <= adds_none, "cap {cap}: {adds} adds, {adds_none} with none");
        }
        let (_, adds_default) = run(SEEN_CAP_BYTES / SEEN_ENTRY_BYTES);
        println!("add calls: {adds_none} with no visited set, {adds_default} with the default cap");
        assert!(adds_default < adds_none, "{adds_default} adds with the default cap, {adds_none} with none");
        // The mark equals the walk of the key lists of each root, too.
        let mut listed: BTreeSet<ObjectId> = BTreeSet::new();
        for r in &roots {
            listed.extend(tree_nodes(&mut NodeReader(Arc::clone(&cs)), r).unwrap().iter().map(to_id));
        }
        assert!(listed.is_subset(&want));
    }

    /// Scrub never skips: damage in a node that two roots share is a `Walk`
    /// find for each root, not for the first one only.
    #[test]
    fn scrub_reports_damage_under_a_shared_node_for_every_root() {
        let dir = tempfile::tempdir().unwrap();
        let (cs, states) = shared_states(dir.path());
        let (a, b) = (states[0], states[1]);
        // The edit changes the manifest map only, so the last node of the walk
        // (a node of the directory map) is the same object in both roots.
        let nodes_a = tree_nodes(&mut NodeReader(Arc::clone(&cs)), &a).unwrap();
        let nodes_b = tree_nodes(&mut NodeReader(Arc::clone(&cs)), &b).unwrap();
        let shared = *nodes_a.last().unwrap();
        assert_eq!(Some(&shared), nodes_b.last());
        // It is a leaf of the directory map below an internal root, so a walk
        // that skips shared nodes would reach it through the first root only.
        let dir_root = {
            let rec = crate::store_io::get_value(&cs, &a).unwrap();
            let at = crate::store::root_rec::DIR_DATA;
            to_id(&ObjectKey(rec[at..at + KEY_BYTES].try_into().unwrap()))
        };
        let ctx = prolly::Ctx::uncached(&cs);
        assert!(prolly::height(&ctx, &dir_root).unwrap() >= 2, "the directory map has an internal root");
        assert_ne!(to_id(&shared), dir_root);
        let mut level = None;
        prolly::visit(&ctx, &dir_root, &mut |v| {
            if v.id == to_id(&shared) {
                level = Some(v.level);
            }
            true
        })
        .unwrap();
        assert_eq!(level, Some(0), "the damaged node is a leaf of the directory map");
        damage_record(dir.path(), &to_id(&shared));
        assert!(matches!(cs.read(&to_id(&shared)), Err(chunk_store::Error::Corrupt(_))));
        let (_, finds) = scrub_all(&cs, &[a, b]);
        let walk_keys: Vec<_> = finds.iter().filter_map(|f| if let ScrubFind::Walk { key, .. } = f { Some(*key) } else { None }).collect();
        assert!(walk_keys.contains(&a), "a Walk find for the first root: {finds:?}");
        assert!(walk_keys.contains(&b), "a Walk find for the second root: {finds:?}");
    }

    #[test]
    fn temp_keys_of_one_root_is_the_file_roots_and_its_estimate() {
        assert_eq!(temp_keys([1_000], 3), 1_003);
        assert_eq!(temp_keys([], 5), 5);
    }

    #[test]
    fn temp_keys_of_many_roots_is_the_largest_and_a_fixed_amount_for_each_other() {
        assert_eq!(temp_keys(vec![2_100_000; 100], 0), 2_100_000 + 99 * EXTRA_ROOT_KEYS);
        assert_eq!(temp_keys(vec![2_100_000; 10_000], 7), 7 + 2_100_000 + 9_999 * EXTRA_ROOT_KEYS);
        // The largest root is the one counted whole.
        assert_eq!(temp_keys([1_000_000, 2_100_000, 1_000_000], 0), 2_100_000 + 2 * EXTRA_ROOT_KEYS);
        assert_eq!(temp_keys([10, 2_100_000, 20], 0), 2_100_030);
    }

    #[test]
    fn temp_keys_is_never_more_than_the_sum() {
        assert_eq!(temp_keys(vec![10; 100], 0), 1_000);
        assert_eq!(temp_keys([EXTRA_ROOT_KEYS, 5], 0), EXTRA_ROOT_KEYS + 5);
    }

    /// Review WR-01: past the leaf quarter of the visited set (a store of
    /// about 2M files), an extra root reads again the leaves under its
    /// changed level-1 node of the manifest map (about 145 leaves of 165
    /// entries, two keys each, `docs/design/store-format.md`) and of the
    /// xattr map (at most one spilled value per entry). The estimate counts at
    /// least that for each extra root, and never more than the sum.
    #[test]
    fn temp_keys_past_the_leaf_quota_counts_a_level_1_subtree_for_each_extra_root() {
        let level1 = 145 * 165 * 2 + 145 * 165;
        // About 20M files: 42M keys for the largest root.
        let largest = 42_000_000u64;
        let extra = temp_keys(vec![largest; 2_000], 0) - largest;
        assert!(extra >= 1_999 * level1, "{extra} keys for 1,999 extra roots");
        assert_eq!(temp_keys(vec![largest; 2], 0), largest + extra / 1_999);
        // At about 1M files (2.1M keys) the leaves fit: the small amount.
        assert_eq!(temp_keys(vec![2_100_000; 2], 0), 2_100_000 + EXTRA_ROOT_KEYS);
        // Never more than the sum.
        assert_eq!(temp_keys([largest, 5], 0), largest + 5);
    }

    /// Review WR-01 (the limit): all roots of one mark share the leaf
    /// quarter of the visited set. When the largest root fits but the extra
    /// roots fill the rest, the roots past that point cost one level-1
    /// subtree each; the roots before it cost the small amount. No cliff:
    /// one more root adds one amount.
    #[test]
    fn temp_keys_counts_the_leaf_quota_that_all_roots_share() {
        let (small, level1) = (EXTRA_ROOT_KEYS, LEVEL1_ROOT_KEYS);
        // 4M keys: 62,500 leaves, 3,036 left, room for 1,012 extra roots.
        let largest = 4_000_000u64;
        assert_eq!(temp_keys(vec![largest; 1_013], 0), largest + 1_012 * small);
        assert_eq!(temp_keys(vec![largest; 2_000], 0), largest + 1_012 * small + 987 * level1);
        // 2.1M keys (the measured 1M-file state): 32,812 leaves, room for
        // 10,908 extra roots, so 10,000 refs stay small; the hard cap of
        // 16,384 refs does not.
        let largest = 2_100_000u64;
        assert_eq!(temp_keys(vec![largest; 10_909], 0), largest + 10_908 * small);
        assert_eq!(temp_keys(vec![largest; 16_384], 0), largest + 10_908 * small + 5_475 * level1);
        assert_eq!(temp_keys(vec![largest; 10_910], 0) - temp_keys(vec![largest; 10_909], 0), level1);
    }

    /// Review IN-06: a read I/O error during the closure check of a raw-hash
    /// ref is an I/O error (`put_ref` gives `RefChangeError::Store`), not
    /// damaged data (`TargetUnresolved`, "not whole in the store").
    #[test]
    fn verify_closure_keeps_a_read_io_error_an_io_error() {
        let mem = chunk_store::mem::MemIo::new();
        let cs = Arc::new(ChunkStore::open_with(Arc::new(mem.clone()), Options::default()).unwrap());
        let (roots, _) = build(&cs);
        let root = roots[0];
        verify_closure(&cs, &root, &root).expect("a whole state verifies");
        mem.set_fail_reads(true);
        let err = verify_closure(&cs, &root, &root).expect_err("a read fails");
        mem.set_fail_reads(false);
        assert!(matches!(err, MetaError::Io(_)), "{err:?}");
    }

    /// Review IN-06 (the rest): an index read error in the chunk check of
    /// the closure check is an I/O error too, not a missing chunk. The index
    /// is in runs (a small memtable), so each `contains` reads a run page.
    /// One read fails, at each point of the check in turn: every error is
    /// `MetaError::Io`, never "missing" (`Corrupted`).
    #[test]
    fn verify_closure_keeps_an_index_read_error_an_io_error() {
        let mem = chunk_store::mem::MemIo::new();
        let opts = Options { index_memtable_limit: 16, index_background_merge: false, ..Options::default() };
        let cs = Arc::new(ChunkStore::open_with(Arc::new(mem.clone()), opts).unwrap());
        let (roots, _) = build(&cs);
        let root = roots[0];
        cs.sync().unwrap();
        assert!(cs.index_info().runs > 0, "the index is in runs");
        verify_closure(&cs, &root, &root).expect("a whole state verifies");
        let mut errors = 0;
        for skip in 0..2_000 {
            mem.fail_read_once_after(skip);
            let r = verify_closure(&cs, &root, &root);
            let failed = mem.take_fail_read_once_after().is_none();
            if !failed {
                // The check made fewer reads than `skip`: all points done.
                r.expect("no read failed");
                break;
            }
            if let Err(e) = r {
                errors += 1;
                assert!(matches!(e, MetaError::Io(_)), "read {skip} failed: {e:?}");
            }
        }
        assert!(errors > 0, "some read failed");
    }

    #[test]
    fn temp_keys_saturates() {
        assert_eq!(temp_keys([u64::MAX, u64::MAX, 1], u64::MAX), u64::MAX);
        assert_eq!(temp_keys([u64::MAX - 1, 5], 0), u64::MAX);
    }

    /// A root that is not in the store: one `Walk` find with its key; the
    /// other roots are still read.
    #[test]
    fn scrub_a_missing_root_is_a_walk_find_and_the_rest_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, _) = build(&cs);
        let (want, _) = scrub_all(&cs, &roots);
        let missing = ObjectKey::example(9);
        let with = [&roots[..1], &[missing], &roots[1..]].concat();
        let (counts, finds) = scrub_all(&cs, &with);
        assert_eq!(finds.len(), 1, "{finds:?}");
        match &finds[0] {
            ScrubFind::Walk { key, .. } => assert_eq!(*key, missing),
            other => panic!("{other:?}"),
        }
        assert_eq!(counts, want);
        assert_eq!(tmp_entries(dir.path()), 0, "the temp files are removed");
    }

    /// The temp folder of the sorters cannot be made (its path is a regular
    /// file): `scrub_objects` returns `Err` (scrub could not run, exit 2),
    /// and gives no find (no damage is made up).
    #[test]
    fn scrub_without_a_temp_folder_is_an_err_and_no_find() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, _) = build(&cs);
        cs.close().unwrap();
        drop(cs);
        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        let opts = Options {
            read_only: true,
            gc_sort_chunk_ids: 3,
            gc_merge_fan_in: 2,
            gc_tmp_dir: Some(file.clone()),
            ..Options::default()
        };
        let cs = Arc::new(ChunkStore::open(dir.path(), opts).unwrap());
        let mut finds = Vec::new();
        let gc_roots = GcRoots { meta_roots: roots.to_vec(), file_roots: Vec::new() };
        let r = scrub_objects(&cs, &gc_roots, &mut |f| finds.push(f));
        assert!(r.is_err(), "{r:?}");
        assert!(finds.is_empty(), "{finds:?}");
        assert!(file.is_file(), "the file is left as it was");
    }
}
