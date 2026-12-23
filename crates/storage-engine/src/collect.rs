//! The collector. The steps have the numbers of the protocol, see
//! `docs/design/storage-many-writers.md`, part "Collect".

use crate::error::{Error, Result, corrupt};
use crate::index::Index;
use crate::pack::{ENTRY, ID, Loc, TAIL, Table, check, object_id, u32_at};
use crate::record::{
    Branch, Commit, Gc, Lease, TOMBSTONE, Tag, Tomb, moved_from_bytes, moved_to_bytes,
};
use crate::store::{GC_KEY, Refs, Store, Tuning};
use crate::liveness::Verdict;
use crate::pack_list::{ListReader, commit_objects, commit_packs, list_of};
use crate::snapshot::{Origin, ROLE_INDEX_FILTER, ROLE_INDEX_RUN, SnapshotReader};
use crate::store_index::{self, FilterTail, RunWriter};
use crate::writer::{Writer, drop_marker, finish_tag};
use object_core::ObjectId;
use object_core::extsort::{
    MERGE_FAN_IN, RecReader, SORT_CHUNK_BYTES, SortCfg, SortedFile, Sorter, TmpDir,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use storage::{
    ErrorKind, PACK_KEY, PackKey, PackName, SnapName, Space, TempScratch, Version, WriterId, swap_sure,
};

/// How much a collector does.
#[derive(Clone, Debug)]
pub struct CollectOptions {
    /// The time between condemn and doom. A reader with no hold can go on that
    /// long after its tag was deleted.
    pub grace: Duration,
    /// A pack is copied when at least one byte of so many is dead.
    pub dead_one_of: u64,
    /// Small packs are put together when there are so many.
    pub small_packs: usize,
    /// The most packs of one round.
    pub max_packs: usize,
    /// How long a tombstone of a tag or a branch stays before its name is
    /// free again, on the clock of one collector process.
    pub tombstone_grace: Duration,
    /// The bytes of records in the buffer of each sort of a round: the RAM
    /// of one sort. The packs that live commits name are in such a sort
    /// (D-10), so this bounds them too, whatever the length of the lists.
    pub sort_bytes: usize,
    /// Build the store index at the end of a round (D7, D8): the shard and
    /// filter objects of a new base from the places of all objects, then its
    /// round manifest, last, and then the delete of the delta keys that the
    /// base merged and of the older bases (see `store_index`). A round
    /// builds when the store has no base, when it doomed a pack, when the
    /// deltas pass a rebuild limit ([`CollectOptions::index_rebuild_part`],
    /// [`CollectOptions::index_rebuild_keys`]), or when an object of a
    /// listed pack has no place in a pack that the base or a delta names
    /// (for example the packs of a writer that writes no delta: a v2.6.0 or
    /// v2.7.0 writer). On by default: the first round of this build gives an
    /// older store its index (D8).
    pub index_build: bool,
    /// The target size of one shard run of the store index (D4): the build
    /// picks the shard bits so that a run is about this size.
    pub index_shard_bytes: u64,
    /// D7: a round rebuilds the base when the listed deltas hold at least
    /// one part in so many of the bytes of the base runs (8: one eighth). 0
    /// counts as 1.
    pub index_rebuild_part: u64,
    /// D7: a round rebuilds the base when it lists at least so many delta
    /// keys. With 0, each round rebuilds.
    pub index_rebuild_keys: usize,
    /// The most delta keys whose objects a round keeps by name (steps 4
    /// and 8), so the RAM of the round stays bounded (41 bytes for each key)
    /// when a writer makes very many keys. The objects of the keys after it
    /// follow the floor rule of snapshot objects with no name: an object of
    /// a writer that has ended can go, and its key then names nothing (the
    /// index is advisory: only a dedup is lost). Default 10,000: 10 times
    /// the keys that one round merges, and far above `Tuning::index_keys_max`
    /// (640), so that no delta that a branch open reads is left out.
    pub index_keep_keys: usize,
}

impl Default for CollectOptions {
    fn default() -> Self {
        CollectOptions {
            grace: Duration::ZERO,
            dead_one_of: 5,
            small_packs: 8,
            max_packs: 4096,
            tombstone_grace: Duration::from_secs(24 * 60 * 60),
            sort_bytes: SORT_CHUNK_BYTES,
            // D8: the first round of this build gives a store its index.
            index_build: true,
            index_shard_bytes: store_index::SHARD_TARGET,
            index_rebuild_part: 8,
            index_rebuild_keys: 64,
            index_keep_keys: 10 * store_index::DELTA_LIST,
        }
    }
}

/// What a round did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Collected {
    /// Deleted packs and their bytes.
    pub packs: u64,
    pub bytes: u64,
    /// The bytes that were copied into new packs.
    pub copied: u64,
    /// Dead writers and readers.
    pub expired: u64,
    /// Tombstones that were removed: their names are free again.
    pub tombstones: u64,
    /// Packs whose table does not read. They stay: their writer is not known.
    pub damaged: u64,
    /// Live objects that no pack has.
    pub missing: u64,
    /// Rounds that doomed nothing because a live name was added or changed
    /// during step 8 (#325). The next round tries again.
    pub skipped: u64,
    /// Packs that a live snapshot commit names, and their bytes. They stay
    /// whole with their dead bytes (D-01, owner answer O1): the collector
    /// does not condemn them, copy from them or doom them.
    pub frozen: u64,
    pub frozen_bytes: u64,
    /// Deleted snapshot objects and their bytes.
    pub snaps: u64,
    pub snap_bytes: u64,
    /// Snapshot objects that no live commit names and whose tail does not
    /// read. They stay: their writer is not known.
    pub snaps_damaged: u64,
    /// Copies that step 9 read and checked before it doomed another copy of
    /// the same object (#719), and those of them that were bad.
    pub checked: u64,
    pub bad_copies: u64,
    /// Reads of the pack list of a live commit (its list object, or the
    /// dictionary of its snapshot object) that gave damage (D-10). The list
    /// objects stay, and the commit is walked as any other commit.
    pub lists_damaged: u64,
    /// What the round did with the store index.
    pub index: IndexBuild,
    /// The shards of the base that the round built (each has a run).
    pub index_shards: u64,
    /// The delta keys that the round listed at its start.
    pub index_deltas: u64,
    /// The delta keys that the new base merged: they were removed.
    pub index_merged: u64,
    /// The index objects that the round deleted after a build: the merged
    /// deltas and the runs and filters of older bases.
    pub index_deleted: u64,
    /// Index objects and manifests that do not read. They stay.
    pub index_damaged: u64,
    /// The packs that hold an object which the base and the deltas do not
    /// name (D7, owner answer of 2026-12-20). A count above 0 makes the
    /// round build a new base. Counted only when no other rule of D7 builds.
    pub index_uncovered: u64,
    /// True when the store had more delta keys than
    /// `CollectOptions::index_keep_keys`: the round kept the objects of the
    /// first keys only.
    pub index_keep_full: bool,
    /// The index steps that failed (a LIST, a write of an index object, a
    /// local scratch file). The index is advisory: the round went on and
    /// deleted its doomed packs, and the next round tries again.
    pub index_errors: u64,
    /// The runs of the base that were gone or did not read in the coverage
    /// check (WR-04 of the phase 57 review). Each makes the round build a new
    /// base.
    pub index_lost_runs: u64,
    /// Payload read operations of the mark (including late copies).
    pub mark_io: CollectIo,
    /// Payload read operations of compaction.
    pub copy_io: CollectIo,
    /// Payload read operations of survivor verification.
    pub verify_io: CollectIo,
}

/// Payload I/O of a GC phase, not including table or lease reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CollectIo {
    /// Calls at the SharedPacks interface, including retries (not SDK attempts).
    pub reads: u64,
    /// Bytes requested, including gaps and retries.
    pub bytes: u64,
    /// Read attempts after the first attempt of an extent.
    pub retries: u64,
    /// Elapsed time of read waves, on the store clock.
    pub time: Duration,
    /// Elapsed time of the whole phase, including planning and applying results.
    pub phase_time: Duration,
    /// Peak payload reservation of one wave; excludes existing sort/index/writer buffers.
    pub peak: u64,
}

impl CollectIo {
    /// Combines the work of two waves or rounds.
    pub fn add(&mut self, other: Self) {
        self.reads += other.reads;
        self.bytes += other.bytes;
        self.retries += other.retries;
        self.time += other.time;
        self.phase_time += other.phase_time;
        self.peak = self.peak.max(other.peak);
    }
}

/// What a round did with the store index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IndexBuild {
    /// No round came to the step of the store index (a busy collector, or
    /// no collector).
    #[default]
    NotRun,
    /// The build is off (`CollectOptions::index_build`).
    Off,
    /// The round wrote a new base and its manifest.
    Built,
    /// The store has a base and no delta, and the base names a place of
    /// each object of the listed packs: no build is needed.
    Current,
    /// The store has a base, its deltas are below the rebuild limit, and
    /// the base and the deltas name a place of each object of the listed
    /// packs.
    BelowLimit,
    /// A manifest of the store has a version that this build does not know
    /// (a newer build wrote it): no build, and no index object is deleted.
    Foreign,
    /// A manifest key has the last build number: no number is left for a
    /// new base.
    NoNumber,
    /// The index step failed before it knew what to do
    /// (`Collected::index_errors`). The round went on.
    Failed,
}

/// What the live names are, in a size that does not grow with their count:
/// the number of the names and the wrapping sum of a 128-bit hash of each. The
/// order of the names does not matter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct NamesDigest {
    count: u64,
    sum: u128,
}

impl NamesDigest {
    /// Adds one live name. `head` is the commit that the name has now: a tag
    /// always has one, a branch can have none. The record of a branch is not
    /// used: it has the lease of its writer, and each renewal changes it.
    fn fold(&mut self, space: Space, key: &str, head: Option<&Commit>) {
        let mut b = Vec::with_capacity(key.len() + 64);
        b.push(u8::from(space == Space::Branch));
        b.extend_from_slice(&(key.len() as u64).to_le_bytes());
        b.extend_from_slice(key.as_bytes());
        match head {
            Some(c) => {
                b.push(1);
                b.extend_from_slice(&c.mark.to_le_bytes());
                b.extend_from_slice(&c.number.to_le_bytes());
                b.extend_from_slice(&c.root.0);
            }
            None => b.push(0),
        }
        let id = object_id(&b);
        let h = u128::from_le_bytes(id.0[1..17].try_into().expect("16 bytes"));
        self.count += 1;
        self.sum = self.sum.wrapping_add(h);
    }
}

/// An id and the kind of its object.
const NODE: usize = ID + 1;
/// An id, how good the pack is, the pack, the stored bytes.
const PLACE: usize = ID + 18;

/// How good a pack is to be the one place of an object.
const GOOD: u8 = 0;
const OF_WRITER: u8 = 1;
const NOT_SURE: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Good,
    /// Its writer lives, so it stays.
    OfWriter,
    /// It can be deleted, but it is no place to count on.
    NotSure,
    /// Its table does not read, so its writer is not known: it stays. A
    /// listed pack is whole (each key is written once), so this is damage or
    /// a read error, and to keep it costs only its bytes.
    Unread,
}

struct Pack {
    name: PackName,
    look: Look,
    /// Full for its size class (#521), see [`full_class`]: its size is no reason to
    /// merge it.
    full: bool,
    /// The list of a live commit names it (step 4).
    named: bool,
    /// A live snapshot commit names it (step 4): it stays whole (D-01, O1).
    frozen: bool,
}

/// The bytes of a pack name in a sort record: the key, and the length
/// big-endian, so that the records sort as the names.
const PACK_NAME: usize = PACK_KEY + 8;
/// A sort record of a named pack (D-10): its name, and 1 when a live
/// snapshot commit names it.
const NAMED: usize = PACK_NAME + 1;

fn name_key(p: &PackName) -> [u8; PACK_NAME] {
    let mut rec = [0; PACK_NAME];
    rec[..PACK_KEY].copy_from_slice(&p.key.0);
    rec[PACK_KEY..].copy_from_slice(&p.len.to_be_bytes());
    rec
}

fn named_rec(p: &PackName, frozen: bool) -> [u8; NAMED] {
    let mut rec = [0; NAMED];
    rec[..PACK_NAME].copy_from_slice(&name_key(p));
    rec[PACK_NAME] = u8::from(frozen);
    rec
}

/// The named packs of a sorted file of [`NAMED`] records, in the order of
/// the names, each name one time with its flags joined.
struct Names {
    r: RecReader<NAMED>,
    next: Option<[u8; NAMED]>,
}

impl Names {
    fn new(file: &SortedFile<NAMED>) -> Result<Names> {
        let mut r = file.reader()?;
        let next = r.next_rec()?;
        Ok(Names { r, next })
    }

    /// The next name, and true when a record of it has the flag.
    fn next(&mut self) -> Result<Option<(PackName, bool)>> {
        let Some(rec) = self.next else { return Ok(None) };
        let mut flag = rec[PACK_NAME] != 0;
        self.next = self.r.next_rec()?;
        while let Some(n) = self.next
            && n[..PACK_NAME] == rec[..PACK_NAME]
        {
            flag |= n[PACK_NAME] != 0;
            self.next = self.r.next_rec()?;
        }
        let key = PackKey(rec[..PACK_KEY].try_into().expect("a key"));
        let len = u64::from_be_bytes(rec[PACK_KEY..PACK_NAME].try_into().expect("8 bytes"));
        Ok(Some((PackName { key, len }, flag)))
    }
}

/// The indexes of the packs in the order of their names.
fn by_name(packs: &[Pack]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..packs.len()).collect();
    order.sort_unstable_by_key(|n| name_key(&packs[*n].name));
    order
}

/// True when a pack of `packs` has this name (`order`: [`by_name`]).
fn has_name(packs: &[Pack], order: &[usize], name: &PackName) -> bool {
    let key = name_key(name);
    order.binary_search_by_key(&key, |n| name_key(&packs[*n].name)).is_ok()
}

/// The pack of `packs` with this name, in a walk of the names in rising
/// order: `at` is the place in `order` ([`by_name`]), and it only goes up.
fn listed_at(packs: &[Pack], order: &[usize], at: &mut usize, name: &PackName) -> Option<usize> {
    let key = name_key(name);
    while *at < order.len() && name_key(&packs[order[*at]].name) < key {
        *at += 1;
    }
    order.get(*at).copied().filter(|n| packs[*n].name == *name)
}

/// A pack is full for its class when it has one entry of a large object (a
/// one-entry pack, `large_object_min` or more), or `pack_objects` entries.
/// A merge of such packs gives as many packs as before.
fn full_class(t: &Tuning, entries: &[(ObjectId, Loc)]) -> bool {
    let large = |l: &Loc| l.raw as usize >= t.large_object_min;
    entries.len() >= t.pack_objects || matches!(entries, [(_, l)] if large(l))
}

/// A lease and where it is.
struct Found {
    space: Space,
    key: String,
    version: Version,
    lease: Lease,
}

/// A lease that somebody watches.
struct Watch {
    version: Version,
    since: Duration,
}

/// Runs one round. `refs` knows the objects of all users of the store.
///
/// # Errors
///
/// CollectorBusy when another collector runs. After each error the store is
/// whole, and the next call goes on.
pub fn collect(store: &Store, refs: &dyn Refs, o: &CollectOptions) -> Result<Collected> {
    collect_until(store, refs, o, &AtomicBool::new(false))
}

/// [`collect`] that ends when `stop` is set. The flag is looked at before the
/// round starts and at each beat of the collector (each poll of a wait and each
/// delete of up to 256 packs), so a round that waits for a dead writer ends
/// within about `Tuning::poll`. The state is left as after any other error.
///
/// # Errors
///
/// `Stopped` when the flag was set. `CollectorBusy` when another collector
/// runs.
pub fn collect_until(store: &Store, refs: &dyn Refs, o: &CollectOptions, stop: &AtomicBool) -> Result<Collected> {
    Ok(round(store, refs, o, stop)?.0)
}

/// [`collect`], and the most names of named packs that the round held in RAM
/// at one time (D-10). For tests.
#[cfg(feature = "conformance")]
pub(crate) fn collect_peak(store: &Store, refs: &dyn Refs, o: &CollectOptions) -> Result<(Collected, usize)> {
    round(store, refs, o, &AtomicBool::new(false))
}

/// [`collect_until`], and the most names of named packs in RAM.
fn round(store: &Store, refs: &dyn Refs, o: &CollectOptions, stop: &AtomicBool) -> Result<(Collected, usize)> {
    if stop.load(Ordering::SeqCst) {
        return Err(Error::Stopped);
    }
    // The lease first (as for each new writer): the state names it as the
    // owner, so that a collector that comes after a crash of this process can
    // prove it dead by the lock file of the lease.
    let writer = Writer::open_bare(store)?;
    let gc = match acquire(store, writer.id()) {
        Ok(gc) => gc,
        Err(e) => {
            let _ = writer.close();
            return Err(e);
        }
    };
    let mut c = Collector {
        store,
        refs,
        o,
        stop,
        gc: gc.0,
        version: gc.1,
        writer,
        beaten: store.clock.now(),
        watch: HashMap::new(),
        writers: BTreeSet::new(),
        floors: HashMap::new(),
        snaps: Vec::new(),
        out: Collected::default(),
        index_foreign: false,
        index_keys: IndexKeys::default(),
        named_peak: 0,
        bad: RoundBad::new(store),
    };
    let mut done = c.run();
    if matches!(done, Err(Error::Corrupt(_)))
        && !matches!(store.gc_state()?, Some((_, v)) if v == c.version)
    {
        // The collector that took over deletes what this one still reads.
        done = Err(Error::CollectorBusy);
    }
    // Also after an error the next one need not wait. When this fails too, it
    // waits until the state counts as left behind.
    let freed = c.free();
    let closed = c.writer.close();
    done?;
    freed?;
    match closed {
        Ok(()) | Err(Error::LeaseLost) => Ok((c.out, c.named_peak)),
        Err(e) => Err(e),
    }
}

/// Step 1. Waits for a collector that shows no sign of life: for `expire`, or
/// not at all when the lock file of its lease proves it dead (row 1). `me` is
/// the lease of this collector.
fn acquire(store: &Store, me: WriterId) -> Result<(Gc, Version)> {
    let mut old = store.gc_state()?;
    if let Some((gc, version)) = &old
        && gc.owner != 0
    {
        let start = store.clock.now();
        let most = match owner_dead(store, gc.owner)? {
            true => Duration::ZERO,
            false => store.t.expire,
        };
        while store.clock.now() - start < most {
            store.clock.sleep(store.t.poll);
            match store.gc_state()? {
                Some((_, v)) if v == *version => {}
                Some((now, v)) if now.owner == 0 => {
                    old = Some((now, v));
                    break;
                }
                _ => return Err(Error::CollectorBusy),
            }
        }
    }
    let (gc, version) = match old {
        Some((gc, v)) => (gc, Some(v)),
        None => (Gc::default(), None),
    };
    let new = Gc {
        owner: me.0,
        seq: gc.seq + 1,
        round: gc.round,
        condemned: Vec::new(),
        doomed: gc.doomed,
        condemned_snaps: Vec::new(),
        doomed_snaps: gc.doomed_snaps,
        tombs: gc.tombs,
    };
    let bytes = new.to_bytes();
    match swap_sure(&*store.values, Space::Gc, GC_KEY, version.as_ref(), &bytes) {
        Ok(v) => Ok((new, v)),
        Err(e) if e.kind == ErrorKind::CasConflict => Err(Error::CollectorBusy),
        Err(e) => Err(e.into()),
    }
}

/// True when the lease of the collector `owner` proves on this machine that
/// its process is dead (row 1: the same kernel, and its lock file is free).
/// Its lease itself is ended in step 2 of the round that takes over.
fn owner_dead(store: &Store, owner: u128) -> Result<bool> {
    let Some(home) = &store.lease_home else {
        return Ok(false);
    };
    let Some((v, _)) = store.get(Space::Lease, &WriterId(owner).to_string())? else {
        return Ok(false);
    };
    let Some(lease) = Lease::from_bytes(&v)?.filter(|l| l.id.0 == owner) else {
        return Ok(false);
    };
    Ok(home.judge(lease.id, lease.alive.as_ref()).0 == Verdict::SameKernel)
}

struct Collector<'a> {
    store: &'a Store,
    refs: &'a dyn Refs,
    o: &'a CollectOptions,
    stop: &'a AtomicBool,
    gc: Gc,
    version: Version,
    /// Writes the copies.
    writer: Writer,
    /// The time of the last renewal.
    beaten: Duration,
    watch: HashMap<(Space, String, WriterId), Watch>,
    /// The writers of the listed packs, from their tails.
    writers: BTreeSet<WriterId>,
    /// The floors of the writers that step 3 read after its lists (`None`:
    /// no writer lease).
    floors: HashMap<WriterId, Option<u64>>,
    /// The snapshot objects that step 3 listed.
    snaps: Vec<SnapName>,
    out: Collected,
    /// A store index manifest has a version that this build does not know:
    /// no build, and no run or filter object is collected.
    index_foreign: bool,
    /// The keys of the store index that step 3 listed before the packs.
    index_keys: IndexKeys,
    /// The most names of named packs that the round held in RAM at one time
    /// (D-10). For tests.
    named_peak: usize,
    /// The copies that this round found bad (#719).
    bad: RoundBad,
}

/// The most bad copies that a round keeps in RAM. A bad copy is rare (it is
/// damage), so this is far above a normal count. Past it, a bad copy is not
/// noted, and step 9 keeps all condemned copies of its object.
const MOST_BAD: usize = 1 << 16;

/// The copies (an object in a pack) that a round read and found bad (#719),
/// and copies that step 9 did not find in a pack that stays.
/// Damage is a property of one copy, not of the id: another pack can have a
/// good copy of the same object. A bad copy is never the copy that a live
/// object counts for ([`holder`]) and never the copy that stays when step 9
/// dooms another copy. The round does not delete a copy only because it is
/// bad: its pack goes only by the normal rules.
pub(crate) struct RoundBad {
    set: HashSet<(ObjectId, PackName)>,
    /// The most copies in `set`.
    most: usize,
    /// The bad copies of the process ([`Store::bad`]): a bad copy goes there
    /// too, and a copy there counts as bad here.
    store: crate::bad_copies::BadCopies,
}

impl RoundBad {
    fn new(store: &Store) -> RoundBad {
        RoundBad { set: HashSet::new(), most: MOST_BAD, store: store.bad.clone() }
    }

    /// Notes a copy whose bytes are wrong, also in [`Store::bad`]. False when
    /// the set of the round is full: the copy is not noted.
    fn bad(&mut self, id: ObjectId, pack: PackName) -> bool {
        self.store.add(id, pack.key);
        self.add(id, pack)
    }

    /// Notes a copy that is of no use in this round. False when the set is
    /// full: the copy is not noted.
    fn add(&mut self, id: ObjectId, pack: PackName) -> bool {
        if self.set.len() >= self.most && !self.set.contains(&(id, pack)) {
            return false;
        }
        self.set.insert((id, pack));
        true
    }

    /// The copy of the object in the pack is known to be bad.
    pub(crate) fn has(&self, id: &[u8; ID], pack: PackName) -> bool {
        let id = ObjectId(*id);
        (!self.set.is_empty() && self.set.contains(&(id, pack))) || self.store.has(&id, &pack.key)
    }
}

/// The roots of a walk, in sort files: those that must read, and holds.
struct Seeds {
    sure: (Sorter<ID>, Sorter<NODE>),
    held: (Sorter<ID>, Sorter<NODE>),
}

impl Seeds {
    fn add(&mut self, c: &Commit, sure: bool) -> Result<()> {
        let (ids, nodes) = match sure {
            true => &mut self.sure,
            false => &mut self.held,
        };
        ids.push(c.root.0)?;
        nodes.push(node(&c.root, c.kind))?;
        Ok(())
    }
}

/// The objects of the snapshot space that live commits keep.
#[derive(Default)]
struct Kept {
    /// The snapshot objects and the list objects that a live commit, a lease
    /// (`committing`) or a hold names.
    snaps: HashSet<SnapName>,
    /// The objects that a key of the store index names ([`Collector::keep_index`]).
    index: HashSet<SnapName>,
}

impl Kept {
    fn has(&self, name: &SnapName) -> bool {
        self.snaps.contains(name) || self.index.contains(name)
    }
}

/// The keys of the store index that a round lists before its list of the
/// packs (research 3.4): a delta listed here names packs that were written
/// before the pack list, so the places of the round have its entries, and a
/// build of the round merges it.
#[derive(Default)]
struct IndexKeys {
    /// The manifest keys whose value reads: key, build number, manifest.
    manifests: Vec<(String, u64, store_index::Manifest)>,
    /// The manifest keys whose value is of this version and does not read.
    damaged: Vec<String>,
    /// The highest build number of a manifest key, also of a key whose value
    /// does not read.
    top: Option<u64>,
    /// The delta keys (at most [`store_index::DELTA_LIST`]) and the objects
    /// that they name. Empty when the build is off.
    deltas: Vec<(String, SnapName)>,
}

impl IndexKeys {
    /// The base that a reader opens: the manifest of the highest number, when
    /// it reads.
    fn base(&self) -> Option<&store_index::Manifest> {
        let top = self.top?;
        self.manifests.iter().find(|m| m.1 == top).map(|m| &m.2)
    }

    /// True when the deltas pass the rebuild limit of D7. With no delta only
    /// a key limit of 0 passes it.
    fn past_limit(&self, o: &CollectOptions, base: &store_index::Manifest) -> bool {
        if o.index_rebuild_keys == 0 {
            return true;
        }
        if self.deltas.is_empty() {
            return false;
        }
        let base_bytes: u64 = base.shards.iter().filter_map(|s| s.run).map(|r| r.len).sum();
        let delta_bytes: u64 = self.deltas.iter().map(|d| d.1.len).sum();
        self.deltas.len() >= o.index_rebuild_keys || delta_bytes.saturating_mul(o.index_rebuild_part.max(1)) >= base_bytes
    }
}

/// What a read of the tail of a snapshot object gives.
enum SnapLook {
    /// It is gone.
    Gone,
    /// Its tail does not read.
    Damaged,
    /// Its origin and its role.
    Read(Origin, u8),
}

/// The live set of a round.
struct Live {
    /// Sorted ids.
    ids: Vec<SortedFile<ID>>,
    /// The objects that were read for their references.
    nodes: Vec<SortedFile<NODE>>,
}

impl Collector<'_> {
    fn run(&mut self) -> Result<()> {
        self.delete_doomed()?;
        self.expire()?;
        self.tombstones()?;
        self.clean_moved()?;
        self.clean_bad_copies()?;
        // Step 3: the packs, and then the leases.
        let (mut packs, index, mut places) = self.packs()?;
        // Step 4.
        let mut live = Live {
            ids: Vec::new(),
            nodes: Vec::new(),
        };
        // D-10: the packs that live commits name go to a sort on disk, with a
        // flag for those of snapshot commits (they stay whole), and are then
        // joined with the listed packs in the order of their names.
        let order = by_name(&packs);
        let mut named = self.sorter::<NAMED>("named")?;
        let mut peak = 0;
        let mut kept = Kept::default();
        let mut seeds = self.seeds()?;
        let listed = |p: &PackName| has_name(&packs, &order, p);
        self.roots(None, &mut seeds, None, &listed, &mut kept, &mut |p, frozen| {
            named.push(named_rec(p, frozen))?;
            peak = peak.max(named.buffered());
            Ok(())
        })?;
        self.keep_index(&mut kept)?;
        // A sort that did not spill keeps its last buffer in RAM.
        let left = named.buffered();
        let named = named.finish()?;
        self.join_named(&mut packs, &mut places, &order, &named, left, &mut peak)?;
        drop((named, order));
        self.named_peak = self.named_peak.max(peak);
        for p in packs.iter().filter(|p| p.frozen) {
            self.out.frozen += 1;
            self.out.frozen_bytes += p.name.len;
        }
        let mark_start = self.store.clock.now();
        self.mark(&mut live, seeds.sure, &packs, &index, true)?;
        self.out.mark_io.phase_time += self.store.clock.now().saturating_sub(mark_start);
        let mut sorted = places.finish()?;
        let (_, missing) = self.count(&packs, &sorted, &live, None)?;
        let mark_start = self.store.clock.now();
        self.mark(&mut live, seeds.held, &packs, &index, false)?;
        self.out.mark_io.phase_time += self.store.clock.now().saturating_sub(mark_start);
        // Step 5.
        let full = self.full(&packs, &sorted, &live)?;
        let (bytes, _) = self.count(&packs, &sorted, &live, Some(&full))?;
        self.out.missing = missing;
        let mut condemned = self.pick(&packs, &bytes);
        let snaps = self.unnamed_snaps(&kept)?;
        if condemned.is_empty() && snaps.is_empty() {
            // The first round on a clean store ends here, so the index is
            // built here too (D8).
            let indexed = self.index_round(&packs, &sorted, &[], &kept);
            return self.index_failed(indexed);
        }
        let copy_start = self.store.clock.now();
        let copied = self.copy(&packs, &mut condemned, &sorted, &live)?;
        self.out.copy_io.phase_time += self.store.clock.now().saturating_sub(copy_start);
        // The packs from here on are the copies of this round.
        let made = packs.len();
        if !copied.is_empty() {
            places = self.sorter("places")?;
            let mut r = sorted.reader()?;
            while let Some(rec) = r.next_rec()? {
                places.push(rec)?;
            }
            for (name, entries) in copied {
                let n = packs.len();
                packs.push(Pack {
                    name,
                    look: Look::Good,
                    full: full_class(&self.store.t, &entries),
                    named: false,
                    frozen: false,
                });
                for (id, l) in entries {
                    places.push(place(&id, GOOD, n, &l))?;
                }
            }
            sorted = places.finish()?;
        }
        // Step 6.
        let names: Vec<PackName> = condemned.iter().map(|n| packs[*n].name).collect();
        self.gc.round += 1;
        self.gc.condemned = names;
        self.gc.condemned_snaps = snaps.clone();
        self.swap()?;
        let start = self.store.clock.now();
        // Step 7.
        self.wait()?;
        while self.store.clock.now() - start < self.o.grace {
            self.store.clock.sleep(self.store.t.poll);
            self.beat()?;
        }
        // Step 8.
        let mut saved = BTreeSet::new();
        let mut seeds = self.seeds()?;
        let mut first = NamesDigest::default();
        // The packs that step 4 has: a snapshot commit that came after it is
        // seen here, and its packs stay too (D-10: in a sort on disk).
        let order = by_name(&packs);
        let listed = |p: &PackName| has_name(&packs, &order, p);
        let mut kept = Kept::default();
        let mut sort = self.sorter::<NAMED>("frozen")?;
        let mut peak = 0;
        self.roots(Some(&mut saved), &mut seeds, Some(&mut first), &listed, &mut kept, &mut |p, frozen| {
            if frozen {
                sort.push(named_rec(p, true))?;
                peak = peak.max(sort.buffered());
            }
            Ok(())
        })?;
        self.keep_index(&mut kept)?;
        peak = peak.max(sort.buffered());
        self.named_peak = self.named_peak.max(peak);
        let mut frozen = vec![false; packs.len()];
        let (file, mut at) = (sort.finish()?, 0);
        let mut names = Names::new(&file)?;
        while let Some((name, _)) = names.next()? {
            if let Some(n) = listed_at(&packs, &order, &mut at, &name) {
                frozen[n] = true;
            }
        }
        drop((names, file, order));
        // #325: a fork or an adopt makes its new name before its reader ends,
        // so a name that was made after the walk passed its key shows in this
        // second walk. The names are read again after the second read of the
        // leases, and when they are not the same, the commit of a new name
        // can be one that no walk and no lease has seen. Then this round dooms
        // no pack. It still ends in the normal way (steps 10 and 11), and the
        // next round tries again.
        let again = self.live_names_digest()?;
        let (doomed, doomed_snaps) = if again == first {
            let mark_start = self.store.clock.now();
            self.mark(&mut live, seeds.sure, &packs, &index, true)?;
            self.mark(&mut live, seeds.held, &packs, &index, false)?;
            self.out.mark_io.phase_time += self.store.clock.now().saturating_sub(mark_start);
            // Step 9.
            let (doomed, moved) = self.decide(&packs, &condemned, &saved, &frozen, made, &sorted, &live)?;
            for (name, to) in moved {
                self.write_moved(name, to)?;
            }
            // A snapshot object that a commit, a lease or a hold of step 8
            // names stays.
            let snaps = snaps.into_iter().filter(|s| !kept.has(s)).collect();
            (doomed, snaps)
        } else {
            self.out.skipped += 1;
            (Vec::new(), Vec::new())
        };
        // Step 10.
        self.gc.condemned = Vec::new();
        self.gc.condemned_snaps = Vec::new();
        self.gc.doomed = doomed;
        self.gc.doomed_snaps = doomed_snaps;
        self.swap()?;
        // The index has no entry of a pack that the next step deletes.
        let gone = self.gc.doomed.clone();
        let indexed = self.index_round(&packs, &sorted, &gone, &kept);
        self.index_failed(indexed)?;
        // Step 11, also after an error of the index step.
        self.delete_doomed()
    }

    /// The store index is advisory (WR-03 of the phase 57 review): an error
    /// of its step is counted in `Collected::index_errors`, and the round
    /// goes on to its deletes. The doomed packs are in the state of step 10,
    /// and the build reads the places of `sorted`, not the packs, so the
    /// deletes do not need the index. A collector that was taken over, that
    /// was asked to stop or whose lease is lost stops as before.
    fn index_failed(&mut self, done: Result<()>) -> Result<()> {
        match done {
            Ok(()) => Ok(()),
            Err(e @ (Error::CollectorBusy | Error::Stopped | Error::LeaseLost)) => Err(e),
            Err(_) => {
                self.out.index_errors += 1;
                if self.out.index == IndexBuild::NotRun {
                    self.out.index = IndexBuild::Failed;
                }
                Ok(())
            }
        }
    }

    /// Lists the keys of the store index, in step 3 before the list of the
    /// packs (research 3.4): each manifest key with its value, and with the
    /// build on, the delta keys (one LIST of at most
    /// [`store_index::DELTA_LIST`]). A manifest of a version that this build
    /// does not know sets `index_foreign`. A manifest of this version that
    /// does not read is counted in `index_damaged`.
    fn list_index(&mut self) -> Result<()> {
        let store = self.store;
        let mut keys = IndexKeys::default();
        let mut found = Vec::new();
        store.keys(Space::Index, store_index::MANIFEST_PREFIX, &mut |key, _| {
            if let Some(n) = store_index::parse_manifest_key(&key) {
                found.push((key, n));
            }
            Ok(())
        })?;
        for (key, n) in found {
            // A key that was removed after the list is no manifest.
            let Some((value, _)) = store.get(Space::Index, &key)? else { continue };
            keys.top = keys.top.max(Some(n));
            if store_index::Manifest::is_unknown_version(&value) {
                self.index_foreign = true;
                continue;
            }
            match store_index::Manifest::from_bytes(&value) {
                Some(m) => keys.manifests.push((key, n, m)),
                None => {
                    self.out.index_damaged += 1;
                    keys.damaged.push(key);
                }
            }
        }
        if self.o.index_build {
            let list = || store.values.list(Space::Index, store_index::DELTA_PREFIX, None, store_index::DELTA_LIST);
            keys.deltas = store
                .again(list)?
                .into_iter()
                .filter_map(|(key, _)| store_index::parse_delta_key(&key).map(|name| (key, name)))
                .collect();
        }
        self.index_keys = keys;
        Ok(())
    }

    /// The objects that a key of the store index names stay: they are not
    /// unnamed snapshot objects (the runs and filters of each manifest that
    /// step 3 read, and the object of each delta key that is there now, from
    /// a list of all delta keys). They pin no pack: nothing here reads their
    /// dictionaries (research C5).
    ///
    /// The keys are not live names: they do not go to `NamesDigest` (research
    /// C6). Each commit can make a delta key, so with them in the digest no
    /// round would doom a pack.
    fn keep_index(&mut self, kept: &mut Kept) -> Result<()> {
        for (_, _, m) in &self.index_keys.manifests {
            kept.index.extend(m.objects());
        }
        // At most `index_keep_keys` keys, in pages: the RAM and the LISTs of
        // a round stay bounded however many keys there are.
        let max = self.o.index_keep_keys;
        let page_len = self.store.t.page.max(1);
        let mut after: Option<String> = None;
        let mut n = 0usize;
        loop {
            // Saturating: `usize::MAX` is a natural value for "no cap".
            let want = max.saturating_sub(n).saturating_add(1).min(page_len);
            let page = self.store.again(|| self.store.values.list(Space::Index, store_index::DELTA_PREFIX, after.as_deref(), want))?;
            let end = page.len() < want;
            after = page.last().map(|k| k.0.clone());
            for (key, _) in page {
                if n == max {
                    self.out.index_keep_full = true;
                    return Ok(());
                }
                n += 1;
                kept.index.extend(store_index::parse_delta_key(&key));
            }
            if end {
                return Ok(());
            }
        }
    }

    /// The store index at the end of a round (D7, D8, research 3.4). With
    /// `CollectOptions::index_build` on and no manifest of an unknown
    /// version, a round builds a new base when the store has no base that
    /// reads, when the round doomed a pack (`doomed`), when the deltas
    /// that step 3 listed pass the rebuild limit, or when a listed pack has
    /// an object that the base and the deltas do not name
    /// ([`Collector::uncovered`]). A build writes the shard
    /// and filter objects from the places of `sorted` and then the new
    /// manifest, last; only then it removes the delta keys that step 3
    /// listed and the manifest keys of the older bases, and then the objects
    /// that those keys name ([`Collector::drop_merged`]). A delta that came
    /// after the list of step 3 stays.
    fn index_round(&mut self, packs: &[Pack], sorted: &SortedFile<PLACE>, doomed: &[PackName], kept: &Kept) -> Result<()> {
        if !self.o.index_build {
            self.out.index = IndexBuild::Off;
            return Ok(());
        }
        if self.index_foreign {
            self.out.index = IndexBuild::Foreign;
            return Ok(());
        }
        let keys = std::mem::take(&mut self.index_keys);
        self.out.index_deltas = keys.deltas.len() as u64;
        let rebuild = match keys.base() {
            None => true,
            Some(base) if !doomed.is_empty() || keys.past_limit(self.o, base) => true,
            Some(base) => match self.uncovered(packs, sorted, base, &keys.deltas)? {
                // A base run is gone or damaged (WR-04 of the phase 57
                // review): rebuild without the coverage count.
                None => {
                    self.out.index_lost_runs += 1;
                    true
                }
                Some(n) => {
                    self.out.index_uncovered = n;
                    n > 0
                }
            },
        };
        if !rebuild {
            self.out.index = match keys.deltas.is_empty() {
                true => IndexBuild::Current,
                false => IndexBuild::BelowLimit,
            };
            // An older base that a round left (it ended after its manifest,
            // before its deletes) goes now: no build must come first.
            return self.drop_merged(&keys, false, keys.top, keys.base(), kept);
        }
        // A key of the last number leaves no number for a new manifest: no
        // build (the manifest that is there stays the newest).
        let Some(number) = keys.top.map_or(Some(self.gc.round), |n| n.checked_add(1)) else {
            self.out.index = IndexBuild::NoNumber;
            return Ok(());
        };
        let manifest = self.build_index(packs, sorted, doomed, number)?;
        self.out.index = IndexBuild::Built;
        self.out.index_shards = manifest.shards.iter().filter(|s| s.run.is_some()).count() as u64;
        self.drop_merged(&keys, true, None, Some(&manifest), kept)
    }

    /// D7, owner answer of 2026-12-20 (finding F1 of plan 57-10): the packs
    /// that hold an object which neither the base nor a delta names. Such a
    /// pack comes from a writer that writes no delta (a v2.6.0 or v2.7.0
    /// writer, a writer with `Tuning::store_index` off, or one that opened
    /// before the first base), and each branch open that needs its objects
    /// reads all pack tables until a new base names them.
    ///
    /// No index object holds a list of the packs that it covers, so the
    /// packs come from the pack dictionaries of the runs of the base and of
    /// the deltas that step 3 listed (one open and the dictionary pages of
    /// each object; no location page). An object is named when one of its
    /// places (durable for sure) is in a named pack. A pack counts when an
    /// object with no named place has a place in it, and that place is not
    /// of a live writer: a live writer writes its delta at its next commit,
    /// and the packs of a writer that ends are looked at in a later round.
    /// The places of `sorted` are those of the packs of step 3, so a pack
    /// that came after the pack list is not looked at in this round.
    ///
    /// A commit between the key list of step 3 and the pack list has its
    /// delta key before the swap that moves the floor of its writer
    /// (`Writer::write_delta`), so when packs are left, the delta keys are
    /// listed once more and the objects of the new keys are read too.
    ///
    /// A build names a place of each object that has a place durable for
    /// sure, so after a build no object counts here and the next round does
    /// not build again for this rule.
    ///
    /// `None` when a run of the base does not read to its end (WR-04 of the
    /// phase 57 review). The count cannot see such a run: with more than one
    /// shard, a pack of many objects has objects in most shards, so the runs
    /// of the other shards name it. A delta that does not read names no pack
    /// and is left to the count.
    fn uncovered(&mut self, packs: &[Pack], sorted: &SortedFile<PLACE>, base: &store_index::Manifest, listed: &[(String, SnapName)]) -> Result<Option<u64>> {
        let order = by_name(packs);
        let mut named = vec![false; packs.len()];
        for name in base.shards.iter().filter_map(|s| s.run) {
            if !self.cover(name, packs, &order, &mut named)? {
                return Ok(None);
            }
        }
        for name in listed.iter().map(|d| d.1) {
            self.cover(name, packs, &order, &mut named)?;
        }
        let left = self.count_uncovered(packs, sorted, &named)?;
        if left == 0 {
            return Ok(Some(0));
        }
        let store = self.store;
        let seen: HashSet<SnapName> = listed.iter().map(|d| d.1).collect();
        let list = || store.values.list(Space::Index, store_index::DELTA_PREFIX, None, store_index::DELTA_LIST);
        let fresh: Vec<SnapName> = store
            .again(list)?
            .into_iter()
            .filter_map(|(key, _)| store_index::parse_delta_key(&key))
            .filter(|name| !seen.contains(name))
            .collect();
        if fresh.is_empty() {
            return Ok(Some(left));
        }
        for name in fresh {
            self.cover(name, packs, &order, &mut named)?;
        }
        self.count_uncovered(packs, sorted, &named).map(Some)
    }

    /// Marks in `named` the listed packs that the pack dictionary of the
    /// index object `name` names. An object that is gone, that does not
    /// read or that is not a run or a delta (any writer can make a delta
    /// key) names no pack. A dictionary that does not read to its end names
    /// no pack either: a reader of that object finds no place in it. True
    /// when the object read to its end as a run or a delta.
    fn cover(&mut self, name: SnapName, packs: &[Pack], order: &[usize], named: &mut [bool]) -> Result<bool> {
        self.beat()?;
        let lost = |e: &Error| match e {
            Error::Store(e) => matches!(e.kind, ErrorKind::Corrupt | ErrorKind::NotFound),
            Error::Corrupt(_) => true,
            _ => false,
        };
        let mut r = match ListReader::open(self.store, name) {
            Ok(r) => r,
            Err(e) if lost(&e) => return Ok(false),
            Err(e) => return Err(e),
        };
        if r.role() != ROLE_INDEX_RUN {
            return Ok(false);
        }
        let (mut at, mut hit) = (0, Vec::new());
        loop {
            let page = match r.next_page() {
                Ok(Some(page)) => page,
                Ok(None) => break,
                Err(e) if lost(&e) => return Ok(false),
                Err(e) => return Err(e),
            };
            hit.extend(page.iter().filter_map(|p| listed_at(packs, order, &mut at, p)));
        }
        for n in hit {
            named[n] = true;
        }
        Ok(true)
    }

    /// The packs of [`Collector::uncovered`] for the packs `named`: one pass
    /// over the places of `sorted` (all places of an id are next to each
    /// other). A place that is not durable for sure is left out, as a build
    /// leaves it out.
    fn count_uncovered(&mut self, packs: &[Pack], sorted: &SortedFile<PLACE>, named: &[bool]) -> Result<u64> {
        let mut found = vec![false; packs.len()];
        let mut r = sorted.reader()?;
        let mut id: Option<[u8; ID]> = None;
        let mut known = false;
        let mut good: Vec<usize> = Vec::new();
        let mut end = |known: bool, good: &mut Vec<usize>| {
            if !known {
                for n in good.iter() {
                    found[*n] = true;
                }
            }
            good.clear();
        };
        let mut seen = 0u64;
        while let Some(rec) = r.next_rec()? {
            seen += 1;
            if seen.is_multiple_of(4096) {
                self.beat()?;
            }
            if rec[ID] == NOT_SURE {
                continue;
            }
            let this: [u8; ID] = rec[..ID].try_into().expect("33 bytes");
            if id != Some(this) {
                end(known, &mut good);
                (id, known) = (Some(this), false);
            }
            let n = u32::from_be_bytes(rec[ID + 1..ID + 5].try_into().expect("4 bytes")) as usize;
            known |= named[n];
            if rec[ID] == GOOD {
                good.push(n);
            }
        }
        end(known, &mut good);
        Ok(found.iter().filter(|f| **f).count() as u64)
    }

    /// Writes one run object and one filter object for each shard from the
    /// places of `sorted` (in the order of the ids, one run and one filter in
    /// RAM at a time; the shard bits from the records of `sorted` and
    /// `CollectOptions::index_shard_bytes`), without the packs of `doomed`
    /// and the packs that are not durable for sure, and then the manifest of
    /// build `number`, last. A build that fails leaves run objects that no
    /// key names, which a later round collects (`unnamed_snaps`).
    fn build_index(&mut self, packs: &[Pack], sorted: &SortedFile<PLACE>, doomed: &[PackName], number: u64) -> Result<store_index::Manifest> {
        // The records are an upper bound of the entries (an id can have
        // more than one place): a filter gets 10 bits or more for each id.
        let bits = store_index::shard_bits(sorted.len(), self.o.index_shard_bytes);
        let origins = self.writer.take_origins(2 << bits);
        let built = self.write_index(packs, sorted, doomed, bits, &origins, number);
        self.writer.release_origins(&origins);
        built
    }

    fn write_index(
        &mut self,
        packs: &[Pack],
        sorted: &SortedFile<PLACE>,
        doomed: &[PackName],
        bits: u8,
        origins: &[Origin],
        number: u64,
    ) -> Result<store_index::Manifest> {
        let store = self.store;
        let gone: HashSet<PackName> = doomed.iter().copied().collect();
        let mut next = origins.iter().copied();
        let mut origin = || next.next().ok_or_else(|| corrupt("a store index build has no origin left"));
        let mut runs = RunWriter::new(store, bits, &mut origin)?.with_filters(sorted.len());
        let mut r = sorted.reader()?;
        let mut last: Option<[u8; ID]> = None;
        // #719: the first known bad copy of the id that is not yet pushed. It
        // is the entry only when the id has no other copy (as `State::add` of
        // a writer does), so a lookup never names a bad copy when a good one
        // is there.
        let mut fallback: Option<([u8; ID], PackName, Loc)> = None;
        let mut seen = 0u64;
        while let Some(rec) = r.next_rec()? {
            seen += 1;
            if seen.is_multiple_of(4096) {
                self.beat()?;
            }
            // The best place of an id comes first.
            let id: [u8; ID] = rec[..ID].try_into().expect("33 bytes");
            if rec[ID] == NOT_SURE || last == Some(id) {
                continue;
            }
            let pack = packs[u32::from_be_bytes(rec[ID + 1..ID + 5].try_into().expect("4 bytes")) as usize].name;
            if gone.contains(&pack) {
                continue;
            }
            if let Some((f, p, l)) = fallback.take_if(|f| f.0 != id) {
                runs.push(ObjectId(f), p, l)?;
            }
            let loc = Loc {
                pack: 0,
                stored: u32_at(&rec, ID + 5),
                off: u32_at(&rec, ID + 9),
                raw: u32_at(&rec, ID + 13),
                kind: rec[ID + 17],
            };
            if self.bad.has(&id, pack) {
                fallback.get_or_insert((id, pack, loc));
                continue;
            }
            fallback = None;
            last = Some(id);
            runs.push(ObjectId(id), pack, loc)?;
        }
        if let Some((f, p, l)) = fallback {
            runs.push(ObjectId(f), p, l)?;
        }
        let manifest = runs.finish()?;
        // The state proves that this collector still owns the round: one that
        // was taken over writes no manifest over a newer round.
        self.swap()?;
        store_index::publish(store, number, &manifest)?;
        Ok(manifest)
    }

    /// Removes the manifest keys that step 3 listed but for the one of build
    /// `base` (after a build: all of them; they are older), with `merged` the
    /// delta keys that step 3 listed, and then the objects that they name. A
    /// manifest key that does not read goes too. A key goes first, so that a crash leaves an object that no key
    /// names (a later round collects it), not a key with no object. Any
    /// writer can make a key, so an object goes only when it reads as an
    /// index object (a run or a delta for a delta key, a run or a filter for
    /// a manifest) and no live commit names it (`kept`); any other object is
    /// left to the rules of the round. One that does not read stays and is
    /// counted in `index_damaged`. No condemn and doom pair is needed: a
    /// reader that loses a run treats it as a miss (research A5).
    ///
    /// An object that the manifest which stays (`stays`: the base of
    /// `base`, or the new manifest of a build) names stays too, also when an
    /// older manifest or a delta key names it (WR-07 of the phase 57 review).
    /// This build never shares an object between two bases, but a later
    /// build of manifest version 1 can reuse an unchanged run, or make a
    /// delta into a run of the base.
    fn drop_merged(&mut self, keys: &IndexKeys, merged: bool, base: Option<u64>, stays: Option<&store_index::Manifest>, kept: &Kept) -> Result<()> {
        let values = &*self.store.values;
        let deltas = match merged {
            true => &keys.deltas[..],
            false => &[],
        };
        let old: Vec<&(String, u64, store_index::Manifest)> = keys.manifests.iter().filter(|m| Some(m.1) != base).collect();
        if deltas.is_empty() && old.is_empty() && keys.damaged.is_empty() {
            return Ok(());
        }
        for (key, _) in deltas {
            self.store.again(|| values.remove(Space::Index, key))?;
            self.out.index_merged += 1;
        }
        for key in old.iter().map(|m| &m.0).chain(&keys.damaged) {
            self.store.again(|| values.remove(Space::Index, key))?;
        }
        self.beat()?;
        let deltas = deltas.iter().map(|d| (d.1, false));
        let objects = old.iter().flat_map(|m| m.2.objects()).map(|n| (n, true));
        let mut out = Vec::new();
        // The objects of the manifest that stays are seen already: they stay.
        let mut seen: HashSet<SnapName> = stays.into_iter().flat_map(|m| m.objects()).collect();
        for (name, filter_ok) in deltas.chain(objects) {
            // Only a live commit, a lease or a hold protects it here: the
            // index names it, and that is what goes.
            if kept.snaps.contains(&name) || !seen.insert(name) {
                continue;
            }
            match self.snap_look(name)? {
                SnapLook::Read(_, ROLE_INDEX_RUN) => out.push(name),
                SnapLook::Read(_, ROLE_INDEX_FILTER) if filter_ok => out.push(name),
                SnapLook::Read(..) | SnapLook::Gone => {}
                SnapLook::Damaged => self.out.index_damaged += 1,
            }
            self.beat()?;
        }
        for part in out.chunks(256) {
            self.store.again(|| self.store.packs.snap_remove(part)).or_else(|e| match e.kind {
                ErrorKind::Ambiguous => self.store.packs.snap_remove(part),
                _ => Err(e),
            })?;
            self.out.index_deleted += part.len() as u64;
            self.beat()?;
        }
        Ok(())
    }

    fn sorter<const N: usize>(&self, name: &'static str) -> Result<Sorter<N>> {
        let cfg = SortCfg {
            chunk_records: (self.o.sort_bytes / N).max(1),
            fan_in: MERGE_FAN_IN,
        };
        // The files of two sorts must not meet.
        let dir = TmpDir::new(&self.store.scratch)?;
        Ok(Sorter::new(Arc::new(dir), name, cfg))
    }

    /// Swaps the state. After a takeover this fails, and nothing more is done.
    fn swap(&mut self) -> Result<()> {
        self.gc.seq += 1;
        let new = self.gc.to_bytes();
        let values = &*self.store.values;
        match swap_sure(values, Space::Gc, GC_KEY, Some(&self.version), &new) {
            Ok(v) => {
                self.version = v;
                self.beaten = self.store.clock.now();
                Ok(())
            }
            Err(e) if e.kind == ErrorKind::CasConflict => Err(Error::CollectorBusy),
            Err(e) => Err(e.into()),
        }
    }

    /// Shows that this collector lives.
    fn beat(&mut self) -> Result<()> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(Error::Stopped);
        }
        if self.store.clock.now() - self.beaten >= self.store.t.renew {
            self.swap()?;
            self.writer.renew()?;
        }
        Ok(())
    }

    fn free(&mut self) -> Result<()> {
        // The state is only of use when the swaps before worked.
        self.gc.owner = 0;
        self.gc.condemned = Vec::new();
        self.gc.condemned_snaps = Vec::new();
        match self.store.gc_state()? {
            Some((now, v)) if v == self.version => {
                self.gc.doomed = now.doomed;
                self.gc.doomed_snaps = now.doomed_snaps;
                self.swap()
            }
            // Somebody took over, or a swap has an unknown result.
            _ => Ok(()),
        }
    }

    /// Step 11, and what an earlier collector left.
    fn delete_doomed(&mut self) -> Result<()> {
        if self.gc.doomed.is_empty() && self.gc.doomed_snaps.is_empty() {
            return Ok(());
        }
        for part in self.gc.doomed.clone().chunks(256) {
            self.store
                .again(|| self.store.packs.remove(part))
                .or_else(|e| {
                    // A delete can be made again with no harm.
                    match e.kind {
                        ErrorKind::Ambiguous => self.store.packs.remove(part),
                        _ => Err(e),
                    }
                })?;
            self.out.packs += part.len() as u64;
            self.out.bytes += part.iter().map(|p| p.len).sum::<u64>();
            self.beat()?;
        }
        for part in self.gc.doomed_snaps.clone().chunks(256) {
            self.store
                .again(|| self.store.packs.snap_remove(part))
                .or_else(|e| match e.kind {
                    ErrorKind::Ambiguous => self.store.packs.snap_remove(part),
                    _ => Err(e),
                })?;
            self.out.snaps += part.len() as u64;
            self.out.snap_bytes += part.iter().map(|p| p.len).sum::<u64>();
            self.beat()?;
        }
        self.gc.doomed = Vec::new();
        self.gc.doomed_snaps = Vec::new();
        self.swap()
    }

    /// Step 5 for snapshot objects (D-16, D-08): the listed objects that no
    /// live commit, lease or hold names (`kept`, step 4). Of these, one
    /// stays when its writer writes it now: the origin in its tail is of a
    /// live writer at its floor or above. One whose tail does not read stays
    /// too, and is counted.
    ///
    /// The floor is from a lease read after the list. A writer keeps the
    /// number of an object at its floor or above until the commit that names
    /// the object is in its lease. So an object that is not of a live writer
    /// here is named by a lease or a name that step 8 reads, or by nothing.
    fn unnamed_snaps(&mut self, kept: &Kept) -> Result<Vec<SnapName>> {
        let mut out = Vec::new();
        for name in std::mem::take(&mut self.snaps) {
            if kept.has(&name) {
                continue;
            }
            let Some((origin, role)) = self.snap_origin(name)? else {
                continue;
            };
            // A manifest of an unknown version names run objects that this
            // build cannot tell from unnamed ones.
            if self.index_foreign && matches!(role, ROLE_INDEX_RUN | ROLE_INDEX_FILTER) {
                continue;
            }
            let floor = match self.floors.get(&origin.writer) {
                Some(f) => *f,
                None => {
                    let f = self.floor_of(origin.writer)?;
                    self.floors.insert(origin.writer, f);
                    f
                }
            };
            if floor.is_none_or(|f| origin.num < f) {
                out.push(name);
            }
            self.beat()?;
        }
        Ok(out)
    }

    /// The origin in the tail of a snapshot object, and its role. `None`: it is gone, or
    /// its tail does not read (counted in `snaps_damaged`). An object that is
    /// not of the snapshot form can be a filter of the store index: its own
    /// tail has the origin.
    fn snap_origin(&mut self, name: SnapName) -> Result<Option<(Origin, u8)>> {
        Ok(match self.snap_look(name)? {
            SnapLook::Read(origin, role) => Some((origin, role)),
            SnapLook::Gone => None,
            SnapLook::Damaged => {
                self.out.snaps_damaged += 1;
                None
            }
        })
    }

    /// The origin and the role in the tail of a snapshot object or of a
    /// filter of the store index, with no count.
    fn snap_look(&self, name: SnapName) -> Result<SnapLook> {
        let store = self.store;
        let read = |off: u64, buf: &mut [u8]| -> Result<()> {
            let n = store.again(|| store.packs.snap_read(name, off, buf))?;
            match n == buf.len() {
                true => Ok(()),
                false => Err(corrupt(format_args!("the snapshot object {name} is short"))),
            }
        };
        let damaged = |e: &Error| match e {
            Error::Store(e) => e.kind == ErrorKind::Corrupt,
            Error::Corrupt(_) => true,
            _ => false,
        };
        let gone = |e: &Error| matches!(e, Error::Store(e) if e.kind == ErrorKind::NotFound);
        let e = match SnapshotReader::open(read, name.len, store.hasher) {
            Ok(object) => return Ok(SnapLook::Read(object.origin(), object.role())),
            Err(e) => e,
        };
        if gone(&e) {
            return Ok(SnapLook::Gone);
        }
        if !damaged(&e) {
            return Err(e);
        }
        match FilterTail::read(read, name.len, store.hasher) {
            Ok(tail) => Ok(SnapLook::Read(tail.origin, ROLE_INDEX_FILTER)),
            Err(e) if gone(&e) => Ok(SnapLook::Gone),
            Err(e) if damaged(&e) => Ok(SnapLook::Damaged),
            Err(e) => Err(e),
        }
    }

    /// The floor of a writer from a read of its lease. `None`: it has no
    /// lease, or it is a reader.
    fn floor_of(&self, writer: WriterId) -> Result<Option<u64>> {
        let found = self.lease(Space::Lease, writer.to_string())?;
        Ok(found.filter(|f| !f.lease.reader).map(|f| f.lease.floor))
    }

    /// All leases, also those in branches.
    /// The leases that a list shows, and those of writers of packs, which are
    /// read with no list.
    fn leases(&self) -> Result<Vec<Found>> {
        let mut keys = BTreeSet::new();
        for space in [Space::Lease, Space::Branch] {
            self.store.keys(space, "", &mut |key, _| {
                keys.insert((space, key));
                Ok(())
            })?;
        }
        keys.extend(self.writers.iter().map(|w| (Space::Lease, w.to_string())));
        let mut out: Vec<Found> = Vec::new();
        for (space, key) in keys {
            if let Some(f) = self.lease(space, key)?
                && !out.iter().any(|o| o.space == f.space && o.key == f.key)
            {
                out.push(f);
            }
        }
        Ok(out)
    }

    fn lease(&self, space: Space, key: String) -> Result<Option<Found>> {
        let Some((v, version)) = self.store.get(space, &key)? else {
            return Ok(None);
        };
        let lease = match space {
            Space::Branch => Branch::from_bytes(&v)?.and_then(|b| b.lease),
            _ => Lease::from_bytes(&v)?,
        };
        // A marker leads to the branch. One that the branch does not name any
        // more is of a dead writer: it expires as a lease does.
        if let Some(b) = lease.as_ref().and_then(|l| l.branch.clone()) {
            let id = lease.as_ref().map(|l| l.id);
            if let Some((Some(record), v)) = self.store.get_branch(&b)?
                && record.lease.as_ref().map(|l| l.id) == id
            {
                let lease = record.lease.expect("it has a lease");
                let (space, key, version) = (Space::Branch, b, v);
                return Ok(Some(Found {
                    space,
                    key,
                    version,
                    lease,
                }));
            }
        }
        if lease.is_none() && space == Space::Lease {
            // It ended, and its owner did not come to the removal.
            self.store.again(|| self.store.values.remove(space, &key))?;
        }
        Ok(lease.map(|lease| Found {
            space,
            key,
            version,
            lease,
        }))
    }

    /// Looks at a lease. True: its owner counts as dead, and it was ended.
    ///
    /// Only row 1 ([`crate::liveness::LeaseHome::judge`]: the same kernel, a
    /// free flock, the same digest) proves the owner dead, and ends the lease
    /// at once. Any other lease, also row 2 (the same machine, another boot: a
    /// clone that lives and renews only each `renew`), ends when its record
    /// does not change for `expire`.
    fn look(&mut self, f: &Found) -> Result<bool> {
        let now = self.store.clock.now();
        let id = (f.space, f.key.clone(), f.lease.id);
        let since = if f.lease.reader {
            // A hold: the time is kept in the store value of this process, so
            // that it counts over rounds (see [`crate::HoldWatch`]).
            let mut seen = self.store.holds.0.lock().unwrap();
            let w = seen.entry(id).or_insert_with(|| (f.version.clone(), now));
            if w.0 != f.version {
                *w = (f.version.clone(), now);
            }
            w.1
        } else {
            let w = self.watch.entry(id).or_insert_with(|| Watch {
                version: f.version.clone(),
                since: now,
            });
            if w.version != f.version {
                w.version = f.version.clone();
                w.since = now;
            }
            w.since
        };
        let (verdict, proof) = match &self.store.lease_home {
            Some(home) => home.judge(f.lease.id, f.lease.alive.as_ref()),
            None => (Verdict::Unknown, None),
        };
        let most = match verdict {
            Verdict::SameKernel => Duration::ZERO,
            // Row 2 is no proof here: a live clone can renew only each `renew`.
            Verdict::Restarted | Verdict::Unknown => self.store.t.expire,
        };
        if now - since < most {
            return Ok(false);
        }
        finish_tag(self.store, &f.lease)?;
        let new = match f.space {
            Space::Branch => match self.store.get_branch(&f.key)? {
                Some((Some(b), v)) if v == f.version => Branch { lease: None, ..b }.to_bytes(),
                _ => return Ok(false),
            },
            _ => Vec::new(),
        };
        let values = &*self.store.values;
        match swap_sure(values, f.space, &f.key, Some(&f.version), &new) {
            Ok(_) => {}
            // It lives.
            Err(e) if e.kind == ErrorKind::CasConflict => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        match f.space {
            Space::Lease => self.store.again(|| values.remove(f.space, &f.key))?,
            // The marker of the branch writer: else it is found again as the
            // lease of a dead writer, and waited for once more.
            _ => drop_marker(self.store, f.lease.id),
        }
        // The record is gone: the lock file of its proof goes too.
        if let Some(lock) = proof {
            lock.remove();
        }
        self.out.expired += 1;
        Ok(true)
    }

    /// Removes the tombstones whose names can be free again: (a) each writer
    /// that lived when a collector first saw one has ended, and (b) the grace
    /// time has passed on the clock of one collector process. The removal is of
    /// that version only, so a create in between wins.
    fn tombstones(&mut self) -> Result<()> {
        const MOST: usize = 4096;
        let by = process_id(self.store)?;
        let now = self.store.clock.now().as_millis() as u64;
        let mut old: HashMap<(u8, String), Tomb> = std::mem::take(&mut self.gc.tombs)
            .into_iter()
            .map(|t| ((t.space, t.key.clone()), t))
            .collect();
        let mut writers: Option<Vec<u128>> = None;
        let mut kept = Vec::new();
        for (n, space) in [(0u8, Space::Name), (1, Space::Branch)] {
            let mut dead = Vec::new();
            self.store.keys(space, "", &mut |key, len| {
                if len <= TOMBSTONE && dead.len() + kept.len() < MOST {
                    dead.push(key);
                }
                Ok(())
            })?;
            for key in dead {
                // A read says what it is now.
                let Some((v, version)) = self.store.get(space, &key)? else {
                    continue;
                };
                let is_dead = match space {
                    Space::Name => matches!(Tag::from_bytes(&v)?, Tag::Dead(_)),
                    _ => Branch::from_bytes(&v)?.is_none(),
                };
                if !is_dead {
                    continue;
                }
                let t = match old.remove(&(n, key.clone())) {
                    Some(t) if t.version == version.0 && t.by == by => t,
                    // Another process counted: this one starts again.
                    Some(t) if t.version == version.0 => Tomb {
                        by,
                        since: now,
                        ..t
                    },
                    _ => {
                        if writers.is_none() {
                            let all = self.leases()?;
                            // Its own writer ends with this round.
                            let me = self.writer.id();
                            let w = all.iter().filter(|f| !f.lease.reader && f.lease.id != me);
                            writers = Some(w.map(|f| f.lease.id.0).collect());
                        }
                        Tomb {
                            space: n,
                            key: key.clone(),
                            version: version.0.clone(),
                            writers: writers.clone().unwrap_or_default(),
                            by,
                            since: now,
                        }
                    }
                };
                let grace = self.o.tombstone_grace.as_millis() as u64;
                if now.saturating_sub(t.since) >= grace && self.all_ended(&t.writers)? {
                    match self.store.values.remove_if(space, &key, &version) {
                        Ok(()) => self.out.tombstones += 1,
                        // It was made again.
                        Err(e) if e.kind == ErrorKind::CasConflict => {}
                        // The server cannot remove it safely, so it stays.
                        Err(e) if e.kind == ErrorKind::Unsupported => {
                            kept.push(t);
                        }
                        Err(e) => return Err(e.into()),
                    }
                    continue;
                }
                kept.push(t);
            }
            self.beat()?;
        }
        self.gc.tombs = kept;
        self.swap()
    }

    /// Each of these writers has ended. A read of its lease is sure; a list is
    /// not needed.
    fn all_ended(&self, writers: &[u128]) -> Result<bool> {
        for w in writers {
            let id = WriterId(*w);
            if let Some(f) = self.lease(Space::Lease, id.to_string())?
                && f.lease.id == id
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Step 2. Waits until each writer lease that is there now did something,
    /// or counts as dead. A hold (the lease of a reader) is never waited for:
    /// a hold keeps its commit as long as it is there (step 4 and step 8 read
    /// it), so nothing here depends on it, and a live hold of a mount renews
    /// only each 5 minutes. A dead hold is ended when this process saw its
    /// record unchanged for `expire` over several rounds, or at once with the
    /// proof of the same kernel (see [`Collector::look`]). A process that sees
    /// a hold for the first time (a single `slicefs gc`) does not end it.
    fn expire(&mut self) -> Result<()> {
        let all = self.leases()?;
        let (holds, mut left): (Vec<Found>, Vec<Found>) =
            all.into_iter().partition(|f| f.lease.reader);
        left.retain(|f| f.lease.id != self.writer.id());
        let mut present = HashSet::new();
        for f in &holds {
            present.insert((f.space, f.key.clone(), f.lease.id));
            self.look(f)?;
        }
        // A hold that is gone (ended, or closed by its owner) is forgotten.
        self.store.holds.0.lock().unwrap().retain(|k, _| present.contains(k));
        loop {
            let mut still = Vec::new();
            for f in left {
                let Some(now) = self.lease(f.space, f.key.clone())? else {
                    continue;
                };
                let same = now.lease.id == f.lease.id && now.version == f.version;
                if same && !self.look(&now)? {
                    still.push(now);
                }
            }
            if still.is_empty() {
                return Ok(());
            }
            left = still;
            self.store.clock.sleep(self.store.t.poll);
            self.beat()?;
        }
    }

    /// Step 7. Waits until each writer saw the round.
    fn wait(&mut self) -> Result<()> {
        let round = self.gc.round;
        let mut left = self.leases()?;
        loop {
            let mut still = Vec::new();
            for f in left {
                let mine = f.lease.id == self.writer.id();
                if mine || f.lease.reader || f.lease.saw >= round || self.look(&f)? {
                    continue;
                }
                still.push(f);
            }
            if still.is_empty() {
                return Ok(());
            }
            self.store.clock.sleep(self.store.t.poll);
            self.beat()?;
            left = Vec::new();
            for f in still {
                // Another owner came after the condemned list.
                let now = self.lease(f.space, f.key)?;
                left.extend(now.filter(|n| n.lease.id == f.lease.id));
            }
        }
    }

    fn seeds(&self) -> Result<Seeds> {
        Ok(Seeds {
            sure: (self.sorter("live")?, self.sorter("nodes")?),
            held: (self.sorter("live")?, self.sorter("nodes")?),
        })
    }

    /// The commits that must stay: first those of leases, then the tags and
    /// the branches, then those of leases again. The saved packs come first.
    /// The roots go to sort files and each pack that a commit names to
    /// `on_pack`, so no commit stays in RAM. Names come one page at a time.
    /// A digest of the live names goes to `names` when it is given.
    ///
    /// D-01 (O1): the packs of a commit with a snapshot object go to
    /// `on_pack` with the flag `true`. They stay whole, and each object that
    /// the commit reaches is in one of them, so the walk does not read the
    /// nodes of that commit. A snapshot commit with a pack that `listed` does
    /// not have (a pack that was moved before, or that came after the list) is
    /// walked as any other commit.
    ///
    /// D-10: the packs of a commit come from its pack list, one page at a
    /// time (`pack_list::commit_packs`), and the objects of the list (its
    /// snapshot object, or its list object and the pages of an index) go to
    /// `kept.snaps`. A list that is read once in a call is not read again. A
    /// list that does not read is counted; its commit is walked.
    fn roots(
        &mut self,
        saved: Option<&mut BTreeSet<PackName>>,
        seeds: &mut Seeds,
        mut names: Option<&mut NamesDigest>,
        listed: &dyn Fn(&PackName) -> bool,
        kept: &mut Kept,
        on_pack: &mut dyn FnMut(&PackName, bool) -> Result<()>,
    ) -> Result<()> {
        let store = self.store;
        let mut damaged = 0u64;
        // The lists that this call read, and whether a snapshot commit of the
        // list can skip its walk.
        let mut done: HashMap<(SnapName, bool), bool> = HashMap::new();
        let mut add = |c: &Commit, sure: bool, seeds: &mut Seeds| -> Result<()> {
            let snap = c.snap.is_some();
            let whole = match list_of(c).map(|name| (name, snap)) {
                Some(key) if done.contains_key(&key) => done[&key],
                key => {
                    let mut all = true;
                    let read = commit_objects(store, c, &mut |n| {
                        kept.snaps.insert(n);
                    })
                    .and_then(|()| {
                        commit_packs(store, c, &mut |page| {
                            for p in page {
                                on_pack(p, snap)?;
                                all &= listed(p);
                            }
                            Ok(())
                        })
                    });
                    match read {
                        Ok(()) => {}
                        Err(Error::Corrupt(_)) => {
                            // The objects that it names stay; the walk keeps
                            // what the commit reaches.
                            kept.snaps.extend(list_of(c));
                            damaged += 1;
                            all = false;
                        }
                        Err(e) => return Err(e),
                    }
                    if let Some(key) = key {
                        done.insert(key, all);
                    }
                    all
                }
            };
            if snap && whole {
                return Ok(());
            }
            seeds.add(c, sure)
        };
        type Add<'a> = dyn FnMut(&Commit, bool, &mut Seeds) -> Result<()> + 'a;
        fn of_leases(all: &[Found], seeds: &mut Seeds, add: &mut Add<'_>) -> Result<()> {
            for f in all {
                if let Some((_, c)) = &f.lease.committing {
                    add(c, true, seeds)?;
                }
                for c in &f.lease.holds {
                    add(c, false, seeds)?;
                }
            }
            Ok(())
        }
        let leases = self.leases()?;
        if let Some(saved) = saved {
            for f in &leases {
                saved.extend(f.lease.saved.iter().copied());
            }
        }
        of_leases(&leases, seeds, &mut add)?;
        drop(leases);
        self.walk_names(&mut |space, key, head| {
            if let Some(c) = head {
                add(c, true, seeds)?;
            }
            if let Some(d) = names.as_deref_mut() {
                d.fold(space, key, head);
            }
            Ok(())
        })?;
        of_leases(&self.leases()?, seeds, &mut add)?;
        self.out.lists_damaged += damaged;
        Ok(())
    }

    /// Calls `each` for each live name, tags first and then branches, with its
    /// head commit (`None` for a branch with no commit). Names come one page at
    /// a time. This is the one rule for what a live name is.
    fn walk_names(
        &mut self,
        each: &mut OnName<'_>,
    ) -> Result<()> {
        let page = self.store.t.page.max(1);
        for space in [Space::Name, Space::Branch] {
            let mut after: Option<String> = None;
            loop {
                let list = || self.store.values.list(space, "", after.as_deref(), page);
                let keys = self.store.again(list)?;
                let end = keys.len() < page;
                after = keys.last().map(|k| k.0.clone());
                for (key, len) in keys {
                    // A deleted one has the length of a tombstone.
                    if len <= TOMBSTONE {
                        continue;
                    }
                    let head = match space {
                        Space::Name => match self.store.get_tag(&key)? {
                            Some((Tag::Live(c), _)) => Some(Some(c)),
                            _ => None,
                        },
                        _ => match self.store.get_branch(&key)? {
                            Some((Some(b), _)) => Some(b.head),
                            _ => None,
                        },
                    };
                    if let Some(head) = head {
                        each(space, &key, head.as_ref())?;
                    }
                }
                self.beat()?;
                if end {
                    break;
                }
            }
        }
        Ok(())
    }

    /// The digest of the live names, with no read of the leases.
    fn live_names_digest(&mut self) -> Result<NamesDigest> {
        let mut digest = NamesDigest::default();
        self.walk_names(&mut |space, key, head| {
            digest.fold(space, key, head);
            Ok(())
        })?;
        Ok(digest)
    }

    /// Step 3: the packs, the places of all objects, and an index of them.
    #[allow(clippy::type_complexity, reason = "three results of one walk")]
    fn packs(&mut self) -> Result<(Vec<Pack>, Index, Sorter<PLACE>)> {
        // The keys of the store index before the packs: the packs of a
        // listed delta are in the list below (research 3.4).
        self.list_index()?;
        let mut listed = Vec::new();
        self.store.packs.each(&mut |l| {
            listed.push(l);
            Ok(())
        })?;
        // The snapshot objects, also before the leases (D-16).
        let mut snaps = Vec::new();
        self.store.packs.snap_each(&mut |n| {
            snaps.push(n);
            Ok(())
        })?;
        self.snaps = snaps;
        // After the lists: the leases. A list can leave a lease out, a read
        // cannot, so the lease of a writer that a tail names and that is not
        // in the list is read when the tail is read (also after the list).
        let leases = self.leases()?;
        let mut floors: HashMap<WriterId, Option<u64>> = leases
            .iter()
            .filter(|f| !f.lease.reader)
            .map(|f| (f.lease.id, Some(f.lease.floor)))
            .collect();
        let mut packs = Vec::new();
        let mut at = HashMap::new();
        for l in &listed {
            at.insert(l.name, packs.len());
            packs.push(Pack {
                name: l.name,
                look: if l.sure { Look::Good } else { Look::NotSure },
                full: false,
                named: false,
                frozen: false,
            });
        }
        let scratch = Arc::new(TempScratch::new(&self.store.scratch));
        let mut index = Index::new(scratch, self.store.t.index_in_ram, self.store.t.index_cache);
        let mut places = self.sorter("places")?;
        // In parts, so that this collector can show that it lives.
        let names: Vec<PackName> = listed.iter().map(|l| l.name).collect();
        for part in names.chunks(64) {
            let mut unread = 0;
            let mut seen = BTreeSet::new();
            let this = &*self;
            this.store.tables(part, &mut |name, table| {
                let n = at[&name];
                // The writer and the number of the pack come only from its
                // tail: a hash key names no writer. A pack whose table does
                // not read has no known writer, so it stays.
                let Some(Table { origin, entries }) = table else {
                    packs[n].look = Look::Unread;
                    unread += 1;
                    return Ok(());
                };
                seen.insert(origin.writer);
                let floor = match floors.get(&origin.writer) {
                    Some(f) => *f,
                    None => {
                        let f = this.floor_of(origin.writer)?;
                        floors.insert(origin.writer, f);
                        f
                    }
                };
                // A pack of a live writer is not looked at when its number is
                // at the floor or higher.
                if floor.is_some_and(|f| origin.num >= f) {
                    packs[n].look = Look::OfWriter;
                }
                let good = match packs[n].look {
                    Look::OfWriter => OF_WRITER,
                    Look::NotSure => NOT_SURE,
                    _ => GOOD,
                };
                packs[n].full = full_class(&this.store.t, &entries);
                for (id, l) in entries {
                    places.push(place(&id, good, n, &l))?;
                    let pack = n as u64;
                    index.add(id, Loc { pack, ..l })?;
                }
                Ok(())
            })?;
            self.writers.extend(seen);
            self.out.damaged += unread;
            self.beat()?;
        }
        self.floors = floors;
        Ok((packs, index, places))
    }

    /// Step 4 (D-10): walks the sorted names of the named packs along the
    /// listed packs in the order of their names (`order`, [`by_name`]), and
    /// sets the flags of each listed one. A name that is not listed is of a
    /// pack that came after the list: its table is read, in parts of 64.
    /// `left` names of `named` are in RAM (a sort that did not spill);
    /// `peak` gets the most names in RAM.
    fn join_named(
        &mut self,
        packs: &mut Vec<Pack>,
        places: &mut Sorter<PLACE>,
        order: &[usize],
        named: &SortedFile<NAMED>,
        left: usize,
        peak: &mut usize,
    ) -> Result<()> {
        let mut names = Names::new(named)?;
        let mut late = Vec::new();
        let mut at = 0;
        while let Some((name, frozen)) = names.next()? {
            match listed_at(packs, order, &mut at, &name) {
                Some(n) => {
                    packs[n].named = true;
                    packs[n].frozen = frozen;
                }
                None => {
                    late.push((name, frozen));
                    *peak = (*peak).max(left + late.len());
                    if late.len() == 64 {
                        self.late_packs(packs, places, &late)?;
                        late.clear();
                    }
                }
            }
        }
        self.late_packs(packs, places, &late)
    }

    /// Commits can have come after the list of packs. Their packs stay, and
    /// their objects are not missing. `late`: the names, and true for one
    /// that a live snapshot commit names.
    fn late_packs(
        &mut self,
        packs: &mut Vec<Pack>,
        places: &mut Sorter<PLACE>,
        late: &[(PackName, bool)],
    ) -> Result<()> {
        if late.is_empty() {
            return Ok(());
        }
        let frozen: HashMap<PackName, bool> = late.iter().copied().collect();
        let names: Vec<PackName> = late.iter().map(|l| l.0).collect();
        for part in names.chunks(64) {
            self.store.tables(part, &mut |name, table| {
                // One that is gone was moved.
                let Some(Table { entries, .. }) = table else { return Ok(()) };
                let n = packs.len();
                packs.push(Pack {
                    name,
                    look: Look::OfWriter,
                    full: full_class(&self.store.t, &entries),
                    named: true,
                    frozen: frozen[&name],
                });
                for (id, l) in entries {
                    places.push(place(&id, OF_WRITER, n, &l))?;
                }
                Ok(())
            })?;
            self.beat()?;
        }
        Ok(())
    }

    /// Steps 4 and 8: adds what the roots reach to the live set.
    fn mark(
        &mut self,
        live: &mut Live,
        seeds: (Sorter<ID>, Sorter<NODE>),
        packs: &[Pack],
        index: &Index,
        strict: bool,
    ) -> Result<()> {
        let (mut ids, mut found) = seeds;
        let mut reader = Nodes {
            store: self.store,
            packs: packs.iter().map(|p| p.name).collect(),
            index,
            late: None,
            io: CollectIo::default(),
            bad: std::mem::replace(&mut self.bad, RoundBad::new(self.store)),
        };
        loop {
            // The nodes that were not read before.
            let next = found.finish()?;
            let mut todo = Vec::new();
            let mut fresh = self.sorter::<NODE>("nodes")?;
            let mut any = false;
            found = self.sorter("nodes")?;
            let mut olds = Vec::new();
            for f in &live.nodes {
                let mut r = f.reader()?;
                let first = r.next_rec()?;
                olds.push((r, first));
            }
            let mut r = next.reader()?;
            while let Some(rec) = r.next_rec()? {
                if has(&mut olds, &rec)? {
                    continue;
                }
                any = true;
                todo.push(rec);
                if todo.len() == READ_BATCH {
                    self.follow(&mut reader, &mut todo, &mut ids, &mut found, &mut fresh, strict)?;
                }
            }
            self.follow(&mut reader, &mut todo, &mut ids, &mut found, &mut fresh, strict)?;
            if !any {
                break;
            }
            live.nodes.push(fresh.finish()?);
        }
        self.out.mark_io.add(reader.io);
        self.bad = std::mem::replace(&mut reader.bad, RoundBad::new(self.store));
        live.ids.push(ids.finish()?);
        Ok(())
    }

    /// Reads nodes, and adds what verified nodes refer to. A failed hold
    /// must not mark a node as visited for a later strict walk.
    #[allow(clippy::too_many_arguments, reason = "the sorts of a mark level")]
    fn follow(
        &mut self,
        reader: &mut Nodes<'_>,
        todo: &mut Vec<[u8; NODE]>,
        ids: &mut Sorter<ID>,
        found: &mut Sorter<NODE>,
        fresh: &mut Sorter<NODE>,
        strict: bool,
    ) -> Result<()> {
        let mut jobs = Vec::new();
        let mut unresolved = Vec::new();
        for rec in todo.drain(..) {
            let id = ObjectId(rec[..ID].try_into().expect("an id"));
            if rec[ID] == 0 {
                fresh.push(rec)?;
            } else if let Some(l) = reader.index.find(&id)? {
                jobs.push(ReadJob { pack: reader.packs[l.pack as usize], id, loc: l, token: rec[ID] as usize });
            } else {
                unresolved.push(rec);
            }
        }
        self.fetch(jobs, ReadMode::Node, &mut |this, job, got| {
            let rec = node(&job.id, job.token as u8);
            match got {
                Stored::Good(data) => {
                    this.add_refs(rec, &data, ids, found, fresh)?;
                }
                other => {
                    if matches!(other, Stored::Bad) {
                        reader.bad.bad(job.id, job.pack);
                    }
                    unresolved.push(rec);
                }
            }
            Ok(())
        })?;
        // Only the coordinator discovers late packs, once per mark call.
        for rec in unresolved {
            let id = ObjectId(rec[..ID].try_into().expect("an id"));
            let data = match reader.get_late(&id, &mut || self.beat()) {
                Err(Error::Corrupt(_)) if !strict => continue,
                r => r?,
            };
            self.add_refs(rec, &data, ids, found, fresh)?;
        }
        self.beat()
    }

    fn add_refs(
        &self,
        rec: [u8; NODE],
        data: &[u8],
        ids: &mut Sorter<ID>,
        found: &mut Sorter<NODE>,
        fresh: &mut Sorter<NODE>,
    ) -> Result<()> {
        for (id, kind) in self.refs.refs(rec[ID], data)? {
            ids.push(id.0)?;
            if kind != 0 {
                found.push(node(&id, kind))?;
            }
        }
        fresh.push(rec)?;
        Ok(())
    }

    /// Only this thread applies the results or modifies persistent state.
    /// A whole wave is drained before the next one is admitted.
    fn fetch(
        &mut self,
        jobs: Vec<ReadJob>,
        mode: ReadMode,
        apply: &mut dyn FnMut(&mut Self, ReadJob, Stored) -> Result<()>,
    ) -> Result<()> {
        let ranges = plan_ranges(&self.store.t, jobs);
        let mut at = 0;
        while at < ranges.len() {
            let (end, peak) = wave_end(&self.store.t, &ranges, at);
            let start = self.store.clock.now();
            let store = self.store;
            let (got, mut io) = read_wave(store, &ranges[at..end], mode, &mut || self.beat())?;
            io.time = store.clock.now().saturating_sub(start);
            io.peak = peak;
            match mode {
                ReadMode::Node => self.out.mark_io.add(io),
                ReadMode::Copy => self.out.copy_io.add(io),
                ReadMode::Verify => self.out.verify_io.add(io),
            }
            for (job, result) in got {
                self.beat()?;
                apply(self, job, result)?;
            }
            at = end;
        }
        Ok(())
    }

    /// Gives each live object to one pack. Gives the live bytes of the packs,
    /// and the number of live objects that no pack has.
    ///
    /// An object counts for one pack only. With `full` (see
    /// [`Collector::full`]) it is the pack that [`holder`] chooses, so the
    /// count does not depend on the order of the list; with `None` it is the
    /// first one.
    fn count(
        &self,
        packs: &[Pack],
        places: &SortedFile<PLACE>,
        live: &Live,
        full: Option<&Full>,
    ) -> Result<(Vec<u64>, u64)> {
        let mut bytes = vec![0u64; packs.len()];
        let mut missing = 0;
        join(places, live, &mut |id, at| {
            let n = match full {
                Some(full) => holder(packs, full, at, &|n| self.bad.has(id, packs[n].name)),
                None => at.first().map(|a| a.1),
            };
            match n {
                Some(n) => {
                    let stored = at.iter().find(|a| a.1 == n).map_or(0, |a| a.2);
                    bytes[n] += u64::from(stored) + ENTRY as u64;
                }
                None => missing += 1,
            }
            Ok(())
        })?;
        Ok((bytes, missing))
    }

    /// What [`holder`] needs of each pack.
    fn full(&self, packs: &[Pack], places: &SortedFile<PLACE>, live: &Live) -> Result<Full> {
        let mut bytes = vec![0u64; packs.len()];
        join(places, live, &mut |_, at| {
            for (_, n, stored) in at {
                bytes[*n] += u64::from(*stored) + ENTRY as u64;
            }
            Ok(())
        })?;
        let named = packs.iter().map(|p| p.named).collect();
        Ok(Full { bytes, named })
    }

    /// Step 5: the packs to condemn. A frozen pack (one that a live snapshot
    /// commit names) is never one of them.
    ///
    /// Small packs are merged when there are `small_packs` of them. A small
    /// pack is below an eighth of `pack_bytes` and below half of the limit of
    /// the small class, and is not full for its class (#521). The small class
    /// fills a pack to about its limit, so a full small pack is not small.
    fn pick(&self, packs: &[Pack], live: &[u64]) -> Vec<usize> {
        let t = &self.store.t;
        let class = (t.small_pack_bytes.min(t.pack_bytes) as u64).min(self.store.packs.max_pack());
        let line = (t.pack_bytes as u64 / 8).min(class / 2);
        let small = |p: &Pack| !p.full && p.name.len < line;
        let free = |p: &&Pack| p.look == Look::Good && !p.frozen;
        let merge = packs.iter().filter(free).filter(|p| small(p)).count() >= self.o.small_packs;
        let mut out = Vec::new();
        for (n, p) in packs.iter().enumerate() {
            if p.frozen {
                continue;
            }
            let dead = p.name.len.saturating_sub(live[n] + TAIL as u64);
            let many = dead > 0 && dead.saturating_mul(self.o.dead_one_of) >= p.name.len;
            let take = match p.look {
                Look::OfWriter | Look::Unread => false,
                Look::NotSure => true,
                Look::Good => live[n] == 0 || many || (merge && small(p)),
            };
            if take {
                out.push(n);
            }
        }
        out.truncate(self.o.max_packs);
        out
    }

    /// Copies the live objects of condemned packs into new ones. A pack with an
    /// object that does not read is not condemned.
    #[allow(clippy::type_complexity, reason = "the packs and their tables")]
    fn copy(
        &mut self,
        packs: &[Pack],
        condemned: &mut Vec<usize>,
        places: &SortedFile<PLACE>,
        live: &Live,
    ) -> Result<Vec<(PackName, Vec<(ObjectId, Loc)>)>> {
        let chosen: HashSet<usize> = condemned.iter().copied().collect();
        // The objects that only condemned packs have, by pack.
        let mut need = self.sorter::<{ 8 + ID }>("copy")?;
        let mut any = false;
        join_offsets(places, live, &mut |id, at| {
            if let Some((_, n, off)) = at.first()
                && at.iter().all(|(_, n, _)| chosen.contains(n))
            {
                let rec = needed(*n, *off, id);
                need.push(rec)?;
                any = true;
            }
            Ok(())
        })?;
        if !any {
            return Ok(Vec::new());
        }
        let mut bad = HashSet::new();
        let need = need.finish()?;
        let mut r = need.reader()?;
        let mut table: Option<(usize, HashMap<ObjectId, Loc>)> = None;
        let mut jobs = Vec::new();
        while let Some(rec) = r.next_rec()? {
            let (n, id) = need_of(&rec);
            if bad.contains(&n) {
                continue;
            }
            if table.as_ref().is_none_or(|t| t.0 != n) {
                let entries = self.store.table(packs[n].name)?.map(|t| t.entries).unwrap_or_default();
                table = Some((n, entries.into_iter().collect()));
                self.beat()?;
            }
            let Some(loc) = table.as_ref().and_then(|t| t.1.get(&id)).copied() else {
                bad.insert(n);
                continue;
            };
            jobs.push(ReadJob { pack: packs[n].name, id, loc, token: n });
            if jobs.len() == READ_BATCH {
                self.copy_batch(std::mem::take(&mut jobs), &mut bad)?;
            }
        }
        self.copy_batch(jobs, &mut bad)?;
        condemned.retain(|n| !bad.contains(n));
        self.writer.flush()?;
        let mut out = Vec::new();
        for name in self.writer.own_packs() {
            let t = self.store.table(name)?;
            out.push((name, t.ok_or_else(|| corrupt("a new pack is gone"))?.entries));
        }
        Ok(out)
    }

    fn copy_batch(&mut self, jobs: Vec<ReadJob>, bad: &mut HashSet<usize>) -> Result<()> {
        self.fetch(jobs, ReadMode::Copy, &mut |this, job, got| {
            if bad.contains(&job.token) {
                return Ok(());
            }
            match got {
                Stored::Good(stored) => {
                    this.writer.store_new(job.id, &stored, job.loc.raw, job.loc.kind, false)?;
                    this.out.copied += stored.len() as u64;
                }
                other => {
                    if matches!(other, Stored::Bad) {
                        this.bad.bad(job.id, job.pack);
                    }
                    bad.insert(job.token);
                }
            }
            Ok(())
        })
    }

    /// Step 9: the packs to doom, and where the live objects of them are. A
    /// pack that a lease saved or that a live snapshot commit names (`frozen`,
    /// by pack, from step 8) stays.
    ///
    /// #719: a copy of a live object is doomed only when another copy stays
    /// that is good. Before a doom counts on a copy that stays, that copy is
    /// read and checked ([`Collector::check_stays`]), except a copy that this
    /// round made (`made`: the packs from this index on; [`Collector::copy`]
    /// checked their bytes). A bad copy is noted, and the next look counts on
    /// the next copy that stays. When no copy that stays is good, the best
    /// condemned copy that is not known to be bad stays (its pack is not
    /// doomed), and it is checked in the same way. Only live objects with a
    /// copy in a doomed pack and a copy in a pack that stays are read:
    /// duplicates, which are rare.
    #[allow(clippy::too_many_arguments, reason = "the packs, their places and the live set of one round")]
    #[allow(clippy::type_complexity, reason = "the packs and their places")]
    fn decide(
        &mut self,
        packs: &[Pack],
        condemned: &[usize],
        saved: &BTreeSet<PackName>,
        frozen: &[bool],
        made: usize,
        places: &SortedFile<PLACE>,
        live: &Live,
    ) -> Result<(Vec<PackName>, BTreeMap<PackName, BTreeSet<PackName>>)> {
        let mut go: BTreeSet<usize> = condemned.iter().copied().collect();
        go.retain(|n| !saved.contains(&packs[*n].name) && !frozen[*n]);
        // A pack that stays counts for all objects, so more than one look can
        // be needed until nothing changes. Each look can only let more stay,
        // and each check can only note more bad copies.
        loop {
            loop {
                let before = go.len();
                let bad = &self.bad;
                join(places, live, &mut |id, at| {
                    let known_bad = |n: usize| bad.has(id, packs[n].name);
                    let stays = |n: usize, good: u8| !go.contains(&n) && good != NOT_SURE && !known_bad(n);
                    if !at.iter().any(|(good, n, _)| stays(*n, *good)) {
                        // The best one that is not known to be bad stays. When
                        // all are bad and one stays, nothing more stays.
                        let all_go = at.iter().all(|a| go.contains(&a.1));
                        let keep = at.iter().find(|a| !known_bad(a.1)).or(at.first().filter(|_| all_go));
                        if let Some((_, n, _)) = keep {
                            go.remove(n);
                        }
                    }
                    Ok(())
                })?;
                if go.len() == before {
                    break;
                }
            }
            let check_start = self.store.clock.now();
            let checked = self.check_stays(packs, &go, made, places, live)?;
            self.out.verify_io.phase_time += self.store.clock.now().saturating_sub(check_start);
            match checked {
                Checked::Good => break,
                Checked::Bad => {}
                Checked::Full => {
                    // Too many bad copies to keep in RAM: doom nothing in this
                    // round. The next round looks again.
                    go.clear();
                    break;
                }
            }
        }
        let mut moved: BTreeMap<PackName, BTreeSet<PackName>> = BTreeMap::new();
        let bad = &self.bad;
        join(places, live, &mut |id, at| {
            let stays = at
                .iter()
                .find(|(g, n, _)| !go.contains(n) && *g != NOT_SURE && !bad.has(id, packs[*n].name));
            for (_, n, _) in at {
                if let (true, Some((_, to, _))) = (go.contains(n), stays) {
                    let to = packs[*to].name;
                    moved.entry(packs[*n].name).or_default().insert(to);
                }
            }
            Ok(())
        })?;
        Ok((go.iter().map(|n| packs[*n].name).collect(), moved))
    }

    /// Step 9, #719 (see [`Collector::decide`]): for each live object with a
    /// copy in `go`, reads and checks the copy that stays, in the order of
    /// the packs (one read of a table for each pack).
    fn check_stays(
        &mut self,
        packs: &[Pack],
        go: &BTreeSet<usize>,
        made: usize,
        places: &SortedFile<PLACE>,
        live: &Live,
    ) -> Result<Checked> {
        let mut need = self.sorter::<{ 8 + ID }>("check")?;
        let mut any = false;
        let bad = &self.bad;
        join_offsets(places, live, &mut |id, at| {
            if !at.iter().any(|a| go.contains(&a.1)) {
                return Ok(());
            }
            let mut stays = at
                .iter()
                .filter(|(g, n, _)| !go.contains(n) && *g != NOT_SURE && !bad.has(id, packs[*n].name))
                .map(|a| (a.1, a.2));
            // A copy of this round is good; with none, the first one that
            // stays is checked.
            let first = stays.next();
            if first.is_some_and(|(n, _)| n >= made) || stays.any(|(n, _)| n >= made) {
                return Ok(());
            }
            if let Some((n, off)) = first {
                let rec = needed(n, off, id);
                need.push(rec)?;
                any = true;
            }
            Ok(())
        })?;
        if !any {
            return Ok(Checked::Good);
        }
        let need = need.finish()?;
        let mut r = need.reader()?;
        let mut table: Option<(usize, HashMap<ObjectId, Loc>)> = None;
        let mut out = Checked::Good;
        let mut jobs = Vec::new();
        while let Some(rec) = r.next_rec()? {
            let (n, id) = need_of(&rec);
            if table.as_ref().is_none_or(|t| t.0 != n) {
                let entries = self.store.table(packs[n].name)?.map(|t| t.entries).unwrap_or_default();
                table = Some((n, entries.into_iter().collect()));
                self.beat()?;
            }
            let Some(loc) = table.as_ref().and_then(|t| t.1.get(&id)).copied() else {
                self.out.checked += 1;
                if !self.bad.add(id, packs[n].name) {
                    return Ok(Checked::Full);
                }
                out = Checked::Bad;
                continue;
            };
            jobs.push(ReadJob { pack: packs[n].name, id, loc, token: n });
            if jobs.len() == READ_BATCH {
                self.check_batch(std::mem::take(&mut jobs), &mut out)?;
                if matches!(out, Checked::Full) {
                    return Ok(out);
                }
            }
        }
        self.check_batch(jobs, &mut out)?;
        Ok(out)
    }

    fn check_batch(&mut self, jobs: Vec<ReadJob>, out: &mut Checked) -> Result<()> {
        self.fetch(jobs, ReadMode::Verify, &mut |this, job, got| {
            if matches!(out, Checked::Full) {
                return Ok(());
            }
            this.out.checked += 1;
            let noted = match got {
                Stored::Good(_) => return Ok(()),
                Stored::Bad => {
                    this.out.bad_copies += 1;
                    this.bad.bad(job.id, job.pack)
                }
                Stored::Gone => this.bad.add(job.id, job.pack),
            };
            *out = if noted { Checked::Bad } else { Checked::Full };
            Ok(())
        })
    }

    /// Says where the objects of a pack are, before it is doomed.
    fn write_moved(&mut self, name: PackName, mut to: BTreeSet<PackName>) -> Result<()> {
        let key = name.key.to_string();
        loop {
            let old = self.store.get(Space::Moved, &key)?;
            let version = match &old {
                Some((v, version)) => {
                    // An earlier round that did not come to its end.
                    to.extend(moved_from_bytes(v)?);
                    Some(version)
                }
                None => None,
            };
            let all: Vec<PackName> = to.iter().copied().collect();
            let new = moved_to_bytes(&all);
            match swap_sure(&*self.store.values, Space::Moved, &key, version, &new) {
                Ok(_) => return self.beat(),
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// #719: the records of bad copies that scrub wrote. The record of a pack
    /// that is gone is removed; the others go to [`Store::bad`], so the round
    /// does not count on those copies. A key of another form is left alone.
    /// The list is normally empty, and then nothing else is read.
    fn clean_bad_copies(&mut self) -> Result<()> {
        let mut records = Vec::new();
        self.store.keys(Space::BadCopy, "", &mut |key, _| {
            records.push(key);
            Ok(())
        })?;
        if records.is_empty() {
            return Ok(());
        }
        let mut there = HashSet::new();
        self.store.packs.each(&mut |l| {
            there.insert(l.name.key);
            Ok(())
        })?;
        for key in records {
            match crate::bad_copies::parse_record(&key) {
                Some((id, pack)) if there.contains(&pack) => {
                    self.store.bad.add(id, pack);
                }
                Some(_) => {
                    let values = &self.store.values;
                    self.store.again(|| values.remove(Space::BadCopy, &key))?;
                }
                None => {}
            }
            self.beat()?;
        }
        Ok(())
    }

    /// Removes the records of moved packs that no live commit can need. The
    /// commits are read after the records: a commit names a deleted pack only
    /// when the one before it did.
    fn clean_moved(&mut self) -> Result<()> {
        // A record is keyed by the key of the pack (`<hex>`), with no length.
        let mut moved: BTreeMap<PackKey, Vec<PackName>> = BTreeMap::new();
        let mut keys = Vec::new();
        self.store.keys(Space::Moved, "", &mut |key, _| {
            keys.push(key);
            Ok(())
        })?;
        for key in keys {
            let pack = PackKey::parse(&key).ok_or_else(|| corrupt("the key of a moved pack"))?;
            if let Some((v, _)) = self.store.get(Space::Moved, &key)? {
                moved.insert(pack, moved_from_bytes(&v)?);
            }
            self.beat()?;
        }
        if moved.is_empty() {
            return Ok(());
        }
        let mut there = HashSet::new();
        self.store.packs.each(&mut |l| {
            there.insert(l.name.key);
            Ok(())
        })?;
        let mut need: BTreeSet<PackKey> = BTreeSet::new();
        let mut todo: Vec<PackKey> = Vec::new();
        let mut seeds = self.seeds()?;
        let mut kept = Kept::default();
        self.roots(None, &mut seeds, None, &|_| false, &mut kept, &mut |p, _| {
            if moved.contains_key(&p.key) {
                todo.push(p.key);
            }
            Ok(())
        })?;
        while let Some(p) = todo.pop() {
            if need.insert(p) {
                let to = moved[&p].iter().map(|t| t.key);
                todo.extend(to.filter(|t| moved.contains_key(t)));
            }
        }
        for pack in moved.into_keys() {
            // A pack that is still there was not doomed.
            if !need.contains(&pack) && !there.contains(&pack) {
                let key = pack.to_string();
                let values = &self.store.values;
                self.store.again(|| values.remove(Space::Moved, &key))?;
            }
        }
        Ok(())
    }
}

/// Of each pack: its live bytes when each live object counts for every pack
/// that has it, and if a live commit names it.
struct Full {
    bytes: Vec<u64>,
    named: Vec<bool>,
}

/// The pack that a live object counts for, so that the count does not depend
/// on the order of the list (the order of the keys). Of the best class:
///
/// 1. the one with the fewest dead bytes. A copy that the collector made holds
///    only live objects, so it wins over the pack that it copied from: that
///    pack then has nothing live, and a later round does not copy the same
///    objects again (#325);
/// 2. the longer one. A merge of small packs that the collector made wins
///    over the small packs, also when live commits name them and not the
///    merge;
/// 3. one that a live commit names. Two writers that stored equal objects
///    have two packs of equal length (K1): the one of the live commit stays;
/// 4. the first one.
///
/// A copy that is known to be bad (`bad`, #719) is never the holder while the
/// object has another copy.
fn holder(packs: &[Pack], full: &Full, at: &[(u8, usize, u32)], bad: &dyn Fn(usize) -> bool) -> Option<usize> {
    // No allocation on the normal path: no copy is bad.
    let good: Vec<(u8, usize, u32)>;
    let at = if at.iter().any(|a| bad(a.1)) && !at.iter().all(|a| bad(a.1)) {
        good = at.iter().copied().filter(|a| !bad(a.1)).collect();
        &good[..]
    } else {
        at
    };
    let best = at.first()?.0;
    let dead = |n: usize| packs[n].name.len.saturating_sub(full.bytes[n] + TAIL as u64);
    let rank = |n: usize| (dead(n), std::cmp::Reverse(packs[n].name.len), !full.named[n], n);
    at.iter().take_while(|a| a.0 == best).map(|a| a.1).min_by_key(|n| rank(*n))
}

/// Reads nodes for the walk.
struct Nodes<'a> {
    store: &'a Store,
    packs: Vec<PackName>,
    index: &'a Index,
    /// The packs that came after step 3.
    late: Option<(Vec<PackName>, Index)>,
    io: CollectIo,
    /// The copies that did not read right.
    bad: RoundBad,
}

impl Nodes<'_> {
    /// `beat` shows that the collector lives.
    fn get_late(&mut self, id: &ObjectId, beat: &mut dyn FnMut() -> Result<()>) -> Result<Vec<u8>> {
        let store = self.store;
        let bad = &mut self.bad;
        let io = &mut self.io;
        let mut read = |name: PackName, l: &Loc| -> Result<Option<Vec<u8>>> {
            let job = ReadJob { pack: name, id: *id, loc: *l, token: 0 };
            let start = store.clock.now();
            let got = read_one(store, job, ReadMode::Node, crate::reader::READS_OF_A_COPY, io)?;
            io.time += store.clock.now().saturating_sub(start);
            io.peak = io.peak.max(job.memory());
            Ok(match got {
                Stored::Good(data) => Some(data),
                Stored::Bad => {
                    bad.bad(*id, name);
                    None
                }
                Stored::Gone => None,
            })
        };
        let mut one = |packs: &[PackName], index: &Index| -> Result<Option<Vec<u8>>> {
            let Some(l) = index.find(id)? else {
                return Ok(None);
            };
            read(packs[l.pack as usize], &l)
        };
        if let Some((packs, index)) = &self.late {
            if let Some(d) = one(packs, index)? {
                return Ok(d);
            }
            // One new list in a walk is enough: packs of commits that came
            // after it are in the next round.
            return Err(unreadable(id));
        }
        // A commit that came after the list, or one wrong copy.
        let scratch = Arc::new(TempScratch::new(&self.store.scratch));
        let mut index = Index::new(scratch, self.store.t.index_in_ram, self.store.t.index_cache);
        let mut names = Vec::new();
        self.store.packs.each(&mut |l| {
            names.push(l.name);
            Ok(())
        })?;
        let mut packs = Vec::new();
        let mut found = None;
        self.store.tables(&names, &mut |name, table| {
            for (i, l) in table.map(|t| t.entries).unwrap_or_default() {
                let pack = packs.len() as u64;
                index.add(i, Loc { pack, ..l })?;
                if i == *id && found.is_none() {
                    found = read(name, &l)?;
                }
            }
            packs.push(name);
            beat()
        })?;
        self.late = Some((packs, index));
        found.ok_or_else(|| unreadable(id))
    }
}

/// The id of the clock of this collector: the times of tombstones are of that
/// clock. Each clock counts from its own start, so each clock gets its own id.
fn process_id(store: &Store) -> Result<u128> {
    type Ids = std::sync::Mutex<Vec<(std::sync::Weak<dyn crate::store::Clock>, u128)>>;
    static IDS: Ids = std::sync::Mutex::new(Vec::new());
    let same = |w: &std::sync::Weak<dyn crate::store::Clock>| {
        std::ptr::addr_eq(w.as_ptr(), Arc::as_ptr(&store.clock))
    };
    let known = |ids: &mut Vec<(std::sync::Weak<dyn crate::store::Clock>, u128)>| {
        // A dropped clock frees its place, and a new clock there is new.
        ids.retain(|(w, _)| w.strong_count() > 0);
        ids.iter().find(|(w, _)| same(w)).map(|(_, id)| *id)
    };
    if let Some(id) = known(&mut IDS.lock().unwrap()) {
        return Ok(id);
    }
    // Not under the lock: a random number can wait for other threads.
    let id = store.random()?;
    let mut ids = IDS.lock().unwrap();
    match known(&mut ids) {
        Some(id) => Ok(id),
        None => {
            ids.push((Arc::downgrade(&store.clock), id));
            Ok(id)
        }
    }
}

/// With an unknown part of the live set nothing can be deleted: the next round
/// tries again.
fn unreadable(id: &ObjectId) -> Error {
    corrupt(format_args!(
        "object {} of a live tag or branch cannot be read; nothing is deleted until \
         it reads again or its name is deleted",
        id.to_hex()
    ))
}

/// What a read of one copy of an object gave.
enum Stored {
    /// The stored bytes, and they are right.
    Good(Vec<u8>),
    /// The bytes do not match the id: the copy is bad (#719).
    Bad,
    /// The pack is gone. That is no damage of the copy.
    Gone,
}

/// What [`Collector::check_stays`] found.
enum Checked {
    /// Each copy that stays and was read is good.
    Good,
    /// Some were not: they are noted, and step 9 looks again.
    Bad,
    /// The set of bad copies is full.
    Full,
}

/// At most this many descriptors can be held by a caller at once. The
/// byte limit below also bounds the buffers of workers AND their results.
const READ_BATCH: usize = 256;
const READ_BUDGET: u64 = 64 << 20;
const RANGE_BYTES: u64 = 2 << 20;
const RANGE_GAP: u64 = 16 << 10;

#[derive(Clone, Copy)]
struct ReadJob {
    pack: PackName,
    id: ObjectId,
    loc: Loc,
    /// Node reference kind, or collector pack number; never used by workers.
    token: usize,
}

impl ReadJob {
    fn valid(self) -> bool {
        self.loc.raw as usize <= Tuning::MAX_OBJECT_LIMIT
            && self.loc.stored as usize <= Tuning::MAX_OBJECT_LIMIT
            && self.loc.end() <= self.pack.len
    }

    fn memory(self) -> u64 {
        // Output plus decode and individual retry scratch. A valid singleton
        // (including a 16 MiB legacy object) fits the 64 MiB wave budget.
        if self.valid() {
            u64::from(self.loc.raw) + 2 * u64::from(self.loc.stored)
        } else {
            0
        }
    }
}

#[derive(Clone, Copy)]
enum ReadMode {
    Node,
    Copy,
    Verify,
}

struct ReadRange {
    pack: PackName,
    off: u64,
    len: u64,
    useful: u64,
    memory: u64,
    jobs: Vec<ReadJob>,
}

impl ReadRange {
    fn new(job: ReadJob) -> Self {
        let len = if job.valid() { u64::from(job.loc.stored) } else { 0 };
        Self {
            pack: job.pack,
            off: u64::from(job.loc.off),
            len,
            useful: len,
            memory: len + job.memory(),
            jobs: vec![job],
        }
    }

    /// The range contains no more than a quarter extra bytes. An oversized
    /// object is a singleton; zero-byte reads retain their backend semantics.
    fn extend(&mut self, job: ReadJob, t: &Tuning) -> bool {
        let off = u64::from(job.loc.off);
        let stored = u64::from(job.loc.stored);
        if self.pack != job.pack || !job.valid() || stored == 0 || self.len == 0
            || off < self.off + self.len || off - (self.off + self.len) > t.read_gap.min(RANGE_GAP)
        {
            return false;
        }
        let len = job.loc.end() - self.off;
        let useful = self.useful + stored;
        let memory = self.memory - self.len + len + job.memory();
        if len > t.read_bytes.min(RANGE_BYTES) || len * 4 > useful * 5 || memory > READ_BUDGET {
            return false;
        }
        self.len = len;
        self.useful = useful;
        self.memory = memory;
        self.jobs.push(job);
        true
    }
}

fn plan_ranges(t: &Tuning, mut jobs: Vec<ReadJob>) -> Vec<ReadRange> {
    // The serial setting retains individual calls for the deterministic
    // conformance model (one simulated actor per caller).
    if t.parallel > 1 {
        jobs.sort_by_key(|j| (j.pack, j.loc.off, j.id));
    }
    let mut out: Vec<ReadRange> = Vec::new();
    for job in jobs {
        if t.parallel > 1 && out.last_mut().is_some_and(|r| r.extend(job, t)) {
            continue;
        }
        out.push(ReadRange::new(job));
    }
    out
}

fn wave_end(t: &Tuning, ranges: &[ReadRange], at: usize) -> (usize, u64) {
    let mut end = at;
    let mut peak = 0;
    // Limit both worker count and bytes, including completed results. No
    // worker or producer can allocate another wave until these are consumed.
    while end < ranges.len() && end - at < t.parallel.clamp(1, 32) {
        let next = peak + ranges[end].memory;
        if next > READ_BUDGET && end > at {
            break;
        }
        assert!(next <= READ_BUDGET, "one GC extent exceeds its budget");
        peak = next;
        end += 1;
    }
    (end, peak)
}

/// A single logical GET, with SharedPacks attempts counted inside again().
fn payload_read(
    store: &Store,
    pack: PackName,
    off: u64,
    buf: &mut [u8],
    io: &mut CollectIo,
    retry: bool,
) -> storage::Result<usize> {
    let mut again = retry;
    store.again(|| {
        io.reads += 1;
        io.bytes += buf.len() as u64;
        io.retries += u64::from(again);
        again = true;
        store.packs.read(pack, off, buf)
    })
}

fn checked(store: &Store, job: ReadJob, mode: ReadMode, stored: &[u8]) -> Option<Vec<u8>> {
    if stored.len() != job.loc.stored as usize {
        return None;
    }
    // Every subrange is independently checked, even when other objects in
    // the same response are good. Keep original encoded bytes for compaction.
    let raw = check(&store.codecs, store.hasher, &job.id, &job.loc, stored)?;
    Some(match mode {
        ReadMode::Node => raw,
        ReadMode::Copy => stored.to_vec(),
        ReadMode::Verify => Vec::new(),
    })
}

fn read_one(
    store: &Store,
    job: ReadJob,
    mode: ReadMode,
    attempts: usize,
    io: &mut CollectIo,
) -> Result<Stored> {
    if !job.valid() {
        return Ok(Stored::Bad);
    }
    let mut buf = vec![0; job.loc.stored as usize];
    for i in 0..attempts {
        let retry = i > 0 || attempts < crate::reader::READS_OF_A_COPY;
        match payload_read(store, job.pack, u64::from(job.loc.off), &mut buf, io, retry) {
            Ok(n) if n == buf.len() => {
                if let Some(data) = checked(store, job, mode, &buf) {
                    return Ok(Stored::Good(data));
                }
            }
            Err(e) if e.kind == ErrorKind::NotFound => return Ok(Stored::Gone),
            Err(e) if e.kind != ErrorKind::Corrupt => return Err(e.into()),
            _ => {}
        }
    }
    Ok(Stored::Bad)
}

type ReadResults = Vec<(ReadJob, Stored)>;

fn read_range(store: &Store, range: &ReadRange, mode: ReadMode) -> Result<(ReadResults, CollectIo)> {
    let mut io = CollectIo::default();
    let mut out = Vec::with_capacity(range.jobs.len());
    if let [job] = range.jobs.as_slice() {
        let got = read_one(store, *job, mode, crate::reader::READS_OF_A_COPY, &mut io)?;
        out.push((*job, got));
        return Ok((out, io));
    }
    let mut buf = vec![0; range.len as usize];
    let n = match payload_read(store, range.pack, range.off, &mut buf, &mut io, false) {
        Ok(n) if n <= buf.len() => n,
        Ok(_) => 0,
        Err(e) if e.kind == ErrorKind::NotFound => {
            out.extend(range.jobs.iter().map(|j| (*j, Stored::Gone)));
            return Ok((out, io));
        }
        Err(e) if e.kind == ErrorKind::Corrupt => 0,
        Err(e) => return Err(e.into()),
    };
    for &job in &range.jobs {
        let off = (u64::from(job.loc.off) - range.off) as usize;
        let to = off + job.loc.stored as usize;
        let data = buf[..n].get(off..to).and_then(|s| checked(store, job, mode, s));
        let got = match data {
            Some(data) => Stored::Good(data),
            // The merged read was one attempt. Only retry unresolved objects.
            None => read_one(store, job, mode, crate::reader::READS_OF_A_COPY - 1, &mut io)?,
        };
        out.push((job, got));
    }
    Ok((out, io))
}

/// The workers are scoped read-only tasks. After each finished range the
/// *coordinator* renews ownership and observes stop, and all workers end
/// before return.
fn read_wave(
    store: &Store,
    ranges: &[ReadRange],
    mode: ReadMode,
    beat: &mut dyn FnMut() -> Result<()>,
) -> Result<(ReadResults, CollectIo)> {
    beat()?;
    if store.t.parallel <= 1 {
        let mut results = Vec::new();
        let mut sum = CollectIo::default();
        for range in ranges {
            let (got, io) = read_range(store, range, mode)?;
            results.extend(got);
            sum.add(io);
            beat()?;
        }
        return Ok((results, sum));
    }
    let done = std::sync::Mutex::new(Vec::new());
    let ready = std::sync::Condvar::new();
    std::thread::scope(|scope| {
        for (i, range) in ranges.iter().enumerate() {
            let (done, ready) = (&done, &ready);
            scope.spawn(move || {
                // A backend panic must not leave the coordinator waiting for
                // a result which will never arrive. Fail this round closed.
                let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_range(store, range, mode)))
                    .unwrap_or_else(|_| Err(corrupt("a collector read worker panicked")));
                done.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((i, got));
                ready.notify_one();
            });
        }
        let mut held = Vec::new();
        while held.len() < ranges.len() {
            let mut guard = done.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // Wait for real I/O, not for time: each worker notifies when it
            // ends, so the coordinator beats after each range, as the serial
            // path does. A clock wait here would let a test clock move.
            while guard.is_empty() {
                guard = ready.wait(guard).unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            held.extend(guard.drain(..));
            drop(guard);
            beat()?;
        }
        held.sort_by_key(|(i, _)| *i);
        let mut results = Vec::new();
        let mut sum = CollectIo::default();
        for (_, got) in held {
            let (got, io) = got?;
            results.extend(got);
            sum.add(io);
        }
        Ok((results, sum))
    })
}

/// A copy/check plan is sorted by pack, then by physical offset, then ID.
fn needed(pack: usize, off: u32, id: &[u8; ID]) -> [u8; 8 + ID] {
    let mut rec = [0; 8 + ID];
    rec[..4].copy_from_slice(&(pack as u32).to_be_bytes());
    rec[4..8].copy_from_slice(&off.to_be_bytes());
    rec[8..].copy_from_slice(id);
    rec
}

fn need_of(rec: &[u8; 8 + ID]) -> (usize, ObjectId) {
    let pack = u32::from_be_bytes(rec[..4].try_into().expect("4 bytes")) as usize;
    (pack, ObjectId(rec[8..].try_into().expect("an id")))
}

fn node(id: &ObjectId, kind: u8) -> [u8; NODE] {
    let mut rec = [0; NODE];
    rec[..ID].copy_from_slice(&id.0);
    rec[ID] = kind;
    rec
}

/// The record of a place: the id, how good the pack is, the pack, the stored
/// bytes (for the sorts of the round), and then the offset, the raw bytes and
/// the kind (for the store index).
fn place(id: &ObjectId, good: u8, pack: usize, l: &Loc) -> [u8; PLACE] {
    let mut rec = [0; PLACE];
    rec[..ID].copy_from_slice(&id.0);
    rec[ID] = good;
    rec[ID + 1..ID + 5].copy_from_slice(&(pack as u32).to_be_bytes());
    rec[ID + 5..ID + 9].copy_from_slice(&l.stored.to_le_bytes());
    rec[ID + 9..ID + 13].copy_from_slice(&l.off.to_le_bytes());
    rec[ID + 13..ID + 17].copy_from_slice(&l.raw.to_le_bytes());
    rec[ID + 17] = l.kind;
    rec
}

type Cursor<const N: usize> = (RecReader<N>, Option<[u8; N]>);

/// The record is in one of the files. The records of the calls go up.
fn has<const N: usize>(files: &mut [Cursor<N>], rec: &[u8; N]) -> Result<bool> {
    let mut found = false;
    for (r, now) in files {
        while now.is_some_and(|n| n < *rec) {
            *now = r.next_rec()?;
        }
        found |= *now == Some(*rec);
    }
    Ok(found)
}

/// Takes a live id and its places.
/// What `walk_names` calls for each live name: its space, its name and its
/// head commit (`None` for a branch with no commit).
type OnName<'a> = dyn FnMut(Space, &str, Option<&Commit>) -> Result<()> + 'a;

type OnPlaces<'a> = dyn FnMut(&[u8; ID], &[(u8, usize, u32)]) -> Result<()> + 'a;

/// Gives each live id, one time, with its places: how good, the pack and the
/// stored bytes, the best one first.
fn join(places: &SortedFile<PLACE>, live: &Live, f: &mut OnPlaces<'_>) -> Result<()> {
    join_field(places, live, 5, f)
}

/// The same ID-ordered join, with the physical offset instead of stored length.
fn join_offsets(places: &SortedFile<PLACE>, live: &Live, f: &mut OnPlaces<'_>) -> Result<()> {
    join_field(places, live, 9, f)
}

fn join_field(places: &SortedFile<PLACE>, live: &Live, field: usize, f: &mut OnPlaces<'_>) -> Result<()> {
    let mut sets: Vec<Cursor<ID>> = Vec::new();
    for s in &live.ids {
        let mut r = s.reader()?;
        let first = r.next_rec()?;
        sets.push((r, first));
    }
    let mut r = places.reader()?;
    let mut now = r.next_rec()?;
    let mut at = Vec::new();
    while let Some(id) = sets.iter().filter_map(|s| s.1).min() {
        for (r, n) in &mut sets {
            if *n == Some(id) {
                *n = r.next_rec()?;
            }
        }
        at.clear();
        while let Some(rec) = now
            && rec[..ID] <= id[..]
        {
            if rec[..ID] == id[..] {
                let n = u32::from_be_bytes(rec[ID + 1..ID + 5].try_into().expect("4 bytes"));
                at.push((rec[ID], n as usize, u32_at(&rec, ID + field)));
            }
            now = r.next_rec()?;
        }
        f(&id, &at)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conformance::model::{options, store};
    use crate::conformance::sim::{Fate, Sim};
    use crate::conformance::{TestRefs, blob};
    use crate::pack::{Origin, object_id};

    /// A collector that holds the state, as a round makes it.
    fn collector<'a>(s: &'a Store, o: &'a CollectOptions, stop: &'a AtomicBool) -> Collector<'a> {
        let writer = Writer::open_bare(s).unwrap();
        let gc = acquire(s, writer.id()).unwrap();
        Collector {
            store: s,
            refs: &TestRefs,
            o,
            stop,
            gc: gc.0,
            version: gc.1,
            writer,
            beaten: s.clock.now(),
            watch: HashMap::new(),
            writers: BTreeSet::new(),
            floors: HashMap::new(),
            snaps: Vec::new(),
            out: Collected::default(),
            index_foreign: false,
            index_keys: IndexKeys::default(),
            named_peak: 0,
            bad: RoundBad::new(s),
        }
    }

    /// Writes a pack of these objects (stored as they are) with this origin,
    /// under the hash of its bytes.
    fn put_objects(s: &Store, objs: &[&[u8]], origin: Origin) -> PackName {
        let mut data = Vec::new();
        let mut entries = Vec::new();
        for obj in objs {
            let loc = Loc {
                pack: 0,
                off: data.len() as u32,
                stored: obj.len() as u32,
                raw: obj.len() as u32,
                kind: 0,
            };
            data.extend_from_slice(obj);
            entries.push((object_id(obj), loc));
        }
        crate::pack::seal(&mut data, &entries, origin);
        let name = PackName {
            key: PackKey(crate::pack::key_of(s.hasher, &data).0),
            len: data.len() as u64,
        };
        s.packs.write(name, &data).unwrap();
        name
    }

    /// The packs that have a good copy of the object.
    fn good_copies(s: &Store, id: &ObjectId) -> Vec<PackName> {
        let mut names = Vec::new();
        s.packs
            .each(&mut |l| {
                names.push(l.name);
                Ok(())
            })
            .unwrap();
        let mut good = Vec::new();
        for name in names {
            let entries = s.table(name).unwrap().map(|t| t.entries).unwrap_or_default();
            for (i, l) in entries {
                if i == *id && matches!(
                    read_one(s, ReadJob { pack: name, id: i, loc: l, token: 0 }, ReadMode::Verify,
                        crate::reader::READS_OF_A_COPY, &mut CollectIo::default()).unwrap(),
                    Stored::Good(_)
                ) {
                    good.push(name);
                }
            }
        }
        good
    }

    /// A live tree of these blobs: a node with a reference to each one.
    fn live(s: &Store, blobs: &[&[u8]]) {
        let w = Writer::open_branch(s, "b", &mut |_, _| Ok(())).unwrap();
        let ids: Vec<ObjectId> = blobs.iter().map(|b| object_id(b)).collect();
        let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
        let root = w.put_node(&crate::conformance::node(&ids), &refs).unwrap();
        w.commit(root, 1, b"").unwrap();
        w.close().unwrap();
    }

    /// Dense slices are one read, even when IDs are not in physical order.
    /// A corrupted slice is retried independently and cannot poison others.
    #[test]
    fn gc_coalesces_dense_reads_and_retries_only_bad_slices() {
        let sim = Sim::new(1, |_, _| Fate::Go);
        let mut s = store(&sim.outside());
        s.t.parallel = 4;
        s.t.read_bytes = RANGE_BYTES;
        s.t.read_gap = RANGE_GAP;
        let data: Vec<Vec<u8>> = (0..64).map(|n| vec![n as u8; 1024]).collect();
        let objs: Vec<&[u8]> = data.iter().map(Vec::as_slice).collect();
        let name = put_objects(&s, &objs, Origin { writer: WriterId(9), num: 1 });
        let jobs: Vec<_> = s.table(name).unwrap().unwrap().entries.into_iter().map(|(id, loc)| {
            ReadJob { pack: name, id, loc, token: 0 }
        }).collect();
        let ranges = plan_ranges(&s.t, jobs.clone());
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].len, 64 * 1024);
        let (got, counts) = read_wave(&s, &ranges, ReadMode::Node, &mut || Ok(())).unwrap();
        assert_eq!(counts.reads, 1);
        assert_eq!(counts.bytes, 64 * 1024);
        assert_eq!(got.len(), 64);
        for (job, result) in got {
            assert!(matches!(result, Stored::Good(bytes) if object_id(&bytes) == job.id));
        }
        // Serial mode has the same verified results and one read per object.
        s.t.parallel = 1;
        let serial = plan_ranges(&s.t, jobs);
        let (got, counts) = read_wave(&s, &serial, ReadMode::Node, &mut || Ok(())).unwrap();
        assert_eq!(counts.reads, 64);
        assert!(got.iter().all(|(j, r)| matches!(r, Stored::Good(bytes) if object_id(bytes) == j.id)));
        s.t.parallel = 4;
        sim.damage(name, 0);
        let (got, counts) = read_wave(&s, &ranges, ReadMode::Copy, &mut || Ok(())).unwrap();
        assert_eq!(counts.reads, 2);
        assert_eq!(counts.retries, 1);
        assert_eq!(got.iter().filter(|(_, r)| matches!(r, Stored::Bad)).count(), 1);
        for (job, result) in got {
            match result {
                Stored::Good(bytes) => assert_eq!(object_id(&bytes), job.id),
                Stored::Bad => assert_eq!(job.loc.off, 0),
                Stored::Gone => panic!("the pack is still present"),
            }
        }
    }

    /// Gaps and nearby objects whose amplification is too large stay separate;
    /// a wave never admits more requests or payload bytes than its limits.
    #[test]
    fn gc_range_plan_bounds_requests_and_payload_memory() {
        let sim = Sim::new(1, |_, _| Fate::Go);
        let mut s = store(&sim.outside());
        s.t.parallel = 4;
        s.t.read_gap = RANGE_GAP;
        s.t.read_bytes = RANGE_BYTES;
        let pack = PackName { key: PackKey([0; storage::PACK_KEY]), len: 64 << 20 };
        let job = |off: u32, stored: u32, raw: u32| ReadJob {
            pack,
            id: object_id(&off.to_le_bytes()),
            loc: Loc { pack: 0, off, stored, raw, kind: 0 },
            token: 0,
        };
        let sparse = plan_ranges(&s.t, vec![job(0u32, 1024, 1024), job(4096, 1024, 1024)]);
        assert_eq!(sparse.len(), 2);
        let adjacent = plan_ranges(&s.t, vec![job(0, 1024, 1024), job(1100, 1024, 1024)]);
        assert_eq!(adjacent.len(), 1);
        let large = plan_ranges(&s.t, (0..4).map(|i| job(i * (16 << 20), 16 << 20, 16 << 20)).collect());
        assert_eq!(large.len(), 4);
        assert_eq!(wave_end(&s.t, &large, 0), (1, READ_BUDGET));
        let small = plan_ranges(&s.t, (0..16).map(|i| job(i * (1 << 20), 1024, 1024)).collect());
        assert_eq!(wave_end(&s.t, &small, 0).0, 4);
    }

    /// Exercise multi-range reads on real scoped workers, not the simulated
    /// actor scheduler. Compaction still retains every live object.
    #[test]
    fn gc_parallel_copy_preserves_live_objects() {
        let sim = Sim::new(1, |_, _| Fate::Go);
        let mut s = store(&sim.outside());
        s.t.parallel = 4;
        s.t.read_bytes = 4096;
        s.t.read_gap = 0;
        let data: Vec<Vec<u8>> = (0..12).map(|n| vec![n as u8; 128]).collect();
        let objs: Vec<&[u8]> = data.iter().map(Vec::as_slice).collect();
        for (n, chunk) in objs.chunks(4).enumerate() {
            put_objects(&s, chunk, Origin { writer: WriterId(9), num: n as u64 + 1 });
        }
        let live_objs: Vec<_> = objs.chunks(4).flat_map(|c| c[..2].iter().copied()).collect();
        live(&s, &live_objs);
        let c = collect(&s, &TestRefs, &options()).unwrap();
        assert!(c.copied > 0, "{c:?}");
        assert!(c.copy_io.reads > 0);
        assert!(c.copy_io.peak <= READ_BUDGET);
        for obj in live_objs {
            assert!(!good_copies(&s, &object_id(obj)).is_empty());
        }
    }

    /// The shared engine returns decoded nodes, original stored copies and
    /// empty verified results; a missing pack is not a bad copy.
    #[test]
    fn gc_ranges_preserve_stored_encoding_and_gone_semantics() {
        let sim = Sim::new(2, |_, _| Fate::Go);
        let mut s = store(&sim.outside());
        s.t.parallel = 4;
        s.t.read_bytes = RANGE_BYTES;
        let raw = vec![19u8; 4096];
        let stored = crate::pack::compress(&s.codecs, &raw, 1).expect("compressible");
        let plain = vec![37u8; 1024];
        let a = Loc { pack: 0, off: 0, stored: stored.len() as u32, raw: raw.len() as u32, kind: 1 };
        let b = Loc { pack: 0, off: stored.len() as u32, stored: plain.len() as u32, raw: plain.len() as u32, kind: 0 };
        let mut pack = stored.clone();
        pack.extend_from_slice(&plain);
        let ia = object_id(&raw);
        let ib = object_id(&plain);
        crate::pack::seal(&mut pack, &[(ia, a), (ib, b)], Origin { writer: WriterId(9), num: 1 });
        let name = PackName { key: PackKey(crate::pack::key_of(s.hasher, &pack).0), len: pack.len() as u64 };
        s.packs.write(name, &pack).unwrap();
        let jobs = vec![ReadJob { pack: name, id: ia, loc: a, token: 0 }, ReadJob { pack: name, id: ib, loc: b, token: 1 }];
        let ranges = plan_ranges(&s.t, jobs);
        assert_eq!(ranges.len(), 1);
        for (mode, expected) in [(ReadMode::Node, &raw), (ReadMode::Copy, &stored)] {
            let (got, io) = read_range(&s, &ranges[0], mode).unwrap();
            assert_eq!(io.reads, 1);
            assert!(matches!(&got[0].1, Stored::Good(data) if data == expected));
            assert!(matches!(&got[1].1, Stored::Good(data) if data == &plain));
        }
        s.packs.remove(&[name]).unwrap();
        let (got, io) = read_range(&s, &ranges[0], ReadMode::Verify).unwrap();
        assert_eq!(io.reads, 1);
        assert!(got.iter().all(|(_, r)| matches!(r, Stored::Gone)));
    }

    /// A stop observed during a parallel wave returns no results to apply.
    #[test]
    fn gc_wave_stop_discards_results() {
        let sim = Sim::new(3, |_, _| Fate::Go);
        let mut s = store(&sim.outside());
        s.t.parallel = 4;
        let a = put_objects(&s, &[b"a"], Origin { writer: WriterId(9), num: 1 });
        let b = put_objects(&s, &[b"b"], Origin { writer: WriterId(9), num: 2 });
        let jobs = [a, b].into_iter().map(|pack| {
            let (id, loc) = s.table(pack).unwrap().unwrap().entries[0];
            ReadJob { pack, id, loc, token: 0 }
        }).collect();
        let ranges = plan_ranges(&s.t, jobs);
        assert_eq!(ranges.len(), 2);
        let mut beats = 0;
        let got = read_wave(&s, &ranges, ReadMode::Node, &mut || {
            beats += 1;
            if beats > 1 { Err(Error::Stopped) } else { Ok(()) }
        });
        assert!(matches!(got, Err(Error::Stopped)));
    }

    /// #719, hazard 1. Object X has a bad copy in pack P, which the round does
    /// not condemn, and a good copy in pack Q, which it condemns. The round
    /// reads the copy in P before it dooms Q: P is bad, so Q stays. With no
    /// damage, Q goes, after one read of the copy in P.
    #[test]
    fn a_bad_copy_is_never_the_copy_that_stays() {
        for damaged in [true, false] {
            let sim = Sim::new(1, |_, _| Fate::Go);
            let s = store(&sim.outside());
            let (x, f1, f2, dead) = (blob(1), blob(2), blob(3), blob(4));
            let origin = |num| Origin { writer: WriterId(0x719), num };
            let p = put_objects(&s, &[&x, &f1, &f2], origin(1));
            let q = put_objects(&s, &[&x, &dead], origin(2));
            if damaged {
                sim.damage(p, 0);
            }
            live(&s, &[&x, &f1, &f2]);
            let c = collect(&s, &TestRefs, &options()).unwrap();
            let names = sim.pack_names();
            assert!(names.contains(&p), "damaged {damaged}: P is not condemned");
            assert_eq!(c.checked, 1, "damaged {damaged}: one read of the copy that stays");
            assert_eq!(c.bad_copies, u64::from(damaged), "damaged {damaged}");
            assert_eq!(names.contains(&q), damaged, "damaged {damaged}: Q stays only when P is bad");
            assert!(!good_copies(&s, &object_id(&x)).is_empty(), "damaged {damaged}: a good copy of X stays");
            // A second round keeps it too.
            collect(&s, &TestRefs, &options()).unwrap();
            assert!(!good_copies(&s, &object_id(&x)).is_empty(), "damaged {damaged}: after a second round");
        }
    }

    /// #719, hazard 2. The round condemns both packs of X. When the bad copy
    /// in P comes first, its copy fails and P stays; then Q is not doomed
    /// because P stays. When Q comes first, X is copied from it. Each order
    /// keeps a good copy of X and of the other live object of P.
    #[test]
    fn two_condemned_copies_keep_the_good_one_in_each_order() {
        let mut orders = BTreeSet::new();
        for k in 0..40 {
            let sim = Sim::new(1, |_, _| Fate::Go);
            let s = store(&sim.outside());
            let (x, f1) = (blob(1), blob(2));
            let origin = |num| Origin { writer: WriterId(0x719), num };
            let p = put_objects(&s, &[&x, &f1, &blob(100 + k)], origin(1));
            let q = put_objects(&s, &[&x, &blob(200 + k)], origin(2));
            sim.damage(p, 0);
            live(&s, &[&x, &f1]);
            collect(&s, &TestRefs, &options()).unwrap();
            orders.insert(p.key < q.key);
            assert!(!good_copies(&s, &object_id(&x)).is_empty(), "k {k}: a good copy of X stays");
            assert!(!good_copies(&s, &object_id(&f1)).is_empty(), "k {k}: f1 stays");
            if orders.len() == 2 && k > 4 {
                break;
            }
        }
        assert_eq!(orders.len(), 2, "both orders of P and Q");
    }

    /// #719, cost: a round that copies the live objects of its condemned
    /// packs reads no copy in step 9: its own copies are checked already.
    #[test]
    fn a_normal_copy_reads_nothing_more() {
        let sim = Sim::new(1, |_, _| Fate::Go);
        let s = store(&sim.outside());
        let origin = |num| Origin { writer: WriterId(0x719), num };
        let (a, b) = (blob(1), blob(2));
        let p = put_objects(&s, &[&a, &blob(3)], origin(1));
        let q = put_objects(&s, &[&b, &blob(4)], origin(2));
        live(&s, &[&a, &b]);
        let c = collect(&s, &TestRefs, &options()).unwrap();
        assert!(c.copied > 0 && c.packs >= 2, "{c:?}");
        assert_eq!((c.checked, c.bad_copies), (0, 0));
        let names = sim.pack_names();
        assert!(!names.contains(&p) && !names.contains(&q));
        assert_eq!(good_copies(&s, &object_id(&a)).len(), 1);
        assert_eq!(good_copies(&s, &object_id(&b)).len(), 1);
    }

    /// #719: past its limit, the set of bad copies notes nothing more, and
    /// step 9 then dooms nothing in the round.
    #[test]
    fn a_full_set_of_bad_copies_dooms_nothing() {
        let sim = Sim::new(1, |_, _| Fate::Go);
        let s = store(&sim.outside());
        let (x, f1, f2, dead) = (blob(1), blob(2), blob(3), blob(4));
        let origin = |num| Origin { writer: WriterId(0x719), num };
        let p = put_objects(&s, &[&x, &f1, &f2], origin(1));
        let q = put_objects(&s, &[&x, &dead], origin(2));
        // A dead pack, which a round dooms when the set has room.
        let gone = put_objects(&s, &[&blob(5), &blob(6)], origin(3));
        sim.damage(p, 0);
        live(&s, &[&x, &f1, &f2]);
        let (stop, o) = (AtomicBool::new(false), options());
        let mut c = collector(&s, &o, &stop);
        c.bad.most = 0;
        assert!(!c.bad.add(object_id(&x), p), "no room");
        c.run().unwrap();
        c.free().unwrap();
        c.writer.close().unwrap();
        let names = sim.pack_names();
        assert!(names.contains(&q) && names.contains(&gone), "nothing is doomed");
        // The process knows the bad copy now: the next round, with room,
        // does not read it again. The dead pack goes, and X keeps a good copy
        // (in Q, or in a copy of it: the bad copy no longer counts for P, so P
        // has dead bytes too).
        assert!(s.bad.has(&object_id(&x), &p.key));
        let c = collect(&s, &TestRefs, &options()).unwrap();
        assert_eq!(c.bad_copies, 0);
        assert!(!sim.pack_names().contains(&gone));
        assert!(!good_copies(&s, &object_id(&x)).is_empty());
    }

    /// Writes a pack of one object with this origin, under the hash of its
    /// bytes. `bad`: a pack whose table does not read.
    fn put_pack(s: &Store, origin: Origin, bad: bool) -> PackName {
        let obj = blob(origin.num + 1000);
        let mut data = obj.clone();
        let loc = Loc {
            pack: 0,
            off: 0,
            stored: obj.len() as u32,
            raw: obj.len() as u32,
            kind: 0,
        };
        crate::pack::seal(&mut data, &[(object_id(&obj), loc)], origin);
        if bad {
            *data.last_mut().unwrap() ^= 1;
        }
        let name = PackName {
            key: PackKey(crate::pack::key_of(s.hasher, &data).0),
            len: data.len() as u64,
        };
        s.packs.write(name, &data).unwrap();
        name
    }

    /// D-16, step 3: the collector finds the writer and the number of a pack
    /// in its tail, and reads the lease of that writer also when no list
    /// shows it. A pack at the floor or above is of the writer; one below is
    /// judged as any other. A pack whose table does not read has no known
    /// writer: it is `Unread` (never condemned) and counted, at any number.
    #[test]
    fn a_pack_of_a_live_writer_is_kept_by_its_tail() {
        let sim = Sim::new(1, |_, _| Fate::Go);
        let s = store(&sim.outside());
        let x = WriterId(0x5eed);
        let lease = Lease {
            id: x,
            floor: 5,
            ..Lease::default()
        };
        swap_sure(&*s.values, Space::Lease, &x.to_string(), None, &lease.to_bytes()).unwrap();
        sim.hide(&format!("lease/{x}"));
        let origin = |num| Origin { writer: x, num };
        let below = put_pack(&s, origin(4), false);
        let at = put_pack(&s, origin(5), false);
        let above = put_pack(&s, origin(6), false);
        let bad_below = put_pack(&s, origin(3), true);
        let bad_above = put_pack(&s, origin(7), true);
        let (stop, o) = (AtomicBool::new(false), options());
        let mut c = collector(&s, &o, &stop);
        assert!(c.leases().unwrap().iter().all(|f| f.lease.id != x), "no list shows the lease");
        let (packs, _, _) = c.packs().unwrap();
        let look = |name: PackName| packs.iter().find(|p| p.name == name).unwrap().look;
        assert!(look(below) == Look::Good, "below the floor");
        assert!(look(at) == Look::OfWriter, "at the floor");
        assert!(look(above) == Look::OfWriter, "above the floor");
        assert!(look(bad_below) == Look::Unread, "a damaged pack below the floor");
        assert!(look(bad_above) == Look::Unread, "a damaged pack above the floor");
        assert!(c.writers.contains(&x), "the writer of the tails");
        assert_eq!(c.out.damaged, 2);
        let live = vec![0; packs.len()];
        let picked = c.pick(&packs, &live);
        let name = |n: &usize| packs[*n].name;
        assert!(picked.iter().map(name).all(|p| p != bad_below && p != bad_above), "an unread pack is never condemned");
        assert!(picked.iter().map(name).any(|p| p == below), "a dead pack below the floor is condemned");
        c.free().unwrap();
        c.writer.close().unwrap();
    }

    /// #325 and K1 with pack keys: the list order is the order of the hashes.
    /// A live object that is in a copy and in the pack it came from counts for
    /// the copy in both orders; of two equal packs, for the one that a live
    /// commit names; full small packs count for their longer merge.
    #[test]
    fn a_live_object_counts_for_its_copy_in_any_order() {
        let pack = |n: u8, len: u64| Pack {
            name: PackName { key: PackKey([n; storage::PACK_KEY]), len },
            look: Look::Good,
            full: false,
            named: false,
            frozen: false,
        };
        let (live, copy, source) = (414, 470, 607);
        for flip in [false, true] {
            let mut packs = vec![pack(1, source), pack(2, copy)];
            if flip {
                packs.reverse();
            }
            let at_copy = usize::from(!flip);
            // A live commit names the source, not the copy: fewer dead bytes
            // come first.
            let named = (0..2).map(|n| n != at_copy).collect();
            let full = Full { bytes: vec![live; 2], named };
            let at = [(GOOD, 0, 100), (GOOD, 1, 100)];
            assert_eq!(holder(&packs, &full, &at, &|_| false), Some(at_copy), "flip {flip}");
            // A better class wins first.
            let at = [(GOOD, 1 - at_copy, 100), (OF_WRITER, at_copy, 100)];
            assert_eq!(holder(&packs, &full, &at, &|_| false), Some(1 - at_copy), "flip {flip}");
        }
        // K1: two equal packs; the one that a live commit names wins.
        for named in [0, 1] {
            let packs = vec![pack(1, copy), pack(2, copy)];
            let full = Full { bytes: vec![live; 2], named: vec![named == 0, named == 1] };
            let at = [(GOOD, 0, 100), (GOOD, 1, 100)];
            assert_eq!(holder(&packs, &full, &at, &|_| false), Some(named), "named {named}");
        }
        // Two small packs with only live objects, and their merge.
        let fits = |len: u64| len - TAIL as u64;
        for flip in [false, true] {
            let mut packs = vec![pack(1, 300), pack(2, 300), pack(3, 544)];
            if flip {
                packs.reverse();
            }
            let bytes = packs.iter().map(|p| fits(p.name.len)).collect();
            let merge = if flip { 0 } else { 2 };
            // Live commits name the small packs, not the merge.
            let named = (0..3).map(|n| n != merge).collect();
            let full = Full { bytes, named };
            let at = [(GOOD, 0, 10), (GOOD, 1, 10), (GOOD, 2, 10)];
            assert_eq!(holder(&packs, &full, &at, &|_| false), Some(merge), "flip {flip}");
        }
        let none = Full { bytes: Vec::new(), named: Vec::new() };
        assert_eq!(holder(&[], &none, &[], &|_| false), None);
        // #719: a copy that is known to be bad is never the holder, also when
        // it is of a better class or has fewer dead bytes. When all copies are
        // bad, the rule is as before.
        let packs = vec![pack(1, copy), pack(2, source)];
        let full = Full { bytes: vec![live; 2], named: vec![true, true] };
        let at = [(GOOD, 0, 100), (GOOD, 1, 100)];
        assert_eq!(holder(&packs, &full, &at, &|_| false), Some(0));
        assert_eq!(holder(&packs, &full, &at, &|n| n == 0), Some(1));
        let at = [(GOOD, 0, 100), (OF_WRITER, 1, 100)];
        assert_eq!(holder(&packs, &full, &at, &|n| n == 0), Some(1));
        assert_eq!(holder(&packs, &full, &at, &|_| true), Some(0));
    }

    /// Finding 5. Holds of commits that are gone: the collector lists the
    /// packs one time in a walk, not one time for each of them.
    #[test]
    fn misses_list_the_packs_one_time() {
        let sim = Sim::new(1, |_, _| Fate::Go);
        let s = store(&sim.outside());
        let w = Writer::open(&s).unwrap();
        for n in 0..5 {
            w.put(&blob(n)).unwrap();
        }
        w.flush().unwrap();
        w.close().unwrap();
        let gone = |n: u64| Commit {
            mark: u128::from(n),
            number: 1,
            root: object_id(&blob(100 + n)),
            kind: 1,
            note: Vec::new(),
            cover: None,
            snap: None,
            list: None,
        };
        let lease = Lease {
            id: WriterId(77),
            reader: true,
            holds: (0..20).map(gone).collect(),
            ..Lease::default()
        };
        let key = lease.id.to_string();
        swap_sure(&*s.values, Space::Lease, &key, None, &lease.to_bytes()).unwrap();
        let lists = || sim.trace().iter().filter(|l| l.contains(" each ")).count();
        let before = lists();
        let done = std::sync::atomic::AtomicBool::new(false);
        sim.run(vec![
            Box::new(|h| {
                let s = store(&h);
                collect(&s, &TestRefs, &options()).unwrap();
                done.store(true, std::sync::atomic::Ordering::SeqCst);
            }),
            // The owner of the lease renews it.
            Box::new(|h| {
                let s = store(&h);
                let mut lease = lease.clone();
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    s.clock.sleep(Duration::from_secs(1));
                    let (_, v) = s.get(Space::Lease, &key).unwrap().unwrap();
                    lease.seq += 1;
                    let new = lease.to_bytes();
                    swap_sure(&*s.values, Space::Lease, &key, Some(&v), &new).unwrap();
                }
            }),
        ]);
        // Each list is one call for each pack, and there are a few lists.
        let packs = sim.pack_names().len().max(1);
        let calls = lists() - before;
        assert!(
            calls <= 6 * (packs + 1),
            "{calls} calls of a list of {packs} packs"
        );
    }
}
