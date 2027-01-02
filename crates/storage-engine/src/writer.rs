//! A writer: it stores objects, and publishes a tag or commits to a branch.
//!
//! - A put adds an object to the open pack in RAM, or it is a hit: the object
//!   is in a pack that is there. A hit notes its pack, under the lock that also
//!   answers a round of the collector.
//! - Full packs upload without the open-pack lock. With optional I/O
//!   scheduling, one multi-object upload can use the upload workers too.
//!   Until it is durable, its objects are read from RAM. At most
//!   [`crate::Tuning::seals_in_flight`] packs of many objects are in this state,
//!   and at most [`crate::Tuning::large_slots`] one-entry packs of
//!   large objects (two separate counts). With
//!   [`crate::Tuning::background_uploads`] a one-entry pack is uploaded by a
//!   thread of the writer, and the put returns when the pack is sealed (#709).
//! - A pack name is sent one time. After an unclear answer the pack gets a new
//!   number.
//! - Each put belongs to a generation. A commit starts a new one, and when it
//!   worked, the older ones need no protection of their own any more.
//!
//! The caller calls [`Writer::renew`] each [`crate::Tuning::renew`], also while
//! other calls run. The only threads made here are the upload threads of
//! [`crate::Tuning::background_uploads`]: at most `large_slots()`,
//! ended when the writer closes or drops.

use crate::bad_copies::BadCopies;
use crate::dedup::{BaseLookup, DedupMap};
use crate::error::{Error, Result, bad, corrupt};
use crate::index::Index;
use crate::liveness::{Alive, Verdict, judge};
use crate::pack::{self, ENTRY, Loc, Origin, TAIL};
use crate::pack_list::{ListBuilder, Merged, commit_packs, find_in, list_of, changed_vec};
use crate::fetch::{Fetched, Fetching};
use crate::reader::{Decode, Gaps, Places, Reader, read_located_into};
use crate::record::{Branch, Commit, Gc, Lease, MARKS};
use crate::snap_make::{self, Built, GetMany};
use crate::store_index::{DeltaLog, IndexCfg, Opened, Probe, StoreIndex};
use crate::stall::{HandBack, Stall};
use crate::store::{Refs, Siblings, SliceScope, Store, Tuning, key_of};
use object_core::ObjectId;
use object_core::hash::ObjectHasher;
use pools::PooledBuf;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use storage::{ErrorKind, Listed, PackKey, PackName, SnapName, Space, TempScratch, Version, WriterId, swap_sure};

/// The value that the lease is in.
#[allow(clippy::large_enum_variant, reason = "a writer has one of them")]
enum Place {
    Lease,
    /// The record of a branch without its lease.
    Branch(Branch),
}

/// What [`Writer::load_pack`] did with a pack.
enum Loaded {
    /// The pack gives no hit: it is gone or damaged, or the collector named it
    /// and this writer did not note it.
    No,
    /// Its table was read before.
    Known,
    /// Its table was read now and its entries are in the index of places.
    Fresh,
}

struct Held {
    lease: Lease,
    place: Place,
    version: Version,
    /// Another one ended the lease.
    lost: bool,
    /// The last swap has an unknown result, so the value is read first.
    unsure: bool,
    /// A tag that has an unknown result.
    pending: Option<Commit>,
}

struct State {
    index: Index,
    /// The packs of the index.
    packs: Vec<PackName>,
    /// Packs that give no hits, and the list of packs that they are older than.
    excluded: HashMap<PackName, u64>,
    /// Counts the lists of packs.
    lists: u64,
    /// The last state of the collector that this writer saw: its counter and
    /// its round.
    gc_seq: u64,
    round: u64,
    condemned: HashSet<PackName>,
    generation: u64,
    /// The packs of hits, by generation.
    hits: BTreeMap<u64, BTreeSet<PackName>>,
    /// The first generation that the lease protects for sure. A commit that is
    /// on its way protects no older one any more.
    keep: u64,
    /// The own packs that can have unpublished data, and their generation.
    own: BTreeMap<u64, (u64, PackName)>,
    /// The number of each pack in `own`, by its key.
    own_nums: HashMap<PackKey, u64>,
    /// The generations of streams that run.
    streams: BTreeMap<u64, usize>,
    /// The number of the next pack, and those that are being written.
    next: u64,
    writing: BTreeSet<u64>,
    /// The objects that no written pack has.
    fresh: HashSet<ObjectId>,
    /// The packs that `excluded` names and that a list does not hold, and
    /// that list (D-10): a commit does not look for them in its base again.
    outside: (Option<SnapName>, HashSet<PackName>),
    /// The most entries of pack lists that a commit or a tag held at one
    /// time (the merge and the change of the list): no whole list (D-10).
    list_peak: usize,
    /// The packs of the dedup map whose table this writer read: true when the
    /// table is in the index, false when the pack gives no hits (it is gone
    /// or damaged). A new list of all packs ([`Writer::refresh`]) clears it.
    mapped: HashMap<PackName, bool>,
    /// The packs that the snapshot build of a held commit holds
    /// ([`Writer::publish_from_with_snapshot`], #531). Each one is saved as
    /// the pack of a hit is, until the tag of the build is made.
    adopted: BTreeSet<PackName>,
    /// The bad copies of the store ([`Store::bad`], #719).
    bad: BadCopies,
}

/// The open pack of a class.
#[derive(Default)]
struct Open {
    data: Vec<u8>,
    entries: Vec<(ObjectId, Loc)>,
    /// The place in `entries` of each id (of its last put), so that a get
    /// does not look at each entry of the pack (#514).
    at: HashMap<ObjectId, u32>,
}

/// The size class of an object: the kind of pack that it goes to (format 11,
/// three classes; see [`Tuning::small_object_max`] and
/// [`Tuning::large_object_min`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    /// A small pack of at most `small_pack_bytes`.
    Small,
    /// An ordinary pack of at most `pack_bytes`: objects of the middle size,
    /// tree nodes, and the copies of the collector.
    Ordinary,
    /// A pack of its own, with one entry.
    Large,
}

/// The open packs: one for each class that has many objects in a pack.
#[derive(Default)]
struct Opens {
    small: Open,
    ordinary: Open,
}

impl Opens {
    /// The open pack of a class. A large object has no open pack: it is
    /// sealed at once.
    fn of(&mut self, class: Class) -> &mut Open {
        match class {
            Class::Small => &mut self.small,
            Class::Ordinary | Class::Large => &mut self.ordinary,
        }
    }
}

/// A full pack, with its table, that waits for its upload or is in it.
struct Sealed {
    seq: u64,
    /// The number in the tail of `data`, until the first try to write it.
    num: Option<u64>,
    data: Arc<Vec<u8>>,
    entries: Arc<Vec<(ObjectId, Loc)>>,
    /// The place in `entries` of each id, as in [`Open`].
    at: Arc<HashMap<ObjectId, u32>>,
    /// A thread uploads it now. When it is false, the last upload failed.
    busy: bool,
    /// A one-entry pack of a large object: it counts against
    /// [`Tuning::large_slots`], not against `seals_in_flight`.
    large: bool,
}

/// The full packs that are not durable yet.
#[derive(Default)]
struct Flight {
    /// The number of the next sealed pack.
    next: u64,
    packs: Vec<Sealed>,
    /// The buffer of the last pack that went out, empty. The next open pack
    /// uses it, so the memory of a pack is made once and not for each pack.
    /// Packs of many objects in flight and the spare are at most
    /// `seals_in_flight`, so with the two open packs (small and ordinary) they
    /// are at most `2 + seals_in_flight` buffers, and the one-entry packs of
    /// large objects are at most `large_slots()` buffers more, each of
    /// at most `max_object + ENTRY + TAIL` bytes. A new try
    /// of a pack writes a copy with a new origin (see `Core::write_pack`):
    /// one more buffer for each such try while it runs. Each open pack and each
    /// sealed pack also have their map of places (`at`), of at most
    /// `pack_objects` ids each.
    spare: Vec<u8>,
    /// The sealed large packs that wait for an upload thread
    /// ([`Tuning::background_uploads`]). Each one is in `packs` too, busy.
    queue: VecDeque<Job>,
    /// The upload threads that wait for a job.
    idle: usize,
    /// The upload threads end: the writer closes or drops.
    stop: bool,
    /// The first error of an upload thread that no caller got yet. The next
    /// put or `flush` gives it and clears it (#801: a caller that puts
    /// before it flushes, as a metadata commit does, must not get it on each
    /// put for ever). The pack of that upload stays sealed: the next flush,
    /// or a put that waits for a slot, uploads it again.
    failed: Option<Error>,
    /// The count of the events that can end a wait for a free upload slot:
    /// an upload end (Ok or an error), a panicked upload, a lost lease and a
    /// change of the close flag (`Core::closing`).
    /// It only goes up. It is read and changed under the `flight` lock; after
    /// a change the condvar `Core::slot` wakes all waiters, with the lock
    /// let go. A turn of the slot wait does not need it: the turn holds
    /// `flight` from its checks to its wait, so an event after a check wakes
    /// it. The count is for a caller that lets `flight` go between its look
    /// and its wait ([`Writer::wait_slot_event`], after a
    /// [`Writer::try_put`]): that caller reads the count before its try and
    /// sees each event since then.
    events: u64,
    /// The reservation of each kind of slot (index 0: the slots of the packs
    /// of many objects, 1: the large slots), if one is registered (see
    /// [`crate::SlotReservation`]). A put or a flush that is not its owner
    /// sees one slot fewer of that kind ([`Writer::slot_free`]). It ends at
    /// the release or the drop of the reservation and at
    /// [`Writer::set_closing`]; each end adds 1 to `events` and wakes the
    /// waiters.
    reserved: crate::reserve::Book,
}

/// A sealed pack that one thread uploads.
struct Job {
    _charge: Option<crate::tasks::Charge>,
    seq: u64,
    /// The number in the tail of `data`, when no try used it yet.
    num: Option<u64>,
    data: Arc<Vec<u8>>,
    entries: Arc<Vec<(ObjectId, Loc)>>,
}

/// How [`Writer::open_branch_with`] gets a branch that has a lease.
pub struct Take<'a> {
    /// What this open can prove about itself: the lease of a writer that was
    /// the same kernel and lock file is dead at once; one of the same machine
    /// and another boot is dead when the record does not change for one `renew`
    /// and one `poll`; any other lease is waited for until `expire`. `None`:
    /// no proof.
    pub alive: Option<&'a Alive>,
    /// Takes the branch at once. The old writer gets `LeaseLost`, and loses
    /// the data that no commit has. This holds for this call only: no other
    /// value of the store changes.
    pub force: bool,
    /// Gets the holder, the time waited and the most time, after each look.
    pub on_wait: &'a dyn Fn(WriterId, Duration, Duration),
    /// Gets the holder when `force` takes a branch that has a lease. Not
    /// called for a branch with no lease.
    pub on_force: &'a dyn Fn(WriterId),
    /// Gets the holder and the verdict when the lease proves that its writer
    /// is dead, before the branch is taken.
    pub on_dead: &'a dyn Fn(WriterId, Verdict),
}

impl Take<'static> {
    /// No force, no proof and no callback: a lease is waited for until
    /// `expire`.
    pub fn plain() -> Take<'static> {
        Take {
            alive: None,
            force: false,
            on_wait: &|_, _, _| {},
            on_force: &|_| {},
            on_dead: &|_, _| {},
        }
    }
}

/// The default of the most real time that one slice of the slot wait
/// blocks. So a waiter on the system clock reads the progress of the other
/// writers of the store at least once a second. It is equal to `WAKE` of
/// `chunk_store::sync`. A caller can inject another value for each writer
/// (see [`Writer::set_slot_wake`]).
pub(crate) const SLOT_WAKE: Duration = Duration::from_secs(1);

/// The state of one wait for a free upload slot: the stall over
/// `Store::progress` and the start of the hand-back (see [`crate::HandBack`]).
/// Both start at the first wait turn. They stay across the turns and across
/// a re-upload of a failed pack that the waiter runs. The value holds no
/// lock and no scope, so it can live across calls.
#[doc(hidden)]
#[derive(Default)]
pub struct SlotWait {
    stall: Option<Stall>,
    yield_from: Option<Duration>,
}

/// The state of the upload waits of one [`Writer::flush`] call (see
/// [`Writer::flush_turn`]): one stall for the whole call, from its first wait
/// turn, and the scope of the wait in slices while the call waits.
struct FlushWait<'s> {
    stall: Option<Stall>,
    scope: Option<SliceScope<'s>>,
    /// The start of the hand-back: the time of the first wait turn of the
    /// call (as [`SlotWait`]). It is read only after a stop.
    yield_from: Option<Duration>,
}

/// The result of [`Writer::try_put`], a put that never waits for a free
/// upload slot.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Put {
    /// The object is in the store (stored now, or it was there before).
    Stored(ObjectId),
    /// No upload slot of this kind is free (`large`: the large slots).
    /// Nothing was stored and nothing changed.
    NoSlot { large: bool },
}

/// A writer.
pub struct Writer {
    store: Store,
    id: WriterId,
    /// The key of the lease or of the branch.
    key: String,
    /// Lock order: `tag`, then `listing`, then `open`, then `flight` (of
    /// `core`), then the thread list of `uploads`, then `held`, then `state`
    /// (of `core`). A backend call runs with none of `open`,
    /// `flight` and `state` held. `held` is held only across the calls on the lease record itself
    /// (its swap, and its read after a swap with an unknown result): the record
    /// has one chain of versions. No other backend call (the tag of a publish)
    /// runs under `held`, so a renew never waits behind one (WR-01 of the
    /// Phase 41 review). `tag` is held across a whole publish of a tag: the
    /// lease has one `committing` slot.
    tag: Mutex<()>,
    /// Held from the read of the list of the head to the swap that names the
    /// new list (a commit, or the `committing` slot of a tag). So the head
    /// names each page that the new list shares with it until then (D-10,
    /// T-49-21), and no other commit of this writer moves the head between.
    listing: Mutex<()>,
    open: Mutex<Opens>,
    /// `flight`, `state` and the condvars, which the upload threads share.
    core: Arc<Core>,
    /// The upload threads of large packs ([`Tuning::background_uploads`]).
    uploads: Uploads,
    /// This is a batch writer (see [`Writer::wait_for_slots`]).
    slot_backpressure: AtomicBool,
    /// The turns in which a put or a flush waited for a free upload slot.
    slot_waits: AtomicU64,
    /// The puts that handed back in the slot wait (see [`crate::HandBack`]).
    slot_yields: AtomicU64,
    /// The most real time that one slice of the slot wait blocks, in
    /// nanoseconds (see [`Writer::set_slot_wake`]).
    slot_wake_ns: AtomicU64,
    held: Mutex<Held>,
    /// The journal lock of a branch writer (see [`crate::BranchLog`]). Row 1 of
    /// the liveness proof holds only while a live lease keeps its flock, so the
    /// writer keeps it as long as it lives.
    lock: Option<Arc<dyn std::any::Any + Send + Sync>>,
    /// The flock of the lock file that proves a lease with no journal lock
    /// (`Store::lease_home`). Kept while the writer lives; [`Writer::close`]
    /// removes the file after the record.
    own: Option<crate::liveness::LeaseLock>,
    /// The advisory dedup map of a lean writer ([`Writer::open_lean`]). It
    /// does not change after the open, so a put reads it with no lock.
    map: Option<DedupMap>,
    /// The base snapshots of a lean writer (D-9 of Phase 49): a put that the
    /// map does not find looks there. It holds no lock over a read.
    bases: Option<BaseLookup>,
    /// True while this writer is lazy: a branch open found a store index and
    /// read no pack table (`open_marked`). Its index of places then has what
    /// the writer put and loaded, and a miss is not proof that an object is
    /// absent: a read, a pin and a relocate go on to the store index and then
    /// to the full [`Writer::refresh`], which ends the lazy mode.
    lazy: AtomicBool,
    /// The store index of a lazy writer. The lock covers the handle only, and
    /// a lookup runs with no lock held. A newer manifest replaces the handle;
    /// the full refresh takes it away.
    sindex: Mutex<Option<Arc<StoreIndex>>>,
    /// The lookups that found a run of the store index gone or damaged.
    index_lost: AtomicU64,
    /// The deltas of the store index that commits and tags wrote.
    delta_writes: AtomicU64,
    /// The deltas that failed (counted; the commit went on).
    delta_errors: AtomicU64,
    /// The branch opens that found more delta keys than
    /// `Tuning::index_keys_max` and read all pack tables.
    index_full_opens: AtomicU64,
    /// The place of this writer in [`Store::siblings`]; dropped (it leaves
    /// the set) at the start of [`Writer::close`] or with the writer.
    sibling: Option<Member>,
}

/// A writer in a [`Siblings`] set. Dropping it removes the writer.
struct Member {
    set: Arc<Siblings>,
    core: std::sync::Weak<Core>,
}

impl Drop for Member {
    fn drop(&mut self) {
        self.set.leave(&self.core);
    }
}

/// The parts of a writer that an upload uses. The upload threads of large
/// packs ([`Tuning::background_uploads`], #709) share it with the writer, so
/// they need no `Writer`.
pub(crate) struct Core {
    store: Store,
    id: WriterId,
    flight: Mutex<Flight>,
    /// Tells that a sealed pack ended its upload, or failed, or that another
    /// event of `Flight::events` came.
    slot: Condvar,
    /// The lease of this writer is lost (`Held::lost`). The guard of `held`
    /// sets it when the `held` lock is let go (see [`Writer::held`]); a put
    /// that waits for a slot then ends with `LeaseLost`.
    lost: AtomicBool,
    /// The front of this writer closes (see [`Writer::set_closing`]): a put
    /// that waits for a slot ends with `Stopped`.
    closing: AtomicBool,
    /// Wakes an idle upload thread: a job is queued, or the threads stop. It
    /// is not on the store clock: an idle thread waits for work, not for time.
    work: Condvar,
    state: Mutex<State>,
    /// True when this writer writes a delta of the store index at each commit
    /// and tag (D12: the store had a manifest at the open, and
    /// `Tuning::store_index` is on). It does not change after the open.
    delta_on: AtomicBool,
    /// The entries of the packs that this writer stored since its last
    /// commit, for its next delta. Its lock is taken with no other lock held.
    delta: Mutex<DeltaLog>,
    /// For tests: runs on the upload thread right after the write of a pack
    /// returned, before the end of the upload is counted (the gap of #851).
    #[cfg(feature = "conformance")]
    after_write: Mutex<Option<AfterWrite>>,
}

/// A test hook of an upload (see `Writer::test_after_write`).
#[cfg(feature = "conformance")]
#[doc(hidden)]
pub type AfterWrite = Arc<dyn Fn() + Send + Sync>;

/// The upload threads of the one-entry packs of large objects
/// ([`Tuning::background_uploads`]): at most `large_slots()`, each
/// started when a queued pack finds no idle thread. Dropped (or
/// [`Uploads::stop`]): no thread takes a new job, each one ends its upload,
/// and all are joined.
struct Uploads {
    core: Arc<Core>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// The upload threads that live now.
    live: Arc<AtomicUsize>,
}

impl Uploads {
    /// Queues a sealed pack for the threads. The caller holds the lock
    /// of `fl`. Starts a thread when no idle thread is there and fewer than
    /// `large_slots()` live. Gives the job back when no thread can
    /// start and none lives: the caller uploads it itself.
    fn give(&self, job: Job, fl: &mut Flight) -> Option<Job> {
        fl.queue.push_back(job);
        let mut threads = lock(&self.threads);
        // A thread that ended is no thread for the queue.
        threads.retain(|t| !t.is_finished());
        if fl.queue.len() > fl.idle && threads.len() < self.core.store.t.large_slots() {
            let core = self.core.clone();
            let live = self.live.clone();
            live.fetch_add(1, Ordering::SeqCst);
            let started = std::thread::Builder::new().name("slicefs-upload".into()).spawn(move || {
                let _gone = Gone(&live);
                core.serve();
            });
            match started {
                Ok(h) => threads.push(h),
                Err(_) => {
                    self.live.fetch_sub(1, Ordering::SeqCst);
                    if threads.is_empty() {
                        return fl.queue.pop_back();
                    }
                }
            }
        }
        drop(threads);
        self.core.work.notify_all();
        None
    }

    /// Ends the threads: each one ends the upload that it runs, and takes no
    /// new job. A queued pack stays sealed; what no commit has goes with the
    /// writer. This wait has no stall limit ([`Tuning::slot_stall`] bounds
    /// only the waits for uploads to end): a backend call that never returns
    /// keeps it.
    fn stop(&self) {
        lock(&self.core.flight).stop = true;
        self.core.work.notify_all();
        let threads = std::mem::take(&mut *lock(&self.threads));
        for t in threads {
            // A thread that panicked has ended too.
            let _ = t.join();
        }
    }
}

impl Drop for Uploads {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Ends an upload whose write panicked (a backend client, an `expect`) as a
/// failed upload (WR-01 of the phase 57 review): the pack is no longer busy,
/// an upload thread keeps an error in `Flight::failed`, and the waiters wake.
/// Without it the pack stays busy for ever: each flush, commit and unmount
/// waits for it until the stall limit and then gives `Busy`.
/// It does nothing when the upload ends with no panic. `counted` is set when
/// `Core::upload` counted its end: then a later unwind of the thread, which
/// has no link to this upload, must not count the end again.
struct Unwound<'a> {
    core: &'a Core,
    seq: u64,
    background: bool,
    counted: std::cell::Cell<bool>,
}

impl Drop for Unwound<'_> {
    fn drop(&mut self) {
        // `panicking` is true for any unwind of the thread. The end counted
        // already when `Core::upload` reached its block: nothing to do then.
        if !std::thread::panicking() || self.counted.get() {
            return;
        }
        let mut fl = lock(&self.core.flight);
        if let Some(s) = fl.packs.iter_mut().find(|s| s.seq == self.seq) {
            s.busy = false;
            s.num = None;
        }
        if self.background && fl.failed.is_none() {
            fl.failed = Some(Error::Store(storage::StoreError::with(ErrorKind::Io, "upload", "the upload of a pack panicked")));
        }
        // A panicked upload is an error end. `Core::upload` did not reach its
        // block, so this end counts once.
        self.core.store.progress.fetch_add(1, Ordering::Release);
        fl.events = fl.events.wrapping_add(1);
        drop(fl);
        self.core.slot.notify_all();
    }
}

/// Counts an upload thread down when it ends, on each path.
struct Gone<'a>(&'a AtomicUsize);

impl Drop for Gone<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Places for Writer {
    fn place(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>> {
        match self.local_place(id)? {
            Some(found) => Ok(Some(found)),
            None if self.lazy.load(Ordering::Relaxed) => self.resolve(id),
            None => Ok(None),
        }
    }

    fn relocate(&self, gone: &[PackName]) -> Result<bool> {
        // The collector may have moved them. A lazy writer follows the
        // moved/ records to the packs that have the objects now, and reads
        // their tables. When no record answers, the list shows the new packs.
        if self.lazy.load(Ordering::Relaxed) {
            if self.follow_moved(gone)? {
                return Ok(true);
            }
            // No record answers: a round after the open can have a new index
            // (one LIST of its keys). Then the list of all packs.
            self.newer_index()?;
        }
        self.refresh()?;
        Ok(true)
    }

    fn lost(&self, id: &ObjectId) -> Error {
        Error::Missing(*id)
    }

    /// #719: the index first (a put can have stored a new copy), then one new
    /// list of all packs, whose index skips the bad copies. The new index
    /// stays, so later reads go to the good copies.
    fn others(&self, ids: &[ObjectId]) -> Result<Vec<Option<(PackName, Loc)>>> {
        let look = |ids: &[ObjectId]| -> Result<Vec<Option<(PackName, Loc)>>> {
            let st = self.state();
            let mut found = Vec::new();
            for id in ids {
                let at = st.index.find(id)?.map(|l| (st.packs[l.pack as usize], l));
                found.push(at.filter(|(p, _)| !self.store.bad.has(id, &p.key)));
            }
            Ok(found)
        };
        let found = look(ids)?;
        if found.iter().all(Option::is_some) {
            return Ok(found);
        }
        self.refresh()?;
        look(ids)
    }
}

/// A stream that is being written: a commit of another thread keeps what it
/// put.
pub struct Stream<'a> {
    w: &'a Writer,
    generation: u64,
}

impl Drop for Stream<'_> {
    fn drop(&mut self) {
        let mut st = self.w.state();
        if let Some(n) = st.streams.get_mut(&self.generation) {
            *n -= 1;
            if *n == 0 {
                st.streams.remove(&self.generation);
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The lock of [`Writer::held`] (see [`Writer::held`]). It derefs to
/// `Held`. Its drop lets the `held` lock go first. Then, when `Held::lost`
/// is set and `Core::lost` was not set yet, it sets `Core::lost` and wakes
/// the puts that wait for a slot (`Core::wake_slot_waiters`). The wake takes
/// `flight`, which comes before `held` in the lock order, so it runs only
/// after `held` is free. No guard is dropped while the same thread holds
/// `open`, `flight`, the thread list of `uploads` or `state`.
struct HeldGuard<'a> {
    guard: Option<MutexGuard<'a, Held>>,
    core: &'a Core,
}

impl std::ops::Deref for HeldGuard<'_> {
    type Target = Held;
    fn deref(&self) -> &Held {
        self.guard.as_ref().expect("the held lock lives until the drop of its guard")
    }
}

impl std::ops::DerefMut for HeldGuard<'_> {
    fn deref_mut(&mut self) -> &mut Held {
        self.guard.as_mut().expect("the held lock lives until the drop of its guard")
    }
}

impl Drop for HeldGuard<'_> {
    fn drop(&mut self) {
        let lost = self.guard.as_ref().is_some_and(|h| h.lost);
        drop(self.guard.take());
        if lost && !self.core.lost.swap(true, Ordering::SeqCst) {
            self.core.wake_slot_waiters();
        }
    }
}

/// The packs that a snapshot build of a held commit holds (`State::adopted`):
/// the writer saves them until the guard is dropped, on each path. The
/// caller holds `tag`, so one build at a time has them.
struct Adopting<'a> {
    w: &'a Writer,
}

impl Drop for Adopting<'_> {
    fn drop(&mut self) {
        self.w.state().adopted.clear();
    }
}

/// The change of a commit to the list of the head (D-10): the packs that
/// come in and the packs that go, each in rising order of the key.
struct Delta {
    added: Vec<PackName>,
    removed: Vec<PackName>,
}

/// The number of a snapshot object in the in-flight set of its writer
/// (`State::writing`): the floor rule of the collector keeps the object while
/// it is there. It leaves the set on drop, on each path.
struct InFlight<'a> {
    w: &'a Writer,
    num: u64,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.w.state().writing.remove(&self.num);
    }
}

impl State {
    /// The packs that must stay when the collector has condemned them.
    fn saved(&self, keep: u64) -> Vec<PackName> {
        let hit = |p: &PackName| self.hits.range(keep..).any(|(_, h)| h.contains(p));
        let own = |p: &PackName| self.own_of(p).is_some_and(|o| o.0 >= keep);
        let held = |p: &PackName| self.adopted.contains(p);
        let all = self.condemned.iter().filter(|p| hit(p) || own(p) || held(p));
        all.copied().collect()
    }

    /// Holds a pack for the snapshot build of a held commit (#531), as a hit
    /// notes its pack. False when a round named the pack (condemned or
    /// doomed) in the state that the list `list` read, or later, and this
    /// writer did not note it before: then the round does not wait for this
    /// writer, and a save can come too late.
    fn hold_pack(&mut self, pack: PackName, list: u64) -> bool {
        let named = self.excluded.get(&pack).is_some_and(|seen| *seen >= list);
        if named && !self.noted(&pack) && !self.adopted.contains(&pack) {
            return false;
        }
        self.adopted.insert(pack);
        true
    }

    /// The generation of an own pack, and its name.
    fn own_of(&self, pack: &PackName) -> Option<&(u64, PackName)> {
        let num = self.own_nums.get(&pack.key)?;
        self.own.get(num).filter(|o| o.1 == *pack)
    }

    /// The first own pack that can have unpublished data.
    fn floor(&self, keep: u64) -> u64 {
        let kept = self.own.iter().find(|(_, o)| o.0 >= keep);
        let first = [kept.map(|(n, _)| *n), self.writing.first().copied()];
        first.into_iter().flatten().fold(self.next, u64::min)
    }

    /// The first generation that needs protection when `cut` was the last one
    /// of a commit.
    fn keep_from(&self, cut: u64) -> u64 {
        let stream = self.streams.keys().next().copied();
        stream.unwrap_or(u64::MAX).min(cut + 1)
    }

    /// Notes what the collector says.
    fn see(&mut self, gc: &Gc) {
        // A renewal that read before another one must not go back.
        if gc.seq < self.gc_seq {
            return;
        }
        self.gc_seq = gc.seq;
        let now = self.lists;
        for p in gc.condemned.iter().chain(&gc.doomed) {
            self.excluded.insert(*p, now);
        }
        self.round = gc.round;
        self.condemned = gc.condemned.iter().copied().collect();
    }

    /// The object is there for a commit of this writer. Notes the hit.
    ///
    /// #719: a copy that is known to be bad gives no hit to a put (`any`
    /// false): the put then stores a new copy, and [`State::add`] makes the
    /// new copy the place of the object. A pin (`any` true) takes it: the
    /// object is in the store, and a change of a file with a bad chunk must
    /// not fail. With no bad copy, the check is one load of an integer.
    fn hit(&mut self, id: &ObjectId, any: bool) -> Result<bool> {
        if self.fresh.contains(id) {
            return Ok(true);
        }
        let Some(l) = self.index.find(id)? else {
            return Ok(false);
        };
        let pack = self.packs[l.pack as usize];
        if !any && self.bad.has(id, &pack.key) {
            return Ok(false);
        }
        // A pack with a hit that still counts is saved in each round.
        if self.excluded.contains_key(&pack) && !self.noted(&pack) {
            return Ok(false);
        }
        self.hits.entry(self.generation).or_default().insert(pack);
        Ok(true)
    }

    /// The pack has data of this writer that no commit covers.
    fn noted(&self, pack: &PackName) -> bool {
        let hits = self.hits.range(self.keep..);
        let own = self.own_of(pack).is_some_and(|o| o.0 >= self.keep);
        hits.into_iter().any(|(_, h)| h.contains(pack)) || own
    }

    /// Adds a pack to the index. A bad copy (#719) is the place of its
    /// object only when the index has no other place.
    fn add(&mut self, name: PackName, entries: &[(ObjectId, Loc)]) -> Result<()> {
        let pack = self.packs.len() as u64;
        self.packs.push(name);
        for (id, l) in entries {
            if !self.bad.has(id, &name.key) || self.index.find(id)?.is_none() {
                self.index.add(*id, Loc { pack, ..*l })?;
            }
        }
        Ok(())
    }
}

impl Writer {
    /// A writer of tags. It reads the tables of all packs, to find hits.
    pub fn open(store: &Store) -> Result<Writer> {
        let id = WriterId(store.random()?);
        let (own, alive) = store.lease_proof(id).unzip();
        let lease = Lease {
            id,
            alive,
            ..Lease::default()
        };
        let key = id.to_string();
        let version = swap_sure(&*store.values, Space::Lease, &key, None, &lease.to_bytes())?;
        let mut w = Self::new(store, id, key, lease, Place::Lease, version);
        w.own = own;
        // Only after the lease is there: see A7 of the protocol.
        w.refresh()?;
        // D12: a store with a manifest gets the deltas of the tags of this
        // writer too (one LIST of the manifest key).
        if store.t.store_index && crate::store_index::has_manifest(store)? {
            w.core.delta_on.store(true, Ordering::Relaxed);
        }
        Ok(w)
    }

    /// A writer of tags that looks for no hits: it reads no table of a pack, so
    /// it costs a lease and nothing that grows with the store. It can publish
    /// a tag of a held commit ([`Writer::publish_from`]); a writer that puts
    /// objects uses [`Writer::open`] (it finds the hits of the packs).
    pub fn open_bare(store: &Store) -> Result<Writer> {
        let id = WriterId(store.random()?);
        let (own, alive) = store.lease_proof(id).unzip();
        let lease = Lease {
            id,
            alive,
            ..Lease::default()
        };
        let key = id.to_string();
        let new = lease.to_bytes();
        let version = swap_sure(&*store.values, Space::Lease, &key, None, &new)?;
        let mut w = Self::new(store, id, key, lease, Place::Lease, version);
        w.own = own;
        Ok(w)
    }

    /// A writer of tags that reads no table of a pack at its open, as
    /// [`Writer::open_bare`], but finds the small objects of recent snapshots
    /// (OBJ-03, D-11). The caller gives the snapshot objects, newest first;
    /// the first [`Tuning::dedup_snapshots`] of them make an advisory map of
    /// at most [`Tuning::dedup_map_bytes`] (see [`DedupMap`]).
    ///
    /// A put that its index does not find asks the map. At the first hit in a
    /// pack, the writer reads the table of that pack one time, with no lock
    /// held, and adds it to its index: so the pack is there after the lease
    /// (A7). The hit then has the rules of each hit: a pack that the
    /// collector condemned or doomed gives no hit unless this writer noted it,
    /// and the pack of a hit is kept by the lease and the commit.
    ///
    /// A miss of the map looks the object up in the location tables of all
    /// `snaps` (D-9 of Phase 49, see [`BaseLookup`]): so objects of every
    /// size are found, one page of a table at a time. A found pack goes the
    /// same way as a pack of the map. A miss there too stores the object, as
    /// a put of a new object does.
    pub fn open_lean(store: &Store, snaps: &[SnapName]) -> Result<Writer> {
        let mut w = Self::open_bare(store)?;
        // D12, as `Writer::open` (WR-02 of the phase 57 review): `slicefs
        // seed` writes its tag with this writer, and a store with a manifest
        // gets the delta of that tag (one LIST of the manifest key), so a
        // branch of the tag opens lazy and finds the seeded objects.
        if store.t.store_index && crate::store_index::has_manifest(store)? {
            w.core.delta_on.store(true, Ordering::Relaxed);
        }
        // #719: the bad copies that scrub recorded: a hit of the map skips them.
        store.load_bad_copies()?;
        // Only after the lease is there: the lease, then `gc/state`, then the
        // packs (A7). The snapshot objects name the packs here.
        if let Some((gc, _)) = store.gc_state()? {
            w.state().see(&gc);
        }
        // One open of each base: the map reads the same copy.
        let bases = BaseLookup::open(store, snaps, &store.t)?;
        w.map = Some(DedupMap::of_bases(&bases, &store.t)?);
        w.bases = Some(bases);
        Ok(w)
    }

    /// The base snapshots of a lean writer and their counts (reads of the
    /// backend, bases that did not read, lookups that found a pack); `None`
    /// for another writer.
    pub fn base_lookup(&self) -> Option<&BaseLookup> {
        self.bases.as_ref()
    }

    /// The writer of a branch, which it makes when it is not there. Waits for
    /// the time of `expire` when another writer has it: BranchBusy when that
    /// one is alive, else this one takes over.
    ///
    /// `before` gets the last writer of the branch and the id of the new one,
    /// before the branch is taken. See [`crate::BranchLog`].
    pub fn open_branch(
        store: &Store,
        name: &str,
        before: &mut dyn FnMut(WriterId, WriterId) -> Result<()>,
    ) -> Result<Writer> {
        Self::open_branch_with(store, name, before, &Take::plain())
    }

    /// Like [`Writer::open_branch`], with the rules of `take` for a branch that
    /// has a lease.
    pub fn open_branch_with(
        store: &Store,
        name: &str,
        before: &mut dyn FnMut(WriterId, WriterId) -> Result<()>,
        take: &Take,
    ) -> Result<Writer> {
        let key = key_of(name)?;
        let id = WriterId(store.random()?);
        Self::open_marked(store, key.clone(), id, take.alive, |alive| {
            Self::take_branch(store, &key, id, before, &Take { alive, ..*take })
        })
    }

    /// Like [`Writer::open_branch`] for a name that is free: the first head of
    /// the new branch has `root`, `kind` and `note`, and the packs of the
    /// commit that `from` holds. The reader must keep its hold until this
    /// call has returned; then the collector keeps the packs, see the protocol.
    /// BadInput when `from` has no live hold, Missing when `root` is in none
    /// of its packs, NameTaken when the branch is there. `take` is for the
    /// signature of [`Writer::open_branch_with`]: a new name has no lease, and
    /// the new lease has the proof of `take`.
    #[allow(
        clippy::too_many_arguments,
        reason = "the call of open_branch_with, with the source of the first head"
    )]
    pub fn open_branch_from(
        store: &Store,
        name: &str,
        from: &Reader,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        before: &mut dyn FnMut(WriterId, WriterId) -> Result<()>,
        take: &Take,
    ) -> Result<Writer> {
        let key = key_of(name)?;
        let first = Self::adopted(store, from, root, kind, note)?;
        let id = WriterId(store.random()?);
        Self::open_marked(store, key.clone(), id, take.alive, |alive| {
            Self::create_branch(store, &key, id, Some(&first), alive, before)
        })
    }

    /// Makes a new branch with no commit and its writer. The name must have no
    /// record at all: a branch that is there (free or not) or a deleted name
    /// gives NameTaken, in the same swap that makes the branch, so two callers
    /// cannot both make it. `before` is as in [`Writer::open_branch`].
    pub fn open_branch_new(
        store: &Store,
        name: &str,
        before: &mut dyn FnMut(WriterId, WriterId) -> Result<()>,
    ) -> Result<Writer> {
        let key = key_of(name)?;
        let id = WriterId(store.random()?);
        Self::open_marked(store, key.clone(), id, None, |alive| {
            Self::create_branch(store, &key, id, None, alive, before)
        })
    }

    /// Takes the branch with a marker under the own id, and makes the writer.
    /// `given` is the proof of the caller (a journal lock); with none, the
    /// marker and the lease get the proof of a lock file of the lease
    /// (`Store::lease_home`). `taken` gets the proof of the lease.
    fn open_marked(
        store: &Store,
        key: String,
        id: WriterId,
        given: Option<&Alive>,
        taken: impl FnOnce(Option<&Alive>) -> Result<(Branch, Version)>,
    ) -> Result<Writer> {
        let (own, alive) = match given {
            Some(a) => (None, Some(a.clone())),
            None => store.lease_proof(id).unzip(),
        };
        // A marker under the own id: a collector that reads the lease of a
        // writer of packs finds the branch, also when no list shows it.
        let marker = Lease {
            id,
            branch: Some(key.clone()),
            alive: alive.clone(),
            ..Lease::default()
        };
        let values = &*store.values;
        swap_sure(
            values,
            Space::Lease,
            &id.to_string(),
            None,
            &marker.to_bytes(),
        )?;
        let (record, version) = match taken(alive.as_ref()) {
            Ok(t) => t,
            Err(e) => {
                // It ends by itself when this fails too.
                if store.again(|| values.remove(Space::Lease, &id.to_string())).is_ok()
                    && let Some(own) = own
                {
                    own.remove();
                }
                return Err(e);
            }
        };
        let lease = record.lease.clone().unwrap_or_default();
        // The list of the head is not read: a commit merges with it (D-10).
        let place = Place::Branch(record);
        let mut w = Self::new(store, id, key, lease, place, version);
        w.own = own;
        w.open_state()?;
        Ok(w)
    }

    /// The first state of a branch writer, after its lease is there (A7): with
    /// a store index, `gc/state` and no pack table (a lazy writer); without
    /// one, the full [`Writer::refresh`] as always. A manifest that does not
    /// read is no manifest. With `Tuning::store_index` off the index is not
    /// read (no LIST). A store with more delta keys than
    /// `Tuning::index_keys_max` gets the full refresh too (counted). A writer
    /// that found a manifest writes its deltas (D12), also after a full
    /// refresh.
    fn open_state(&self) -> Result<()> {
        if !self.store.t.store_index {
            return self.refresh();
        }
        let index = match StoreIndex::open_capped(&self.store, IndexCfg::of(&self.store.t))? {
            Opened::Absent => return self.refresh(),
            Opened::TooManyDeltas => {
                self.core.delta_on.store(true, Ordering::Relaxed);
                self.index_full_opens.fetch_add(1, Ordering::Relaxed);
                crate::collect::schedule_index_maintenance(&self.store, usize::MAX, 0);
                return self.refresh();
            }
            Opened::Index(index) => *index,
        };
        self.core.delta_on.store(true, Ordering::Relaxed);
        // #719: the bad copies that scrub recorded (one LIST), so a copy that
        // the index names and that is known bad gives no hit to a put.
        self.store.load_bad_copies()?;
        if let Some((gc, _)) = self.store.gc_state()? {
            self.state().see(&gc);
        }
        let deltas = index.deltas();
        *lock(&self.sindex) = Some(Arc::new(index));
        self.lazy.store(true, Ordering::Relaxed);
        crate::collect::schedule_index_maintenance(&self.store, deltas, 0);
        Ok(())
    }

    /// The commit of a fork or an adopt: the one that the held reader has, with
    /// another root.
    fn adopted(
        store: &Store,
        from: &Reader,
        root: ObjectId,
        kind: u8,
        note: &[u8],
    ) -> Result<Commit> {
        if !from.holds()? {
            return Err(bad("a fork or an adopt needs a reader with a live hold"));
        }
        if !from.has(&root)? {
            return Err(Error::Missing(root));
        }
        Ok(Commit {
            mark: store.random()?,
            number: 1,
            root,
            kind,
            note: note.to_vec(),
            cover: None,
            snap: None,
            // The list of the source (D-10), or its snapshot object, whose
            // dictionary is its list: no copy of the list.
            list: list_of(from.commit()),
        })
    }

    /// Makes a branch that is not there, with its first head and its lease in
    /// one swap.
    fn create_branch(
        store: &Store,
        key: &str,
        id: WriterId,
        first: Option<&Commit>,
        alive: Option<&Alive>,
        before: &mut dyn FnMut(WriterId, WriterId) -> Result<()>,
    ) -> Result<(Branch, Version)> {
        if store.get_branch(key)?.is_some() {
            return Err(Error::NameTaken);
        }
        before(Branch::default().last, id)?;
        let new = Branch {
            last: id,
            lease: Some(Lease {
                id,
                alive: alive.cloned(),
                ..Lease::default()
            }),
            head: first.cloned(),
            marks: first.map(|c| c.mark).into_iter().collect(),
        };
        match swap_sure(&*store.values, Space::Branch, key, None, &new.to_bytes()) {
            Ok(v) => Ok((new, v)),
            Err(e) if e.kind == ErrorKind::CasConflict => Err(Error::NameTaken),
            Err(e) => Err(e.into()),
        }
    }

    fn take_branch(
        store: &Store,
        key: &str,
        id: WriterId,
        before: &mut dyn FnMut(WriterId, WriterId) -> Result<()>,
        take: &Take,
    ) -> Result<(Branch, Version)> {
        let key = key.to_string();
        let taken = loop {
            let (old, version) = match store.get_branch(&key)? {
                None => (Branch::default(), None),
                Some((None, _)) => return Err(Error::NameTaken),
                Some((Some(b), v)) => (b, Some(v)),
            };
            if let Some(l) = &old.lease {
                let v = version.as_ref().expect("a lease has a version");
                if take.force {
                    (take.on_force)(l.id);
                } else {
                    let item = Item {
                        key: &key,
                        version: v,
                        lease: l,
                        alive: take.alive,
                    };
                    let seen = |_: usize, waited: Duration, most: Duration| (take.on_wait)(l.id, waited, most);
                    match proven_dead(store, &[item], &seen)?.remove(0) {
                        Proven::Dead(verdict) => (take.on_dead)(l.id, verdict),
                        Proven::Live => return Err(Error::BranchBusy),
                        // No proof: a writer that does not renew for `expire` is dead.
                        Proven::Unknown => {
                            let most = store.t.expire;
                            if !dead(store, Space::Branch, &key, v, most, &|waited| {
                                (take.on_wait)(l.id, waited, most);
                            })? {
                                return Err(Error::BranchBusy);
                            }
                        }
                    }
                }
                finish_tag(store, l)?;
            }
            before(old.last, id)?;
            // The writer that this one takes the branch from, when it is dead.
            let gone = old.lease.as_ref().filter(|_| !take.force).map(|l| l.id);
            let lease = Lease {
                id,
                alive: take.alive.cloned(),
                ..Lease::default()
            };
            let new = Branch {
                last: id,
                lease: Some(lease),
                ..old
            };
            let swap = swap_sure(
                &*store.values,
                Space::Branch,
                &key,
                version.as_ref(),
                &new.to_bytes(),
            );
            match swap {
                Ok(v) => {
                    if let Some(gone) = gone {
                        drop_marker(store, gone);
                    }
                    break (new, v);
                }
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                Err(e) => return Err(e.into()),
            }
        };
        Ok(taken)
    }

    fn new(
        store: &Store,
        id: WriterId,
        key: String,
        lease: Lease,
        place: Place,
        version: Version,
    ) -> Writer {
        let core = Arc::new(Core {
            store: store.clone(),
            id,
            flight: Mutex::default(),
            slot: Condvar::new(),
            lost: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            work: Condvar::new(),
            state: Mutex::new(State {
                bad: store.bad.clone(),
                index: new_index(store),
                packs: Vec::new(),
                excluded: HashMap::new(),
                lists: 0,
                gc_seq: 0,
                round: 0,
                condemned: HashSet::new(),
                generation: 1,
                hits: BTreeMap::new(),
                keep: 0,
                own: BTreeMap::new(),
                own_nums: HashMap::new(),
                streams: BTreeMap::new(),
                next: 0,
                writing: BTreeSet::new(),
                fresh: HashSet::new(),
                outside: (None, HashSet::new()),
                list_peak: 0,
                mapped: HashMap::new(),
                adopted: BTreeSet::new(),
            }),
            delta_on: AtomicBool::new(false),
            delta: Mutex::default(),
            #[cfg(feature = "conformance")]
            after_write: Mutex::new(None),
        });
        let uploads = Uploads {
            core: core.clone(),
            threads: Mutex::default(),
            live: Arc::default(),
        };
        let sibling = store.siblings.as_ref().map(|set| {
            set.join(&core);
            Member { set: Arc::clone(set), core: Arc::downgrade(&core) }
        });
        Writer {
            store: store.clone(),
            id,
            key,
            tag: Mutex::default(),
            listing: Mutex::default(),
            open: Mutex::default(),
            core,
            uploads,
            slot_backpressure: AtomicBool::new(false),
            slot_waits: AtomicU64::new(0),
            slot_yields: AtomicU64::new(0),
            slot_wake_ns: AtomicU64::new(SLOT_WAKE.as_nanos() as u64),
            held: Mutex::new(Held {
                lease,
                place,
                version,
                lost: false,
                unsure: false,
                pending: None,
            }),
            lock: None,
            own: None,
            map: None,
            bases: None,
            lazy: AtomicBool::new(false),
            sindex: Mutex::new(None),
            index_lost: AtomicU64::new(0),
            delta_writes: AtomicU64::new(0),
            delta_errors: AtomicU64::new(0),
            index_full_opens: AtomicU64::new(0),
            sibling,
        }
    }

    /// Keeps the journal lock until this writer is dropped.
    pub(crate) fn keep_lock(&mut self, lock: Arc<dyn std::any::Any + Send + Sync>) {
        self.lock = Some(lock);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.core.state)
    }

    /// The lock of `held`. Each lock of `held` goes through this guard: `sync`
    /// and `swap` set `Held::lost`, and their callers return early with `?`,
    /// so only the drop of a guard sees each exit. See [`HeldGuard`].
    fn held(&self) -> HeldGuard<'_> {
        HeldGuard { guard: Some(lock(&self.held)), core: &self.core }
    }

    /// The id of this writer.
    pub fn id(&self) -> WriterId {
        self.id
    }

    /// The head of the branch that this writer has.
    pub fn head(&self) -> Option<Commit> {
        match &self.held().place {
            Place::Branch(b) => b.head.clone(),
            Place::Lease => None,
        }
    }

    /// Lists all packs again and reads their tables: a cost that grows with
    /// the packs of the store. It ends the lazy mode of a branch writer.
    /// Its callers: [`Writer::open`] (a writer of tags reads all tables at
    /// its open), the open of a branch writer when the store has no index
    /// that it can use (no manifest, `Tuning::store_index` off, or more
    /// delta keys than `Tuning::index_keys_max`), and the last step of the
    /// resolve of a lazy writer, after the store index and a newer manifest
    /// did not answer: in [`Writer::pin`] (and so in each commit, which pins
    /// its root, and in `put_node`, which pins each link), in a read of an
    /// object that this writer has no place for, and in `relocate` (after
    /// the `moved/` records). No code calls it from time to time.
    pub fn refresh(&self) -> Result<()> {
        // #719: the bad copies that scrub recorded, before the index is built,
        // so the build and the hits skip them.
        self.store.load_bad_copies()?;
        let list = {
            let mut st = self.state();
            st.lists += 1;
            st.lists
        };
        let gc = self.store.gc_state()?.map_or(Gc::default(), |(g, _)| g);
        let mut names = Vec::new();
        self.store.packs.each(&mut |l: Listed| {
            // What is not durable for sure gives no hit, see `SharedDir`.
            if l.sure {
                names.push(l.name);
            }
            Ok(())
        })?;
        // An object can have a copy in a pack that stays.
        {
            let st = self.state();
            let named: HashSet<&PackName> = gc.condemned.iter().chain(&gc.doomed).collect();
            names.retain(|n| !named.contains(n) || st.noted(n));
        }
        let mut index = new_index(&self.store);
        let mut packs: Vec<PackName> = Vec::new();
        let bad = &self.store.bad;
        // #719: the bad copies, added after the pass where no other copy is.
        let mut skipped = Vec::new();
        self.store.tables(&names, &mut |name, table| {
            // A pack that does not read gives no hits.
            for (id, l) in table.map(|t| t.entries).unwrap_or_default() {
                let l = Loc { pack: packs.len() as u64, ..l };
                if bad.has(&id, &name.key) {
                    skipped.push((id, l));
                } else {
                    index.add(id, l)?;
                }
            }
            packs.push(name);
            Ok(())
        })?;
        let mut st = self.state();
        // Own packs that came during the list.
        let late: Vec<PackName> = st.own.values().map(|o| o.1).collect();
        for p in late {
            if !packs.contains(&p) {
                for (id, l) in self.store.table(p)?.map(|t| t.entries).unwrap_or_default() {
                    let l = Loc { pack: packs.len() as u64, ..l };
                    if bad.has(&id, &p.key) {
                        skipped.push((id, l));
                    } else {
                        index.add(id, l)?;
                    }
                }
                packs.push(p);
            }
        }
        add_bad(&mut index, skipped)?;
        // The packs that a later answer of the collector named stay out.
        st.excluded.retain(|_, seen| *seen >= list);
        for p in gc.condemned.iter().chain(&gc.doomed) {
            st.excluded.insert(*p, list);
        }
        st.index = index;
        st.packs = packs;
        // The index has no table that the map added.
        st.mapped.clear();
        // The index of places has all packs now: the writer is not lazy.
        self.lazy.store(false, Ordering::Relaxed);
        *lock(&self.sindex) = None;
        Ok(())
    }

    /// Starts a stream: what is put until the end of it stays also when another
    /// thread commits.
    pub fn stream(&self) -> Stream<'_> {
        let mut st = self.state();
        let generation = st.generation;
        *st.streams.entry(generation).or_default() += 1;
        Stream {
            w: self,
            generation,
        }
    }

    /// The hash of the store of this writer.
    pub fn hasher(&self) -> &'static dyn ObjectHasher {
        self.store.hasher
    }

    /// From now on, this is a batch writer (a seed): a full set of slots is
    /// backpressure, not an error. A put that needs a free upload slot waits
    /// while uploads of the store end, and gives [`crate::Error::Busy`] only
    /// when no upload of the store ends for [`Tuning::slot_stall`]. When an
    /// upload of this writer fails, the put uploads the failed pack again
    /// itself.
    pub fn wait_for_slots(&self) {
        self.slot_backpressure.store(true, Ordering::Relaxed);
    }

    /// The turns in which a put or a flush of this writer waited for a free
    /// upload slot (for tests and counts).
    pub fn slot_waits(&self) -> u64 {
        self.slot_waits.load(Ordering::Relaxed)
    }

    /// The puts of this writer that handed back in the wait for a free
    /// upload slot (see [`crate::HandBack`]), for tests.
    #[doc(hidden)]
    pub fn slot_yields(&self) -> u64 {
        self.slot_yields.load(Ordering::Relaxed)
    }

    /// Sets the most real time that one slice of the slot wait of this
    /// writer blocks (default 1 s). A caller injects it, for tests: a tiny
    /// cap or a cap of hours, so a test needs no real slice of 1 s.
    /// Production keeps the default.
    #[doc(hidden)]
    pub fn set_slot_wake(&self, cap: Duration) {
        self.slot_wake_ns.store(u64::try_from(cap.as_nanos()).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// Sets or clears the close flag of the front of this writer, and wakes
    /// each put that waits for a free upload slot. While the flag is set, such
    /// a put ends with `Stopped`, so it lets its lock of the front go and the
    /// close does not wait behind it. A put that does not wait is not
    /// changed, and `flush` does not read the flag. The front sets it before
    /// the flush of its close, and clears it when that flush fails: the
    /// writer stays usable after a failed close.
    #[doc(hidden)]
    pub fn set_closing(&self, on: bool) {
        self.core.closing.store(on, Ordering::SeqCst);
        // A closing front keeps no slot for a reservation: its owner gets
        // `Stopped` as each other put does.
        if on {
            lock(&self.core.flight).reserved.clear();
        }
        self.core.wake_slot_waiters();
    }

    /// The count of the events that can end a wait for a free upload slot
    /// (`Flight::events`): an upload end (Ok or an error), a panicked upload,
    /// a lost lease and a change of the close flag. It only goes up. For tests, and for a caller that
    /// waits for the next event.
    #[doc(hidden)]
    pub fn slot_events(&self) -> u64 {
        lock(&self.core.flight).events
    }

    /// The most real time that one slice of the slot wait of this writer
    /// blocks (see [`Writer::set_slot_wake`]).
    #[doc(hidden)]
    pub fn slot_wake(&self) -> Duration {
        Duration::from_nanos(self.slot_wake_ns.load(Ordering::Relaxed))
    }

    /// Reads the number of upload threads of this writer that live now
    /// ([`Tuning::background_uploads`]). The reader works also after the
    /// writer closed or dropped: then it gives 0 (for tests and counts).
    pub fn upload_threads(&self) -> impl Fn() -> usize + Send + Sync + 'static {
        let live = self.uploads.live.clone();
        move || live.load(Ordering::SeqCst)
    }

    /// Stores an object. It is durable after a publish or a commit. Its raw
    /// size sets the kind of pack that it goes to (see
    /// [`Tuning::small_object_max`] and [`Tuning::large_object_min`]).
    pub fn put(&self, data: &[u8]) -> Result<ObjectId> {
        self.put_as(data, false)
    }

    /// Store contiguous, already cut chunks. Only the hashes and compression
    /// run on helpers. The writer owns all protected hits and pack changes.
    pub fn put_chunks(&self, block: Arc<Vec<u8>>, ranges: &[Range<usize>]) -> Result<Vec<ObjectId>> {
        if ranges.is_empty() || ranges.len() > 32 || ranges.iter().any(|r| r.is_empty() || r.end > block.len()
            || r.len() > self.store.t.max_object || r.len() > 256 << 10)
            || ranges.windows(2).any(|rs| rs[0].end != rs[1].start)
        {
            return Err(bad("invalid chunk batch"));
        }
        let serial = || ranges.iter().map(|r| self.put(&block[r.clone()])).collect::<Result<Vec<_>>>();
        let bytes = ranges.last().unwrap().end - ranges[0].start;
        if bytes > 512 << 10 || !crate::tasks::enabled() || ranges.len() < 2 {
            return serial();
        }
        // The block stays owned by FileWriter. Charge its full capacity
        // conservatively, plus scratch and compressed results, before dispatch.
        let Some(_batch) = crate::tasks::reserve(block.capacity().saturating_add(3 * bytes + 8192)) else {
            return serial();
        };
        self.check_tuning()?;
        let mid = ranges.len() / 2;
        let input = block.clone();
        let second = ranges[mid..].to_vec();
        let hasher = self.store.hasher;
        let Some(hash) = crate::tasks::CPU.submit(4096, move || {
            second.iter().map(|r| hasher.id(&input[r.clone()])).collect::<Vec<_>>()
        }) else { return serial() };
        let mut ids: Vec<_> = ranges[..mid].iter().map(|r| hasher.id(&block[r.clone()])).collect();
        ids.extend(hash.take().0);
        let mut misses = Vec::new();
        let mut order: Vec<_> = (0..ids.len()).collect();
        // A batch already in hand can share index shards and cached pages.
        // Never wait for a future request to enlarge it. Only the advisory
        // lookups are reordered; protected hits still pass State::hit and
        // the misses are accepted into packs in original stream order.
        if self.store_index().is_some() {
            order.sort_unstable_by_key(|&i| ids[i]);
        }
        // Keep speculative reads independent of writer state, within the
        // existing process-wide adaptive READ budget. The coordinator alone
        // installs authenticated tables and notes hits against the current GC
        // exclusions. Lean/base maps retain their normal precedence.
        if self.map.is_none() && self.bases.is_none() && let Some(index) = self.store_index() {
            for window in order.chunks(4) {
                let mut work = Vec::with_capacity(window.len());
                for &i in window {
                    self.check_upload_error()?;
                    if self.state().hit(&ids[i], false)? {
                        continue;
                    }
                    let ix = index.clone();
                    let id = ids[i];
                    let ticket = crate::tasks::READ.submit(4096, move || ix.lookup(&id));
                    work.push((i, ticket));
                }
                for (i, ticket) in work {
                    self.check_upload_error()?;
                    let id = &ids[i];
                    let hit = match ticket {
                        Some(ticket) => {
                            let (probe, _charge) = ticket.take();
                            // Even if an earlier table supplied this ID, a
                            // speculative lost run must not hide its loss.
                            if matches!(&probe, Ok(Probe::Lost)) {
                                self.index_lost.fetch_add(1, Ordering::Relaxed);
                                self.newer_index()?;
                            }
                            if self.state().hit(id, false)? {
                                true
                            } else if self.store_index().is_some_and(|current| Arc::ptr_eq(&current, &index)) {
                                match probe? {
                                    Probe::Found(pack, loc) => {
                                        !matches!(self.load_pack_hint(pack, Some(loc))?, Loaded::No)
                                            && self.state().hit(id, false)?
                                    }
                                    Probe::Miss | Probe::Lost => self.sibling_hit(id, false)?,
                                }
                            } else {
                                // Refresh might have changed the advisory
                                // index while a helper was in flight.
                                self.map_hit(id, false)?
                            }
                        }
                        None => self.state().hit(id, false)? || self.map_hit(id, false)?,
                    };
                    if !hit {
                        misses.push(i);
                    }
                }
            }
        } else {
            for i in order {
                self.check_upload_error()?;
                if !self.state().hit(&ids[i], false)? && !self.map_hit(&ids[i], false)? {
                    misses.push(i);
                }
            }
        }
        misses.sort_unstable();
        let level = self.store.t.zstd_level;
        if !misses.is_empty() && !zstd::compression_level_range().contains(&level) {
            return Err(bad("the zstd level is out of range"));
        }
        let split = misses.len().div_ceil(2);
        let helper = if split < misses.len() && level != 0 {
            let work: Vec<_> = misses[split..].iter().map(|&i| ranges[i].clone()).collect();
            let codecs = self.store.codecs.clone();
            let input = block.clone();
            crate::tasks::CPU.submit(4096, move || {
                work.iter().map(|r| pack::compress(&codecs, &input[r.clone()], level)).collect::<Vec<_>>()
            })
        } else { None };
        let local = if helper.is_some() { split } else { misses.len() };
        for &i in &misses[..local] {
            let data = &block[ranges[i].clone()];
            let z = pack::compress(&self.store.codecs, data, level);
            self.check_upload_error()?;
            self.accept_chunk(ids[i], data, false, z.as_deref())?;
        }
        if let Some(task) = helper {
            let (results, _charge) = task.take();
            for (&i, z) in misses[split..].iter().zip(results) {
                self.check_upload_error()?;
                self.accept_chunk(ids[i], &block[ranges[i].clone()], false, z.as_deref())?;
            }
        }
        self.check_upload_error()?;
        Ok(ids)
    }

    /// Gives the kept error of an upload thread once, and clears it (#801).
    fn check_upload_error(&self) -> Result<()> {
        if self.store.t.background_uploads
            && let Some(e) = lock(&self.core.flight).failed.take()
        {
            return Err(e);
        }
        Ok(())
    }

    /// [`Writer::put`]. A node goes to an ordinary pack at each size: a timed
    /// commit of a branch keeps its nodes there.
    fn put_as(&self, data: &[u8], node: bool) -> Result<ObjectId> {
        self.check_tuning()?;
        self.check_upload_error()?;
        if data.len() > self.store.t.max_object {
            return Err(bad("the object is too long"));
        }
        let id = self.store.object_id(data);
        if self.state().hit(&id, false)? || self.map_hit(&id, false)? {
            return Ok(id);
        }
        let level = self.store.t.zstd_level;
        if !zstd::compression_level_range().contains(&level) {
            return Err(bad("the zstd level is out of range"));
        }
        let z = pack::compress(&self.store.codecs, data, level);
        self.accept_chunk(id, data, node, z.as_deref())?;
        Ok(id)
    }

    fn accept_chunk(&self, id: ObjectId, data: &[u8], node: bool, z: Option<&[u8]>) -> Result<()> {
        self.place(id, data, node, z, true).map(drop)
    }

    /// [`Writer::accept_chunk`]. With no `wait`, a full set of slots gives
    /// `Ok(false)` and changes nothing (see [`Writer::try_put`]).
    fn place(&self, id: ObjectId, data: &[u8], node: bool, z: Option<&[u8]>, wait: bool) -> Result<bool> {
        let (stored, kind) = match z {
            Some(z) => (z, 1),
            None => (data, 0),
        };
        let t = &self.store.t;
        let class = match data.len() {
            _ if node => Class::Ordinary,
            n if n >= t.large_object_min => Class::Large,
            n if n < t.small_object_max => Class::Small,
            _ => Class::Ordinary,
        };
        self.store_at(class, id, stored, data.len() as u32, kind, true, crate::tasks::enabled(), wait)
    }

    /// A put that never waits for a free upload slot: the path of
    /// [`Writer::put`] up to the point where that put would wait.
    ///
    /// - A hit gives `Stored`.
    /// - A large object (raw size at or above [`Tuning::large_object_min`])
    ///   gives `NoSlot { large: true }` when the large slots are full. The
    ///   test comes after the hash and the hit check and before the
    ///   compression, so a try that finds no slot does not compress.
    /// - Any object gives `NoSlot` at the point where `put` waits for a slot
    ///   (for an object that is not large, after the compression: the test
    ///   of a full pack needs the stored size).
    ///
    /// `NoSlot` changes nothing: no seal, no pack number, no entry in an
    /// open pack, no change of `fresh`. A failed pack is not uploaded again
    /// here: [`Writer::wait_slot_event`] and [`Writer::wait_slot_free`] do
    /// that. For a caller that must not wait while it holds a lock (the
    /// shared window of the big-chunk cut of the front).
    #[doc(hidden)]
    pub fn try_put(&self, data: &[u8]) -> Result<Put> {
        self.check_tuning()?;
        self.check_upload_error()?;
        let t = &self.store.t;
        if data.len() > t.max_object {
            return Err(bad("the object is too long"));
        }
        let id = self.store.object_id(data);
        if self.state().hit(&id, false)? || self.map_hit(&id, false)? {
            return Ok(Put::Stored(id));
        }
        let level = t.zstd_level;
        if !zstd::compression_level_range().contains(&level) {
            return Err(bad("the zstd level is out of range"));
        }
        let large = data.len() >= t.large_object_min;
        if large && !self.slot_free(&lock(&self.core.flight), true) {
            return Ok(Put::NoSlot { large: true });
        }
        let z = pack::compress(&self.store.codecs, data, level);
        match self.place(id, data, false, z.as_deref(), false)? {
            true => Ok(Put::Stored(id)),
            false => Ok(Put::NoSlot { large }),
        }
    }

    /// Waits until an upload slot of the kind `large` is free, by the turns
    /// of the slot wait of a put (see `slot_turn`): it uploads again a
    /// failed pack of that kind, and ends with `LeaseLost`, `Stopped`, or
    /// `Busy` at the stall or at the hand-back. `w` keeps the stall and the
    /// hand-back across calls; the scope of the slices ends when this
    /// returns. `Ok` does not keep the slot: the caller then tries its put.
    #[doc(hidden)]
    pub fn wait_slot_free(&self, large: bool, w: &mut SlotWait) -> Result<()> {
        let mut scope = None;
        loop {
            let fl = lock(&self.core.flight);
            if self.slot_free(&fl, large) {
                return Ok(());
            }
            self.slot_waits.fetch_add(1, Ordering::Relaxed);
            self.slot_turn(w, &mut scope, fl, large)?;
        }
    }

    /// [`Writer::wait_slot_free`], but it also returns when the event count
    /// ([`Writer::slot_events`]) is no longer `seen`. `Ok` means "look
    /// again". A caller reads `seen` before its try ([`Writer::try_put`]),
    /// so an event between the try and this wait is not lost.
    #[doc(hidden)]
    pub fn wait_slot_event(&self, seen: u64, large: bool, w: &mut SlotWait) -> Result<()> {
        let mut scope = None;
        loop {
            let fl = lock(&self.core.flight);
            if fl.events != seen || self.slot_free(&fl, large) {
                return Ok(());
            }
            self.slot_waits.fetch_add(1, Ordering::Relaxed);
            self.slot_turn(w, &mut scope, fl, large)?;
        }
    }

    /// True when an upload slot of the kind `large` is free for the calling
    /// thread: a large pack counts against the large slots, any other sealed
    /// pack against the slots of the packs of many objects. A reservation of
    /// that kind that the thread does not own keeps one slot (see
    /// [`crate::SlotReservation`]).
    fn slot_free(&self, fl: &Flight, large: bool) -> bool {
        let t = &self.store.t;
        let slots = if large { t.large_slots() } else { t.seals_in_flight };
        let kept = fl.reserved.keeps(large);
        fl.packs.iter().filter(|s| s.large == large).count() + usize::from(kept) < slots.max(1)
    }

    /// For tests: `hook` runs on the upload thread of each pack of this
    /// writer right after its write returned, before the end of the upload
    /// is counted (`None`: no hook).
    #[cfg(feature = "conformance")]
    #[doc(hidden)]
    pub fn test_after_write(&self, hook: Option<AfterWrite>) {
        *lock(&self.core.after_write) = hook;
    }

    /// True when a reservation of the kind `large` is registered in this
    /// writer (see [`crate::SlotReservation`]), for tests.
    #[doc(hidden)]
    pub fn slot_reserved(&self, large: bool) -> bool {
        lock(&self.core.flight).reserved.is_registered(large)
    }

    /// The object is in a pack of the dedup map, of a base snapshot or of the
    /// store index, and that pack gives a hit (see [`Writer::open_lean`]).
    /// False with none of them. The lookup holds no lock; the read of the table
    /// of a pack runs with no lock held, one time for each pack. `any`: see
    /// [`State::hit`] (#719: a known bad copy that the index names gives no
    /// hit to a put).
    fn map_hit(&self, id: &ObjectId, any: bool) -> Result<bool> {
        let Some((pack, hint)) = self.locate(id)? else {
            return Ok(false);
        };
        match self.load_pack_hint(pack, hint)? {
            Loaded::No => Ok(false),
            _ => self.state().hit(id, any),
        }
    }

    /// The final advisory source after a store-index miss. As with every
    /// indexed hit, the actual pack table and State::hit remain authoritative.
    fn sibling_hit(&self, id: &ObjectId, any: bool) -> Result<bool> {
        let Some(pack) = self.sibling.as_ref().and_then(|m| m.set.find(&self.core, id)) else {
            return Ok(false);
        };
        Ok(!matches!(self.load_pack(pack)?, Loaded::No) && self.state().hit(id, any)?)
    }

    /// The pack that the advisory maps name for the object: the dedup map and
    /// the base snapshots of a lean writer, then the store index of a lazy
    /// writer, then the other writers of [`Store::siblings`]. A pack to look
    /// at, not proof: [`Writer::load_pack`] reads its table from the store.
    ///
    /// Lock rule: it runs with no lock of this writer held, so the sibling
    /// lookup never holds the own state lock while it takes the state lock of
    /// another writer.
    fn locate(&self, id: &ObjectId) -> Result<Option<(PackName, Option<Loc>)>> {
        let found = match self.map.as_ref().and_then(|m| m.find(id)) {
            Some(pack) => Some(pack),
            // D-9: the base snapshots have objects of every size.
            None => match &self.bases {
                Some(b) => b.find(id)?,
                None => None,
            },
        };
        if let Some(pack) = found {
            return Ok(Some((pack, None)));
        }
        if let Some((pack, loc)) = self.index_find(id)? {
            return Ok(Some((pack, Some(loc))));
        }
        // MULTI-01: a durable pack of another writer of this store in this
        // process. The caller holds no state lock here, and the lookup takes
        // the state lock of one other writer at a time (see [`Siblings`]).
        Ok(self.sibling.as_ref().and_then(|m| m.set.find(&self.core, id)).map(|pack| (pack, None)))
    }

    /// The pack that the store index names for the object. A run that is gone
    /// or damaged is counted, and its shard is dead for this handle. The keys
    /// are then listed again one time: a newer manifest (a round after the
    /// open) replaces the handle, and the lookup is made again on it. With no
    /// newer manifest the answer is a miss.
    fn index_find(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>> {
        let Some(index) = lock(&self.sindex).clone() else {
            return Ok(None);
        };
        match index.lookup(id)? {
            Probe::Found(pack, loc) => Ok(Some((pack, loc))),
            Probe::Miss => Ok(None),
            Probe::Lost => {
                self.index_lost.fetch_add(1, Ordering::Relaxed);
                if !self.newer_index()? {
                    return Ok(None);
                }
                let Some(index) = lock(&self.sindex).clone() else {
                    return Ok(None);
                };
                match index.lookup(id)? {
                    Probe::Found(pack, loc) => Ok(Some((pack, loc))),
                    Probe::Miss => Ok(None),
                    Probe::Lost => {
                        self.index_lost.fetch_add(1, Ordering::Relaxed);
                        Ok(None)
                    }
                }
            }
        }
    }

    /// Lists the manifest keys again (one LIST). A manifest that is newer than
    /// the one of this writer is read (one GET) and replaces it, with its own
    /// runs and no dead shard. True when it did.
    fn newer_index(&self) -> Result<bool> {
        let Some(old) = lock(&self.sindex).clone() else {
            return Ok(false);
        };
        match StoreIndex::open_newer(&self.store, IndexCfg::of(&self.store.t), old.number())? {
            Some(new) => {
                *lock(&self.sindex) = Some(Arc::new(new));
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// The runs of the store index that were found gone or damaged.
    pub fn index_losses(&self) -> u64 {
        self.index_lost.load(Ordering::Relaxed)
    }

    /// The deltas of the store index that the commits and tags of this
    /// writer wrote.
    pub fn delta_writes(&self) -> u64 {
        self.delta_writes.load(Ordering::Relaxed)
    }

    /// The deltas that failed: each was counted, and its commit went on.
    pub fn delta_errors(&self) -> u64 {
        self.delta_errors.load(Ordering::Relaxed)
    }

    /// 1 when the open of this branch writer found more delta keys than
    /// `Tuning::index_keys_max` and read all pack tables, else 0.
    pub fn index_full_opens(&self) -> u64 {
        self.index_full_opens.load(Ordering::Relaxed)
    }

    /// True when the commits and tags of this writer write deltas of the
    /// store index (D12).
    pub fn writes_deltas(&self) -> bool {
        self.core.delta_on.load(Ordering::Relaxed)
    }

    /// Writes the delta of the store index for the packs that this writer
    /// stored since its last delta (D6, D11): after the pack-list object and
    /// before the swap that names the commit or the tag. Its origin number
    /// stays in the in-flight set until the key is written, so the floor rule
    /// of the collector keeps the object while no key names it. A writer that
    /// writes no deltas, or whose lease is lost, writes none. An error is
    /// counted and the commit goes on (the index is advisory): the entries of
    /// that delta are not written again.
    fn write_delta(&self) {
        if !self.core.delta_on.load(Ordering::Relaxed) {
            return;
        }
        let log = std::mem::take(&mut *lock(&self.core.delta));
        if log.is_empty() || self.held().lost {
            return;
        }
        let origin = self.take_origins(1);
        let done = log.write(&self.store, origin[0]);
        self.release_origins(&origin);
        match done {
            Ok(Some(_)) => {
                let writes = self.delta_writes.fetch_add(1, Ordering::Relaxed) + 1;
                crate::collect::schedule_index_maintenance(&self.store, 0, writes);
            }
            Ok(None) => {}
            Err(_) => {
                self.delta_errors.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// The store index of a lazy writer: `None` for a writer that read all
    /// tables (a store with no manifest, or a writer that ran a full refresh).
    pub fn store_index(&self) -> Option<Arc<StoreIndex>> {
        lock(&self.sindex).clone()
    }

    /// True while the writer read no pack table at its open and has not run a
    /// full refresh since (see the field `lazy`).
    pub fn is_lazy(&self) -> bool {
        self.lazy.load(Ordering::Relaxed)
    }

    /// Reads the table of `pack` one time and adds its entries to the index of
    /// places, as the table of a hit pack is read (A7: the lease and `gc/state`
    /// come first). A pack that the collector condemned or doomed gives no
    /// entry unless this writer noted it, and a pack that is gone or damaged
    /// gives none either.
    fn load_pack(&self, pack: PackName) -> Result<Loaded> {
        self.load_pack_hint(pack, None)
    }

    fn load_pack_hint(&self, pack: PackName, hint: Option<Loc>) -> Result<Loaded> {
        {
            let st = self.state();
            match st.mapped.get(&pack) {
                Some(true) => return Ok(Loaded::Known),
                Some(false) => return Ok(Loaded::No),
                // No read of a pack that gives no hit.
                None if st.excluded.contains_key(&pack) && !st.noted(&pack) => return Ok(Loaded::No),
                None => {}
            }
        }
        // Only use the short range when the advisory location would fill
        // a one-entry pack. The table itself remains the proof of a hit.
        let one = hint.is_some_and(|loc| loc.off == 0 && u64::from(loc.stored) + (pack::ENTRY + pack::TAIL) as u64 == pack.len);
        let table = match self.store.table_hint(pack, one) {
            Ok(t) => t,
            // A pack that does not read gives no hits, as in a refresh.
            Err(Error::Store(e)) if e.kind == ErrorKind::Corrupt => None,
            Err(e) => return Err(e),
        };
        let mut st = self.state();
        // Another thread can have read it in the meantime.
        let entries = table.map(|t| t.entries);
        Ok(match st.mapped.entry(pack) {
            std::collections::hash_map::Entry::Occupied(o) => match *o.get() {
                true => Loaded::Known,
                false => Loaded::No,
            },
            std::collections::hash_map::Entry::Vacant(v) => {
                let known = entries.is_some();
                v.insert(known);
                match &entries {
                    Some(entries) => {
                        st.add(pack, entries)?;
                        Loaded::Fresh
                    }
                    None => Loaded::No,
                }
            }
        })
    }

    /// The place of an object in the index of places of this writer.
    fn local_place(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>> {
        let st = self.state();
        let found = st.index.find(id)?;
        Ok(found.map(|l| (st.packs[l.pack as usize], l)))
    }

    /// The place of an object for a lazy writer that does not have it: the
    /// store index names a pack and its table is read; when that does not
    /// give the object, the keys are listed once more (a round after the open
    /// can have a newer manifest), and then one full refresh answers (a miss
    /// is no proof). No hit is noted: this is for a read.
    fn resolve(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>> {
        if let Some(found) = self.via_index(id)? {
            return Ok(Some(found));
        }
        if self.newer_index()?
            && let Some(found) = self.via_index(id)?
        {
            return Ok(Some(found));
        }
        self.refresh()?;
        self.local_place(id)
    }

    /// The place of an object through the store index: the pack that it names,
    /// and the table of that pack.
    fn via_index(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>> {
        if let Some((pack, loc)) = self.index_find(id)?
            && !matches!(self.load_pack_hint(pack, Some(loc))?, Loaded::No)
        {
            return self.local_place(id);
        }
        Ok(None)
    }

    /// Reads the tables of the packs that the moved/ records of `gone` name,
    /// and of those that their records name when a pack is gone too. True when
    /// a table was new: the objects of `gone` can be in it. False: the writer
    /// knows no new place, and the caller lists the packs.
    fn follow_moved(&self, gone: &[PackName]) -> Result<bool> {
        let mut seen: HashSet<PackName> = gone.iter().copied().collect();
        let mut names = gone.to_vec();
        let mut fresh = false;
        while !names.is_empty() {
            let mut next = Vec::new();
            for p in &names {
                for to in self.store.moved(*p)?.unwrap_or_default() {
                    if !seen.insert(to) {
                        continue;
                    }
                    match self.load_pack(to)? {
                        Loaded::Fresh => fresh = true,
                        Loaded::Known => {}
                        Loaded::No => next.push(to),
                    }
                }
            }
            names = next;
        }
        Ok(fresh)
    }

    /// Refuses a `Tuning` that cannot hold its largest object, or that is
    /// above the limits of the backend or of the engine.
    fn check_tuning(&self) -> Result<()> {
        let t = &self.store.t;
        let max_pack = self.store.packs.max_pack();
        if t.large_slots() == 0 {
            return Err(Error::BadInput("large_seals_in_flight is 0: a large object could never upload".into()));
        }
        if t.index_keys_max == 0 {
            return Err(Error::BadInput("index_keys_max is 0: a branch open could read no delta of the store index".into()));
        }
        if t.slot_stall.is_zero() {
            return Err(Error::BadInput("slot_stall is 0: each put that waits for a free upload slot would give Busy at once".into()));
        }
        if t.max_object > Tuning::MAX_OBJECT_LIMIT {
            return Err(Error::BadInput(format!(
                "max_object {} is above the limit {}",
                t.max_object,
                Tuning::MAX_OBJECT_LIMIT
            )));
        }
        if t.pack_bytes as u64 > max_pack {
            return Err(Error::BadInput(format!(
                "pack_bytes {} is above the most of a pack of the backend, {max_pack}",
                t.pack_bytes
            )));
        }
        let need = t.max_object + ENTRY + TAIL;
        if need > t.pack_bytes {
            return Err(Error::BadInput(format!(
                "an object of max_object {} needs {need} bytes in a pack, \
                 but pack_bytes is {}",
                t.max_object, t.pack_bytes
            )));
        }
        if t.small_object_max > t.large_object_min {
            return Err(Error::BadInput(format!(
                "small_object_max {} is above large_object_min {}",
                t.small_object_max, t.large_object_min
            )));
        }
        let small = t.small_object_max + ENTRY + TAIL;
        if small > t.small_pack_bytes {
            return Err(Error::BadInput(format!(
                "an object of small_object_max {} needs {small} bytes in a pack, \
                 but small_pack_bytes is {}",
                t.small_object_max, t.small_pack_bytes
            )));
        }
        Ok(())
    }

    /// Stores an object that has references. Each of them must be there: it
    /// was put by this writer, or it is in a pack that gives hits.
    pub fn put_node(&self, data: &[u8], refs: &[(ObjectId, u8)]) -> Result<ObjectId> {
        for (id, _) in refs {
            if id.tag() != self.store.hasher.tag() {
                return Err(bad("a reference has the hash of another store"));
            }
            self.pin(id)?;
        }
        self.put_as(data, true)
    }

    /// Makes an object that is in the store a part of the next commit, as a put
    /// of its bytes does. Missing when it is not there. An object that has
    /// references must be a part of the head that the next commit replaces, or
    /// of a commit that a hold keeps: this looks at the object only.
    pub fn pin(&self, id: &ObjectId) -> Result<()> {
        if self.state().hit(id, true)? || self.map_hit(id, true)? {
            return Ok(());
        }
        // A lazy writer looks at a newer manifest first (one LIST).
        if self.lazy.load(Ordering::Relaxed) && self.newer_index()? && self.map_hit(id, true)? {
            return Ok(());
        }
        // The collector may have moved it.
        self.refresh()?;
        if self.state().hit(id, true)? || self.map_hit(id, true)? {
            return Ok(());
        }
        Err(Error::Missing(*id))
    }

    /// Reads one object that this writer put, or that a pack in its index has.
    pub fn get(&self, id: &ObjectId) -> Result<Vec<u8>> {
        let mut got = self.get_many(std::slice::from_ref(id))?;
        got.pop().ok_or(Error::Missing(*id))
    }

    /// Reads objects, in the order of the ids. The caller bounds the bytes.
    /// An object can be in the open pack, in a pack of this writer, or in a
    /// pack that the index knows. An object that no known pack has is Missing.
    /// No lock is held during a read of the backend.
    /// Near objects of one pack are joined across gaps of at most
    /// `read_gap` each, as [`Reader::get_many`] does.
    pub fn get_many(&self, ids: &[ObjectId]) -> Result<Vec<Vec<u8>>> {
        self.get_many_with(ids, self.store.t.read_bytes, Gaps::Each).map(Fetched::into_vecs)
    }

    /// Reads objects into pooled buffers of the store, in the order of the
    /// ids. The stored bytes of an object of an open pack are copied into a
    /// pooled buffer under the `open` lock (a copy only), and checked after
    /// the lock: so a put, a flush or another read does not wait for the hash
    /// and the decompress of a batch. An object of a sealed pack (in its
    /// upload) is checked there and copied once into a pooled buffer. The
    /// rest is read as [`Reader::get_many_into`] reads: near objects of one
    /// pack are one read of at most `limit` stored bytes, and the gaps
    /// between objects are at most `read_gap` for the whole batch. The caller
    /// bounds the bytes of the batch with `ids`. No lock is held during a
    /// read of the backend.
    pub fn get_many_into(&self, ids: &[ObjectId], limit: u64) -> Result<Fetched> {
        self.get_many_with(ids, limit, Gaps::Batch)
    }

    fn get_many_with(&self, ids: &[ObjectId], limit: u64, gaps: Gaps) -> Result<Fetched> {
        let mut out = Fetching::new(ids.len());
        // The open packs first. An object that is not in them is in a pack
        // that waits for its upload, or the index has it.
        let (copy, found) = {
            let opens = lock(&self.open);
            copy_stored(&self.store, &[&opens.small, &opens.ordinary], ids)?
        };
        check_copied(&self.store, copy, found, ids, &mut out)?;
        // The sealed packs: the object is in one of them or in the index,
        // because an upload adds to the index before it leaves the list.
        if !out.missing().is_empty() {
            let sealed: Vec<_> = {
                let fl = lock(&self.core.flight);
                fl.packs
                    .iter()
                    .map(|s| (s.data.clone(), s.entries.clone(), s.at.clone()))
                    .collect()
            };
            for (data, entries, at) in sealed {
                from_buffer_into(&self.store, &data, &entries, &at, ids, &mut out)?;
            }
        }
        let rest = out.missing();
        if !rest.is_empty() {
            let wanted: Vec<ObjectId> = rest.iter().map(|i| ids[*i]).collect();
            out.merge(&rest, read_located_into(&self.store, self, &wanted, limit, gaps)?);
        }
        Ok(out.done().expect("each id has its bytes"))
    }

    /// The object is in the open pack or in a pack of the index of places of
    /// this writer. No note of a hit. A writer that is not lazy answers from
    /// its local index only, with no read of the backend. A lazy writer
    /// ([`Writer::is_lazy`]) has only the tables that it read, so a local
    /// miss is no proof: it asks the store index, a newer manifest and then
    /// the full refresh, so its "false" is true for the store, at the cost of
    /// reads that can grow with the packs. No decision of the engine rests
    /// on this call (research F20); its callers are the `contains` calls of
    /// a chunk store front and the walk of a closure.
    pub fn contains(&self, id: &ObjectId) -> Result<bool> {
        {
            let st = self.state();
            if st.fresh.contains(id) || st.index.find(id)?.is_some() {
                return Ok(true);
            }
        }
        // A lazy writer does not have each table: its answer comes from the
        // store index and then, when that has no entry, from a full refresh.
        // So this one call can read the backend.
        if self.lazy.load(Ordering::Relaxed) {
            return Ok(self.resolve(id)?.is_some());
        }
        Ok(false)
    }

    /// Adds stored bytes to the open ordinary pack: the copies of the
    /// collector. They do not go by size: a copy of a large object in a pack
    /// of its own would be a small pack for the next round again.
    pub(crate) fn store_new(
        &self,
        id: ObjectId,
        stored: &[u8],
        raw: u32,
        kind: u8,
        dedup: bool,
    ) -> Result<()> {
        self.store_in(Class::Ordinary, id, stored, raw, kind, dedup, false)
    }

    /// Adds stored bytes to the open pack of `class`, or to a sealed pack of
    /// its own for a large object. Only foreground puts may hand off
    /// multi-object packs. Background errors go through the flush fence.
    #[allow(clippy::too_many_arguments, reason = "object location and upload policy")]
    fn store_in(
        &self,
        class: Class,
        id: ObjectId,
        stored: &[u8],
        raw: u32,
        kind: u8,
        dedup: bool,
        handoff: bool,
    ) -> Result<()> {
        self.store_at(class, id, stored, raw, kind, dedup, handoff, true).map(drop)
    }

    /// [`Writer::store_in`]. With no `may_wait`, a full set of slots of the kind
    /// gives `Ok(false)` at the point where the put would wait, before any
    /// change (no seal, no pack number, no entry, no `fresh`). `Ok(true)`:
    /// the object is in the store.
    #[allow(clippy::too_many_arguments, reason = "object location and upload policy")]
    fn store_at(
        &self,
        class: Class,
        id: ObjectId,
        stored: &[u8],
        raw: u32,
        kind: u8,
        dedup: bool,
        handoff: bool,
        may_wait: bool,
    ) -> Result<bool> {
        let t = &self.store.t;
        let limit = match class {
            Class::Small => t.small_pack_bytes.min(t.pack_bytes),
            Class::Ordinary | Class::Large => t.pack_bytes,
        };
        let most = (limit as u64).min(self.store.packs.max_pack()) as usize;
        let large = class == Class::Large;
        // The stall and the hand-back of the wait for a slot, from its first
        // turn (see `slot_turn`).
        let mut wait = SlotWait::default();
        // The wait for a slot, from its first turn to its end (see
        // `SliceScope`); `slot_turn` ends it before an upload.
        let mut waiting: Option<SliceScope<'_>> = None;
        loop {
            let mut opens = lock(&self.open);
            // Another thread can have put it.
            if dedup && self.state().hit(&id, false)? {
                return Ok(true);
            }
            let open = opens.of(class);
            let with =
                |o: &Open| o.data.len() + stored.len() + (o.entries.len() + 1) * ENTRY + TAIL;
            let full = !open.entries.is_empty()
                && (with(open) > most || open.entries.len() >= t.pack_objects);
            let mut job = None;
            // A large object is a full pack of its own: it needs a slot too.
            if full || large {
                let mut fl = lock(&self.core.flight);
                if !self.slot_free(&fl, large) {
                    // A try with no wait: nothing has changed yet.
                    if !may_wait {
                        return Ok(false);
                    }
                    drop(opens);
                    self.slot_waits.fetch_add(1, Ordering::Relaxed);
                    // One wait for the three cases: a full pack of many
                    // objects, a large object with background uploads (the
                    // upload threads of this writer hold the large slots,
                    // #709), and a writer that waits for slots (a seed). Each
                    // waits while uploads of the store end, and gives `Busy`
                    // only at the stall or at the hand-back of its caller.
                    self.slot_turn(&mut wait, &mut waiting, fl, large)?;
                    continue;
                }
                // A slot is free: the wait has ended.
                drop(waiting.take());
                if large {
                    // The object goes to the list of sealed packs before the
                    // locks are let go, so a get finds it there.
                    let mut data = Vec::with_capacity(stored.len() + ENTRY + TAIL);
                    data.extend_from_slice(stored);
                    let loc = Loc {
                        pack: 0,
                        off: 0,
                        stored: stored.len() as u32,
                        raw,
                        kind,
                    };
                    let at = HashMap::from([(id, 0)]);
                    let job = self.seal(data, vec![(id, loc)], at, true, &mut fl);
                    self.state().fresh.insert(id);
                    // An upload thread takes it: the put returns now, and the
                    // pack holds its slot until it is durable (#709).
                    let job = match t.background_uploads {
                        true => self.uploads.give(job, &mut fl),
                        false => Some(job),
                    };
                    drop(fl);
                    drop(opens);
                    return job.map_or(Ok(()), |j| self.upload(j)).map(|()| true);
                }
                let mut sealed = self.detach(open, &mut fl);
                // Reuse the existing flight sequence, error latch, panic
                // recovery and flush fence. The additional lease also covers
                // a retry copy with a fresh origin after an ambiguous PUT.
                job = if t.background_uploads && handoff
                    && let Some(charge) = crate::tasks::upload(sealed.data.capacity().saturating_add(sealed.data.len()))
                {
                    sealed._charge = Some(charge);
                    self.uploads.give(sealed, &mut fl)
                } else {
                    Some(sealed)
                };
            }
            // A slot is free, or the pack is not full: the wait has ended.
            drop(waiting.take());
            let loc = Loc {
                pack: 0,
                off: open.data.len() as u32,
                stored: stored.len() as u32,
                raw,
                kind,
            };
            open.data.extend_from_slice(stored);
            // `pack_objects` and the pack size keep the count far below u32::MAX.
            let place = open.entries.len() as u32;
            open.entries.push((id, loc));
            open.at.insert(id, place);
            self.state().fresh.insert(id);
            drop(opens);
            return job.map_or(Ok(()), |j| self.upload(j)).map(|()| true);
        }
    }

    /// Moves the open pack to the list of sealed packs. The caller holds both
    /// locks and has checked that there is a free slot.
    fn detach(&self, open: &mut Open, fl: &mut Flight) -> Job {
        let data = std::mem::replace(&mut open.data, std::mem::take(&mut fl.spare));
        let entries = std::mem::take(&mut open.entries);
        let at = std::mem::take(&mut open.at);
        self.seal(data, entries, at, false, fl)
    }

    /// Seals the bytes and the table of a pack, and adds it to the list of
    /// sealed packs. The caller holds the lock of `fl` and has checked that
    /// there is a free slot.
    fn seal(
        &self,
        mut data: Vec<u8>,
        entries: Vec<(ObjectId, Loc)>,
        at: HashMap<ObjectId, u32>,
        large: bool,
        fl: &mut Flight,
    ) -> Job {
        // The tail holds the number, so the number is taken now. It is in
        // `writing` from here to the end of the first try to write the pack.
        // That can only lower `State::floor` (the collector keeps more of
        // this writer), never raise it: the floor is the lowest number that
        // can have unpublished data, and this number has such data until its
        // write ends.
        let num = self.take_num();
        let origin = Origin {
            writer: self.id,
            num,
        };
        pack::seal(&mut data, &entries, origin);
        let job = Job {
            _charge: None,
            seq: fl.next,
            num: Some(num),
            data: Arc::new(data),
            entries: Arc::new(entries),
        };
        fl.next += 1;
        fl.packs.push(Sealed {
            seq: job.seq,
            num: job.num,
            data: job.data.clone(),
            entries: job.entries.clone(),
            at: Arc::new(at),
            busy: true,
            large,
        });
        job
    }

    /// Takes the sealed pack that failed its upload, if there is one that
    /// `want` accepts.
    fn claim(fl: &mut Flight, want: impl Fn(&Sealed) -> bool) -> Option<Job> {
        let s = fl.packs.iter_mut().find(|s| !s.busy && want(s))?;
        s.busy = true;
        Some(Job {
            _charge: None,
            seq: s.seq,
            num: s.num,
            data: s.data.clone(),
            entries: s.entries.clone(),
        })
    }

    /// The wait of `flush` for a slot of a pack of many objects: all those
    /// slots are taken. One turn of the flush wait ([`Writer::flush_turn`]):
    /// it uploads again such a pack that failed, or waits until an upload
    /// ends. It gives `Busy` after [`Tuning::slot_stall`] with no store
    /// progress, and `LeaseLost` at a lost lease; it does not read the close
    /// flag. After a stop of the store it gives `Stopped` in a scope of
    /// [`crate::StopEnds`], and else `Busy(hand-back)` at the end of the
    /// hand-back of the thread ([`crate::HandBack`]). The caller tests the
    /// slots again after `Ok`.
    fn flush_wait_slot<'s>(&'s self, w: &mut FlushWait<'s>, fl: MutexGuard<'_, Flight>) -> Result<()> {
        self.flush_turn(w, fl, Some(&|s: &Sealed| !s.large))
    }

    /// One turn of the wait of a put for a free slot of one kind (`large`:
    /// the large slots). The caller holds `fl`, has found all slots of that
    /// kind taken, and tests the slots again after `Ok`. In this order:
    ///
    /// 1. A pack of that kind failed its upload: the waiter uploads it again
    ///    on its own thread, after the end of the scope (an upload is work,
    ///    and a clock that a test moves must not wait for it).
    /// 2. The lease is lost (`Core::lost`): the put gives `LeaseLost`.
    /// 3. The front closes (`Core::closing`, see [`Writer::set_closing`]):
    ///    the put gives `Stopped`. In a scope of [`crate::StopEnds`], a set
    ///    stop flag of the store ([`Store::stop`]) also gives `Stopped`.
    /// 4. The stall: the activity count ([`Store::activity`]: the pack
    ///    writes that returned and the counted upload ends) did not change
    ///    for [`Tuning::slot_stall`]. The put gives `Busy(slot_stall)`. An
    ///    upload of any writer of the store is progress, from the return of
    ///    its write (the gap of #851, plan 71-18). Outside a scope of
    ///    [`crate::StopEnds`] the stop flag is not read (D-04 of Phase 70,
    ///    kept by D-02 of Phase 73.1): this wait waits for uploads that end
    ///    by themselves, as `flush` does. The stall exit records the give-up
    ///    ([`Store::note_give_up`]). A wait whose first turn finds the count
    ///    of a give-up ([`Store::in_give_up_at`], plan 71-18) is stalled at
    ///    once: it gives `Busy(slot_stall)` here, after steps 1 to 3.
    /// 5. The hand-back of the calling thread (see [`crate::HandBack`]) has
    ///    passed: the put gives `Busy(hand-back)`. The stall comes first, so
    ///    a tie goes to the stall. A thread in the owner scope of a
    ///    [`crate::SlotReservation`] registers it here, for the kind `large`,
    ///    with `flight` still held: the next slot that frees stays free for
    ///    it.
    ///
    /// Each exit with `Busy` adds 1 to `busy.slot_wait`. Else the turn waits
    /// one slice of the time to the earlier end. The real time of the slice
    /// is at most the wake cap of the writer ([`Writer::slot_wake`]).
    ///
    /// No wake is lost: the turn holds the `flight` lock from its checks to
    /// the wait, and the condvar wait lets the lock go only when the wait
    /// starts. Each event changes its state, then takes `flight`, and only
    /// then wakes the waiters. Thus an event that comes after a check wakes
    /// this wait. Do not let `flight` go between the checks and the wait.
    /// `Flight::events` is not read here: it is for a caller that lets
    /// `flight` go between its look and its wait ([`Writer::wait_slot_event`]).
    fn slot_turn<'s>(&'s self, w: &mut SlotWait, scope: &mut Option<SliceScope<'s>>, mut fl: MutexGuard<'_, Flight>, large: bool) -> Result<()> {
        // One snapshot of the progress and of the clock for each turn (the
        // count did not change while the time was read, #853): the stall,
        // the hand-back and the slice count from them. The first turn starts
        // the stall and the hand-back, also when it uploads.
        let (progress, now) = self.progress_at();
        let limit = self.store.t.slot_stall;
        let stall = w.stall.get_or_insert_with(|| self.first_stall(progress, now));
        let from = *w.yield_from.get_or_insert(now);
        if let Some(job) = Self::claim(&mut fl, |s| s.large == large) {
            drop(fl);
            drop(scope.take());
            return self.upload(job);
        }
        if self.core.lost.load(Ordering::SeqCst) {
            return Err(Error::LeaseLost);
        }
        if self.core.closing.load(Ordering::SeqCst) {
            return Err(Error::Stopped);
        }
        // Only in a scope of the stop rule (a step that holds a lock): no
        // `slot_wait`, no give-up mark.
        if crate::StopEnds::current() && self.store.stop.is_set() {
            return Err(Error::Stopped);
        }
        if stall.observe(progress, now) {
            self.store.note_give_up(progress);
            self.store.busy.slot_wait.fetch_add(1, Ordering::Relaxed);
            return Err(Error::Busy(limit));
        }
        let mut left = stall.left(now);
        // A caller that tries again by itself gets the busy result at the
        // end of its hand-back (D-10): a park, or the final commit of an
        // unmount (D-01 of Phase 73.1). It then tries again.
        if let Some(y) = HandBack::current() {
            let end = from.saturating_add(y);
            if now >= end {
                if let Some(claim) = crate::reserve::current() {
                    self.core.reserve(&mut fl, large, claim);
                }
                self.store.busy.slot_wait.fetch_add(1, Ordering::Relaxed);
                self.slot_yields.fetch_add(1, Ordering::Relaxed);
                return Err(Error::Busy(y));
            }
            left = left.min(end - now);
        }
        // `fl` is held from the checks above to this wait, so no event is
        // lost here (see the doc of this function).
        drop(self.core.slot.wait_timeout(fl, scope.get_or_insert_with(|| SliceScope::new(&*self.store.clock)).slice(left).min(self.slot_wake())).unwrap_or_else(|e| e.into_inner()));
        Ok(())
    }

    /// One turn of an upload wait of [`Writer::flush`]. The caller holds
    /// `fl` and found that it must wait: for a slot of a pack of many objects
    /// (`flush_wait_slot`), or for the packs sealed before the call. It tests
    /// its condition again after `Ok`. `w` is the state of the whole `flush`
    /// call. In this order:
    ///
    /// 1. A sealed pack that `want` accepts failed its upload: the flush
    ///    uploads it again on its own thread, after the end of the scope
    ///    (`None`: no pack is taken, see the failed upload thread in
    ///    `flush`).
    /// 2. The lease is lost (`Core::lost`): the flush gives `LeaseLost`.
    /// 3. In a scope of [`crate::StopEnds`], a set stop flag of the store
    ///    ([`Store::stop`]) gives `Stopped` (D-03 of Phase 73.1), as in
    ///    [`Writer::slot_turn`]: no `slot_wait` count and no give-up mark.
    /// 4. The stall: the activity count ([`Store::activity`]) did not
    ///    change for [`Tuning::slot_stall`] from the first turn of the call.
    ///    The flush gives `Busy(slot_stall)` and adds 1 to `busy.slot_wait`.
    ///    An upload end of any writer of the store is progress. As in
    ///    [`Writer::slot_turn`], the exit records the give-up, and a first
    ///    turn that finds the count of a give-up is stalled at once (plan
    ///    71-18).
    /// 5. Only when the stop flag of the store is set: the hand-back of the
    ///    thread (see [`crate::HandBack`]), counted from the first turn of
    ///    the call, has passed (D-01 of Phase 73.1, the final commit of an
    ///    unmount). The flush gives `Busy(hand-back)` and adds 1 to
    ///    `busy.slot_wait` and to `slot_yields`; it records no give-up. The
    ///    stall comes first, so a tie goes to the stall. Before a stop the
    ///    hand-back is not read, so the park path does not change.
    ///
    /// Else the turn waits one slice of the time to the earlier end, at most
    /// the wake cap of the writer ([`Writer::slot_wake`]). The close flag of
    /// the front is not read: the close of a front sets it before its own
    /// flush. As in [`Writer::slot_turn`], each turn reads the progress count
    /// and the clock as one snapshot (#853), and the turn holds `fl` from its
    /// checks to the wait, so no wake is lost.
    fn flush_turn<'s>(&'s self, w: &mut FlushWait<'s>, mut fl: MutexGuard<'_, Flight>, want: Option<&dyn Fn(&Sealed) -> bool>) -> Result<()> {
        let (progress, now) = self.progress_at();
        let limit = self.store.t.slot_stall;
        let stall = w.stall.get_or_insert_with(|| self.first_stall(progress, now));
        let from = *w.yield_from.get_or_insert(now);
        if let Some(want) = want
            && let Some(job) = Self::claim(&mut fl, want)
        {
            drop(fl);
            drop(w.scope.take());
            return self.upload(job);
        }
        if self.core.lost.load(Ordering::SeqCst) {
            return Err(Error::LeaseLost);
        }
        // Only in a scope of the stop rule (D-03 of Phase 73.1), as in
        // `slot_turn`: no `slot_wait`, no give-up mark. The close flag is
        // not read (see the doc).
        if crate::StopEnds::current() && self.store.stop.is_set() {
            return Err(Error::Stopped);
        }
        if stall.observe(progress, now) {
            self.store.note_give_up(progress);
            self.store.busy.slot_wait.fetch_add(1, Ordering::Relaxed);
            return Err(Error::Busy(limit));
        }
        let mut left = stall.left(now);
        // After a stop, a caller that tries again by itself gets the busy
        // result at the end of its hand-back (D-01 of Phase 73.1: the final
        // commit of an unmount). Before the stop it is not read, so the park
        // path does not change.
        if self.store.stop.is_set()
            && let Some(y) = HandBack::current()
        {
            let end = from.saturating_add(y);
            if now >= end {
                self.store.busy.slot_wait.fetch_add(1, Ordering::Relaxed);
                self.slot_yields.fetch_add(1, Ordering::Relaxed);
                return Err(Error::Busy(y));
            }
            left = left.min(end - now);
        }
        // `fl` is held from the checks above to this wait (see the doc).
        drop(self.core.slot.wait_timeout(fl, w.scope.get_or_insert_with(|| SliceScope::new(&*self.store.clock)).slice(left).min(self.slot_wake())).unwrap_or_else(|e| e.into_inner()));
        Ok(())
    }

    /// The activity count of the store ([`Store::activity`]: the writes
    /// that returned and the counted upload ends) and the time of its clock
    /// as one snapshot (#853), for a turn of an upload wait.
    fn progress_at(&self) -> (u64, Duration) {
        crate::stall::progress_at(|| self.store.activity(), &*self.store.clock)
    }

    /// The stall of an upload wait at its first turn, from the snapshot
    /// `(progress, now)` of that turn (plan 71-18). When the store gave up a
    /// wait at this same count (no upload ended since
    /// that give-up, [`Store::in_give_up_at`]), the stall is over at once
    /// ([`Stall::given_up`]): the wait ends busy at its stall check, after
    /// the steps before that check (the upload again of a failed pack, a
    /// lost lease, a closing front). Else, and always in a scope of
    /// [`crate::OwnStall`], it is a new stall of [`Tuning::slot_stall`].
    fn first_stall(&self, progress: u64, now: Duration) -> Stall {
        let limit = self.store.t.slot_stall;
        if !crate::OwnStall::current() && self.store.in_give_up_at(progress) { Stall::given_up(progress, now, limit) } else { Stall::new(progress, now, limit) }
    }

    /// Uploads a sealed pack on this thread (see [`Core::upload`]).
    fn upload(&self, job: Job) -> Result<()> {
        self.core.upload(job, false)
    }

    /// A new pack number (see [`Core::take_num`]).
    fn take_num(&self) -> u64 {
        self.core.take_num()
    }

    /// `n` new origins for objects that this writer stores outside its packs
    /// (the runs of a store index). Each number stays in the in-flight set
    /// until [`Writer::release_origins`], so the floor rule of the collector
    /// keeps the objects that carry them while no key names them.
    pub(crate) fn take_origins(&self, n: usize) -> Vec<crate::snapshot::Origin> {
        (0..n).map(|_| crate::snapshot::Origin { writer: self.id, num: self.take_num() }).collect()
    }

    /// Takes the origins of [`Writer::take_origins`] out of the in-flight set.
    pub(crate) fn release_origins(&self, origins: &[crate::snapshot::Origin]) {
        let mut st = self.state();
        for o in origins {
            st.writing.remove(&o.num);
        }
    }

    /// A new number for a later object of a pack list. It is not in
    /// `writing`: the first number of the list is there, and it is lower.
    fn next_num(&self) -> u64 {
        let mut st = self.state();
        let num = st.next;
        st.next += 1;
        num
    }

    /// Builds and stores the pack-list object of `packs`, which come in
    /// rising order of the key (D-10). Each object takes its own origin
    /// number. The first number stays in the in-flight set until the
    /// returned guard is dropped, as for a snapshot object: the caller drops
    /// it after the commit is in the lease. Gives the name (`None` for no
    /// pack) and the most entries that the builder held. Only the seams of
    /// the tests build a list from a whole set of packs; a commit merges.
    #[cfg(feature = "conformance")]
    fn build_list(&self, packs: &mut dyn Iterator<Item = PackName>) -> Result<(Option<SnapName>, InFlight<'_>, usize)> {
        let flight = InFlight { w: self, num: self.take_num() };
        let mut first = Some(flight.num);
        let origin = Box::new(move || crate::snapshot::Origin {
            writer: self.id,
            num: first.take().unwrap_or_else(|| self.next_num()),
        });
        let mut b = ListBuilder::new(&self.store, origin)?;
        for p in packs {
            b.push(p)?;
        }
        let peak = b.peak_entries();
        Ok((b.finish()?, flight, peak))
    }

    /// The list of a commit: the list `base` (of the head) with the change
    /// `d` ([`ListBuilder::merge`], D-10). It shares the pages that did not
    /// change. The guard is the one of [`Writer::build_list`].
    fn merge_list(&self, base: Option<SnapName>, d: &Delta) -> Result<(Merged, InFlight<'_>)> {
        let flight = InFlight { w: self, num: self.take_num() };
        let mut first = Some(flight.num);
        let origin = Box::new(move || crate::snapshot::Origin {
            writer: self.id,
            num: first.take().unwrap_or_else(|| self.next_num()),
        });
        let merged = ListBuilder::merge(&self.store, origin, base, &d.added, &d.removed)?;
        let mut st = self.state();
        st.list_peak = st.list_peak.max(merged.peak + d.added.len() + d.removed.len());
        Ok((merged, flight))
    }

    /// The most entries of pack lists that a commit or a tag of this writer
    /// held at one time: the seam of the tests of D-10
    /// (`conformance::list_peak`).
    #[cfg(feature = "conformance")]
    pub(crate) fn list_peak(&self) -> usize {
        self.state().list_peak
    }

    /// A branch commit whose base is a list of `packs` (rising order of the
    /// key), not the list of the head, with no check that the packs are
    /// there: the seam of the tests of D-10 (`conformance::commit_listed`).
    #[cfg(feature = "conformance")]
    pub(crate) fn commit_listed(&self, root: ObjectId, kind: u8, packs: &mut dyn Iterator<Item = PackName>) -> Result<Commit> {
        let (list, _flight, _) = self.build_list(packs)?;
        self.commit_on(root, kind, b"", None, None, Some(list))
    }

    /// A tag whose pack list is `packs` (rising order of the key), made
    /// through the steps of [`Writer::make_tag`], with no check that the
    /// packs are there: the seam of the tests of pack lists
    /// (`conformance::publish_listed`). Gives the commit and the most
    /// entries that the list builder held.
    #[cfg(feature = "conformance")]
    pub(crate) fn publish_list(
        &self,
        tag: &str,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        packs: &mut dyn Iterator<Item = PackName>,
    ) -> Result<(Commit, usize)> {
        let key = key_of(tag)?;
        let _one = lock(&self.tag);
        let (list, _flight, peak) = self.build_list(packs)?;
        let commit = Commit {
            mark: self.store.random()?,
            number: 1,
            root,
            kind,
            note: note.to_vec(),
            cover: None,
            snap: None,
            list,
        };
        Ok((self.make_tag(&key, commit, None)?, peak))
    }

    /// The packs that were written and that no commit covers.
    pub(crate) fn own_packs(&self) -> Vec<PackName> {
        self.state().own.values().map(|o| o.1).collect()
    }

    /// The store-wide progress count (see `Store::progress`): +1 at each end
    /// of a pack upload. No lock: one atomic load.
    pub fn progress(&self) -> u64 {
        self.store.progress.load(Ordering::Acquire)
    }

    /// After Ok each earlier put is in a durable pack. It seals the open pack
    /// of each class, waits for uploads of other threads and of the upload
    /// threads, and makes again an upload that failed. After an upload thread
    /// failed, it gives that first error (once), when the other uploads of its
    /// packs have ended; the failed pack stays sealed for the next flush.
    ///
    /// Its waits for uploads (for a free slot, and for the packs sealed
    /// before the call) end by the stall rule of a put: `Busy(slot_stall)`
    /// when no pack upload of the store ends for [`Tuning::slot_stall`], and
    /// `LeaseLost` at a lost lease. A slow store that makes progress never
    /// gives `Busy`. One stall counts for the whole call, and it adds 1 to
    /// `busy.slot_wait`. A busy flush drops nothing: the open pack stays in
    /// RAM and the sealed packs stay for the next flush. The close flag of
    /// the front ([`Writer::set_closing`]) is not read: the close of a front
    /// sets it before its own flush. After a stop of the store
    /// ([`Store::stop`]), a wait gives `Stopped` on a thread in a scope of
    /// [`crate::StopEnds`], and else `Busy(hand-back)` at the end of the
    /// hand-back of the thread ([`crate::HandBack`]). Before a stop the
    /// hand-back is not read.
    pub fn flush(&self) -> Result<()> {
        // The stall and the wait scope of the whole call (see `flush_turn`).
        let mut w = FlushWait { stall: None, scope: None, yield_from: None };
        let mut upto = 0;
        for class in [Class::Small, Class::Ordinary] {
            upto = loop {
                let mut opens = lock(&self.open);
                let mut fl = lock(&self.core.flight);
                let open = opens.of(class);
                if open.entries.is_empty() {
                    break fl.next;
                }
                // The open packs of many objects wait for the slots of such
                // packs only: a large pack in flight does not hold them. A
                // reservation that this thread does not own keeps one slot.
                if !self.slot_free(&fl, false) {
                    drop(opens);
                    self.slot_waits.fetch_add(1, Ordering::Relaxed);
                    self.flush_wait_slot(&mut w, fl)?;
                    continue;
                }
                // A slot is free: the wait has ended, and an upload is work
                // that a clock that a test moves must not wait for.
                drop(w.scope.take());
                let job = self.detach(open, &mut fl);
                let upto = fl.next;
                drop(fl);
                drop(opens);
                self.upload(job)?;
                break upto;
            };
        }
        let mut fl = lock(&self.core.flight);
        let before = |s: &Sealed| s.seq < upto;
        while fl.packs.iter().any(before) {
            // An upload thread failed: the flush gives its error when no
            // upload of its packs runs any more, and does not upload the
            // failed pack again (the next flush does).
            let failed = fl.failed.is_some();
            if failed && !fl.packs.iter().any(|s| s.seq < upto && s.busy) {
                break;
            }
            let want: Option<&dyn Fn(&Sealed) -> bool> = if failed { None } else { Some(&before) };
            self.flush_turn(&mut w, fl, want)?;
            fl = lock(&self.core.flight);
        }
        drop(w.scope.take());
        match fl.failed.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// The counter of `gc/state` (`Gc::seq`, each swap raises it) while a
    /// collector round runs (`gc/state` names an owner: step 1 sets it, the end
    /// of the round clears it); `None` when no round runs. One read of
    /// `gc/state`, no lock of this writer. A caller that renews at a fixed time
    /// can renew soon after each new counter: steps 2 and 7 of the round wait
    /// for a change of this lease, so they end at that renewal, not at the
    /// next fixed one. A collector that died leaves its owner, but its counter
    /// does not change any more.
    pub fn collector_seq(&self) -> Result<Option<u64>> {
        Ok(self.store.gc_state()?.and_then(|(gc, _)| (gc.owner != 0).then_some(gc.seq)))
    }

    /// Renews the lease, and answers the collector.
    pub fn renew(&self) -> Result<()> {
        let gc = self.store.gc_state()?.map(|(g, _)| g);
        let mut held = self.held();
        self.sync(&mut held)?;
        {
            let mut st = self.state();
            if let Some(gc) = &gc {
                st.see(gc);
            }
            held.lease.saw = st.round;
            held.lease.saved = st.saved(0);
            held.lease.floor = st.floor(0);
        }
        self.swap(&mut held)
    }

    /// Keeps a commit until this writer ends. NotFound when it is not the one
    /// of the tag any more.
    pub fn hold(&self, tag: &str) -> Result<Commit> {
        let commit = self.store.tag(tag)?;
        let mut held = self.held();
        self.sync(&mut held)?;
        held.lease.holds.push(commit.clone());
        self.swap(&mut held)?;
        drop(held);
        // Only now the collector keeps it for sure, when it is still there.
        match self.store.tag(tag)? == commit {
            true => Ok(commit),
            false => Err(Error::NotFound),
        }
    }

    /// Reads the value again after a swap with an unknown result.
    fn sync(&self, held: &mut Held) -> Result<()> {
        if held.lost {
            return Err(Error::LeaseLost);
        }
        if !held.unsure {
            return Ok(());
        }
        let (lease, version) = match &mut held.place {
            Place::Lease => match self.store.get(Space::Lease, &self.key)? {
                Some((v, version)) => (Lease::from_bytes(&v)?, version),
                None => (None, held.version.clone()),
            },
            Place::Branch(b) => match self.store.get_branch(&self.key)? {
                Some((Some(now), version)) => {
                    // So a commit that worked after all is seen.
                    *b = now;
                    (b.lease.clone(), version)
                }
                _ => (None, held.version.clone()),
            },
        };
        match lease.filter(|l| l.id == self.id) {
            Some(l) => {
                held.lease = l;
                held.version = version;
                held.unsure = false;
                Ok(())
            }
            None => {
                held.lost = true;
                Err(Error::LeaseLost)
            }
        }
    }

    /// Swaps the lease in.
    fn swap(&self, held: &mut Held) -> Result<()> {
        held.lease.seq += 1;
        let (space, new) = match &mut held.place {
            Place::Lease => (Space::Lease, held.lease.to_bytes()),
            Place::Branch(b) => {
                b.lease = Some(held.lease.clone());
                (Space::Branch, b.to_bytes())
            }
        };
        let values = &*self.store.values;
        match swap_sure(values, space, &self.key, Some(&held.version), &new) {
            Ok(v) => {
                held.version = v;
                Ok(())
            }
            Err(e) if e.kind == ErrorKind::CasConflict => {
                held.lost = true;
                Err(Error::LeaseLost)
            }
            Err(e) => {
                held.unsure = true;
                Err(e.into())
            }
        }
    }

    /// Ends the generation, makes its data durable, and proves that the root
    /// is there. Gives the generation and the packs that the new commit adds
    /// to the list of the head (hits and own packs), in rising order of the
    /// key.
    fn prepare(&self, root: &ObjectId) -> Result<(u64, Vec<PackName>)> {
        self.pin(root)?;
        let cut = {
            let mut st = self.state();
            st.generation += 1;
            st.generation - 1
        };
        self.flush()?;
        let st = self.state();
        let mut fresh: BTreeSet<PackName> = st.hits.values().flatten().copied().collect();
        fresh.extend(st.own.values().map(|o| o.1));
        Ok((cut, fresh.into_iter().collect()))
    }

    /// The change of a commit to the list `base` of the head: the packs of
    /// `fresh`, and for each pack of the base or of `fresh` that the
    /// collector named, its replacement (D-10). Reads only the pages of the
    /// base that can hold a named pack; a pack that the base does not hold
    /// is not looked for again in the lists after it.
    fn delta(&self, base: Option<SnapName>, fresh: &[PackName]) -> Result<Delta> {
        let named: Vec<PackName> = {
            let mut st = self.state();
            if st.outside.0 != base {
                st.outside = (base, HashSet::new());
            }
            let mut named: Vec<PackName> = st.excluded.keys().filter(|p| !st.outside.1.contains(p)).copied().collect();
            named.sort();
            named
        };
        let (mut held, want): (Vec<PackName>, Vec<PackName>) = named.iter().partition(|p| fresh.binary_search(p).is_ok());
        if let Some(b) = base {
            let found = find_in(&self.store, b, &want)?;
            let mut st = self.state();
            if st.outside.0 == base {
                st.outside.1.extend(want.iter().filter(|p| found.binary_search(p).is_err()));
            }
            held.extend(found);
        }
        held.sort();
        let mut added: BTreeSet<PackName> = fresh.iter().copied().collect();
        let mut removed = BTreeSet::new();
        // The packs that the collector named can be gone by now.
        for p in held {
            // The collector knows nothing of hits that are not published, so a
            // pack that this writer still needs stays.
            if self.state().noted(&p) {
                continue;
            }
            match self.store.moved(p)? {
                // All that the last commit needs of it is in the others.
                Some(to) => {
                    added.extend(to);
                    removed.insert(p);
                }
                // A pack with no live object goes with no record. A read is
                // sure that it is gone, a list is not.
                None if self.store.table(p)?.is_none() => {
                    removed.insert(p);
                }
                None => {}
            }
        }
        let added = added.into_iter().filter(|p| !removed.contains(p)).collect();
        Ok(Delta { added, removed: removed.into_iter().collect() })
    }

    /// The list of the head of the branch (`None` for a lease or a branch
    /// with no head). After a swap with an unknown result, the branch is
    /// read again first. The caller holds `listing`.
    fn head_list(&self) -> Result<Option<SnapName>> {
        let mut held = self.held();
        self.sync(&mut held)?;
        Ok(match &held.place {
            Place::Branch(b) => b.head.as_ref().and_then(list_of),
            Place::Lease => None,
        })
    }

    /// The commit with the list `list`, made from `base` with `d`, is the
    /// head: the named packs that `base` does not hold are not in `list`
    /// either, but for the added ones.
    fn landed(&self, base: Option<SnapName>, d: &Delta, list: Option<SnapName>) {
        let mut st = self.state();
        let State { outside, excluded, .. } = &mut *st;
        if outside.0 != base {
            *outside = (list, HashSet::new());
            return;
        }
        outside.0 = list;
        outside.1.extend(d.removed.iter().copied());
        outside.1.retain(|p| excluded.contains_key(p) && d.added.binary_search(p).is_err());
    }

    /// The commit worked: the older generations need nothing any more.
    fn published(&self, cut: u64) -> MutexGuard<'_, State> {
        let mut st = self.state();
        let keep = st.keep_from(cut);
        st.hits = st.hits.split_off(&keep);
        st.own.retain(|_, o| o.0 >= keep);
        let State { own, own_nums, .. } = &mut *st;
        own_nums.retain(|_, n| own.contains_key(n));
        st
    }

    /// Publishes a tag. Each tag is made one time. It covers all puts that
    /// ended before, but those of a [`Stream`] that still runs.
    pub fn publish(&self, tag: &str, root: ObjectId, kind: u8, note: &[u8]) -> Result<Commit> {
        let key = key_of(tag)?;
        let _one = lock(&self.tag);
        if let Some(done) = self.settle(&key, root, kind, note)? {
            return Ok(done);
        }
        let (cut, fresh) = self.prepare(&root)?;
        // The tag shares the pages of the list of the head (D-10); the head
        // names them until the lease names the tag.
        let _listing = lock(&self.listing);
        let base = self.head_list()?;
        let d = self.delta(base, &fresh)?;
        let (merged, _flight) = self.merge_list(base, &d)?;
        let commit = Commit {
            mark: self.store.random()?,
            number: 1,
            root,
            kind,
            note: note.to_vec(),
            cover: None,
            snap: None,
            list: merged.list,
        };
        self.make_tag(&key, commit, Some(cut))
    }

    /// Makes a tag for the commit that a held reader has, with its packs. It
    /// refuses as [`Writer::open_branch_from`] does. A tag is made one time.
    /// Nothing that this writer put is covered.
    pub fn publish_from(
        &self,
        tag: &str,
        from: &Reader,
        root: ObjectId,
        kind: u8,
        note: &[u8],
    ) -> Result<Commit> {
        let key = key_of(tag)?;
        let _one = lock(&self.tag);
        if let Some(done) = self.settle(&key, root, kind, note)? {
            return Ok(done);
        }
        let commit = Self::adopted(&self.store, from, root, kind, note)?;
        self.make_tag(&key, commit, None)
    }

    /// [`Writer::publish`] with a snapshot metadata object (OBJ-02, D-09): the
    /// object has every tree node of the commit and the place of every packed
    /// object that it reaches; the commit names it, and its packs are the
    /// dictionary of the object. `refs` gives the links of the nodes.
    pub fn publish_with_snapshot(&self, tag: &str, root: ObjectId, kind: u8, note: &[u8], refs: &dyn Refs) -> Result<Commit> {
        let key = key_of(tag)?;
        let _one = lock(&self.tag);
        if let Some(done) = self.settle(&key, root, kind, note)? {
            return Ok(done);
        }
        let (cut, fresh) = self.prepare(&root)?;
        let packs = {
            let _listing = lock(&self.listing);
            let base = self.head_list()?;
            let d = self.delta(base, &fresh)?;
            // The build holds the packs of its dictionary (`snap_make`).
            changed_vec(&self.store, base, &d.added, &d.removed)?
        };
        let (built, _flight) = self.build_snapshot(root, kind, refs, &packs, &|ids| self.get_many(ids), None, None)?;
        let commit = Commit {
            mark: self.store.random()?,
            number: 1,
            root,
            kind,
            note: note.to_vec(),
            cover: None,
            snap: Some(built.name),
            list: None,
        };
        self.make_tag(&key, commit, Some(cut))
    }

    /// [`Writer::publish_from`] with a snapshot metadata object, as
    /// [`Writer::publish_with_snapshot`]. The nodes are read through `from`.
    ///
    /// The commit of `from` can be a plain commit: the collector does not
    /// keep its packs whole. So this writer holds each pack of the dictionary
    /// from before the build to the tag swap, as the pack of a hit (#531): a
    /// round that condemns one waits for this lease, and the lease saves it.
    /// A pack that a round named before this writer held it is not in the
    /// dictionary. The build uses the packs of its `moved/` record. When it
    /// has no record, the build reads the objects that it needs from it
    /// through `from` and copies them to new packs of this writer, as a put
    /// that gives no hit in such a pack does (#540). Thus the dictionary has
    /// only held packs and new packs, a reader of the tag never reads a
    /// `moved/` record, and the call does not wait for a round.
    pub fn publish_from_with_snapshot(
        &self,
        tag: &str,
        from: &Reader,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        refs: &dyn Refs,
    ) -> Result<Commit> {
        let key = key_of(tag)?;
        let _one = lock(&self.tag);
        if let Some(done) = self.settle(&key, root, kind, note)? {
            return Ok(done);
        }
        let commit = Self::adopted(&self.store, from, root, kind, note)?;
        let _held = Adopting { w: self };
        let (list, packs) = self.hold_packs(from.commit())?;
        let level = self.store.t.zstd_level;
        if !zstd::compression_level_range().contains(&level) {
            return Err(bad("the zstd level is out of range"));
        }
        let before: HashSet<PackName> = self.own_packs().into_iter().collect();
        let mut held = |p: PackName| self.state().hold_pack(p, list);
        let mut copy = |id: ObjectId, data: &[u8]| {
            let z = pack::compress(&self.store.codecs, data, level);
            let (stored, kind) = z.as_deref().map_or((data, 0), |z| (z, 1));
            // No hit: the copy must be in a new pack of this writer.
            self.store_new(id, stored, data.len() as u32, kind, false)
        };
        let mut done = || {
            self.flush()?;
            let new: Vec<PackName> = self.own_packs().into_iter().filter(|p| !before.contains(p)).collect();
            // The lease saves them to the tag swap, also when a commit of
            // another thread ends their generation.
            let mut st = self.state();
            for p in &new {
                st.adopted.insert(*p);
            }
            Ok(new)
        };
        let mut keep = snap_make::Keep { held: &mut held, copy: &mut copy, done: &mut done };
        let get = |ids: &[ObjectId]| from.get_many(ids);
        let (built, _flight) = self.build_snapshot(root, kind, refs, &packs, &get, Some(from), Some(&mut keep))?;
        let all = {
            let mut st = self.state();
            built.packs.iter().all(|p| st.hold_pack(*p, list))
        };
        if !all {
            return Err(corrupt("the snapshot build named a pack that this writer does not hold"));
        }
        let commit = Commit { snap: Some(built.name), list: None, ..commit };
        self.make_tag(&key, commit, None)
    }

    /// Holds the packs of the commit of `from` for its snapshot build (#531,
    /// option 1). The lease of this writer is there, so the order is the one
    /// of each hit: the lease, then `gc/state`, then the packs (A7).
    ///
    /// A pack that a round named before this writer held it gives no hold.
    /// Then the packs of its `moved/` record are held in its place. A pack
    /// with no record is left out: the build copies the objects that it
    /// needs from it (#540). No wait for a round.
    ///
    /// Gives the number of the list (see `State::hold_pack`) and the held
    /// packs, in the order of the commit. The list of the commit is read one
    /// page at a time; the held packs are the dictionary of the build
    /// (`snap_make` holds them).
    fn hold_packs(&self, source: &Commit) -> Result<(u64, Vec<PackName>)> {
        let list = {
            let mut st = self.state();
            st.lists += 1;
            st.lists
        };
        if let Some((gc, _)) = self.store.gc_state()? {
            self.state().see(&gc);
        }
        // The packs that a moved/ record named: the packs of the list come
        // one time each, these can come more times.
        let mut seen = HashSet::new();
        let mut held = Vec::new();
        commit_packs(&self.store, source, &mut |page| {
            let mut todo: VecDeque<PackName> = VecDeque::new();
            for p in page {
                todo.push_back(*p);
                let mut first = true;
                while let Some(p) = todo.pop_front() {
                    if !std::mem::take(&mut first) && !seen.insert(p) {
                        continue;
                    }
                    if self.state().hold_pack(p, list) {
                        held.push(p);
                    } else if let Some(to) = self.store.moved(p)? {
                        todo.extend(to);
                    }
                }
            }
            Ok(())
        })?;
        Ok((list, held))
    }

    /// Builds and stores the snapshot object of a commit (`snap_make`), with
    /// the packs that it may name and its copies when `keep` is there. Its
    /// origin number comes from the pack number counter and stays in the
    /// in-flight set until the returned guard is dropped: the caller drops it
    /// after the commit is in the lease (D-16). The build renews the lease of
    /// this writer, and the hold of `from`, every `Tuning::renew_every`.
    #[allow(clippy::too_many_arguments, reason = "the parts of a commit, its reader and the packs that it may name")]
    fn build_snapshot(
        &self,
        root: ObjectId,
        kind: u8,
        refs: &dyn Refs,
        packs: &[PackName],
        get: &GetMany<'_>,
        from: Option<&Reader>,
        keep: Option<&mut snap_make::Keep<'_>>,
    ) -> Result<(Built, InFlight<'_>)> {
        let flight = InFlight { w: self, num: self.take_num() };
        let origin = crate::snapshot::Origin { writer: self.id, num: flight.num };
        let every = self.store.t.renew_every();
        let mut renewed = self.store.clock.now();
        let mut beat = || -> Result<()> {
            let now = self.store.clock.now();
            if now.saturating_sub(renewed) >= every {
                self.renew()?;
                if let Some(r) = from {
                    r.renew()?;
                }
                renewed = now;
            }
            Ok(())
        };
        let built = match snap_make::make_keeping(&self.store, origin, root, kind, refs, packs, get, &mut beat, keep) {
            // A long stop of this process can end its lease (or the hold of
            // `from`), and then a collector can delete the packs that it
            // needs. That is a lost lease, not a missing object.
            Err(Error::Missing(what)) => {
                self.renew()?;
                if let Some(r) = from {
                    r.renew()?;
                }
                return Err(Error::Missing(what));
            }
            r => r?,
        };
        Ok((built, flight))
    }

    /// Finishes an earlier tag with an unknown result. Gives its commit when it
    /// is the one of this call.
    fn settle(&self, key: &str, root: ObjectId, kind: u8, note: &[u8]) -> Result<Option<Commit>> {
        let Some(done) = self.finish_pending()? else {
            return Ok(None);
        };
        let mut held = self.held();
        let same = done.root == root && done.kind == kind && done.note == note;
        let this = same && held_key(&held) == key;
        let ended = self.sync(&mut held).and_then(|()| self.end_tag(&mut held));
        if this {
            // The tag is there. When the lease is lost, the next call says so.
            return Ok(Some(done));
        }
        ended?;
        Ok(None)
    }

    /// The lease steps of a tag: the commit is in the lease, then the tag is
    /// made, then the lease forgets it. The caller holds `tag`. The tag is made
    /// with no `held`: a renew can swap the lease meanwhile (the lease keeps
    /// `committing`), so the record of a live writer keeps changing also when
    /// the tag call is slow. The lease is read again before the last swap when
    /// a swap between had an unknown result.
    fn make_tag(&self, key: &str, commit: Commit, cut: Option<u64>) -> Result<Commit> {
        // As for a commit: the delta before the swap that names the tag.
        self.write_delta();
        {
            let mut held = self.held();
            self.sync(&mut held)?;
            held.lease.committing = Some((key.to_string(), commit.clone()));
            if let Err(e) = self.swap(&mut held) {
                // Nobody can see a tag. After a swap that worked all the same, the
                // next call finishes it.
                return Err(self.unfinished(&mut held, e, &commit));
            }
        }
        let made = self.store.create_tag(key, &commit);
        let mut held = self.held();
        if let Err(e) = made {
            if matches!(e, Error::NameTaken) {
                self.sync(&mut held)?;
                self.end_tag(&mut held)?;
                return Err(e);
            }
            return Err(self.unfinished(&mut held, e, &commit));
        }
        // The writer of a branch has data that only its next commit needs.
        if let (Some(cut), Place::Lease) = (cut, &held.place) {
            drop(self.published(cut));
        }
        // The tag is there. When this fails, the next call says so.
        let _ = self.sync(&mut held).and_then(|()| self.end_tag(&mut held));
        Ok(commit)
    }

    fn unfinished(&self, held: &mut Held, e: Error, commit: &Commit) -> Error {
        match e {
            Error::Store(e) => {
                held.pending = Some(commit.clone());
                Error::Unfinished(e)
            }
            e => e,
        }
    }

    /// Finishes a tag with an unknown result. Gives its commit when it is
    /// published. The tag is made with no `held`, as in [`Writer::make_tag`];
    /// the caller holds `tag` or owns the writer.
    fn finish_pending(&self) -> Result<Option<Commit>> {
        let (key, c) = {
            let mut held = self.held();
            let Some(commit) = held.pending.clone() else {
                return Ok(None);
            };
            self.sync(&mut held)?;
            let mine = held.lease.committing.clone();
            match mine.filter(|(_, c)| c.mark == commit.mark) {
                Some(kc) => kc,
                None => {
                    // The first swap did not work, and it never will.
                    held.pending = None;
                    held.lease.committing = None;
                    return Ok(None);
                }
            }
        };
        let made = self.store.create_tag(&key, &c);
        let mut held = self.held();
        match made {
            Ok(()) => {
                held.pending = None;
                Ok(Some(c))
            }
            Err(Error::NameTaken) => {
                held.pending = None;
                self.sync(&mut held)?;
                self.end_tag(&mut held)?;
                Err(Error::NameTaken)
            }
            Err(Error::Store(e)) => Err(Error::Unfinished(e)),
            Err(e) => Err(e),
        }
    }

    /// The tag is there, or it is taken: the lease says nothing of it any more.
    fn end_tag(&self, held: &mut Held) -> Result<()> {
        held.lease.committing = None;
        {
            let st = self.state();
            held.lease.saved = st.saved(0);
            held.lease.floor = st.floor(0);
        }
        self.swap(held)
    }

    /// Commits to the branch. Only this makes the new root visible, with one
    /// swap. It covers all puts that ended before, but those of a [`Stream`]
    /// that still runs.
    pub fn commit(&self, root: ObjectId, kind: u8, note: &[u8]) -> Result<Commit> {
        self.commit_at(root, kind, note, None)
    }

    /// [`Writer::commit`] with a snapshot metadata object, as
    /// [`Writer::publish_with_snapshot`]: for the end of a seed. A timed
    /// commit of a branch gets none (D-16).
    pub fn commit_with_snapshot(&self, root: ObjectId, kind: u8, note: &[u8], refs: &dyn Refs) -> Result<Commit> {
        self.commit_with(root, kind, note, None, Some(refs))
    }

    /// The same, with the position of the journal that the commit covers.
    pub(crate) fn commit_at(
        &self,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        cover: Option<(u128, u64)>,
    ) -> Result<Commit> {
        self.commit_with(root, kind, note, cover, None)
    }

    /// A commit, with a snapshot object when `refs` is given. The object is
    /// built before `held` is taken: the build reads the store for a long time.
    pub(crate) fn commit_with(
        &self,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        cover: Option<(u128, u64)>,
        refs: Option<&dyn Refs>,
    ) -> Result<Commit> {
        self.commit_on(root, kind, note, cover, refs, None)
    }

    /// [`Writer::commit_with`]. The list of the commit is the list of the
    /// head with the change of this commit (D-10), or with `seed` the list
    /// `seed` with it (a seam of the tests).
    fn commit_on(
        &self,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        cover: Option<(u128, u64)>,
        refs: Option<&dyn Refs>,
        seed: Option<Option<SnapName>>,
    ) -> Result<Commit> {
        let (cut, fresh) = self.prepare(&root)?;
        let _listing = lock(&self.listing);
        {
            let mut held = self.held();
            if let Some(h) = self.landed_before(&mut held, root, kind, note, cover)? {
                drop(held);
                drop(self.published(cut));
                return Ok(h);
            }
        }
        let base = match seed {
            Some(b) => b,
            None => self.head_list()?,
        };
        let d = self.delta(base, &fresh)?;
        // The list object or the snapshot object of the commit. Its first
        // origin number stays in flight until the commit is in the lease.
        let (snap, list, _flight) = match refs {
            None => {
                let (merged, flight) = self.merge_list(base, &d)?;
                (None, merged.list, flight)
            }
            Some(refs) => {
                // The build of a snapshot object holds the packs of its
                // dictionary (`snap_make`), so here the list is in RAM.
                let packs = changed_vec(&self.store, base, &d.added, &d.removed)?;
                let (built, flight) = self.build_snapshot(root, kind, refs, &packs, &|ids| self.get_many(ids), None, None)?;
                (Some(built.name), None, flight)
            }
        };
        // D11: the packs are durable and the list object is there; the delta
        // comes before the swap that names the commit.
        self.write_delta();
        let mut held = self.held();
        if let Some(h) = self.landed_before(&mut held, root, kind, note, cover)? {
            drop(held);
            drop(self.published(cut));
            return Ok(h);
        }
        let now = match &held.place {
            Place::Branch(b) => b.head.as_ref().and_then(list_of),
            Place::Lease => None,
        };
        if seed.is_none() && now != base {
            // Only this writer moves the head while its lease is live, and
            // `listing` orders its commits: another head is another writer.
            // The lease is lost, as at each other exit with `LeaseLost`: the
            // drop of `held` (after the lock is let go, D-06) sets
            // `Core::lost` and wakes the puts that wait for a slot.
            held.lost = true;
            return Err(Error::LeaseLost);
        }
        let mark = self.store.random()?;
        let old = match &held.place {
            Place::Branch(b) => b.clone(),
            Place::Lease => return Err(bad("this writer has no branch")),
        };
        let commit = Commit {
            mark,
            number: old.head.as_ref().map_or(0, |h| h.number) + 1,
            root,
            kind,
            note: note.to_vec(),
            cover,
            snap,
            list,
        };
        let mut marks = old.marks.clone();
        marks.push(mark);
        marks.drain(..marks.len().saturating_sub(MARKS));
        let lease = held.lease.clone();
        let before = {
            let mut st = self.state();
            let keep = st.keep_from(cut);
            held.lease.saved = st.saved(keep);
            held.lease.floor = st.floor(keep);
            // From now on a hit counts only when this lease saves its pack.
            std::mem::replace(&mut st.keep, keep)
        };
        held.place = Place::Branch(Branch {
            head: Some(commit.clone()),
            marks,
            ..old.clone()
        });
        match self.swap(&mut held) {
            Ok(()) => {
                drop(held);
                drop(self.published(cut));
                self.landed(base, &d, list_of(&commit));
                Ok(commit)
            }
            Err(e) => {
                // A swap that can still land keeps the stricter rule.
                if !held.unsure {
                    self.state().keep = before;
                }
                held.place = Place::Branch(old);
                held.lease = lease;
                match e {
                    Error::Store(e) if held.unsure => Err(Error::Unfinished(e)),
                    e => Err(e),
                }
            }
        }
    }

    /// After a swap with an unknown result: reads the branch, and gives its
    /// head when it is a commit of this call that worked after all (the
    /// same root, kind, note and cover).
    fn landed_before(
        &self,
        held: &mut Held,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        cover: Option<(u128, u64)>,
    ) -> Result<Option<Commit>> {
        let before = match (&held.place, held.unsure) {
            (Place::Branch(b), true) => Some(b.marks.last().copied()),
            (Place::Branch(_), false) => None,
            (Place::Lease, _) => return Err(bad("this writer has no branch")),
        };
        self.sync(held)?;
        if let (Some(before), Place::Branch(b)) = (before, &held.place) {
            // An earlier call with an unknown result worked after all.
            let h = b.head.clone().filter(|h| Some(h.mark) != before);
            return Ok(h.filter(|h| h.root == root && h.kind == kind && h.note == note && h.cover == cover));
        }
        Ok(None)
    }

    /// Ends the writer. What it did not publish goes. It first ends the
    /// upload threads, and waits for each thread to end the upload that it
    /// runs. That wait has no stall limit: a backend call that never returns
    /// keeps it.
    pub fn close(mut self) -> Result<()> {
        // No other writer of the set asks this one any more.
        drop(self.sibling.take());
        // No upload runs after the lease ends: the threads end their uploads
        // first.
        self.uploads.stop();
        if self.finish_pending()?.is_some() {
            self.held().lease.committing = None;
        }
        let mut held = self.held();
        self.sync(&mut held)?;
        let (space, new) = match &held.place {
            Place::Lease => (Space::Lease, Vec::new()),
            Place::Branch(b) => {
                let free = Branch {
                    lease: None,
                    ..b.clone()
                };
                (Space::Branch, free.to_bytes())
            }
        };
        let values = &*self.store.values;
        match swap_sure(values, space, &self.key, Some(&held.version), &new) {
            Err(e) if e.kind == ErrorKind::CasConflict => {
                // Another one ended the lease: its lock file has no use now.
                drop(held);
                if let Some(lock) = self.own.take() {
                    lock.remove();
                }
                return Err(Error::LeaseLost);
            }
            r => r?,
        };
        // The lease of a writer of tags, or the marker of a branch writer.
        let own = self.id.to_string();
        self.store.again(|| values.remove(Space::Lease, &own))?;
        drop(held);
        // The record is gone: the lock file of its proof goes too.
        if let Some(lock) = self.own.take() {
            lock.remove();
        }
        Ok(())
    }
}


impl crate::reserve::Keeper for Core {
    /// Ends each reservation of `claim` in this core, as an event of the
    /// slot wait: the change, then `events`, then the wake, with no lost
    /// wake (see `Writer::slot_turn`). The caller holds no lock of this core.
    fn unreserve(&self, claim: &Arc<crate::reserve::Claim>) {
        let mut fl = lock(&self.flight);
        if fl.reserved.end(claim) {
            fl.events = fl.events.wrapping_add(1);
            drop(fl);
            self.slot.notify_all();
        }
    }
}

impl Core {
    /// Adds 1 to `Flight::events` under the `flight` lock, and wakes each put
    /// that waits for a slot, after the lock is let go. The caller holds no
    /// lock of the writer that comes after `flight` in the lock order (the
    /// thread list of `uploads`, `held`, `state`): this takes `flight`.
    fn wake_slot_waiters(&self) {
        let mut fl = lock(&self.flight);
        fl.events = fl.events.wrapping_add(1);
        drop(fl);
        self.slot.notify_all();
    }

    /// Registers `claim` for the kind `large` (see [`crate::SlotReservation`]),
    /// when that kind has no reservation and no other writer keeps `claim`.
    /// The caller holds `fl`, the `flight` lock of this core, and found no
    /// free slot of that kind. No wake: a reservation only keeps a slot.
    fn reserve(self: &Arc<Self>, fl: &mut Flight, large: bool, claim: Arc<crate::reserve::Claim>) {
        let keeper: Arc<dyn crate::reserve::Keeper> = Arc::clone(self) as Arc<dyn crate::reserve::Keeper>;
        fl.reserved.register(large, claim, &keeper);
    }

    /// The pack whose write ended that the index of places of this writer
    /// names for `id`, for the sibling lookup of another writer
    /// ([`Siblings`]). The index has an entry only for a pack whose write
    /// ended (`write_pack` adds it after the backend said Ok) or a durable
    /// pack whose table was read; an object in an open or sealed pack that is
    /// not written is only in `fresh`, and gives no answer. A pack that the
    /// collector excluded and that this writer did not note gives none
    /// either. An error of the index is no answer: the lookup is advisory.
    /// Takes the state lock of this writer only.
    pub(crate) fn durable_pack(&self, id: &ObjectId) -> Option<PackName> {
        let st = lock(&self.state);
        if st.fresh.contains(id) {
            return None;
        }
        let l = st.index.find(id).ok()??;
        let pack = *st.packs.get(l.pack as usize)?;
        if st.excluded.contains_key(&pack) && !st.noted(&pack) {
            return None;
        }
        Some(pack)
    }

    /// The loop of an upload thread: it takes a queued pack, uploads
    /// it, and waits for the next one, until the writer stops the threads.
    fn serve(&self) {
        loop {
            let job = {
                let mut fl = lock(&self.flight);
                loop {
                    if fl.stop {
                        return;
                    }
                    if let Some(job) = fl.queue.pop_front() {
                        break job;
                    }
                    fl.idle += 1;
                    fl = self.work.wait(fl).unwrap_or_else(|e| e.into_inner());
                    fl.idle -= 1;
                }
            };
            // The error is in `Flight::failed`: the next put or flush gives it.
            // A panic of the upload is an error of it too (see `Unwound`),
            // and the thread lives on for the next job (WR-01 of the phase 57
            // review): a thread that ended would leave its queued jobs with
            // no thread.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.upload(job, true)));
        }
    }

    /// Uploads a sealed pack, with no lock held. After an error the pack stays
    /// in the list, with its objects, for the next try. An upload thread
    /// (`background`) keeps the first error in `Flight::failed`, under the
    /// same lock that marks the pack failed: a flush never sees the failed
    /// pack without the error.
    fn upload(&self, job: Job, background: bool) -> Result<()> {
        let unwound = Unwound { core: self, seq: job.seq, background, counted: std::cell::Cell::new(false) };
        let done = self.write_pack(&job);
        // The write returned: progress of the store, before the end is
        // counted under the slot lock (the gap of #851, plan 71-18).
        self.store.note_write_ended();
        #[cfg(feature = "conformance")]
        {
            let hook = lock(&self.after_write).clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        {
            let mut fl = lock(&self.flight);
            match &done {
                Ok(()) => {
                    fl.packs.retain(|s| s.seq != job.seq);
                    // Nobody else reads this buffer now: it serves the next pack.
                    if let Ok(mut buf) = Arc::try_unwrap(job.data) {
                        buf.clear();
                        fl.spare = buf;
                    }
                }
                Err(e) => {
                    if let Some(s) = fl.packs.iter_mut().find(|s| s.seq == job.seq) {
                        s.busy = false;
                        // A try used the number of the seal.
                        s.num = None;
                    }
                    if background && fl.failed.is_none() {
                        fl.failed = Some(again(e));
                    }
                }
            }
            // The end of an upload, ok or error, is one step of the store. A
            // waiter that sees the new count under the lock also sees the
            // pack list as this end left it.
            self.store.progress.fetch_add(1, Ordering::Release);
            fl.events = fl.events.wrapping_add(1);
            unwound.counted.set(true);
        }
        self.slot.notify_all();
        done
    }

    /// A new pack number, held in `writing` until the caller's write ends.
    fn take_num(&self) -> u64 {
        let mut st = lock(&self.state);
        let num = st.next;
        st.next += 1;
        st.writing.insert(num);
        num
    }

    /// Writes the bytes of a sealed pack. The pack is the own one of this
    /// writer only after the backend said Ok.
    fn write_pack(&self, job: &Job) -> Result<()> {
        let len = job.data.len() as u64;
        let mut done = Err(Error::LeaseLost);
        // The number of the seal goes out with the first try only. Each later
        // try (after an unclear answer, or a new upload of a pack that
        // failed) takes a new number and writes a copy with that origin in
        // its tail: other bytes under another name, so a name and a key are
        // sent one time only.
        let mut first = job.num;
        for _ in 0..4 {
            let (num, data) = match first.take() {
                Some(num) => (num, Arc::clone(&job.data)),
                None => {
                    let num = self.take_num();
                    let mut copy = job.data.to_vec();
                    pack::set_origin(&mut copy, Origin { writer: self.id, num });
                    (num, Arc::new(copy))
                }
            };
            let key = PackKey(pack::key_of(self.store.hasher, &data).0);
            let name = PackName { key, len };
            let wrote = self.store.packs.write_shared(name, data);
            let mut st = lock(&self.state);
            st.writing.remove(&num);
            match wrote {
                Ok(()) => {
                    let generation = st.generation;
                    st.own.insert(num, (generation, name));
                    st.own_nums.insert(key, num);
                    st.add(name, &job.entries)?;
                    for (id, _) in job.entries.iter() {
                        st.fresh.remove(id);
                    }
                    drop(st);
                    // The entries of the next delta (D6), with no other lock.
                    if self.delta_on.load(Ordering::Relaxed) {
                        lock(&self.delta).add(&self.store, name, &job.entries);
                    }
                    return Ok(());
                }
                Err(e) if unclear(e.kind) => done = Err(e.into()),
                Err(e) => {
                    done = Err(e.into());
                    break;
                }
            }
            drop(st);
            self.store.clock.sleep(Duration::from_millis(20));
        }
        done
    }
}

/// A copy of an error of an upload thread, for each call that gives it
/// (`Flight::failed`): the kind, the call and the text stay.
fn again(e: &Error) -> Error {
    e.copy()
}

fn held_key(held: &Held) -> &str {
    held.lease.committing.as_ref().map_or("", |(k, _)| k)
}

/// #719: adds the bad copies that an index build skipped, each one only when
/// the index has no other place of its object. A pin takes such a copy, and a
/// read of it is Corrupt, not Missing.
pub(crate) fn add_bad(index: &mut Index, skipped: Vec<(ObjectId, Loc)>) -> Result<()> {
    for (id, l) in skipped {
        if index.find(&id)?.is_none() {
            index.add(id, l)?;
        }
    }
    Ok(())
}

fn new_index(store: &Store) -> Index {
    let scratch = Arc::new(TempScratch::new(&store.scratch));
    Index::new(scratch, store.t.index_in_ram, store.t.index_cache)
}

/// Gives each id of `ids` with no part yet that the entries of a pack buffer
/// have its part in `out`: the object is checked in the buffer and its bytes
/// are written into one decode buffer (decompressed, or copied as they are).
/// `at` gives the place of an id in `entries`: the work is for each id, not
/// for each entry of the pack (#514).
fn from_buffer_into(
    store: &Store,
    data: &[u8],
    entries: &[(ObjectId, Loc)],
    at: &HashMap<ObjectId, u32>,
    ids: &[ObjectId],
    out: &mut Fetching,
) -> Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let missing = out.missing();
    let found: Vec<(usize, &Loc)> = missing
        .into_iter()
        .filter_map(|i| at.get(&ids[i]).and_then(|k| entries.get(*k as usize)).map(|(_, l)| (i, l)))
        .collect();
    let mut dec = Decode::new(found.iter().map(|(_, l)| l.raw as usize).sum());
    for (i, l) in found {
        let from = l.off as usize;
        let stored = data.get(from..from + l.stored as usize);
        if !stored.is_some_and(|s| dec.put(store, out, i, &ids[i], l, s)) {
            return Err(corrupt(format_args!("object {}", ids[i].to_hex())));
        }
    }
    Ok(())
}

/// The objects of an open pack in a copy of their stored bytes: the index of
/// the id, the place in the pack, and the range in the copy.
type Copied = Vec<(usize, Loc, Range<usize>)>;

/// Copies the stored bytes of the objects of `ids` that the open packs have
/// (the first pack that has an id gives it) into one pooled buffer, with no
/// check. The caller holds the lock of the packs, and checks the copy after
/// it drops the lock ([`check_copied`]).
fn copy_stored(store: &Store, opens: &[&Open], ids: &[ObjectId]) -> Result<(Option<PooledBuf>, Copied)> {
    let mut at: Vec<(usize, &Open, Loc)> = Vec::new();
    let mut taken = vec![false; ids.len()];
    for open in opens {
        for (i, id) in ids.iter().enumerate() {
            if taken[i] {
                continue;
            }
            if let Some((_, l)) = open.at.get(id).and_then(|k| open.entries.get(*k as usize)) {
                at.push((i, open, *l));
                taken[i] = true;
            }
        }
    }
    if at.is_empty() {
        return Ok((None, Vec::new()));
    }
    let mut copy = store.buffers.take(at.iter().map(|(_, _, l)| l.stored as usize).sum());
    let mut found = Vec::with_capacity(at.len());
    for (i, open, l) in at {
        let from = l.off as usize;
        let Some(stored) = open.data.get(from..from + l.stored as usize) else {
            return Err(corrupt(format_args!("object {}", ids[i].to_hex())));
        };
        let start = copy.len();
        copy.extend_from_slice(stored);
        found.push((i, l, start..copy.len()));
    }
    Ok((Some(copy), found))
}

/// Checks the objects that [`copy_stored`] copied, with no lock held. An
/// object as it is (kind 0) keeps its part in the copy, a kind 1 object is
/// decompressed into a decode buffer. The copy is kept only when a part is in
/// it. `decoded_bytes` counts the bytes of each object once (the copy of a
/// kind 0 object, the decompressed bytes of a kind 1 object).
fn check_copied(store: &Store, copy: Option<PooledBuf>, found: Copied, ids: &[ObjectId], out: &mut Fetching) -> Result<()> {
    let Some(copy) = copy else {
        return Ok(());
    };
    let mut dec = Decode::new(found.iter().filter(|(_, l, _)| l.kind == 1).map(|(_, l, _)| l.raw as usize).sum());
    let mut here = Vec::new();
    for (i, l, r) in found {
        #[cfg(test)]
        tests::on_ram_check();
        let stored = &copy[r.clone()];
        let good = match l.kind {
            1 => dec.put(store, out, i, &ids[i], &l, stored),
            _ => pack::check_into(&store.codecs, store.hasher, &ids[i], &l, stored, &mut []).is_some(),
        };
        if !good {
            return Err(corrupt(format_args!("object {}", ids[i].to_hex())));
        }
        if l.kind != 1 {
            out.counts.decoded_bytes += r.len() as u64;
            here.push((i, r));
        }
    }
    if !here.is_empty() {
        let b = out.push(copy);
        for (i, r) in here {
            out.set(i, b, r);
        }
    }
    Ok(())
}

/// The request can have worked, or can work later.
fn unclear(k: ErrorKind) -> bool {
    matches!(
        k,
        ErrorKind::Ambiguous | ErrorKind::Transient | ErrorKind::TimedOut
    )
}

/// Waits until a value changes (false), or until `most` has passed with no
/// change (true). `progress` gets the time that was waited after each look.
fn dead(
    store: &Store,
    space: Space,
    key: &str,
    version: &Version,
    most: Duration,
    progress: &dyn Fn(Duration),
) -> Result<bool> {
    let start = store.clock.now();
    while store.clock.now() - start < most {
        store.clock.sleep(store.t.poll);
        match store.get(space, key)? {
            Some((_, v)) if v == *version => progress(store.clock.now() - start),
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// A lease that an open or an end of a dead lease looks at.
pub(crate) struct Item<'a> {
    /// The key of the branch.
    pub key: &'a str,
    /// The version of its record, where the lease was read.
    pub version: &'a Version,
    pub lease: &'a Lease,
    /// The proof of the one that looks.
    pub alive: Option<&'a Alive>,
}

/// What the proof says about the writer of a lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Proven {
    /// Dead: row 1, or row 2 after a watch with no change.
    Dead(Verdict),
    /// The record changed in the watch: a live writer renewed it.
    Live,
    /// No proof (row 3).
    Unknown,
}

/// The one rule for the open and for the delete paths: judges each lease with
/// [`judge`]. Row 1 is dead at once. All leases of row 2 share one watch of
/// `renew + poll`: a record that changes in it has a live writer, one that
/// does not is dead. Row 3 gives `Unknown`, with no wait. `progress` gets the
/// index of the item, the time waited and the most time, after each look.
pub(crate) fn proven_dead(store: &Store, items: &[Item], progress: &dyn Fn(usize, Duration, Duration)) -> Result<Vec<Proven>> {
    proven(store, items, progress, true)
}

/// [`proven_dead`]; with `watch` false, row 2 is `Unknown` with no watch (only
/// row 1 is a proof).
fn proven(store: &Store, items: &[Item], progress: &dyn Fn(usize, Duration, Duration), watch: bool) -> Result<Vec<Proven>> {
    let mut out: Vec<Proven> = items
        .iter()
        .map(|i| match judge(i.lease.alive.as_ref(), i.alive) {
            Verdict::SameKernel => Proven::Dead(Verdict::SameKernel),
            Verdict::Restarted if watch => Proven::Dead(Verdict::Restarted),
            Verdict::Restarted | Verdict::Unknown => Proven::Unknown,
        })
        .collect();
    // A restart is only a guess until the watch has ended: a clone with the
    // same machine id is alive and renews.
    let mut watching: Vec<usize> = (0..items.len()).filter(|n| out[*n] == Proven::Dead(Verdict::Restarted)).collect();
    let most = store.t.renew + store.t.poll;
    let start = store.clock.now();
    while !watching.is_empty() && store.clock.now() - start < most {
        store.clock.sleep(store.t.poll);
        let mut still = Vec::new();
        for n in watching {
            let i = &items[n];
            match store.get(Space::Branch, i.key)? {
                Some((_, v)) if v == *i.version => {
                    progress(n, store.clock.now() - start, most);
                    still.push(n);
                }
                _ => out[n] = Proven::Live,
            }
        }
        watching = still;
    }
    Ok(out)
}

/// Ends the leases of the writers that [`proven_dead`] judges dead: the tag
/// that a dead writer started is finished, and then the lease is cleared with
/// a compare-and-swap on the version that was judged. True for each lease that
/// is ended. A lease that is live or unknown, or that changed in between, gives
/// false and no wait for `expire`.
///
/// With `watch` false only row 1 ends a lease: a lease of another boot stays,
/// with no watch (a live writer that does not renew, such as the target of
/// `rehash`, must not be ended by a watch).
pub(crate) fn end_dead(store: &Store, items: &[Item], progress: &dyn Fn(usize, Duration, Duration), watch: bool) -> Result<Vec<bool>> {
    let proven = proven(store, items, progress, watch)?;
    let mut out = Vec::with_capacity(items.len());
    for (item, p) in items.iter().zip(proven) {
        if !matches!(p, Proven::Dead(_)) {
            out.push(false);
            continue;
        }
        finish_tag(store, item.lease)?;
        let new = match store.get_branch(item.key)? {
            Some((Some(b), v)) if v == *item.version => Branch { lease: None, ..b }.to_bytes(),
            _ => {
                out.push(false);
                continue;
            }
        };
        match swap_sure(&*store.values, Space::Branch, item.key, Some(item.version), &new) {
            Ok(_) => {
                drop_marker(store, item.lease.id);
                out.push(true);
            }
            // It lives, or another one ended it.
            Err(e) if e.kind == ErrorKind::CasConflict => out.push(false),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(out)
}

/// Removes the marker (`lease/<id>`) of a branch writer that is dead and that
/// another writer replaced, or whose lease was ended. A marker that the branch
/// does not name any more makes a collector wait for `expire` to see that
/// its writer is dead; here the death is known (a proof, or the wait of `expire`
/// that took the branch), so the wait is not needed. The writer has no packs
/// that something needs: what it did not commit is in its journal. A failure
/// leaves the marker, and the collector ends it after `expire`, as before.
pub(crate) fn drop_marker(store: &Store, writer: WriterId) {
    let _ = store.again(|| store.values.remove(Space::Lease, &writer.to_string()));
}

/// Finishes the tag that a dead writer started to publish.
pub(crate) fn finish_tag(store: &Store, lease: &Lease) -> Result<()> {
    let Some((key, commit)) = &lease.committing else {
        return Ok(());
    };
    match store.create_tag(key, commit) {
        // Another writer made it first: then this one publishes nothing.
        Err(Error::NameTaken) => Ok(()),
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::GC_KEY;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use storage::{SharedDir, SharedPacks, Values};

    /// Values where the first read of the state of the collector waits for a
    /// word after it has read.
    struct Slow {
        inner: Arc<SharedDir>,
        hold: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    }

    impl Values for Slow {
        fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
            let got = Values::get(&*self.inner, space, key);
            if space == Space::Gc {
                let wait = self.hold.lock().unwrap().take();
                if let Some((read, go)) = wait {
                    read.send(()).unwrap();
                    go.recv().unwrap();
                }
            }
            got
        }
        fn swap(
            &self,
            space: Space,
            key: &str,
            expected: Option<&Version>,
            new: &[u8],
        ) -> storage::Result<Version> {
            Values::swap(&*self.inner, space, key, expected, new)
        }
        fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
            Values::remove(&*self.inner, space, key)
        }
        fn remove_if(&self, space: Space, key: &str, v: &Version) -> storage::Result<()> {
            self.inner.remove_if(space, key, v)
        }
        fn list(
            &self,
            space: Space,
            prefix: &str,
            after: Option<&str>,
            limit: usize,
        ) -> storage::Result<Vec<(String, u64)>> {
            Values::list(&*self.inner, space, prefix, after, limit)
        }
    }

    fn set_gc(s: &Store, gc: &Gc) {
        let old = s.get(Space::Gc, GC_KEY).unwrap().map(|(_, v)| v);
        let values = &*s.values;
        swap_sure(values, Space::Gc, GC_KEY, old.as_ref(), &gc.to_bytes()).unwrap();
    }

    /// A writer that died while it published a tag: the end of its lease first
    /// makes the tag, so the commit is not lost (as the collector does).
    #[test]
    fn a_tag_that_a_dead_writer_started_is_finished_before_its_lease_ends() {
        use crate::liveness::HostIds;
        let m = Arc::new(storage::mem_shared::MemShared::new());
        let s = Store::new(m.clone(), m, std::env::temp_dir());
        let alive = Alive::of(&HostIds::new(None, Some([1; 16])), Some((1, 2)), Some([3; 16]), "b").unwrap();
        let take = Take { alive: Some(&alive), ..Take::plain() };
        let w = Writer::open_branch_with(&s, "b", &mut |_, _| Ok(()), &take).unwrap();
        let root = w.put(b"x").unwrap();
        let commit = w.commit(root, 0, b"").unwrap();
        // The state of a writer that died in the middle of `publish`.
        let (b, version) = s.get_branch("b").unwrap().unwrap();
        let mut b = b.unwrap();
        b.lease.as_mut().unwrap().committing = Some(("tag-key".to_string(), commit.clone()));
        swap_sure(&*s.values, Space::Branch, "b", Some(&version), &b.to_bytes()).unwrap();
        drop(w);
        assert!(s.tag("tag-key").is_err(), "the tag is not there yet");
        let (b, version) = s.get_branch("b").unwrap().unwrap();
        let lease = b.unwrap().lease.unwrap();
        let item = Item { key: "b", version: &version, lease: &lease, alive: Some(&alive) };
        assert_eq!(end_dead(&s, &[item], &|_, _, _| {}, true).unwrap(), vec![true]);
        assert_eq!(s.tag("tag-key").unwrap().root, commit.root);
        assert!(s.get_branch("b").unwrap().unwrap().0.unwrap().lease.is_none());
        // The same lease cannot be ended twice: the version moved.
        let item = Item { key: "b", version: &version, lease: &lease, alive: Some(&alive) };
        assert_eq!(end_dead(&s, &[item], &|_, _, _| {}, true).unwrap(), vec![false]);
    }

    /// Finding 3. A renewal that read an older state of the collector, and
    /// takes the lock after a newer renewal, moves the writer back. A pack that
    /// the newer round condemned and that the writer needs is not saved any more.
    #[test]
    fn a_slow_renewal_does_not_go_back() {
        let dir = tempfile::tempdir().unwrap();
        let d = Arc::new(SharedDir::open(dir.path()).unwrap());
        let slow = Arc::new(Slow {
            inner: d.clone(),
            hold: Mutex::default(),
        });
        let s = Store::new(d.clone(), slow.clone(), dir.path().join("scratch"));
        // Two dead packs.
        for data in [b"p", b"q"] {
            let w = Writer::open(&s).unwrap();
            w.put(data).unwrap();
            w.flush().unwrap();
            w.close().unwrap();
        }
        let packs: Vec<PackName> = {
            let mut all = Vec::new();
            SharedPacks::each(&*d, &mut |l| {
                all.push(l.name);
                Ok(())
            })
            .unwrap();
            all
        };
        let w = Writer::open(&s).unwrap();
        w.put(b"p").unwrap();
        w.put(b"q").unwrap();
        let state = |seq, round, p: PackName| Gc {
            owner: 1,
            seq,
            round,
            condemned: vec![p],
            doomed: Vec::new(),
            tombs: Vec::new(),
            ..Gc::default()
        };
        set_gc(&s, &state(5, 1, packs[0]));
        let (read, wait) = channel();
        let (go, gone) = channel();
        *slow.hold.lock().unwrap() = Some((read, gone));
        std::thread::scope(|sc| {
            let old = sc.spawn(|| w.renew());
            wait.recv().unwrap();
            // Round 2 condemns the other pack, and the writer says so.
            set_gc(&s, &state(6, 2, packs[1]));
            w.renew().unwrap();
            go.send(()).unwrap();
            old.join().unwrap().unwrap();
        });
        let (v, _) = s.get(Space::Lease, &w.id().to_string()).unwrap().unwrap();
        let lease = Lease::from_bytes(&v).unwrap().unwrap();
        assert_eq!(lease.saw, 2);
        assert!(lease.saved.contains(&packs[1]), "{:?}", lease.saved);
    }

    /// #540, a collector that was killed after its condemn step: its
    /// condemned list stays in `gc/state`, and no round ends. A snapshot tag
    /// of a held commit whose packs are all in that list does not wait for
    /// the round: the build copies the objects that it needs to new packs of
    /// the writer, at once on the `ManualClock`. The tag names no condemned
    /// pack, and it reads whole when they are gone (no `moved/` record).
    #[test]
    fn a_snapshot_tag_of_a_held_commit_does_not_wait_for_a_killed_collector() {
        use crate::conformance::{Rng, TestRefs, blob, put_tree, read_all, shape};
        use crate::manual_clock::ManualClock;
        let m = Arc::new(storage::mem_shared::MemShared::new());
        let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
        let clock: Arc<dyn crate::store::Clock> = ManualClock::new();
        s.clock = clock;
        let w = Writer::open_branch(&s, "a", &mut |_, _| Ok(())).unwrap();
        for n in 0..30 {
            w.put(&blob(1000 + n)).unwrap();
        }
        let root = put_tree(&w, &shape(&mut Rng::new(16), 40), &mut || Ok(())).unwrap();
        let source = w.commit(root, 2, b"source").unwrap();
        w.close().unwrap();
        let source_packs = crate::pack_list::commit_pack_vec(&s, &source).unwrap();
        // The dead collector condemned each pack of the source.
        let dead = Gc { owner: 77, seq: 1, round: 1, condemned: source_packs.clone(), ..Gc::default() };
        set_gc(&s, &dead);

        let from = Reader::open_branch(&s, "a", true).unwrap();
        let w = Writer::open_bare(&s).unwrap();
        let start = s.clock.now();
        let tag = w.publish_from_with_snapshot("t", &from, root, 2, b"tag", &TestRefs).unwrap();
        assert_eq!(s.clock.now(), start, "the tag did not wait");
        let tag_packs = crate::pack_list::commit_pack_vec(&s, &tag).unwrap();
        assert!(!tag_packs.is_empty());
        for p in &tag_packs {
            assert!(!source_packs.contains(p), "the tag names the condemned pack {p}");
            let table = s.table(*p).unwrap().expect("a pack of the tag is there");
            assert_eq!(table.origin.writer, w.id(), "the pack {p} is a new pack of the writer");
        }
        w.close().unwrap();
        from.close().unwrap();

        // The round ends: the condemned packs are gone, with no record.
        s.delete_branch("a").unwrap();
        s.packs.remove(&source_packs).unwrap();
        let r = Reader::open_tag(&s, "t", false).unwrap();
        assert!(read_all(&r).unwrap() > 0);
    }

    /// #540, a pack of the source that moved before the hold (it is gone,
    /// with a `moved/` record), and the copy of the record that a dead
    /// collector condemned: the build follows the record, cannot hold the
    /// copy, and copies what it needs to a new pack, with no wait.
    #[test]
    fn a_snapshot_tag_copies_from_a_condemned_pack_of_a_moved_record() {
        use crate::conformance::{Rng, TestRefs, blob, move_pack, put_tree, read_all, shape};
        use crate::manual_clock::ManualClock;
        let m = Arc::new(storage::mem_shared::MemShared::new());
        let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
        let clock: Arc<dyn crate::store::Clock> = ManualClock::new();
        s.clock = clock;
        let w = Writer::open_branch(&s, "a", &mut |_, _| Ok(())).unwrap();
        for n in 0..30 {
            w.put(&blob(1000 + n)).unwrap();
        }
        let root = put_tree(&w, &shape(&mut Rng::new(16), 40), &mut || Ok(())).unwrap();
        let source = w.commit(root, 2, b"source").unwrap();
        w.close().unwrap();
        let source_packs = crate::pack_list::commit_pack_vec(&s, &source).unwrap();
        let moved: Vec<PackName> = source_packs
            .iter()
            .map(|p| move_pack(&s, *p, crate::Origin { writer: WriterId(0x5eed), num: 1 }).unwrap())
            .collect();
        set_gc(&s, &Gc { owner: 77, seq: 1, round: 1, condemned: moved.clone(), ..Gc::default() });

        let from = Reader::open_branch(&s, "a", true).unwrap();
        let w = Writer::open_bare(&s).unwrap();
        let start = s.clock.now();
        let tag = w.publish_from_with_snapshot("t", &from, root, 2, b"tag", &TestRefs).unwrap();
        assert_eq!(s.clock.now(), start, "the tag did not wait");
        let tag_packs = crate::pack_list::commit_pack_vec(&s, &tag).unwrap();
        for p in &tag_packs {
            assert!(!moved.contains(p), "the tag names the condemned pack {p}");
            assert!(!source_packs.contains(p), "the tag names the gone pack {p}");
            assert_eq!(s.table(*p).unwrap().expect("a pack of the tag is there").origin.writer, w.id());
        }
        w.close().unwrap();
        from.close().unwrap();
        s.delete_branch("a").unwrap();
        s.packs.remove(&moved).unwrap();
        let r = Reader::open_tag(&s, "t", false).unwrap();
        assert!(read_all(&r).unwrap() > 0);
    }

    thread_local! {
        /// WR-01: a hook that runs before the check of each object of a
        /// pack in RAM, on this thread.
        static ON_RAM_CHECK: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn on_ram_check() {
        ON_RAM_CHECK.with(|h| {
            if let Some(f) = h.borrow().as_ref() {
                f();
            }
        });
    }

    /// WR-01: a read of objects of the open packs holds the `open` lock only
    /// to copy their stored bytes. The hash and the decompress run with the
    /// lock free, so a `put` (or a flush, or another read) does not wait for
    /// them.
    #[test]
    fn the_check_of_open_pack_objects_runs_with_the_open_lock_free() {
        use crate::conformance::{Rng, blob};
        use std::cell::Cell;
        use std::rc::Rc;
        let m = Arc::new(storage::mem_shared::MemShared::new());
        let mut s = Store::new(m.clone(), m, std::env::temp_dir());
        let clock: Arc<dyn crate::store::Clock> = crate::manual_clock::ManualClock::new();
        s.clock = clock;
        let w = Arc::new(Writer::open(&s).unwrap());
        // Objects as they are, compressed ones, and a small one.
        let datas: Vec<Vec<u8>> = vec![Rng::new(1).bytes(5000), vec![7; 6000], Rng::new(2).bytes(9000), b"small".to_vec(), vec![3; 9000]];
        let ids: Vec<ObjectId> = datas.iter().map(|d| w.put(d).unwrap()).collect();
        let (checks, free) = (Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize)));
        let hook = {
            let (w, checks, free) = (Arc::clone(&w), Rc::clone(&checks), Rc::clone(&free));
            move || {
                checks.set(checks.get() + 1);
                let open = w.open.try_lock().is_ok();
                if open {
                    free.set(free.get() + 1);
                    // A put does not wait for the check.
                    w.put(&blob(100 + checks.get() as u64)).unwrap();
                }
            }
        };
        ON_RAM_CHECK.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
        let got = w.get_many_into(&ids, 1 << 20);
        ON_RAM_CHECK.with(|h| *h.borrow_mut() = None);
        let got = got.unwrap();
        for (k, d) in datas.iter().enumerate() {
            assert_eq!(got.bytes(k), &d[..], "object {k}");
        }
        assert_eq!(checks.get(), datas.len(), "each object was checked from RAM");
        assert_eq!(free.get(), checks.get(), "the open lock was free at each check");
    }
}
