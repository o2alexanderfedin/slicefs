//! [`WeakCache`]: a cache of immutable objects with a weak index and a
//! strong CLOCK tail (spike #685).
//!
//! - **The weak index** maps a key to a `Weak` of its entry. It finds each
//!   object that some holder still keeps. It holds no object itself.
//! - **The strong tail** keeps recently used objects alive after their last
//!   other holder drops them. It has a byte cap, and CLOCK picks its
//!   victims. Only the tail counts against the cap.
//! - **Self-removing entries.** Rust has no reference queue. So the `Drop`
//!   of an entry removes its own key from its shard, only if the index still
//!   points to this allocation (pointer equality). A new entry for the same
//!   key, made after the old one started to drop, stays.
//! - **No `Drop` under a lock.** Code that can drop the last strong
//!   reference (a tail victim, a replaced flight) collects it under the lock
//!   and drops it after the unlock. A lookup under a lock never upgrades and
//!   discards; scans use `strong_count`.
//! - **Single flight.** [`WeakCache::claim`] gives one caller the load of a
//!   missing key; the others wait for that load and get its value or its
//!   error. A [`Loader`] that drops unfilled gives its waiters
//!   [`LoadError::Abandoned`], so a wait always ends when the loader ends.
//!
//! The tail counts the bytes of a group once: objects that share one buffer
//! (for example the chunks of one batch read) give the same group id, and
//! the bytes of the group count while at least one of its objects is in the
//! tail. So the memory that the tail keeps alive stays at or below the cap.
//!
//! Pressure ([`Relieve`]): `Warning` lowers the tail cap to half, `Critical`
//! to zero, `Normal` puts the cap back. The weak index is never cut by hand:
//! an entry that a live holder keeps stays findable (see
//! [`WeakCache::relieve_to`]).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::hash::{BuildHasher, Hash, RandomState};
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Instant;

use crate::lock_wait::{LockWait, LockWaitStats};
use crate::pressure::{Pressure, Relief, Relieve};

/// The memory that one object keeps alive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Charge {
    /// The bytes of the object, or of its group.
    pub bytes: usize,
    /// Objects with the same group share their bytes (for example one
    /// buffer): the tail counts `bytes` once for the group. `None`: the
    /// object counts alone.
    pub group: Option<usize>,
}

/// The error that a waiter gets.
#[derive(Clone, Debug)]
pub enum LoadError {
    /// The load failed with this error.
    Failed(Arc<dyn std::error::Error + Send + Sync>),
    /// The loader dropped without a value (an early return or a panic).
    Abandoned,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Failed(e) => write!(f, "the load failed: {e}"),
            LoadError::Abandoned => write!(f, "the loader stopped with no value"),
        }
    }
}

impl std::error::Error for LoadError {}

/// One cached object. It removes its own key from the index when it drops.
struct Entry<K: Hash + Eq, V> {
    key: K,
    value: V,
    charge: Charge,
    /// The CLOCK bit: set by a hit, cleared by a sweep of the tail.
    referenced: AtomicBool,
    /// True while the tail holds this entry (set and cleared under the tail
    /// lock).
    in_tail: AtomicBool,
    index: Arc<Index<K, V>>,
}

impl<K: Hash + Eq, V> Drop for Entry<K, V> {
    fn drop(&mut self) {
        #[cfg(test)]
        {
            let hook = self.index.drop_hook.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        let me: *const Entry<K, V> = self;
        let shard = self.index.shard(&self.key);
        let mut m = self.index.lock.lock(shard);
        // Only our own allocation: a new entry for the key stays. The removed
        // value is a dead `Weak` (no object drop under the lock).
        if let Some(Slot::Ready(w)) = m.get(&self.key)
            && std::ptr::eq(w.as_ptr(), me)
        {
            m.remove(&self.key);
        }
    }
}

/// The result of a load, shared by its waiters.
struct Flight<K: Hash + Eq, V> {
    result: Mutex<Option<Result<Handle<K, V>, LoadError>>>,
    done: Condvar,
}

enum Slot<K: Hash + Eq, V> {
    Ready(Weak<Entry<K, V>>),
    Loading(Arc<Flight<K, V>>),
}

/// One shard of the index.
type Shard<K, V> = Mutex<HashMap<K, Slot<K, V>>>;

struct Index<K: Hash + Eq, V> {
    shards: Box<[Shard<K, V>]>,
    hasher: RandomState,
    lock: LockWait,
    #[cfg(test)]
    drop_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl<K: Hash + Eq, V> Index<K, V> {
    fn shard(&self, k: &K) -> &Shard<K, V> {
        let i = self.hasher.hash_one(k) as usize % self.shards.len();
        &self.shards[i]
    }
}

/// The CLOCK ring of the strong tail.
struct Tail<K: Hash + Eq, V> {
    ring: VecDeque<Arc<Entry<K, V>>>,
    bytes: usize,
    /// For each group in the tail: its count of entries.
    groups: HashMap<usize, usize>,
}

impl<K: Hash + Eq, V> Tail<K, V> {
    fn add(&mut self, e: Arc<Entry<K, V>>) {
        match e.charge.group {
            Some(g) => {
                let n = self.groups.entry(g).or_insert(0);
                if *n == 0 {
                    self.bytes += e.charge.bytes;
                }
                *n += 1;
            }
            None => self.bytes += e.charge.bytes,
        }
        e.in_tail.store(true, Ordering::Relaxed);
        self.ring.push_back(e);
    }

    /// The bytes that adding `c` would add.
    fn cost(&self, c: &Charge) -> usize {
        match c.group {
            Some(g) if self.groups.get(&g).is_some_and(|n| *n > 0) => 0,
            _ => c.bytes,
        }
    }

    fn uncharge(&mut self, e: &Entry<K, V>) {
        e.in_tail.store(false, Ordering::Relaxed);
        match e.charge.group {
            Some(g) => {
                let n = self.groups.get_mut(&g).expect("a group in the tail is counted");
                *n -= 1;
                if *n == 0 {
                    self.groups.remove(&g);
                    self.bytes -= e.charge.bytes;
                }
            }
            None => self.bytes -= e.charge.bytes,
        }
    }

    /// Removes entries by CLOCK until `bytes + extra <= cap`; the victims go
    /// into `out` (dropped by the caller after the unlock).
    fn evict(&mut self, cap: usize, extra: usize, out: &mut Vec<Arc<Entry<K, V>>>) {
        // Each entry gets at most one second chance: two turns of the ring
        // find a victim while one is left.
        let mut turns = 2 * self.ring.len() + 1;
        while self.bytes + extra > cap && turns > 0 {
            turns -= 1;
            let Some(e) = self.ring.pop_front() else { break };
            if e.referenced.swap(false, Ordering::Relaxed) {
                self.ring.push_back(e);
                continue;
            }
            self.uncharge(&e);
            out.push(e);
        }
    }
}

/// The counters of a [`WeakCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WeakCacheStats {
    /// Lookups that found a live object.
    pub hits: u64,
    /// Lookups that found nothing and became the loader.
    pub misses: u64,
    /// Lookups that waited for the load of another caller.
    pub joins: u64,
    /// Loads that failed or were abandoned.
    pub load_errors: u64,
    /// Entries that the tail dropped (by the cap or by pressure).
    pub evicted: u64,
    /// The entries in the tail now.
    pub tail_len: u64,
    /// The bytes that the tail counts now.
    pub tail_bytes: u64,
    /// The tail cap now (lower under pressure).
    pub cap_bytes: u64,
    /// The keys in the index now (live, loading, or dying).
    pub index_len: u64,
    /// The keys whose entry has no strong reference. Only a drop in
    /// progress makes one; at rest it is 0.
    pub dead: u64,
    /// The capacity of all shard tables (in slots).
    pub index_capacity: u64,
    /// Callers that wait for a load now.
    pub waiting: u64,
    pub shard_lock: LockWaitStats,
    pub tail_lock: LockWaitStats,
}

impl fmt::Display for WeakCacheStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "hits={} misses={} joins={} load_errors={} evicted={} tail_len={} tail_bytes={} cap={} index_len={} dead={} shard_lock[{}] tail_lock[{}]",
            self.hits,
            self.misses,
            self.joins,
            self.load_errors,
            self.evicted,
            self.tail_len,
            self.tail_bytes,
            self.cap_bytes,
            self.index_len,
            self.dead,
            self.shard_lock,
            self.tail_lock
        )
    }
}

struct Core<K: Hash + Eq, V> {
    index: Arc<Index<K, V>>,
    tail: Mutex<Tail<K, V>>,
    tail_lock: LockWait,
    max_bytes: usize,
    cap_bytes: AtomicUsize,
    name: &'static str,
    hits: AtomicU64,
    misses: AtomicU64,
    joins: AtomicU64,
    load_errors: AtomicU64,
    evicted: AtomicU64,
    waiting: AtomicU64,
}

/// A cache of immutable objects: a sharded weak index and a strong CLOCK
/// tail with a byte cap. See the module doc.
pub struct WeakCache<K: Hash + Eq, V> {
    core: Arc<Core<K, V>>,
}

impl<K: Hash + Eq, V> Clone for WeakCache<K, V> {
    fn clone(&self) -> Self {
        WeakCache { core: Arc::clone(&self.core) }
    }
}

/// A holder of one cached object: a strong reference.
pub struct Handle<K: Hash + Eq, V>(Arc<Entry<K, V>>);

impl<K: Hash + Eq, V> Clone for Handle<K, V> {
    fn clone(&self) -> Self {
        Handle(Arc::clone(&self.0))
    }
}

impl<K: Hash + Eq, V> Deref for Handle<K, V> {
    type Target = V;
    fn deref(&self) -> &V {
        &self.0.value
    }
}

impl<K: Hash + Eq, V> Handle<K, V> {
    pub fn key(&self) -> &K {
        &self.0.key
    }

    /// True when `a` and `b` hold the same object.
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
}

impl<K: Hash + Eq, V> fmt::Debug for Handle<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handle").field("charge", &self.0.charge).finish()
    }
}

/// The result of [`WeakCache::claim`].
pub enum Claim<K: Hash + Eq + Clone, V> {
    /// The object is live.
    Hit(Handle<K, V>),
    /// Another caller loads it: [`Waiter::wait`] for it.
    Wait(Waiter<K, V>),
    /// This caller loads it: [`Loader::fill`] with the result.
    Load(Loader<K, V>),
}

/// A wait for the load of another caller.
pub struct Waiter<K: Hash + Eq, V> {
    flight: Arc<Flight<K, V>>,
    core: Arc<Core<K, V>>,
}

impl<K: Hash + Eq + Clone, V> Waiter<K, V> {
    /// The value or the error of the load. It ends when the loader fills
    /// or drops.
    pub fn wait(self) -> Result<Handle<K, V>, LoadError> {
        self.core.waiting.fetch_add(1, Ordering::Relaxed);
        let mut r = self.flight.result.lock().unwrap_or_else(|e| e.into_inner());
        while r.is_none() {
            r = self.flight.done.wait(r).unwrap_or_else(|e| e.into_inner());
        }
        let out = r.as_ref().expect("filled").clone();
        drop(r);
        self.core.waiting.fetch_sub(1, Ordering::Relaxed);
        if let Ok(h) = &out {
            self.core.touch(h);
        }
        out
    }
}

/// The load of one key. Fill it once; a drop with no fill gives the
/// waiters [`LoadError::Abandoned`].
pub struct Loader<K: Hash + Eq + Clone, V> {
    key: K,
    flight: Option<Arc<Flight<K, V>>>,
    core: Arc<Core<K, V>>,
}

impl<K: Hash + Eq + Clone, V> Loader<K, V> {
    pub fn key(&self) -> &K {
        &self.key
    }

    /// Puts the loaded object into the index and the tail and gives it to
    /// the waiters; or gives them the error and removes the key.
    pub fn fill(mut self, r: Result<(V, Charge), LoadError>) -> Result<Handle<K, V>, LoadError> {
        let flight = self.flight.take().expect("one fill");
        self.core.finish(&self.key, &flight, r)
    }
}

impl<K: Hash + Eq + Clone, V> Drop for Loader<K, V> {
    fn drop(&mut self) {
        if let Some(flight) = self.flight.take() {
            let _ = self.core.finish(&self.key, &flight, Err(LoadError::Abandoned));
        }
    }
}

impl<K: Hash + Eq + Clone, V> Core<K, V> {
    /// A hit: set the CLOCK bit, and put the entry back into the tail when
    /// the tail had dropped it (a holder kept it alive).
    fn touch(&self, h: &Handle<K, V>) {
        h.0.referenced.store(true, Ordering::Relaxed);
        if !h.0.in_tail.load(Ordering::Relaxed) {
            self.admit(&h.0);
        }
    }

    /// Puts `e` into the tail, after CLOCK evictions to stay under the cap.
    /// An entry that does not fit the cap alone stays out.
    fn admit(&self, e: &Arc<Entry<K, V>>) {
        let cap = self.cap_bytes.load(Ordering::Relaxed);
        let mut gone = Vec::new();
        {
            let mut t = self.tail_lock.lock(&self.tail);
            if e.in_tail.load(Ordering::Relaxed) {
                return;
            }
            let cost = t.cost(&e.charge);
            if cost > cap {
                return;
            }
            t.evict(cap, cost, &mut gone);
            if t.bytes + t.cost(&e.charge) <= cap {
                t.add(Arc::clone(e));
            }
        }
        self.evicted.fetch_add(gone.len() as u64, Ordering::Relaxed);
        // The victims drop here, after the unlock: a last drop removes its
        // key from its shard and can give a buffer back to a pool.
        drop(gone);
    }

    fn finish(&self, key: &K, flight: &Arc<Flight<K, V>>, r: Result<(V, Charge), LoadError>) -> Result<Handle<K, V>, LoadError> {
        let out = match r {
            Ok((value, charge)) => {
                let e = Arc::new(Entry {
                    key: key.clone(),
                    value,
                    charge,
                    referenced: AtomicBool::new(false),
                    in_tail: AtomicBool::new(false),
                    index: Arc::clone(&self.index),
                });
                let old = {
                    let mut m = self.index.lock.lock(self.index.shard(key));
                    match m.get(key) {
                        Some(Slot::Loading(f)) if Arc::ptr_eq(f, flight) => m.insert(key.clone(), Slot::Ready(Arc::downgrade(&e))),
                        _ => None,
                    }
                };
                drop(old);
                self.admit(&e);
                Ok(Handle(e))
            }
            Err(err) => {
                self.load_errors.fetch_add(1, Ordering::Relaxed);
                let old = {
                    let mut m = self.index.lock.lock(self.index.shard(key));
                    match m.get(key) {
                        Some(Slot::Loading(f)) if Arc::ptr_eq(f, flight) => m.remove(key),
                        _ => None,
                    }
                };
                drop(old);
                Err(err)
            }
        };
        *flight.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(out.clone());
        flight.done.notify_all();
        out
    }
}

impl<K: Hash + Eq + Clone, V> WeakCache<K, V> {
    /// A cache with `shards` index shards and a tail of at most `cap_bytes`.
    pub fn new(name: &'static str, shards: usize, cap_bytes: usize) -> Self {
        let shards = shards.max(1);
        WeakCache {
            core: Arc::new(Core {
                index: Arc::new(Index {
                    shards: (0..shards).map(|_| Mutex::new(HashMap::new())).collect(),
                    hasher: RandomState::new(),
                    lock: LockWait::new(),
                    #[cfg(test)]
                    drop_hook: Mutex::new(None),
                }),
                tail: Mutex::new(Tail { ring: VecDeque::new(), bytes: 0, groups: HashMap::new() }),
                tail_lock: LockWait::new(),
                max_bytes: cap_bytes,
                cap_bytes: AtomicUsize::new(cap_bytes),
                name,
                hits: AtomicU64::new(0),
                misses: AtomicU64::new(0),
                joins: AtomicU64::new(0),
                load_errors: AtomicU64::new(0),
                evicted: AtomicU64::new(0),
                waiting: AtomicU64::new(0),
            }),
        }
    }

    /// The live object of `key`, or `None`. A hit takes one shard lock and
    /// one atomic increment; it does not change the index.
    pub fn get(&self, key: &K) -> Option<Handle<K, V>> {
        let found = {
            let m = self.core.index.lock.lock(self.core.index.shard(key));
            match m.get(key) {
                Some(Slot::Ready(w)) => w.upgrade(),
                _ => None,
            }
        };
        let h = Handle(found?);
        self.core.hits.fetch_add(1, Ordering::Relaxed);
        self.core.touch(&h);
        Some(h)
    }

    /// A hit, a wait for the load of another caller, or the load for this
    /// caller. A caller that holds loaders must fill them before it waits,
    /// so two callers never wait for each other.
    pub fn claim(&self, key: &K) -> Claim<K, V> {
        let core = &self.core;
        let (claim, old) = {
            let mut m = core.index.lock.lock(core.index.shard(key));
            match m.get(key) {
                Some(Slot::Ready(w)) => match w.upgrade() {
                    Some(e) => (Claim::Hit(Handle(e)), None),
                    // A drop in progress: the dying entry does not remove a
                    // new one (pointer check), so load again.
                    None => {
                        let f = Arc::new(Flight { result: Mutex::new(None), done: Condvar::new() });
                        let old = m.insert(key.clone(), Slot::Loading(Arc::clone(&f)));
                        (Claim::Load(Loader { key: key.clone(), flight: Some(f), core: Arc::clone(core) }), old)
                    }
                },
                Some(Slot::Loading(f)) => (Claim::Wait(Waiter { flight: Arc::clone(f), core: Arc::clone(core) }), None),
                None => {
                    let f = Arc::new(Flight { result: Mutex::new(None), done: Condvar::new() });
                    m.insert(key.clone(), Slot::Loading(Arc::clone(&f)));
                    (Claim::Load(Loader { key: key.clone(), flight: Some(f), core: Arc::clone(core) }), None)
                }
            }
        };
        drop(old);
        match &claim {
            Claim::Hit(h) => {
                core.hits.fetch_add(1, Ordering::Relaxed);
                core.touch(h);
            }
            Claim::Wait(_) => {
                core.joins.fetch_add(1, Ordering::Relaxed);
            }
            Claim::Load(_) => {
                core.misses.fetch_add(1, Ordering::Relaxed);
            }
        }
        claim
    }

    /// The live object of `key`, or the one that `load` makes. Concurrent
    /// misses of one key run one `load`; the others get its value or its
    /// error.
    pub fn get_or_load(&self, key: &K, load: impl FnOnce() -> Result<(V, Charge), LoadError>) -> Result<Handle<K, V>, LoadError> {
        match self.claim(key) {
            Claim::Hit(h) => Ok(h),
            Claim::Wait(w) => w.wait(),
            Claim::Load(l) => {
                let r = load();
                l.fill(r)
            }
        }
    }

    /// Sets the tail cap to `cap` (at most the normal cap) and drops what is
    /// over it. Then each shard table gives back its spare capacity.
    ///
    /// The weak index is not cut by hand. An entry that only the tail kept
    /// dies with its last reference and removes its own key. An entry that
    /// a live holder (a reply in flight, a reader) still keeps stays in the
    /// index: to remove it would free no memory, because the holder keeps the
    /// object; it would only stop the sharing, so the next reader would
    /// decode a second copy and use more memory.
    pub fn relieve_to(&self, cap: usize) -> Relief {
        let core = &self.core;
        let cap = cap.min(core.max_bytes);
        core.cap_bytes.store(cap, Ordering::Relaxed);
        let mut gone = Vec::new();
        let before = {
            let mut t = core.tail_lock.lock(&core.tail);
            let before = t.bytes;
            t.evict(cap, 0, &mut gone);
            // Referenced entries got a second chance above; under pressure
            // they go too, oldest first.
            while t.bytes > cap {
                let Some(e) = t.ring.pop_front() else { break };
                t.uncharge(&e);
                gone.push(e);
            }
            before - t.bytes
        };
        let items = gone.len() as u64;
        core.evicted.fetch_add(items, Ordering::Relaxed);
        drop(gone);
        for s in core.index.shards.iter() {
            core.index.lock.lock(s).shrink_to_fit();
        }
        Relief { bytes: before as u64, items }
    }

    /// The counters. It locks each shard in turn; it never upgrades.
    pub fn stats(&self) -> WeakCacheStats {
        let core = &self.core;
        let (mut index_len, mut dead, mut index_capacity) = (0u64, 0u64, 0u64);
        for s in core.index.shards.iter() {
            let m = core.index.lock.lock(s);
            index_len += m.len() as u64;
            index_capacity += m.capacity() as u64;
            dead += m.values().filter(|v| matches!(v, Slot::Ready(w) if w.strong_count() == 0)).count() as u64;
        }
        let (tail_len, tail_bytes) = {
            let t = core.tail_lock.lock(&core.tail);
            (t.ring.len() as u64, t.bytes as u64)
        };
        WeakCacheStats {
            hits: core.hits.load(Ordering::Relaxed),
            misses: core.misses.load(Ordering::Relaxed),
            joins: core.joins.load(Ordering::Relaxed),
            load_errors: core.load_errors.load(Ordering::Relaxed),
            evicted: core.evicted.load(Ordering::Relaxed),
            tail_len,
            tail_bytes,
            cap_bytes: core.cap_bytes.load(Ordering::Relaxed) as u64,
            index_len,
            dead,
            index_capacity,
            waiting: core.waiting.load(Ordering::Relaxed),
            shard_lock: core.index.lock.stats(),
            tail_lock: core.tail_lock.stats(),
        }
    }

    /// The normal tail cap.
    pub fn max_bytes(&self) -> usize {
        self.core.max_bytes
    }
}

impl<K: Hash + Eq + Clone + Send + Sync, V: Send + Sync> Relieve for WeakCache<K, V> {
    fn name(&self) -> &'static str {
        self.core.name
    }

    fn relieve(&self, level: Pressure) -> Relief {
        let max = self.core.max_bytes;
        match level {
            Pressure::Normal => {
                self.core.cap_bytes.store(max, Ordering::Relaxed);
                Relief::default()
            }
            Pressure::Warning => self.relieve_to(max / 2),
            Pressure::Critical => self.relieve_to(0),
        }
    }
}

impl<K: Hash + Eq + Clone, V> fmt::Debug for WeakCache<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WeakCache").field("name", &self.core.name).field("stats", &self.stats()).finish()
    }
}

/// The time of one pressure event: [`Relieve::relieve`] and its duration.
pub fn timed_relieve(r: &dyn Relieve, level: Pressure) -> (Relief, std::time::Duration) {
    let t = Instant::now();
    let out = r.relieve(level);
    (out, t.elapsed())
}

#[cfg(test)]
mod tests;
