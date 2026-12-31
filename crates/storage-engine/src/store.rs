//! A store, and what all its users share: limits, retries, tables, tags.

use crate::bad_copies::BadCopies;
use crate::buffers::Buffers;
use crate::busy::BusyCounters;
use crate::codecs::{Codecs, DEFAULT_CODECS};
use crate::error::{Error, Result, bad, corrupt};
use crate::pack::{self, Table};
use crate::record::{Branch, Commit, Gc, TOMBSTONE, Tag, moved_from_bytes};
use crate::stall::StopFlag;
use object_core::ObjectId;
use object_core::hash::{DEFAULT_HASHER, ObjectHasher};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use storage::{
    ErrorKind, MAX_KEY, PackName, SharedPacks, Space, Values, Version, WriterId, decode, encode,
    swap_sure,
};

/// The one key of the state of the collector.
pub const GC_KEY: &str = "state";

/// The real time that one condvar wait blocks, at most, on a clock that is not
/// the system clock (see [`Clock::slice`]).
pub const TICK: Duration = Duration::from_millis(5);

/// What a periodic loop tells a clock about itself, so that a clock that a test
/// moves knows when the loop has finished its pass (see [`Clock::track`]).
/// Dropping the handle ends the track.
pub trait LoopTrack: Send + Sync {
    /// The loop blocks now until `deadline` of the clock (`None`: until an
    /// event that is not time).
    fn waits(&self, deadline: Option<Duration>);
    /// The loop runs its pass now.
    fn runs(&self);
    /// The loop gives the clock the way to end its wait early: a clock that
    /// a test moves calls `wake` (with no lock of the clock held) when it has
    /// moved to or past the deadline that the loop waits for. A loop that
    /// waits on a condvar in slices ([`SliceScope`]) gives a `wake` that
    /// takes the lock of the condvar and notifies it, so the loop reads the
    /// clock at once and not at the end of its slice (#490). The default does
    /// nothing: then the loop sees the deadline at the end of its slice.
    fn on_due(&self, _wake: Arc<dyn Fn() + Send + Sync>) {}
}

/// Time that only goes up. Two processes never compare it.
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
    fn sleep(&self, d: Duration);

    /// The real time that one condvar wait may block while `left` of the time
    /// of this clock is left. A wait on a condvar cannot wake when a test
    /// moves a clock, so it waits one slice, then reads [`Clock::now`] again.
    /// Give it the true `left` (the deadline minus `now`); if the wait has a
    /// cap of its own, apply the cap to the result.
    ///
    /// The default is `left` or [`TICK`], whichever is less: a clock that a
    /// test moves is read again each tick. A clock that runs on real time
    /// (the system clock, or the clock of an embedder) overrides this to
    /// return `left`, so that a wait stays one timed wait.
    ///
    /// Only a [`SliceScope`] calls it (see [`SliceScope::slice`]): code
    /// outside a scope cannot make an [`InScope`]. So a clock that a test
    /// moves always knows when a wait in slices ends.
    fn slice(&self, left: Duration, _: InScope) -> Duration {
        left.min(TICK)
    }

    /// The calling thread left its condvar wait in slices, by its condition
    /// or by the time. The drop of a [`SliceScope`] calls it. The default
    /// does nothing. It must not panic: a drop calls it.
    fn wait_ends(&self, _: InScope) {}

    /// Start to track the calling thread as a periodic loop (the renew, the
    /// collector, the follower, the commit timer, the watcher). A clock that a
    /// test moves uses it to wait, before it moves on, until the loop has done
    /// its pass. The default does not track: a clock that runs on real time
    /// has no use for it.
    fn track(&self, _name: &str) -> Option<Box<dyn LoopTrack>> {
        None
    }
}

/// The proof that a call of [`Clock::slice`] or [`Clock::wait_ends`] comes
/// from a [`SliceScope`]. Only this crate makes one. A clock that overrides
/// these calls names it in its signature, and a clock that wraps another
/// clock gives it on to the inner clock.
pub struct InScope(());

/// One condvar wait in slices of a clock, from its start to its end. Only a
/// scope gives slices ([`SliceScope::slice`]), so each wait in slices has a
/// scope, and the drop of the scope tells the clock that the wait ended (also
/// at an early return and at a panic). A clock that a test moves waits for the
/// thread until the thread has read its deadline or has left the wait, also
/// when the OS runs the thread late.
///
/// ```
/// use std::sync::{Condvar, Mutex};
/// use std::time::Duration;
/// use storage_engine::{Clock, ManualClock, SliceScope};
///
/// let clock = ManualClock::new();
/// let (m, cv) = (Mutex::new(()), Condvar::new());
/// let scope = SliceScope::new(clock.as_ref());
/// let g = m.lock().unwrap();
/// let _ = cv.wait_timeout(g, scope.slice(Duration::from_millis(1))).unwrap();
/// ```
///
/// A wait in slices with no scope does not compile (#431):
///
/// ```compile_fail,E0061
/// use std::sync::{Condvar, Mutex};
/// use std::time::Duration;
/// use storage_engine::{Clock, ManualClock, SliceScope};
///
/// let clock = ManualClock::new();
/// let (m, cv) = (Mutex::new(()), Condvar::new());
/// let g = m.lock().unwrap();
/// let _ = cv.wait_timeout(g, clock.slice(Duration::from_millis(1))).unwrap();
/// ```
///
/// Code outside this crate cannot make the proof of a scope:
///
/// ```compile_fail,E0423
/// use std::time::Duration;
/// use storage_engine::{Clock, InScope, ManualClock};
///
/// let clock = ManualClock::new();
/// let _ = clock.slice(Duration::from_millis(1), InScope(()));
/// ```
///
/// Make the scope before the wait loop, and keep it until the thread leaves
/// the loop, by its condition or by the time. Do not make a scope for each
/// turn of the loop: between the end of a turn and the next read of the
/// clock, the clock does not know the thread, and it can go past the
/// deadline. The exception is a loop with a track (see [`Clock::track`]): its
/// track holds the clock between the turns. Do no other work in the scope: a
/// clock that a test moves waits until the thread reads the clock again.
#[must_use = "the drop of the scope ends the wait"]
pub struct SliceScope<'a> {
    clock: &'a dyn Clock,
    /// A clock keeps the wait of each thread: the scope stays on its thread.
    _thread: PhantomData<*const ()>,
}

impl<'a> SliceScope<'a> {
    /// Start the wait of the calling thread on `clock`.
    pub fn new(clock: &'a dyn Clock) -> Self {
        SliceScope { clock, _thread: PhantomData }
    }

    /// The real time that one condvar wait of this scope may block while
    /// `left` of the time of the clock is left (see [`Clock::slice`]).
    pub fn slice(&self, left: Duration) -> Duration {
        self.clock.slice(left, InScope(()))
    }
}

impl Drop for SliceScope<'_> {
    fn drop(&mut self) {
        self.clock.wait_ends(InScope(()));
    }
}

/// The clock of this process.
pub struct SystemClock(Instant);

impl Default for SystemClock {
    fn default() -> Self {
        SystemClock(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }

    /// One timed wait for the whole time that is left: a wait on the system
    /// clock does not wake to read the clock again.
    fn slice(&self, left: Duration, _: InScope) -> Duration {
        left
    }
}

/// What a collector process saw of the hold records (the leases of readers):
/// for each one, the version of its record and the time on the clock of this
/// process when it was first seen with that version. It is in memory only: it is
/// not in the store, and a new process starts with none. The clones of a
/// [`Store`] share it, so the rounds of one collector that uses one `Store`
/// value see a hold more than one time. A round never waits for a hold: it ends
/// a hold that did not change for `expire` over several rounds.
#[derive(Clone, Default)]
pub struct HoldWatch(pub(crate) Arc<Mutex<HashMap<HoldKey, (Version, Duration)>>>);

/// The key of a hold record: its space, its key and the id of its lease.
pub(crate) type HoldKey = (Space, String, WriterId);

/// Sizes and times. None of them is in the store.
#[derive(Clone, Debug)]
pub struct Tuning {
    /// The most bytes of a pack, which RAM holds.
    pub pack_bytes: usize,
    /// The most objects of a pack.
    pub pack_objects: usize,
    /// The most bytes of an object.
    pub max_object: usize,
    /// The index entries that stay in RAM.
    pub index_in_ram: usize,
    /// The most bytes of the page cache of one index: the fence pages of its
    /// runs, read from scratch. The budget is for each index, not for the
    /// process: a process has one index for each writer, for each reader and
    /// one or two in a round of the collector, so the bound is this value
    /// times the live indexes.
    pub index_cache: usize,
    /// How many requests run at the same time when tables are read.
    pub parallel: usize,
    /// The most bytes of a gap between two objects of a pack that one read
    /// joins. For a READ batch (`get_many_into`) it is also the most gap
    /// bytes of the whole batch; `get_many` tests each gap alone.
    pub read_gap: u64,
    /// The most bytes of one read of many objects.
    pub read_bytes: u64,
    /// A lease that does not change for this time is of a dead process. It
    /// must be longer than a request can take, and much longer than `renew`.
    pub expire: Duration,
    /// The longest time that the lease record of a live writer stays the same:
    /// the watch of a restarted machine (row 2 of the liveness proof) waits
    /// `renew + poll` for a change. A live writer starts a renewal every
    /// [`Tuning::renew_every`], so a renewal lands in time also when its calls
    /// take up to half of `renew`.
    pub renew: Duration,
    /// The time between two looks of somebody who waits.
    pub poll: Duration,
    /// The keys of one page of a list.
    pub page: usize,
    /// How many full packs of many objects (small and ordinary) upload at the
    /// same time. A put that fills one more waits. A one-entry pack of a large
    /// object does not take one of these slots: it takes one of
    /// [`Tuning::large_slots`]. So RAM holds at most one open pack for each
    /// class that has many objects (small and ordinary), plus this many full
    /// packs, plus the large packs of `large_slots()`.
    pub seals_in_flight: usize,
    /// An override of the number of large slots: how many one-entry packs of
    /// large objects (raw size of `large_object_min` or more) upload at the
    /// same time. `None` (the default): the number comes from
    /// `large_seal_bytes_in_flight` (see [`Tuning::large_slots`]). `Some(n)`:
    /// `n` slots, whatever the budget is; `Some(0)` is refused at the open of
    /// a writer. A put of one more large object waits while uploads of the
    /// store end, and gives `Busy` only at [`Tuning::slot_stall`] with no
    /// upload end, as for `seals_in_flight`. One slot holds one buffer of
    /// at most `max_object + ENTRY + TAIL` bytes (`max_object + 102`), so the
    /// slots hold at most `large_slots() x (max_object + 102)` bytes of RAM.
    /// With `background_uploads` off, an upload runs on the thread of the put,
    /// so more slots help only when more threads put at the same time; with it
    /// on, the upload threads of the writer fill the slots also for one
    /// putting thread.
    pub large_seals_in_flight: Option<usize>,
    /// The byte budget of the large slots of one writer, when
    /// `large_seals_in_flight` is `None`: the slots are
    /// `max(2, large_seal_bytes_in_flight / max_object)`. Default 32 MiB: 32
    /// slots for a `max_object` of 1 MiB (the default sizes, and each profile
    /// whose max chunk is 1 MiB or less), 8 for 4 MiB chunks, 2 for 16 MiB
    /// chunks. The budget counts object bytes; each slot adds 102 bytes of
    /// entry and tail. A budget below `2 x max_object` still gives 2 slots.
    /// Owner decision of 2026-12-19 (plan 57-07, #709).
    pub large_seal_bytes_in_flight: usize,
    /// A put of a large object (a one-entry pack, see `large_object_min`)
    /// returns when its pack is sealed in RAM, and the writer uploads the
    /// pack on a thread of its own: at most `large_slots()` such
    /// threads, started on first use and ended when the writer closes or
    /// drops (#709). A get finds the object in RAM until its upload ends.
    /// `flush`, and so each commit, returns only when each sealed pack is
    /// durable, and gives the first error of such an upload; each put gives
    /// that error too until the flush. A put that finds the large slots full
    /// waits by the same rule as each other put: while uploads of the store
    /// end, and `Busy` only at [`Tuning::slot_stall`] with no upload end.
    /// The upload threads of the writer hold these slots, and each upload
    /// ends, well or with an error (the put then uploads the failed pack
    /// again itself). The RAM bound does not change: a sealed
    /// large pack holds its slot until it is durable, so these packs hold at
    /// most `large_slots() x (max_object + 102)` bytes. Off: the put
    /// uploads the pack itself, as a put that fills a pack of many objects
    /// does. Packs of many objects upload on the thread of the put in both
    /// cases. Default on: in the interleaved A/B of plan 57-07 (1 GiB, one
    /// putting thread, 40 ms for each request, 2 large slots) the
    /// first commit of 256/1024/4096 took 13308 ms [13247-13435] with it on
    /// and 29608 ms [29459-29822] with it off.
    pub background_uploads: bool,
    /// The size classes (format 11, three classes). An object whose raw size is
    /// below this value goes to a small pack (see `small_pack_bytes`). A chunk
    /// store sets it to the minimum chunk size of its profile, so the small
    /// class holds small files and the last short chunk of each file. It must
    /// not be above `large_object_min`; when the two are equal, the middle
    /// class is empty.
    pub small_object_max: usize,
    /// An object whose raw size is at or above this value goes to a pack of its
    /// own, with one entry. So it has a key of its own: the hash of that pack.
    /// An object between `small_object_max` and this value goes to an ordinary
    /// pack of `pack_bytes`. A tree node (`Writer::put_node`) goes to an
    /// ordinary pack at each size. A copy of the collector goes to an ordinary
    /// pack too.
    pub large_object_min: usize,
    /// The most bytes of a small pack. The limit that a put uses is the
    /// smallest of this value, `pack_bytes` and the most of a pack of the
    /// backend: a test that makes `pack_bytes` small makes the small packs
    /// small too. It must hold an object of `small_object_max` with its table.
    pub small_pack_bytes: usize,
    /// The stall limit of every wait of the engine for uploads: a put that
    /// waits for a free upload slot, and the waits of `Writer::flush` for a
    /// free slot and for its sealed packs. So the limit also applies to
    /// `sync` and `close` of a chunk-store front, and to each commit that
    /// flushes. Such a wait gives [`crate::Error::Busy`] only when no pack
    /// upload of the store ends for this time. An upload of any writer of the
    /// store counts. So a wait on a slow disk or link goes on while uploads
    /// end. After such a give-up, a later wait of the store that starts
    /// while no upload ended since gives `Busy` at once (plan 71-18, see
    /// [`Store::note_give_up`]). Default 60 s, the same as
    /// `mount.stall_limit` of slicefs. In a
    /// slicefs `App`, a store takes `mount.stall_limit`, unless the program
    /// set another value here. This value replaces the fixed wait of
    /// `slot_wait` of earlier releases. The limit does not apply to one
    /// backend call: a write that never returns is not bounded by it.
    pub slot_stall: Duration,
    /// The zstd level of the stored objects. A level that zstd does not know
    /// makes each put fail with `BadInput`.
    pub zstd_level: i32,
    /// The sizes of the build of a snapshot object: its pages, and the buffer
    /// of each external sort of the build and of the walk of the tree. The
    /// RAM of a build does not grow with the tree; these sizes set it.
    pub snapshot: crate::snapshot::SnapshotCfg,
    /// The pages of the pack-list object of a commit (D-10): where a page
    /// ends, and its most packs.
    pub pack_list: crate::pack_list::PackListCfg,
    /// A reader of a snapshot commit reads a snapshot object of at most this
    /// many bytes whole, with one GET, into a scratch file on the local disk
    /// (not into RAM), and reads all its pages from that file. A longer
    /// object is read by ranges: one GET of its tail and roots at the open,
    /// then the pages that a lookup needs (D-7, #524).
    pub snapshot_whole_max: u64,
    /// The most bytes of the page cache of one open snapshot object: pages
    /// after their check and their unpack, so a walk of a tree does not read
    /// or unpack one page again and again. The pool bench of a read-only
    /// mount of a seed of 1 GiB (#524) read 37 to 83 MB/s with 8 MiB (the
    /// cache let pages go that the next lookups needed) and 511 to 730 MB/s
    /// with 64 MiB, at a peak RSS of 27 MiB.
    pub snapshot_cache: usize,
    /// The advisory dedup map of a lean writer (a writer that reads no pack
    /// table at its open; see [`crate::DedupMap`]): the number of snapshot
    /// objects that it reads, the first of the list that its caller gives
    /// (newest first). More snapshots give more hits, but each hit keeps an
    /// old pack for one more commit.
    pub dedup_snapshots: usize,
    /// The most bytes of RAM of that map. An entry costs
    /// [`crate::dedup::ENTRY_BYTES`] bytes, a pack of an entry
    /// [`crate::dedup::PACK_BYTES`] bytes. The map never grows past this
    /// value: an entry that does not fit is dropped, and a dropped entry only
    /// stores a duplicate.
    pub dedup_map_bytes: usize,
    /// The most bytes of the page caches of the base snapshots of a lean
    /// writer, for all its bases (see [`crate::dedup::BaseLookup`], D-9 of
    /// Phase 49): each base gets an equal part. A lookup of an object that
    /// the dedup map does not have reads one page of the location table of
    /// a base (and one of its dictionary); a kept page is not read again.
    pub base_page_cache_bytes: usize,
    /// The store index (#709, D12). On (the default): a writer uses the index
    /// when the store has a round manifest. A branch open then reads the
    /// manifest and no pack table, and each commit and tag of a writer that
    /// found a manifest at its open writes one delta of the entries of the
    /// packs that it stored since its last commit (D6, D11). Off: the writer
    /// does not read the index (a branch open reads all pack tables, as a
    /// writer of v2.7.0 does) and writes no delta. The collector builds the
    /// index with its own switch (`CollectOptions::index_build`).
    pub store_index: bool,
    /// The most delta keys of the store index that a branch open reads
    /// (research R14). Above it the open lists all packs and reads their
    /// tables (the full refresh), and counts it. The deltas of one handle
    /// share one scratch file on the local disk, so they hold one open file
    /// in all, not one each. Each delta that reads holds its roots and its
    /// part of the page cache (half of `index_page_cache`, at least one page
    /// of 16 KiB each). A successful local copy retains the roots and
    /// at most a 4 KiB whole copy (rather than 64 KiB); a remote ranged
    /// fallback retains the existing 64 KiB first read behavior. The first
    /// lookup of a handle reads each listed delta whole, one GET each, up
    /// to `parallel` at a time. Default 640: 10 times the
    /// delta keys at which a round of the collector rebuilds the base
    /// (`CollectOptions::index_rebuild_keys`, 64). 0 is refused.
    pub index_keys_max: usize,
    /// The bytes of RAM of the page caches of one store index handle: half
    /// for the pages of the runs that are open (an equal part for each of
    /// at most 8), half for the pages of the deltas (an equal part for each,
    /// and at least one page of 16 KiB each). Default 64 MiB, as
    /// `snapshot_cache`.
    pub index_page_cache: usize,
    /// The bytes of filter pages of the store index that one handle keeps on
    /// the local disk, in one scratch file (D5). A lookup reads only the page
    /// of 4 KiB of the filter that holds the bits of its id (one ranged GET),
    /// and keeps it; when the file is full, the oldest page goes. 0: no
    /// filter is read, and each lookup reads the run of its shard. A value
    /// below one page keeps no page, and each lookup fetches its page.
    /// Default 256 MiB: 65,536 pages of 4 KiB (D5).
    pub index_filter_disk: u64,
    /// The short wait of the journal of a branch before a disk sync, for the
    /// callers that the last disk sync let go (see [`storage::Gather`]). The
    /// clock of the wait is the clock of the store.
    pub journal_gather: storage::Gather,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            pack_bytes: 32 << 20,
            pack_objects: 16 << 10,
            max_object: 1 << 20,
            index_in_ram: 32 << 10,
            index_cache: crate::index::DEFAULT_CACHE,
            parallel: 16,
            read_gap: 64 << 10,
            read_bytes: 8 << 20,
            expire: Duration::from_secs(15 * 60),
            renew: Duration::from_secs(30),
            poll: Duration::from_secs(2),
            page: 1000,
            seals_in_flight: 2,
            large_seals_in_flight: None,
            large_seal_bytes_in_flight: 32 << 20,
            background_uploads: true,
            small_object_max: 4 << 10,
            large_object_min: 1 << 20,
            small_pack_bytes: 8 << 20,
            slot_stall: Duration::from_secs(60),
            zstd_level: 1,
            snapshot: crate::snapshot::SnapshotCfg::default(),
            pack_list: crate::pack_list::PackListCfg::default(),
            snapshot_whole_max: 64 << 20,
            snapshot_cache: 64 << 20,
            dedup_snapshots: 2,
            dedup_map_bytes: 16 << 20,
            base_page_cache_bytes: 32 << 20,
            store_index: true,
            index_keys_max: 640,
            index_page_cache: 64 << 20,
            index_filter_disk: 256 << 20,
            journal_gather: storage::Gather::default(),
        }
    }
}

impl Tuning {
    /// The time from the end of one renewal of a live writer to the start of
    /// the next: half of `renew`. A renewal is calls of the backend (a read of
    /// the state of the collector and the swap of the lease record), and they
    /// take time, so the record changes at most `renew_every` and one renewal
    /// apart. With half of `renew` that is in the watch of `renew + poll` (the
    /// proof that a writer of a restarted machine is dead, row 2) while a
    /// renewal takes less than `renew / 2 + poll`. With `renew` itself, one
    /// renewal that took more than `poll` (2 s) let the watch evict a live
    /// clone (WR-01 of the Phase 41 review).
    pub fn renew_every(&self) -> Duration {
        self.renew / 2
    }

    /// The time between two renewals of a reader hold: 5 minutes, and at most
    /// a third of `expire`, so that a short `expire` (a test) stays safe.
    ///
    /// A hold may renew slowly because nobody watches it. The watch of a
    /// restarted machine (row 2, `renew + poll`) looks only at the lease of a
    /// branch writer. The collector ends a hold only when its record does
    /// not change for `expire`, or at once when the lock file of its owner
    /// proves the owner dead. Each renewal is calls of the backend (on S3, paid
    /// requests), so a slow period costs less. A writer lease may not renew
    /// slowly: the takeover watch of a restarted machine (#313) needs
    /// [`Tuning::renew_every`]. A clean close removes the hold record at once.
    pub fn hold_renew_every(&self) -> Duration {
        Duration::from_secs(5 * 60).min(self.expire / 3)
    }

    /// The number of large slots of a writer: `large_seals_in_flight` when
    /// the caller set it (the override wins), else
    /// `max(2, large_seal_bytes_in_flight / max_object)`. So the object bytes
    /// of the large packs in flight stay at most the budget (plus 102 bytes
    /// for each slot), unless the budget is below `2 x max_object`.
    pub fn large_slots(&self) -> usize {
        self.large_seals_in_flight
            .unwrap_or_else(|| (self.large_seal_bytes_in_flight / self.max_object.max(1)).max(2))
    }

    /// The most bytes of an object that any store holds: 16 MiB. A bigger
    /// `max_object` is refused at the first put.
    pub const MAX_OBJECT_LIMIT: usize = 16 << 20;

    /// The most bytes of a pack that a backend takes: 64 MiB.
    const MAX_PACK_BYTES: usize = 64 << 20;

    /// The sizes for chunks of at most `max_chunk` bytes: an object can be a
    /// whole chunk (at least 1 MiB), and a pack is four times the biggest
    /// chunk (at least 32 MiB, at most 64 MiB), so it holds three of them
    /// with their table. So 16 MiB chunks give 64 MiB packs. A put sends a
    /// chunk of `large_object_min` or more to a pack of its own; an ordinary
    /// pack holds such a chunk only as a copy of the collector.
    /// `seals_in_flight` stays 2; the large slots follow `max_object` (see
    /// [`Tuning::large_slots`]). A `max_chunk` above `MAX_OBJECT_LIMIT`
    /// gives a `max_object` that the first put refuses.
    pub fn for_chunk_max(max_chunk: u32) -> Tuning {
        let chunk = max_chunk as usize;
        let d = Tuning::default();
        Tuning {
            max_object: d.max_object.max(chunk),
            pack_bytes: d
                .pack_bytes
                .max(chunk.saturating_mul(4))
                .min(Self::MAX_PACK_BYTES),
            ..d
        }
    }
}

/// How to find the references of an object. Kind 0 has none.
pub trait Refs: Send + Sync {
    fn refs(&self, kind: u8, data: &[u8]) -> Result<Vec<(ObjectId, u8)>>;
}

/// A store.
#[derive(Clone)]
pub struct Store {
    pub packs: Arc<dyn SharedPacks>,
    pub values: Arc<dyn Values>,
    /// A directory of this machine for temporary files.
    pub scratch: PathBuf,
    pub clock: Arc<dyn Clock>,
    /// Gives random numbers that nobody ever got before.
    pub ids: Arc<dyn Fn() -> storage::Result<u128> + Send + Sync>,
    pub t: Tuning,
    /// The one hash of this store: the ids of its objects are made with it,
    /// and each object that is read is checked with it. The first byte of an
    /// id names it. Set it before the first writer or reader opens.
    pub hasher: &'static dyn ObjectHasher,
    /// The lock files of this machine that give a proof to each lease that has
    /// none of its own (a hold, a writer of tags, a branch writer with no
    /// journal lock), so that a collector of this machine ends the lease of a
    /// killed process at once. `None`: those leases have no proof, and a dead
    /// one is ended after `expire`.
    pub lease_home: Option<Arc<crate::liveness::LeaseHome>>,
    /// What this process saw of the holds; see [`HoldWatch`].
    pub holds: HoldWatch,
    /// The copies of objects that this process found bad (#719); see
    /// [`BadCopies`].
    pub bad: BadCopies,
    /// The zstd contexts of the objects that this store compresses and
    /// reads. The composition root gives its own; [`Store::new`] makes
    /// [`Codecs::pooled`] with [`DEFAULT_CODECS`].
    pub codecs: Arc<Codecs>,
    /// The reply and extent buffers of the reads of this store. The
    /// composition root gives its own; [`Store::new`] makes
    /// [`Buffers::pooled`].
    pub buffers: Arc<Buffers>,
    /// The busy-source counters of this store. The composition root gives its
    /// own, shared by every store that it opens; [`Store::new`] makes a new
    /// set.
    pub busy: Arc<BusyCounters>,
    /// The store-wide progress count (STALL-01): +1 at each end of a pack
    /// upload (ok, error or panic) of every writer that is opened from this
    /// `Store` or a clone of it. It only goes up. One atomic load reads it.
    /// Each [`Store::new`] makes a new count, so each store that an `App`
    /// opens has its own.
    pub progress: Arc<AtomicU64>,
    /// The stop flag of this store (STALL-04). The composition root gives
    /// `App::stop_flag().for_store()`; [`Store::new`] makes a new one.
    pub stop: StopFlag,
    /// The writers of this store location in this process, for the sibling
    /// lookup of a put ([`Siblings`], MULTI-01). `None` (the default of
    /// [`Store::new`]): each writer finds only its own places, as before.
    /// Only memory: nothing of it goes into the store.
    pub siblings: Option<Arc<Siblings>>,
}

/// The writers of one store location in one process (MULTI-01, D4(c) of
/// Phase 60). The composition root gives the same set to each [`Store`] that
/// it opens for one location. Each writer joins it at its open and leaves it
/// at its close or drop. A put that the own index of places of a writer does
/// not find asks the other writers for a pack that holds the object and whose
/// write ended; the writer then reads the table of that pack from the store,
/// as for each other hit, and notes the hit, so its commit names the pack
/// (A21 of the protocol). An object that is only in the open pack of another
/// writer (in RAM) gives no hit: two copies can then be stored, and the
/// collector drops one later.
///
/// Lock rule: the lock of the set is a leaf. It is held only to copy the
/// handles out; no state lock of a writer is taken under it. A lookup takes
/// the state lock of one other writer at a time, and never while it holds
/// its own state lock. Memory: one weak handle for each writer, no copy of
/// an entry.
#[derive(Default)]
pub struct Siblings {
    writers: Mutex<Vec<std::sync::Weak<crate::writer::Core>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Siblings {
    /// The writers in the set that live now.
    pub fn len(&self) -> usize {
        lock(&self.writers).iter().filter(|w| w.strong_count() > 0).count()
    }

    /// True when no writer of the set lives.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Adds a writer.
    pub(crate) fn join(&self, core: &Arc<crate::writer::Core>) {
        let mut w = lock(&self.writers);
        w.retain(|w| w.strong_count() > 0);
        w.push(Arc::downgrade(core));
    }

    /// Removes a writer (and each one that is gone).
    pub(crate) fn leave(&self, core: &std::sync::Weak<crate::writer::Core>) {
        lock(&self.writers).retain(|w| w.strong_count() > 0 && !w.ptr_eq(core));
    }

    /// A pack whose write ended and that holds `id`, from a writer of the
    /// set other than `me`. Advisory: the caller reads the table of the pack
    /// from the store before it trusts it.
    pub(crate) fn find(&self, me: &Arc<crate::writer::Core>, id: &ObjectId) -> Option<PackName> {
        // No allocation while the set has only this writer.
        let others: Vec<Arc<crate::writer::Core>> = lock(&self.writers)
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .filter(|c| !Arc::ptr_eq(c, me))
            .collect();
        others.iter().find_map(|c| c.durable_pack(id))
    }
}

/// Takes a pack and its table.
type OnTable<'a> = dyn FnMut(PackName, Option<Table>) -> Result<()> + 'a;

/// The tries of a call that changed nothing.
const TRIES: u32 = 4;

impl Store {
    /// A store with the normal sizes and the clock of this process.
    pub fn new(packs: Arc<dyn SharedPacks>, values: Arc<dyn Values>, scratch: PathBuf) -> Store {
        Store {
            packs,
            values,
            scratch,
            clock: Arc::new(SystemClock::default()),
            ids: Arc::new(|| Ok(WriterId::random()?.0)),
            t: Tuning::default(),
            hasher: DEFAULT_HASHER,
            lease_home: None,
            holds: HoldWatch::default(),
            bad: BadCopies::default(),
            codecs: Arc::new(Codecs::pooled(DEFAULT_CODECS)),
            buffers: Arc::new(Buffers::pooled()),
            busy: Arc::new(BusyCounters::default()),
            progress: Arc::new(AtomicU64::new(0)),
            stop: StopFlag::default(),
            siblings: None,
        }
    }

    /// The activity count of this store (plan 71-18): the pack writes that
    /// returned plus the ends of uploads that the engine counted
    /// (`progress`). Both only go up, so the sum changes at each of them. A
    /// write that returned is progress before its end is counted (the gap
    /// of #851): the upload thread notes it at once. The waits of the engine
    /// for uploads observe this count, and a give-up records it.
    #[doc(hidden)]
    pub fn activity(&self) -> u64 {
        // The writes first: a write is noted before its end is counted, so
        // this order never sees a counted end whose write is not seen.
        let writes = self.stop.writes_ended();
        writes.wrapping_add(self.progress.load(std::sync::atomic::Ordering::Acquire))
    }

    /// A pack write of this store returned (ok or error): the upload thread
    /// notes it right after the write, before it counts the end. Public for
    /// the tests of the workspace (a write in the gap of #851).
    #[doc(hidden)]
    pub fn note_write_ended(&self) {
        self.stop.note_write_ended();
    }

    /// A wait on this store gave up busy at its stall limit: the activity
    /// count `seen` ([`Store::activity`]) did not change for that whole
    /// limit (plan 71-18). Until the count changes, a later wait for an
    /// upload of this store that starts with this count ends busy at once
    /// (see [`Store::in_give_up_at`]). The mark is in the own part of
    /// [`Store::stop`], which the clones of this `Store` share.
    #[doc(hidden)]
    pub fn note_give_up(&self, seen: u64) {
        self.stop.gave_up().note(self.progress_id(), seen);
    }

    /// True when a wait that read the activity count `seen` starts in the
    /// state of an earlier give-up (plan 71-18): a wait gave up at the count
    /// `seen`, and the count is still `seen` after the read of the mark. The
    /// caller read `seen` before this call (a snapshot with its clock).
    #[doc(hidden)]
    pub fn in_give_up_at(&self, seen: u64) -> bool {
        self.stop.gave_up().holds(self.progress_id(), seen) && self.activity() == seen
    }

    /// The identity of the progress counter of this store: the address of
    /// its `Arc`, the same for each clone.
    fn progress_id(&self) -> usize {
        Arc::as_ptr(&self.progress) as usize
    }

    /// A proof for a new lease `id` from [`Store::lease_home`], and the flock
    /// that keeps it true while the owner lives. `None` with no home, or when
    /// the lock file cannot be made.
    pub(crate) fn lease_proof(&self, id: WriterId) -> Option<(crate::liveness::LeaseLock, crate::liveness::Alive)> {
        self.lease_home.as_ref()?.take(id)
    }

    /// The id of an object in this store.
    pub fn object_id(&self, data: &[u8]) -> ObjectId {
        self.hasher.id(data)
    }

    /// Makes a call again while that does no harm.
    pub(crate) fn again<T>(&self, mut f: impl FnMut() -> storage::Result<T>) -> storage::Result<T> {
        for tried in 1..TRIES {
            match f() {
                Err(e) if matches!(e.kind, ErrorKind::Transient | ErrorKind::TimedOut) => {
                    self.clock.sleep(Duration::from_millis(20) * tried);
                }
                r => return r,
            }
        }
        f()
    }

    pub(crate) fn random(&self) -> Result<u128> {
        Ok((self.ids)()?)
    }

    pub(crate) fn get(&self, space: Space, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        Ok(self.again(|| self.values.get(space, key))?)
    }

    /// All keys of a space that start with a prefix, page by page.
    pub(crate) fn keys(
        &self,
        space: Space,
        prefix: &str,
        f: &mut dyn FnMut(String, u64) -> Result<()>,
    ) -> Result<()> {
        let page_len = self.t.page;
        let mut after: Option<String> = None;
        loop {
            let page =
                self.again(|| self.values.list(space, prefix, after.as_deref(), page_len))?;
            let end = page.len() < page_len;
            after = page.last().map(|k| k.0.clone());
            for (key, len) in page {
                f(key, len)?;
            }
            if end {
                return Ok(());
            }
        }
    }

    pub(crate) fn gc_state(&self) -> Result<Option<(Gc, Version)>> {
        match self.get(Space::Gc, GC_KEY)? {
            None => Ok(None),
            Some((v, version)) => Ok(Some((Gc::from_bytes(&v)?, version))),
        }
    }

    /// #719: reads the records of bad copies that scrub wrote, and adds them
    /// to [`Store::bad`]. One list of the space, which is normally empty. A key
    /// of another form is not a record of this build: it is left alone.
    pub fn load_bad_copies(&self) -> Result<()> {
        self.keys(Space::BadCopy, "", &mut |key, _| {
            if let Some((id, pack)) = crate::bad_copies::parse_record(&key) {
                self.bad.add(id, pack);
            }
            Ok(())
        })
    }

    /// #719: writes a durable record of each bad copy that this process knows
    /// (scrub calls it after its reads). Gives the count of new records. A
    /// record that is there already stays as it is.
    pub fn record_bad_copies(&self) -> Result<usize> {
        let mut made = 0;
        for (id, pack) in self.bad.list() {
            let key = crate::bad_copies::record_key(&id, &pack);
            if self.get(Space::BadCopy, &key)?.is_some() {
                continue;
            }
            match swap_sure(&*self.values, Space::BadCopy, &key, None, &[]) {
                Ok(_) => made += 1,
                // Another scrub wrote it in the meantime.
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(made)
    }

    /// Where the objects of a deleted pack are now.
    pub(crate) fn moved(&self, pack: PackName) -> Result<Option<Vec<PackName>>> {
        match self.get(Space::Moved, &pack.key.to_string())? {
            None => Ok(None),
            Some((v, _)) => Ok(Some(moved_from_bytes(&v)?)),
        }
    }

    /// The table of a pack and its origin. `None`: the pack is gone. One wrong
    /// read is no damage.
    pub(crate) fn table(&self, name: PackName) -> Result<Option<Table>> {
        self.table_hint(name, false)
    }

    /// The ordinary table validation, with an advisory one-entry range size.
    pub(crate) fn table_hint(&self, name: PackName, one_entry: bool) -> Result<Option<Table>> {
        let read = || self.again(|| pack::read_table_hint(&*self.packs, name, one_entry));
        for _ in 0..2 {
            match read() {
                Err(e) if e.kind == ErrorKind::Corrupt => {}
                Err(e) if e.kind == ErrorKind::NotFound => return Ok(None),
                r => return Ok(Some(r?)),
            }
        }
        match read() {
            Err(e) if e.kind == ErrorKind::NotFound => Ok(None),
            r => Ok(Some(r?)),
        }
    }

    /// Reads the tables of packs, many at the same time, and gives them in any
    /// order. `None`: the pack is gone or damaged.
    pub(crate) fn tables(&self, names: &[PackName], f: &mut OnTable<'_>) -> Result<()> {
        let one = |name: PackName| match self.table(name) {
            Err(Error::Store(e)) if e.kind == ErrorKind::Corrupt => Ok((name, None)),
            r => r.map(|t| (name, t)),
        };
        let threads = self.t.parallel.min(names.len());
        if threads <= 1 {
            return names.iter().try_for_each(|n| {
                let (name, t) = one(*n)?;
                f(name, t)
            });
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|sc| {
            // A bound, so that tables do not pile up in RAM.
            let (send, get) = std::sync::mpsc::sync_channel(threads);
            for _ in 0..threads {
                let (send, next, one) = (send.clone(), &next, &one);
                sc.spawn(move || {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(name) = names.get(i) else { return };
                        // The other end is gone after an error.
                        if send.send(one(*name)).is_err() {
                            return;
                        }
                    }
                });
            }
            drop(send);
            get.into_iter().try_for_each(|got| {
                let (name, t) = got?;
                f(name, t)
            })
        })
    }

    /// The commit of a tag.
    pub fn tag(&self, name: &str) -> Result<Commit> {
        match self.get_tag(&key_of(name)?)? {
            Some((Tag::Live(c), _)) => Ok(c),
            _ => Err(Error::NotFound),
        }
    }

    /// True when the tag space has a record of `name`: a live tag, or the
    /// tombstone of a deleted tag that the collector has not removed yet (its
    /// grace time). Such a name cannot be published (`NameTaken`). It reads
    /// one record and changes nothing.
    pub fn name_held(&self, name: &str) -> Result<bool> {
        Ok(self.get(Space::Name, &key_of(name)?)?.is_some())
    }

    /// The kind of the commit of the tag `name` when its record has the
    /// layout of store format 10 (SliceFS 0.1.0), which [`Store::tag`] gives
    /// as damaged data. `None`: no such tag, or a record of another layout.
    /// It reads the record only and changes nothing.
    pub fn format_10_tag_kind(&self, name: &str) -> Result<Option<u8>> {
        Ok(self.get(Space::Name, &key_of(name)?)?.and_then(|(v, _)| Tag::format_10_kind(&v)))
    }

    pub(crate) fn get_tag(&self, key: &str) -> Result<Option<(Tag, Version)>> {
        match self.get(Space::Name, key)? {
            None => Ok(None),
            Some((v, version)) => Ok(Some((Tag::from_bytes(&v)?, version))),
        }
    }

    /// The record of a branch. `None` in it: the branch was deleted.
    pub(crate) fn get_branch(&self, key: &str) -> Result<Option<(Option<Branch>, Version)>> {
        match self.get(Space::Branch, key)? {
            None => Ok(None),
            Some((v, version)) => Ok(Some((Branch::from_bytes(&v)?, version))),
        }
    }

    /// True when a writer holds the lease of the branch now (the lease is not
    /// proved alive: a dead writer's lease counts until an open, a call of
    /// [`crate::BranchLog::end_dead_leases`] or the collector ends it).
    /// NotFound when the branch is not there or was deleted.
    pub fn branch_leased(&self, name: &str) -> Result<bool> {
        match self.get_branch(&key_of(name)?)? {
            Some((Some(b), _)) => Ok(b.lease.is_some()),
            _ => Err(Error::NotFound),
        }
    }

    /// The writer that holds the lease of the branch now: `None` when the
    /// branch has no lease (nobody writes it, or the writer closed it). Only
    /// the lease counts, not the last writer that the record also keeps. Like
    /// [`Store::branch_leased`], it does not prove that the writer lives.
    /// NotFound when the branch is not there or was deleted.
    pub fn branch_writer(&self, name: &str) -> Result<Option<WriterId>> {
        match self.get_branch(&key_of(name)?)? {
            Some((Some(b), _)) => Ok(b.lease.map(|l| l.id)),
            _ => Err(Error::NotFound),
        }
    }

    /// The head of a branch. NotFound when nobody committed.
    pub fn branch(&self, name: &str) -> Result<Commit> {
        let record = self.get_branch(&key_of(name)?)?.and_then(|(b, _)| b);
        record.and_then(|b| b.head).ok_or(Error::NotFound)
    }

    /// Makes a tag, also when an earlier try of the same commit did.
    pub(crate) fn create_tag(&self, key: &str, commit: &Commit) -> Result<()> {
        let new = Tag::Live(commit.clone()).to_bytes();
        match swap_sure(&*self.values, Space::Name, key, None, &new) {
            Ok(_) => return Ok(()),
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            Err(e) => return Err(e.into()),
        }
        // A tag with the bytes of this commit is no conflict.
        match self.get_tag(key)? {
            // It was made, and somebody deleted it after that.
            Some((Tag::Dead(mark), _)) if mark == commit.mark => Ok(()),
            Some(_) => Err(Error::NameTaken),
            None => Err(corrupt("a tag is gone, but tags never go")),
        }
    }

    /// Deletes a tag. Its name is never free again.
    pub fn delete_tag(&self, name: &str) -> Result<()> {
        let key = key_of(name)?;
        loop {
            let Some((Tag::Live(c), version)) = self.get_tag(&key)? else {
                return Err(Error::NotFound);
            };
            let dead = Tag::Dead(c.mark).to_bytes();
            match swap_sure(&*self.values, Space::Name, &key, Some(&version), &dead) {
                Ok(_) => return Ok(()),
                // Somebody else deleted it: the next look gives NotFound.
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Deletes a branch that nobody writes. A lease, also a dead writer's, gives
    /// BranchBusy until an open, [`crate::BranchLog::end_dead_leases`] or the
    /// collector ends it. Its name is never free again.
    pub fn delete_branch(&self, name: &str) -> Result<()> {
        let key = key_of(name)?;
        loop {
            let Some((Some(b), version)) = self.get_branch(&key)? else {
                return Err(Error::NotFound);
            };
            if b.lease.is_some() {
                return Err(Error::BranchBusy);
            }
            let mark = b.head.map_or(0, |h| h.mark);
            let dead = Tag::Dead(mark).to_bytes();
            match swap_sure(&*self.values, Space::Branch, &key, Some(&version), &dead) {
                Ok(_) => return Ok(()),
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// The tags after `after` that start with `prefix`, in the order of their
    /// keys. At most `limit`; fewer only at the end.
    pub fn list_tags(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<String>> {
        self.list(Space::Name, prefix, after, limit)
    }

    /// The same for branches.
    pub fn list_branches(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<String>> {
        self.list(Space::Branch, prefix, after, limit)
    }

    /// All live tags with the prefix, in encoded-key order. Like
    /// `list_tags`, the result is advisory and does not pin any object.
    pub fn all_tags(&self, prefix: &str) -> Result<Vec<String>> {
        self.all_names(Space::Name, prefix)
    }

    /// All live branches with the prefix, including branches with no head.
    pub fn all_branches(&self, prefix: &str) -> Result<Vec<String>> {
        self.all_names(Space::Branch, prefix)
    }

    fn all_names(&self, space: Space, prefix: &str) -> Result<Vec<String>> {
        let prefix = encode(prefix);
        self.again(|| self.values.list_longer_than(space, &prefix, TOMBSTONE))?
            .into_iter()
            .map(|key| decode(&key).ok_or_else(|| corrupt("a key")))
            .collect()
    }

    fn list(
        &self,
        space: Space,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<String>> {
        let limit = limit.max(1);
        let prefix = encode(prefix);
        let mut after = after.map(encode);
        let mut out = Vec::new();
        loop {
            let page = self.again(|| self.values.list(space, &prefix, after.as_deref(), limit))?;
            let end = page.len() < limit;
            after = page.last().map(|k| k.0.clone());
            for (key, len) in page {
                // A deleted one has the length of a tombstone.
                if len > TOMBSTONE {
                    out.push(decode(&key).ok_or_else(|| corrupt("a key"))?);
                    if out.len() == limit {
                        return Ok(out);
                    }
                }
            }
            if end {
                return Ok(out);
            }
        }
    }
}

/// The key of a tag or of a branch.
pub(crate) fn key_of(name: &str) -> Result<String> {
    let key = encode(name);
    if key.is_empty() || key.len() > MAX_KEY {
        return Err(bad(
            "a name has 1 to 240 bytes; other characters than a-z 0-9 . _ - count as 3",
        ));
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Owner decision of 2026-12-09: a reader hold renews about every 5
    /// minutes, and always at least three times inside `expire`, so a hold
    /// that lives is never near the end of its `expire`.
    #[test]
    fn hold_renewal_is_slow_but_inside_expire() {
        assert_eq!(Tuning::default().hold_renew_every(), Duration::from_secs(5 * 60));
        for expire in [Duration::from_millis(1), Duration::from_millis(500), Duration::from_secs(3), Duration::from_secs(60), Duration::from_secs(15 * 60), Duration::from_secs(3600)] {
            let t = Tuning { expire, ..Tuning::default() };
            assert!(t.hold_renew_every() * 3 <= t.expire, "{expire:?}: {:?}", t.hold_renew_every());
            assert!(t.hold_renew_every() <= Duration::from_secs(5 * 60), "{expire:?}");
        }
    }

    /// A live tag and the tombstone of a deleted tag hold the name; a name
    /// with no record does not.
    #[test]
    fn name_held_by_a_live_tag_and_by_a_tombstone() {
        let m = Arc::new(storage::mem_shared::MemShared::new());
        let s = Store::new(m.clone(), m, std::env::temp_dir());
        assert!(!s.name_held("t").unwrap(), "no record");
        let w = crate::Writer::open(&s).unwrap();
        let root = w.put(b"x").unwrap();
        w.publish("t", root, 0, b"").unwrap();
        w.close().unwrap();
        assert!(s.name_held("t").unwrap(), "a live tag");
        s.delete_tag("t").unwrap();
        assert!(s.tag("t").is_err(), "no live tag");
        assert!(s.name_held("t").unwrap(), "a tombstone");
        assert!(!s.name_held("other").unwrap());
    }

    /// A writer lease keeps its fast renewal: the takeover watch of a
    /// restarted machine (#313) needs it.
    #[test]
    fn writer_renewal_is_unchanged() {
        assert_eq!(Tuning::default().renew_every(), Duration::from_secs(15));
        let t = Tuning { renew: Duration::from_millis(200), ..Tuning::default() };
        assert_eq!(t.renew_every(), Duration::from_millis(100));
    }
}
