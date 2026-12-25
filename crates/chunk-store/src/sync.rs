//! The lock API of the hot crates (`chunk-store`, `metadata`, `slicefs-cli`):
//! `parking_lot` locks with a rank, a debug-build order checker and the
//! `lock-stats` timing (Phase 19).
//!
//! - [`Mutex`], [`RwLock`] and [`Condvar`] wrap the `parking_lot` types. There
//!   is no poison: a lock is free again after a panic.
//! - Every lock has a [`Rank`]. In a debug build a thread-local stack holds the
//!   ranks the thread has locked; taking a lock against the rank panics with
//!   `lock rank violation` (see the rules at [`Rank`]). A release build has no
//!   stack and no checks.
//! - A lock built with `.timed(site, clock)` records its wait and hold time
//!   into [`crate::lock_stats`] when the `lock-stats` feature is on. The times
//!   are read from `clock`, the clock of the store that owns the lock (the
//!   clock of the `App`; a test gives a `ManualClock`). With the feature off
//!   there is no timing code and the clock is not kept.
//! - The commit gate is a std lock that this shim does not own. [`rank::enter`]
//!   puts a rank-1 entry on the stack while the thread holds the gate, and
//!   [`rank::require_gate`] turns on the rule that a Stripe or Cell lock needs
//!   that entry.
//!
//! The std `Mutex<StoreIo>` and the commit gate stay std types (Phase 19, D-18).
//!
//! Under `--cfg loom` (the Phase 21.2 models) the same types wrap the loom
//! locks, and rank tracking is off: loom runs model threads on one OS thread,
//! so a thread-local rank stack would mix them.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::Duration;

use crate::lock_stats::Site;
use storage_engine::{Clock, SliceScope, SystemClock};

#[cfg(not(loom))]
pub use parking_lot::WaitTimeoutResult;

/// The result of [`Condvar::wait_for`] under `--cfg loom`: loom 0.7.3 waits
/// never time out, so `timed_out` is always false.
#[cfg(loom)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitTimeoutResult(bool);

#[cfg(loom)]
impl WaitTimeoutResult {
    pub fn timed_out(self) -> bool {
        self.0
    }
}

/// The lock types under the shim: `parking_lot`, or with `--cfg loom` small
/// `parking_lot`-shaped adapters over the loom types, so a loom model runs the
/// shim code as it is (Phase 21.2).
#[cfg(not(loom))]
use parking_lot as imp;

#[cfg(loom)]
mod imp {
    use std::ops::{Deref, DerefMut};
    use std::sync::{PoisonError, TryLockError};
    use std::time::Duration;

    pub use loom::sync::{RwLockReadGuard, RwLockWriteGuard};

    /// A loom mutex with the `parking_lot` API (no poison).
    pub struct Mutex<T>(loom::sync::Mutex<T>);

    /// A loom guard; `None` only inside a condvar wait.
    pub struct MutexGuard<'a, T>(Option<loom::sync::MutexGuard<'a, T>>);

    fn ok_or_poisoned<G>(r: Result<G, TryLockError<G>>) -> Option<G> {
        match r {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    impl<T> Mutex<T> {
        pub fn new(value: T) -> Self {
            Mutex(loom::sync::Mutex::new(value))
        }

        pub fn lock(&self) -> MutexGuard<'_, T> {
            MutexGuard(Some(self.0.lock().unwrap_or_else(PoisonError::into_inner)))
        }

        pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
            ok_or_poisoned(self.0.try_lock()).map(|g| MutexGuard(Some(g)))
        }

        pub fn into_inner(self) -> T {
            self.0.into_inner().unwrap_or_else(PoisonError::into_inner)
        }

        pub fn get_mut(&mut self) -> &mut T {
            self.0.get_mut().unwrap_or_else(PoisonError::into_inner)
        }
    }

    impl<T> Deref for MutexGuard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            self.0.as_ref().expect("guard is held")
        }
    }

    impl<T> DerefMut for MutexGuard<'_, T> {
        fn deref_mut(&mut self) -> &mut T {
            self.0.as_mut().expect("guard is held")
        }
    }

    /// A loom read-write lock with the `parking_lot` API (no poison).
    pub struct RwLock<T>(loom::sync::RwLock<T>);

    impl<T> RwLock<T> {
        pub fn new(value: T) -> Self {
            RwLock(loom::sync::RwLock::new(value))
        }

        pub fn read(&self) -> RwLockReadGuard<'_, T> {
            self.0.read().unwrap_or_else(PoisonError::into_inner)
        }

        pub fn write(&self) -> RwLockWriteGuard<'_, T> {
            self.0.write().unwrap_or_else(PoisonError::into_inner)
        }

        #[cfg_attr(not(feature = "lock-stats"), allow(dead_code, reason = "only the lock-stats code calls it"))]
        pub fn try_read(&self) -> Option<RwLockReadGuard<'_, T>> {
            ok_or_poisoned(self.0.try_read())
        }

        #[cfg_attr(not(feature = "lock-stats"), allow(dead_code, reason = "only the lock-stats code calls it"))]
        pub fn try_write(&self) -> Option<RwLockWriteGuard<'_, T>> {
            ok_or_poisoned(self.0.try_write())
        }
    }

    /// A loom condvar with the `parking_lot` API: the wait takes the guard by
    /// `&mut`, moves the loom guard out and back.
    #[derive(Default)]
    pub struct Condvar(loom::sync::Condvar);

    impl Condvar {
        pub fn new() -> Self {
            Condvar(loom::sync::Condvar::new())
        }

        pub fn wait<T>(&self, guard: &mut MutexGuard<'_, T>) {
            let g = guard.0.take().expect("guard is held");
            guard.0 = Some(self.0.wait(g).unwrap_or_else(PoisonError::into_inner));
        }

        /// loom 0.7.3 never times out: this is `wait`.
        pub fn wait_for<T>(&self, guard: &mut MutexGuard<'_, T>, _timeout: Duration) -> super::WaitTimeoutResult {
            self.wait(guard);
            super::WaitTimeoutResult(false)
        }

        pub fn notify_one(&self) {
            self.0.notify_one();
        }

        pub fn notify_all(&self) {
            self.0.notify_all();
        }
    }
}

/// Std-shaped primitives for the code that uses std locks on purpose (the
/// request pool, the commit gate, the flusher atomics). This is the one cfg
/// point of the models (Phase 21.2): with `--cfg loom` the same names are the
/// loom types, so a loom model runs the real code.
///
/// `Arc` and `Weak` are not here: callers keep `std::sync::Arc` and `Weak`.
/// loom 0.7.3 has no `Weak`, and the flusher and the commit timer use it. A
/// std `Arc` around loom locks is sound for the models: they check the lock
/// and condvar protocol, not the reference count.
pub mod raw {
    #[cfg(not(loom))]
    pub use std::sync::{
        atomic, Condvar, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard,
    };
    #[cfg(not(loom))]
    pub use std::thread;

    #[cfg(loom)]
    pub use loom::sync::{
        atomic, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard,
    };
    #[cfg(loom)]
    pub use loom::thread;
    /// loom's locks return the std `LockResult`.
    #[cfg(loom)]
    pub use std::sync::PoisonError;
}

/// Where a lock sits in the one global lock order. A thread takes locks in
/// ascending rank. Rules, checked in debug builds:
///
/// - A lower rank than the lock last taken panics.
/// - The same rank panics for `Head`, `Gate`, `Rename` and `Cell` (one at a
///   time).
/// - The same rank for `Stripe` needs a strictly greater key (stripes in
///   ascending order).
/// - The same rank may nest for `Short`, `Apply` and `Store`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rank {
    /// The head lock of a mount (`SliceFsFilesystem::hold_head` in
    /// slicefs-cli): a commit that moves the head holds it to its end, and
    /// the request thread holds it from the read of a target of the mounted
    /// ref to the write of a ref at that target. It comes before the gate.
    Head = 0,
    /// The commit gate (std, modelled through [`rank::enter`]).
    Gate = 1,
    /// The cross-directory rename mutex, and the commit lock of the metadata
    /// store (held from the commit cut to the root; the cut takes cell and map
    /// locks with it held). One thread never holds both: the commit lock is
    /// taken by the commit and GC threads, the rename mutex by requests, and
    /// the checker refuses two locks of this rank at once.
    Rename = 2,
    /// A namespace stripe.
    Stripe = 3,
    /// The state of one open file.
    Cell = 4,
    /// A short map lock (handles, orphans, cell map shards, readers map).
    Short = 5,
    /// The apply lock of the metadata store (`flush_trees` and `begin_commit`
    /// hold it across reads and puts of tree nodes). It is below `Store`, so
    /// the front of the engine (`assert_none_at_least(Rank::Store)`) can run
    /// under it: a node read or put under this lock calls the engine, which
    /// can wait for a backend. No other lock has this rank.
    Apply = 6,
    /// Store internals (metadata store, WAL, chunk store).
    Store = 7,
}

/// The debug-build stack of locks held by this thread.
#[cfg(all(debug_assertions, not(loom)))]
mod track {
    use super::Rank;
    use std::cell::{Cell, RefCell};

    thread_local! {
        static HELD: RefCell<Vec<(Rank, u64)>> = const { RefCell::new(Vec::new()) };
        static NEED_GATE: Cell<bool> = const { Cell::new(false) };
    }

    /// Panic if taking `rank`/`key` now would break the rank rules.
    pub fn check(rank: Rank, key: u64) {
        HELD.with(|h| {
            let h = h.borrow();
            if matches!(rank, Rank::Stripe | Rank::Cell)
                && NEED_GATE.with(Cell::get)
                && !h.iter().any(|e| e.0 == Rank::Gate)
            {
                panic!("lock rank violation: {rank:?}/{key} taken without the commit gate");
            }
            if let Some(&(top, top_key)) = h.last() {
                let bad = if rank != top {
                    rank < top
                } else {
                    match rank {
                        Rank::Head | Rank::Gate | Rank::Rename | Rank::Cell => true,
                        Rank::Stripe => key <= top_key,
                        Rank::Short | Rank::Apply | Rank::Store => false,
                    }
                };
                if bad {
                    panic!(
                        "lock rank violation: {rank:?}/{key} taken while holding {top:?}/{top_key}"
                    );
                }
            }
        });
    }

    pub fn push(rank: Rank, key: u64) {
        HELD.with(|h| h.borrow_mut().push((rank, key)));
    }

    /// Remove the newest entry equal to `(rank, key)`; return its position.
    pub fn remove(rank: Rank, key: u64) -> Option<usize> {
        // A thread that is ending may have dropped its stack already.
        HELD.try_with(|h| {
            let mut h = h.borrow_mut();
            let at = h.iter().rposition(|e| *e == (rank, key))?;
            h.remove(at);
            Some(at)
        })
        .ok()
        .flatten()
    }

    pub fn insert(at: usize, rank: Rank, key: u64) {
        HELD.with(|h| {
            let mut h = h.borrow_mut();
            let at = at.min(h.len());
            h.insert(at, (rank, key));
        });
    }

    pub fn held() -> Vec<(Rank, u64)> {
        HELD.with(|h| h.borrow().clone())
    }

    pub fn set_need_gate(on: bool) {
        NEED_GATE.with(|c| c.set(on));
    }
}

/// One entry of the rank stack, removed when dropped. Empty in a release build.
struct Entry {
    #[cfg(all(debug_assertions, not(loom)))]
    rank: Rank,
    #[cfg(all(debug_assertions, not(loom)))]
    key: u64,
}

impl Entry {
    /// Check the rules, before a lock is taken.
    #[inline(always)]
    fn check(_rank: Rank, _key: u64) {
        #[cfg(all(debug_assertions, not(loom)))]
        track::check(_rank, _key);
    }

    /// Record a lock that is now held.
    #[inline(always)]
    fn push(_rank: Rank, _key: u64) -> Entry {
        #[cfg(all(debug_assertions, not(loom)))]
        track::push(_rank, _key);
        Entry {
            #[cfg(all(debug_assertions, not(loom)))]
            rank: _rank,
            #[cfg(all(debug_assertions, not(loom)))]
            key: _key,
        }
    }

    /// Take the entry off the stack while the thread waits on a condvar.
    #[inline(always)]
    fn suspend(&self) -> Option<usize> {
        #[cfg(all(debug_assertions, not(loom)))]
        {
            track::remove(self.rank, self.key)
        }
        #[cfg(any(not(debug_assertions), loom))]
        {
            None
        }
    }

    /// Put the entry back where it was.
    #[inline(always)]
    fn resume(&self, _at: Option<usize>) {
        #[cfg(all(debug_assertions, not(loom)))]
        if let Some(at) = _at {
            track::insert(at, self.rank, self.key);
        }
    }
}

impl Drop for Entry {
    #[inline(always)]
    fn drop(&mut self) {
        #[cfg(all(debug_assertions, not(loom)))]
        track::remove(self.rank, self.key);
    }
}

/// The rank stack of this thread, for the commit gate (a std lock) and tests.
pub mod rank {
    use super::{Entry, Rank};

    /// A rank entry for a lock this shim does not own. Dropping it ends the
    /// entry.
    #[must_use = "the entry ends when the marker is dropped"]
    pub struct Marker {
        _entry: Entry,
    }

    /// Record that this thread now holds a lock of `rank` that is not a shim
    /// lock (the std commit gate is `Rank::Gate`). The same order rules apply.
    pub fn enter(rank: Rank) -> Marker {
        Entry::check(rank, 0);
        Marker { _entry: Entry::push(rank, 0) }
    }

    /// Turn the strict-gate rule on or off for this thread. While on, taking a
    /// Stripe or Cell lock with no `Gate` entry held panics with `taken without
    /// the commit gate`. A no-op in a release build.
    pub fn require_gate(_on: bool) {
        #[cfg(all(debug_assertions, not(loom)))]
        super::track::set_need_gate(_on);
    }

    /// The ranks and keys this thread holds, oldest first. Empty in a release
    /// build.
    pub fn held() -> Vec<(Rank, u64)> {
        #[cfg(all(debug_assertions, not(loom)))]
        {
            super::track::held()
        }
        #[cfg(any(not(debug_assertions), loom))]
        {
            Vec::new()
        }
    }
}

/// Panic when this thread holds a lock of `rank` or a higher rank (INT-06). The
/// engine front calls it with `Rank::Store` at each entry: a call into the
/// engine can wait for a backend, so no store lock may be held then. A no-op in
/// a release build.
#[cfg(all(debug_assertions, not(loom)))]
pub fn assert_none_at_least(rank: Rank) {
    if let Some((held, key)) = track::held().into_iter().find(|e| e.0 >= rank) {
        panic!("lock rank violation: store call while holding {held:?}/{key}");
    }
}

/// Panic when this thread holds a lock of `rank` or a higher rank. A no-op in
/// this build.
#[cfg(any(not(debug_assertions), loom))]
#[inline(always)]
pub fn assert_none_at_least(_rank: Rank) {}

// ── Timing ───────────────────────────────────────────────────────────────────

/// The site of a timed lock and the clock that its times come from.
#[cfg(feature = "lock-stats")]
struct TimedSite {
    site: Site,
    clock: Arc<dyn Clock>,
}

/// Wait and hold of one acquisition, on the clock of the lock; records into
/// `lock_stats` when dropped.
#[cfg(feature = "lock-stats")]
struct Timing<'a> {
    site: Site,
    clock: &'a dyn Clock,
    wait_ns: u64,
    acquired: Duration,
}

#[cfg(feature = "lock-stats")]
impl Drop for Timing<'_> {
    fn drop(&mut self) {
        let hold_ns = self.clock.now().saturating_sub(self.acquired).as_nanos() as u64;
        crate::lock_stats::record(self.site, self.wait_ns, hold_ns);
    }
}

/// Take a lock: `fast` is the try, `slow` the blocking call. The wait is 0
/// when the lock was free.
#[cfg(feature = "lock-stats")]
fn acquire<'a, G>(
    timed: Option<&'a TimedSite>,
    fast: impl FnOnce() -> Option<G>,
    slow: impl FnOnce() -> G,
) -> (G, Option<Timing<'a>>) {
    let Some(t) = timed else { return (slow(), None) };
    let clock = &*t.clock;
    let (g, wait_ns) = match fast() {
        Some(g) => (g, 0),
        None => {
            let start = clock.now();
            let g = slow();
            (g, clock.now().saturating_sub(start).as_nanos() as u64)
        }
    };
    (g, Some(Timing { site: t.site, clock, wait_ns, acquired: clock.now() }))
}

/// Rank, key and timing site of one lock.
struct Meta {
    rank: Rank,
    key: u64,
    #[cfg(feature = "lock-stats")]
    timed: Option<TimedSite>,
}

impl Meta {
    fn new(rank: Rank, key: u64) -> Self {
        Meta {
            rank,
            key,
            #[cfg(feature = "lock-stats")]
            timed: None,
        }
    }

    /// Time the lock as `site` on `clock` (with `lock-stats`; else a no-op).
    #[cfg_attr(not(feature = "lock-stats"), allow(unused_variables, reason = "only the lock-stats code keeps the site and the clock"))]
    fn time(&mut self, site: Site, clock: &Arc<dyn Clock>) {
        #[cfg(feature = "lock-stats")]
        {
            self.timed = Some(TimedSite { site, clock: Arc::clone(clock) });
        }
    }
}

// ── Mutex ────────────────────────────────────────────────────────────────────

/// A `parking_lot` mutex with a rank. No poison.
pub struct Mutex<T> {
    m: imp::Mutex<T>,
    meta: Meta,
}

/// The guard of a [`Mutex`]. Derefs to the value.
pub struct MutexGuard<'a, T> {
    // Field order is drop order: unlock, then leave the rank stack, then record.
    g: imp::MutexGuard<'a, T>,
    rank: Entry,
    #[cfg(feature = "lock-stats")]
    _timing: Option<Timing<'a>>,
}

impl<T> Mutex<T> {
    pub fn new(rank: Rank, value: T) -> Self {
        Mutex { m: imp::Mutex::new(value), meta: Meta::new(rank, 0) }
    }

    /// `key` orders locks of the same rank: the stripe index, or the inode
    /// number.
    pub fn new_keyed(rank: Rank, key: u64, value: T) -> Self {
        Mutex { m: imp::Mutex::new(value), meta: Meta::new(rank, key) }
    }

    /// Record the wait and hold of this lock as `site`, in the time of
    /// `clock` (with `lock-stats`).
    pub fn timed(mut self, site: Site, clock: &Arc<dyn Clock>) -> Self {
        self.meta.time(site, clock);
        self
    }

    pub fn lock(&self) -> MutexGuard<'_, T> {
        Entry::check(self.meta.rank, self.meta.key);
        #[cfg(feature = "lock-stats")]
        let (g, timing) = acquire(self.meta.timed.as_ref(), || self.m.try_lock(), || self.m.lock());
        #[cfg(not(feature = "lock-stats"))]
        let g = self.m.lock();
        MutexGuard {
            g,
            rank: Entry::push(self.meta.rank, self.meta.key),
            #[cfg(feature = "lock-stats")]
            _timing: timing,
        }
    }

    /// Lock if free. The rank rules apply as for `lock`.
    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        Entry::check(self.meta.rank, self.meta.key);
        let g = self.m.try_lock()?;
        Some(MutexGuard {
            g,
            rank: Entry::push(self.meta.rank, self.meta.key),
            #[cfg(feature = "lock-stats")]
            _timing: self.meta.timed.as_ref().map(|t| Timing {
                site: t.site,
                clock: &*t.clock,
                wait_ns: 0,
                acquired: t.clock.now(),
            }),
        })
    }

    pub fn into_inner(self) -> T {
        self.m.into_inner()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.m.get_mut()
    }
}

impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.g
    }
}

impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.g
    }
}

// ── RwLock ───────────────────────────────────────────────────────────────────

/// A `parking_lot` read-write lock with a rank. No poison.
pub struct RwLock<T> {
    l: imp::RwLock<T>,
    meta: Meta,
}

/// The read guard of an [`RwLock`].
pub struct RwLockReadGuard<'a, T> {
    g: imp::RwLockReadGuard<'a, T>,
    _rank: Entry,
    #[cfg(feature = "lock-stats")]
    _timing: Option<Timing<'a>>,
}

/// The write guard of an [`RwLock`].
pub struct RwLockWriteGuard<'a, T> {
    g: imp::RwLockWriteGuard<'a, T>,
    _rank: Entry,
    #[cfg(feature = "lock-stats")]
    _timing: Option<Timing<'a>>,
}

impl<T> RwLock<T> {
    pub fn new(rank: Rank, value: T) -> Self {
        RwLock { l: imp::RwLock::new(value), meta: Meta::new(rank, 0) }
    }

    pub fn new_keyed(rank: Rank, key: u64, value: T) -> Self {
        RwLock { l: imp::RwLock::new(value), meta: Meta::new(rank, key) }
    }

    /// Record the wait and hold of this lock as `site`, in the time of
    /// `clock` (with `lock-stats`).
    pub fn timed(mut self, site: Site, clock: &Arc<dyn Clock>) -> Self {
        self.meta.time(site, clock);
        self
    }

    pub fn read(&self) -> RwLockReadGuard<'_, T> {
        Entry::check(self.meta.rank, self.meta.key);
        #[cfg(feature = "lock-stats")]
        let (g, timing) = acquire(self.meta.timed.as_ref(), || self.l.try_read(), || self.l.read());
        #[cfg(not(feature = "lock-stats"))]
        let g = self.l.read();
        RwLockReadGuard {
            g,
            _rank: Entry::push(self.meta.rank, self.meta.key),
            #[cfg(feature = "lock-stats")]
            _timing: timing,
        }
    }

    pub fn write(&self) -> RwLockWriteGuard<'_, T> {
        Entry::check(self.meta.rank, self.meta.key);
        #[cfg(feature = "lock-stats")]
        let (g, timing) = acquire(self.meta.timed.as_ref(), || self.l.try_write(), || self.l.write());
        #[cfg(not(feature = "lock-stats"))]
        let g = self.l.write();
        RwLockWriteGuard {
            g,
            _rank: Entry::push(self.meta.rank, self.meta.key),
            #[cfg(feature = "lock-stats")]
            _timing: timing,
        }
    }
}

impl<T> Deref for RwLockReadGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.g
    }
}

impl<T> Deref for RwLockWriteGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.g
    }
}

impl<T> DerefMut for RwLockWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.g
    }
}

// ── Condvar ──────────────────────────────────────────────────────────────────

/// A `parking_lot` condition variable for a shim [`Mutex`]. The wait takes the
/// guard by `&mut`; the rank entry is off the stack while the thread waits.
#[derive(Default)]
pub struct Condvar(imp::Condvar);

impl Condvar {
    pub fn new() -> Self {
        Condvar(imp::Condvar::new())
    }

    pub fn wait<T>(&self, guard: &mut MutexGuard<'_, T>) {
        let at = guard.rank.suspend();
        self.0.wait(&mut guard.g);
        guard.rank.resume(at);
    }

    pub fn wait_for<T>(&self, guard: &mut MutexGuard<'_, T>, timeout: Duration) -> WaitTimeoutResult {
        let at = guard.rank.suspend();
        let r = self.0.wait_for(&mut guard.g, timeout);
        guard.rank.resume(at);
        r
    }

    pub fn notify_one(&self) {
        self.0.notify_one();
    }

    pub fn notify_all(&self) {
        self.0.notify_all();
    }
}

// ── SyncWait ─────────────────────────────────────────────────────────────────

/// The most real time that one condvar wait of [`SyncWait::wait_on_until`]
/// blocks: a waiter on the system clock reads its cancel check (the stop
/// flag, the progress of the store) at least once a second. No exit depends
/// on it; it only bounds how late a cancel is seen. (`WAIT_SLICE` of the
/// request pool and of the retry park is the same idea.)
pub const WAKE: Duration = Duration::from_secs(1);

/// How [`SyncWait::wait_on_until`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitEnd {
    /// The sync has ended.
    Done,
    /// The limit of the clock has passed.
    TimedOut,
    /// The cancel check of the caller said stop.
    Cancelled,
}

/// The end of a background sync: one thread calls [`SyncWait::done`], others
/// wait for it. Used by the write-ahead log and the write log of the file
/// system.
#[derive(Clone)]
pub struct SyncWait(std::sync::Arc<(Mutex<bool>, Condvar)>);

impl Default for SyncWait {
    fn default() -> Self {
        SyncWait(std::sync::Arc::new((Mutex::new(Rank::Store, false), Condvar::new())))
    }
}

impl SyncWait {
    /// Mark the sync as ended.
    pub fn done(&self) {
        *self.0 .0.lock() = true;
        self.0 .1.notify_all();
    }

    /// True if the sync has ended.
    pub fn is_done(&self) -> bool {
        *self.0 .0.lock()
    }

    /// Wait until the sync has ended.
    pub fn wait(&self) {
        let mut d = self.0 .0.lock();
        while !*d {
            self.0 .1.wait(&mut d);
        }
    }

    /// Wait until the sync has ended, at most `limit` of `clock`. True if it
    /// ended. On a clock that a test moves, the wait reads the clock again
    /// after each slice (see [`SliceScope`]).
    pub fn wait_on(&self, clock: &dyn Clock, limit: Duration) -> bool {
        // The whole wait in one scope.
        let scope = SliceScope::new(clock);
        let until = clock.now().saturating_add(limit);
        let mut d = self.0 .0.lock();
        while !*d {
            let left = until.saturating_sub(clock.now());
            if left.is_zero() {
                return false;
            }
            self.0 .1.wait_for(&mut d, scope.slice(left));
        }
        true
    }

    /// Wait until the sync has ended, at most `limit` of `clock`, or until
    /// `cancel` says stop. Each turn reads `done`, then `cancel`, then the
    /// time left. `cancel` runs with the lock of this wait held (rank
    /// `Store`): it must only read atomics (a stop flag, a progress count).
    /// One slice blocks at most [`WAKE`] of real time, so a cancel is seen
    /// within that on the system clock and within a `TICK` on a manual
    /// clock, with no move of the clock.
    ///
    /// On a clock that a test moves, the wait is a tracked loop that waits
    /// for `limit` and gives the clock a wake (`LoopTrack::on_due`, #490):
    /// when the clock passes the end of the wait, it notifies this wait at
    /// once, not at the end of a real-time slice. A short wait (the pauses of
    /// a poll) so costs no real time for each stop of the clock. The system
    /// clock does not track.
    pub fn wait_on_until(&self, clock: &dyn Clock, limit: Duration, cancel: &dyn Fn() -> bool) -> WaitEnd {
        // The whole wait in one scope.
        let scope = SliceScope::new(clock);
        let until = clock.now().saturating_add(limit);
        // Dropped after the lock below, and before the scope.
        let track = clock.track("a SyncWait::wait_on_until");
        if let Some(t) = &track {
            // Notify under the lock of the wait: the wait reads the clock
            // and blocks under that lock, so no notify is lost.
            let pair = Arc::clone(&self.0);
            t.on_due(Arc::new(move || {
                let _d = pair.0.lock();
                pair.1.notify_all();
            }));
            t.waits(Some(until));
        }
        let mut d = self.0 .0.lock();
        loop {
            if *d {
                return WaitEnd::Done;
            }
            if cancel() {
                return WaitEnd::Cancelled;
            }
            let left = until.saturating_sub(clock.now());
            if left.is_zero() {
                return WaitEnd::TimedOut;
            }
            self.0 .1.wait_for(&mut d, scope.slice(left).min(WAKE));
        }
    }

    /// Wait until the sync has ended, at most `limit` of the system clock.
    /// True if it ended.
    pub fn wait_timeout(&self, limit: Duration) -> bool {
        self.wait_on(&SystemClock::default(), limit)
    }
}

#[cfg(all(test, debug_assertions, not(loom)))]
mod tests {
    use super::*;
    use std::sync::Arc;

    const BAD: &str = "lock rank violation";

    /// Marks a `SyncWait` as ended when dropped, also at a failed assert: a
    /// waiter thread of a test does not wait on.
    struct DoneOnDrop<'a>(&'a SyncWait);

    impl Drop for DoneOnDrop<'_> {
        fn drop(&mut self) {
            self.0.done();
        }
    }

    /// `wait_on` waits on the given clock: with no `done`, it returns false
    /// when the manual clock passes the limit, with no real wait of the
    /// limit; after `done` it returns true at once. `wait_timeout` (the
    /// system clock) is unchanged.
    #[test]
    fn wait_on_ends_at_the_limit_of_the_clock() {
        use std::time::Instant;
        use storage_engine::ManualClock;
        let manual = ManualClock::new();
        let w = SyncWait::default();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let _end = DoneOnDrop(&w);
            let (w, manual) = (&w, &manual);
            s.spawn(move || tx.send(w.wait_on(manual.as_ref(), Duration::from_secs(1))).unwrap());
            // The waiter has its deadline on the clock before the clock moves.
            let start = Instant::now();
            while manual.next_deadline() != Some(Duration::from_secs(1)) {
                assert!(start.elapsed() < Duration::from_secs(5), "the waiter does not wait on the manual clock");
                std::thread::yield_now();
            }
            manual.advance(Duration::from_secs(1));
            let r = rx.recv_timeout(Duration::from_secs(5)).expect("the wait ends when the clock passes its limit");
            assert!(!r, "no done: the wait timed out");
        });
        // `_end` marked it done.
        assert!(w.wait_on(manual.as_ref(), Duration::from_secs(1)), "after done the wait ends at once");
        assert!(w.wait_timeout(Duration::from_secs(1)), "wait_timeout sees done");
        assert!(!SyncWait::default().wait_timeout(Duration::ZERO), "a zero limit with no done is false");
    }

    /// The waiter of the `wait_on_until` tests: it blocks on `w` with the
    /// limit `limit` of `manual` and the cancel flag `cancel`, and sends how
    /// it ended. The caller holds a `DoneOnDrop` of `w`, so a failed assert
    /// does not leave the waiter blocked.
    fn until_waiter<'s>(
        s: &'s std::thread::Scope<'s, '_>,
        w: &'s SyncWait,
        manual: &'s Arc<storage_engine::ManualClock>,
        cancel: &'s std::sync::atomic::AtomicBool,
        tx: std::sync::mpsc::Sender<WaitEnd>,
    ) {
        s.spawn(move || {
            let end = w.wait_on_until(manual.as_ref(), Duration::from_secs(1), &|| cancel.load(std::sync::atomic::Ordering::SeqCst));
            tx.send(end).unwrap();
        });
        // The waiter has its deadline on the clock before the test acts.
        let start = std::time::Instant::now();
        while manual.next_deadline() != Some(Duration::from_secs(1)) {
            assert!(start.elapsed() < Duration::from_secs(5), "the waiter does not wait on the manual clock");
            std::thread::yield_now();
        }
    }

    /// `wait_on_until` ends with `Done` when the sync ends, with no move of
    /// the clock.
    #[test]
    fn wait_on_until_ends_when_done() {
        let manual = storage_engine::ManualClock::new();
        let (w, cancel) = (SyncWait::default(), std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let _end = DoneOnDrop(&w);
            until_waiter(s, &w, &manual, &cancel, tx);
            w.done();
            let r = rx.recv_timeout(Duration::from_secs(5)).expect("the wait ends when the sync ends");
            assert_eq!(r, WaitEnd::Done);
        });
        assert_eq!(storage_engine::Clock::now(&*manual), Duration::ZERO, "no move of the clock");
        assert_eq!(w.wait_on_until(manual.as_ref(), Duration::ZERO, &|| true), WaitEnd::Done, "done comes first");
    }

    /// `wait_on_until` with no done and no cancel ends with `TimedOut` when
    /// the manual clock passes its limit.
    #[test]
    fn wait_on_until_times_out_at_its_limit_on_the_clock() {
        let manual = storage_engine::ManualClock::new();
        let (w, cancel) = (SyncWait::default(), std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let _end = DoneOnDrop(&w);
            until_waiter(s, &w, &manual, &cancel, tx);
            manual.advance(Duration::from_secs(1) - Duration::from_nanos(1));
            assert!(rx.try_recv().is_err(), "no end before the limit");
            manual.advance(Duration::from_nanos(1));
            let r = rx.recv_timeout(Duration::from_secs(5)).expect("the wait ends when the clock passes its limit");
            assert_eq!(r, WaitEnd::TimedOut);
        });
        assert_eq!(SyncWait::default().wait_on_until(manual.as_ref(), Duration::ZERO, &|| false), WaitEnd::TimedOut, "a zero limit");
    }

    /// A thread blocked in `wait_on_until` ends with `Cancelled` when its
    /// cancel check says stop, with no move of the clock (STALL-04).
    #[test]
    fn wait_on_until_ends_on_cancel_with_no_clock_advance() {
        let manual = storage_engine::ManualClock::new();
        let (w, cancel) = (SyncWait::default(), std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let _end = DoneOnDrop(&w);
            until_waiter(s, &w, &manual, &cancel, tx);
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            let r = rx.recv_timeout(Duration::from_secs(5));
            assert_eq!(r, Ok(WaitEnd::Cancelled), "the wait ends at the cancel");
        });
        assert_eq!(storage_engine::Clock::now(&*manual), Duration::ZERO, "no move of the clock");
    }

    #[test]
    fn short_then_store_passes() {
        let a = Mutex::new(Rank::Short, 1);
        let b = Mutex::new(Rank::Store, 2);
        let _a = a.lock();
        let _b = b.lock();
        assert_eq!(rank::held(), [(Rank::Short, 0), (Rank::Store, 0)]);
    }

    #[test]
    #[should_panic(expected = "lock rank violation: Short/0 taken while holding Store/0")]
    fn store_then_short_panics() {
        let a = Mutex::new(Rank::Short, ());
        let b = Mutex::new(Rank::Store, ());
        let _b = b.lock();
        let _a = a.lock();
    }

    #[test]
    #[should_panic(expected = "lock rank violation")]
    fn cell_then_stripe_panics() {
        let s = Mutex::new_keyed(Rank::Stripe, 1, ());
        let c = Mutex::new_keyed(Rank::Cell, 7, ());
        let _c = c.lock();
        let _s = s.lock();
    }

    #[test]
    #[should_panic(expected = "lock rank violation: Stripe/1 taken while holding Stripe/3")]
    fn stripe_descending_panics() {
        let s1 = Mutex::new_keyed(Rank::Stripe, 1, ());
        let s3 = RwLock::new_keyed(Rank::Stripe, 3, ());
        let _s3 = s3.write();
        let _s1 = s1.lock();
    }

    #[test]
    fn stripe_ascending_passes() {
        let s1 = Mutex::new_keyed(Rank::Stripe, 1, ());
        let s3 = Mutex::new_keyed(Rank::Stripe, 3, ());
        let _a = s1.lock();
        let _b = s3.lock();
    }

    #[test]
    #[should_panic(expected = "lock rank violation")]
    fn same_stripe_twice_panics() {
        let s = Mutex::new_keyed(Rank::Stripe, 2, ());
        let _a = s.lock();
        let _b = s.lock();
    }

    #[test]
    #[should_panic(expected = "lock rank violation")]
    fn two_cells_panic_even_in_key_order() {
        let a = Mutex::new_keyed(Rank::Cell, 1, ());
        let b = Mutex::new_keyed(Rank::Cell, 2, ());
        let _a = a.lock();
        let _b = b.lock();
    }

    #[test]
    #[should_panic(expected = "lock rank violation")]
    fn rename_then_rename_panics() {
        let a = Mutex::new(Rank::Rename, ());
        let b = Mutex::new(Rank::Rename, ());
        let _a = a.lock();
        let _b = b.lock();
    }

    #[test]
    fn apply_sits_between_short_and_store() {
        let (s, a, st) = (Mutex::new(Rank::Short, ()), Mutex::new(Rank::Apply, ()), Mutex::new(Rank::Store, ()));
        let (_s, _a, _st) = (s.lock(), a.lock(), st.lock());
        assert_eq!(rank::held(), [(Rank::Short, 0), (Rank::Apply, 0), (Rank::Store, 0)]);
    }

    #[test]
    #[should_panic(expected = "lock rank violation")]
    fn apply_after_store_panics() {
        let (a, st) = (Mutex::new(Rank::Apply, ()), Mutex::new(Rank::Store, ()));
        let _st = st.lock();
        let _a = a.lock();
    }

    #[test]
    fn a_store_call_may_run_under_the_apply_lock() {
        let a = Mutex::new(Rank::Apply, ());
        let _a = a.lock();
        // The front calls this at each entry (INT-06): Apply is below Store.
        super::assert_none_at_least(Rank::Store);
    }

    #[test]
    #[should_panic(expected = "store call while holding")]
    fn a_store_call_under_a_store_lock_panics() {
        let st = Mutex::new(Rank::Store, ());
        let _st = st.lock();
        super::assert_none_at_least(Rank::Store);
    }

    #[test]
    fn same_rank_short_and_store_nest() {
        let (a, b) = (Mutex::new(Rank::Short, ()), RwLock::new(Rank::Short, ()));
        let _a = a.lock();
        let _b = b.read();
        drop((_a, _b));
        let (c, d) = (Mutex::new(Rank::Store, ()), Mutex::new(Rank::Store, ()));
        let _c = c.lock();
        let _d = d.lock();
    }

    #[test]
    fn guards_drop_out_of_order() {
        let a = Mutex::new(Rank::Short, ());
        let b = Mutex::new(Rank::Store, ());
        let ga = a.lock();
        let gb = b.lock();
        drop(ga);
        assert_eq!(rank::held(), [(Rank::Store, 0)]);
        drop(gb);
        assert!(rank::held().is_empty());
    }

    #[test]
    fn try_lock_busy_leaves_no_entry() {
        let m = Arc::new(Mutex::new(Rank::Short, ()));
        let g = m.lock();
        let m2 = m.clone();
        // Another thread sees the lock busy.
        assert!(std::thread::spawn(move || m2.try_lock().is_none()).join().unwrap());
        drop(g);
        assert!(rank::held().is_empty());
        assert!(m.try_lock().is_some());
    }

    #[test]
    fn condvar_wait_takes_entry_off_the_stack() {
        let a = Mutex::new(Rank::Short, ());
        let b = Mutex::new(Rank::Store, ());
        let cv = Condvar::new();
        let mut ga = a.lock();
        let _gb = b.lock();
        // The suspend and resume that `wait` does, seen from the test.
        let at = ga.rank.suspend();
        assert_eq!(rank::held(), [(Rank::Store, 0)]);
        ga.rank.resume(at);
        assert_eq!(rank::held(), [(Rank::Short, 0), (Rank::Store, 0)]);
        // A real timed wait puts the entry back at the same place.
        let r = cv.wait_for(&mut ga, Duration::from_millis(5));
        assert!(r.timed_out());
        assert_eq!(rank::held(), [(Rank::Short, 0), (Rank::Store, 0)]);
    }

    #[test]
    fn condvar_notify_wakes_waiter() {
        let pair = Arc::new((Mutex::new(Rank::Short, false), Condvar::new()));
        let p2 = pair.clone();
        let t = std::thread::spawn(move || {
            let mut g = p2.0.lock();
            while !*g {
                p2.1.wait(&mut g);
            }
            rank::held()
        });
        std::thread::sleep(Duration::from_millis(10));
        *pair.0.lock() = true;
        pair.1.notify_all();
        assert_eq!(t.join().unwrap(), [(Rank::Short, 0)]);
    }

    #[test]
    fn head_then_gate_passes() {
        let h = Mutex::new(Rank::Head, ());
        let _h = h.lock();
        let _gate = rank::enter(Rank::Gate);
        assert_eq!(rank::held(), [(Rank::Head, 0), (Rank::Gate, 0)]);
    }

    #[test]
    #[should_panic(expected = "lock rank violation: Head/0 taken while holding Gate/0")]
    fn gate_then_head_panics() {
        let h = Mutex::new(Rank::Head, ());
        let _gate = rank::enter(Rank::Gate);
        let _h = h.lock();
    }

    #[test]
    #[should_panic(expected = "lock rank violation: Head/0 taken while holding Head/0")]
    fn head_twice_panics() {
        let (a, b) = (Mutex::new(Rank::Head, ()), Mutex::new(Rank::Head, ()));
        let _a = a.lock();
        let _b = b.lock();
    }

    #[test]
    fn gate_marker_then_cell_passes() {
        let c = Mutex::new_keyed(Rank::Cell, 1, ());
        let _gate = rank::enter(Rank::Gate);
        let _c = c.lock();
        assert_eq!(rank::held(), [(Rank::Gate, 0), (Rank::Cell, 1)]);
    }

    #[test]
    #[should_panic(expected = "taken without the commit gate")]
    fn strict_gate_cell_without_gate_panics() {
        rank::require_gate(true);
        let c = Mutex::new_keyed(Rank::Cell, 1, ());
        let _c = c.lock();
    }

    #[test]
    #[should_panic(expected = "taken without the commit gate")]
    fn strict_gate_stripe_without_gate_panics() {
        rank::require_gate(true);
        let s = Mutex::new_keyed(Rank::Stripe, 1, ());
        let _s = s.lock();
    }

    #[test]
    fn strict_gate_with_gate_passes_and_short_needs_none() {
        rank::require_gate(true);
        let s = Mutex::new_keyed(Rank::Stripe, 1, ());
        let c = Mutex::new_keyed(Rank::Cell, 1, ());
        let m = Mutex::new(Rank::Short, ());
        drop(m.lock());
        {
            let _gate = rank::enter(Rank::Gate);
            let _s = s.lock();
            let _c = c.lock();
        }
        rank::require_gate(false);
        drop(c.lock());
    }

    #[test]
    #[should_panic(expected = "lock rank violation")]
    fn gate_after_a_lock_panics() {
        let m = Mutex::new(Rank::Short, ());
        let _m = m.lock();
        let _gate = rank::enter(Rank::Gate);
    }

    #[test]
    fn exclusive_gate_holder_locks_cells_one_at_a_time() {
        rank::require_gate(true);
        let cells: Vec<_> = (1..=3).map(|i| Mutex::new_keyed(Rank::Cell, i, i)).collect();
        let _gate = rank::enter(Rank::Gate);
        for c in &cells {
            let g = c.lock();
            assert!(*g > 0);
        }
        rank::require_gate(false);
    }

    #[test]
    fn mutex_counts_across_threads() {
        let m = Arc::new(Mutex::new(Rank::Short, 0u32));
        let ts: Vec<_> = (0..4)
            .map(|_| {
                let m = m.clone();
                std::thread::spawn(move || {
                    for _ in 0..200 {
                        *m.lock() += 1;
                    }
                })
            })
            .collect();
        for t in ts {
            t.join().unwrap();
        }
        assert_eq!(*m.lock(), 800);
    }

    #[test]
    fn rwlock_read_write() {
        let l = RwLock::new(Rank::Short, 1);
        assert_eq!(*l.read(), 1);
        *l.write() = 2;
        assert_eq!(*l.read(), 2);
        assert!(rank::held().is_empty());
    }

    #[cfg(feature = "lock-stats")]
    #[test]
    fn timed_lock_records_its_site() {
        // `Readers` is not used by chunk-store itself.
        let count = |label: &str| {
            crate::lock_stats::snapshot().into_iter().find(|s| s.label == label).unwrap().count
        };
        let before = count("readers");
        let clock: Arc<dyn Clock> = Arc::new(SystemClock::default());
        let m = Mutex::new(Rank::Short, ()).timed(Site::Readers, &clock);
        drop(m.lock());
        let l = RwLock::new(Rank::Short, ()).timed(Site::Readers, &clock);
        drop(l.read());
        drop(l.write());
        assert!(count("readers") >= before + 3);
    }

    /// VT-03: a timed lock reads the clock that it was given, not real
    /// time: a hold across a move of a manual clock is that move, and a
    /// wait and a hold with no move are 0. `Handles` is not used by
    /// chunk-store itself.
    #[cfg(feature = "lock-stats")]
    #[test]
    fn timed_lock_reads_its_clock() {
        use storage_engine::ManualClock;
        const MOVE: Duration = Duration::from_secs(7);
        let stats = || crate::lock_stats::snapshot().into_iter().find(|s| s.label == "handles").unwrap();
        let manual = ManualClock::new();
        let clock: Arc<dyn Clock> = manual.clone();
        let m = Mutex::new(Rank::Short, ()).timed(Site::Handles, &clock);
        let before = stats().count;
        let g = m.lock();
        manual.advance(MOVE);
        drop(g);
        drop(m.lock());
        let s = stats();
        assert_eq!(s.count, before + 2);
        assert_eq!(s.wait_max_ns, 0, "no wait on the clock");
        // The histogram keeps 3 significant digits: the max is the top of
        // the bucket of the hold.
        let hold = s.hold_max_ns;
        assert!(hold >= MOVE.as_nanos() as u64 && hold < MOVE.as_nanos() as u64 * 1001 / 1000, "the hold across the move: {hold} ns");
        assert_eq!(s.hold_p50_ns, 0, "the hold with no move of the clock");
    }

    #[test]
    fn rank_names_in_message_are_checked() {
        // The message names both locks.
        let r = std::panic::catch_unwind(|| {
            let a = Mutex::new_keyed(Rank::Cell, 9, ());
            let b = Mutex::new_keyed(Rank::Stripe, 4, ());
            let _a = a.lock();
            let _b = b.lock();
        });
        let msg = *r.unwrap_err().downcast::<String>().unwrap();
        assert!(msg.contains(BAD) && msg.contains("Stripe/4") && msg.contains("Cell/9"), "{msg}");
    }
}

/// loom model of the shim backend (Phase 21.2). Run only with `--cfg loom`
/// (`scripts/safety/model.sh`).
#[cfg(all(test, loom))]
mod loom_tests {
    use super::*;
    use std::sync::Arc;

    /// One thread sets a flag under a shim `Mutex` and calls `notify_one`; the
    /// main thread waits with `wait_for` until the flag is set. Threads: main
    /// + 1 = 2. Bound: none (every order). A lost notify is a loom deadlock:
    /// loom waits never time out.
    #[test]
    fn loom_shim_condvar_wakes_a_waiter_all_orders() {
        let mut b = loom::model::Builder::new();
        b.preemption_bound = None;
        b.check(|| {
            let pair = Arc::new((Mutex::new(Rank::Short, false), Condvar::new()));
            let other = Arc::clone(&pair);
            let t = raw::thread::spawn(move || {
                let (m, cv) = &*other;
                *m.lock() = true;
                cv.notify_one();
            });
            let (m, cv) = &*pair;
            let mut g = m.lock();
            while !*g {
                let _ = cv.wait_for(&mut g, Duration::from_secs(3600));
            }
            assert!(*g);
            drop(g);
            t.join().unwrap();
        });
    }
}
