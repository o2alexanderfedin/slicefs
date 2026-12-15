//! Pools of items that cost much to make (for example a zstd context), behind
//! a trait, so that the composition root gives each service its pool.
//!
//! - [`Pool`]: the trait. A service keeps an `Arc<dyn Pool<T>>`.
//! - [`BoundedPool`]: keeps at most `cap` idle items.
//! - [`NoPool`]: keeps nothing (each use makes a new item), for A/B runs and
//!   as the reference of tests.
//! - [`Pooled`]: the guard of a taken item. It gives the item back when it
//!   drops, also when a panic unwinds.
//! - [`Shrink`]: frees idle items. It is the hook of a later memory governor.
//!
//! Only the standard library: no new dependency.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// A pool of items of type `T`.
pub trait Pool<T: Send>: Send + Sync {
    /// An idle item, or `None` when the pool has none. It counts a hit or a
    /// miss.
    fn take(&self) -> Option<T>;
    /// Gives an item back. A pool that is full drops it.
    fn give(&self, item: T);
    /// The counters of the pool.
    fn stats(&self) -> PoolStats;
}

/// The counters of a pool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PoolStats {
    /// Takes that got an idle item.
    pub hits: u64,
    /// Takes that got no item (the caller made one).
    pub misses: u64,
    /// Items given back that the pool kept.
    pub returns: u64,
    /// Items given back that the pool dropped, because it was full.
    pub dropped_at_cap: u64,
    /// The idle items now in the pool.
    pub held: u64,
}

impl fmt::Display for PoolStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "hits={} misses={} returns={} dropped={} held={}", self.hits, self.misses, self.returns, self.dropped_at_cap, self.held)
    }
}

/// Frees idle items when memory is short. A later memory governor calls it;
/// nothing calls it yet.
pub trait Shrink: Send + Sync {
    /// The name of the pool, for a log line.
    fn name(&self) -> &'static str;
    /// Frees idle items until at most `keep` stay. Returns how many it freed.
    fn shrink_to(&self, keep: usize) -> usize;
}

/// An item taken from a pool. It gives the item back to the pool when it
/// drops, also when a panic unwinds. [`Pooled::into_inner`] takes the item
/// out for good (for an item that an error made bad).
pub struct Pooled<'p, T: Send> {
    /// `Some` until the drop or [`Pooled::into_inner`].
    item: Option<T>,
    pool: &'p dyn Pool<T>,
}

impl<'p, T: Send> Pooled<'p, T> {
    /// Puts `item` under a guard that gives it to `pool` at the drop.
    pub fn new(pool: &'p dyn Pool<T>, item: T) -> Self {
        Pooled { item: Some(item), pool }
    }

    /// The item, which then does not go back to the pool.
    pub fn into_inner(mut self) -> T {
        self.item.take().expect("a guard holds its item until the drop")
    }
}

impl<T: Send> Deref for Pooled<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.item.as_ref().expect("a guard holds its item until the drop")
    }
}

impl<T: Send> DerefMut for Pooled<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.item.as_mut().expect("a guard holds its item until the drop")
    }
}

impl<T: Send> Drop for Pooled<'_, T> {
    fn drop(&mut self) {
        if let Some(item) = self.item.take() {
            self.pool.give(item);
        }
    }
}

/// An idle item of `pool`, else a new one from `make` (the take counted the
/// miss).
pub fn take_or<'p, T: Send>(pool: &'p dyn Pool<T>, make: impl FnOnce() -> T) -> Pooled<'p, T> {
    let item = pool.take().unwrap_or_else(make);
    Pooled::new(pool, item)
}

/// [`take_or`] with a `make` that can fail. The error of `make` comes back,
/// and no item goes to the pool.
pub fn try_take_or<'p, T: Send, E>(pool: &'p dyn Pool<T>, make: impl FnOnce() -> Result<T, E>) -> Result<Pooled<'p, T>, E> {
    let item = match pool.take() {
        Some(item) => item,
        None => make()?,
    };
    Ok(Pooled::new(pool, item))
}

/// Locks `m`; a panic of another holder does not make the lock unusable (a
/// guard gives its item back while a panic unwinds).
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A pool that keeps at most `cap` idle items. An item given back to a full
/// pool is dropped.
pub struct BoundedPool<T> {
    name: &'static str,
    cap: usize,
    items: Mutex<Vec<T>>,
    hits: AtomicU64,
    misses: AtomicU64,
    returns: AtomicU64,
    dropped_at_cap: AtomicU64,
}

impl<T> BoundedPool<T> {
    /// An empty pool named `name` (for [`Shrink::name`]) that keeps at most
    /// `cap` idle items.
    pub fn new(name: &'static str, cap: usize) -> Self {
        BoundedPool {
            name,
            cap,
            items: Mutex::new(Vec::new()),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            returns: AtomicU64::new(0),
            dropped_at_cap: AtomicU64::new(0),
        }
    }

    /// The most idle items that the pool keeps.
    pub fn cap(&self) -> usize {
        self.cap
    }
}

impl<T: Send> Pool<T> for BoundedPool<T> {
    fn take(&self) -> Option<T> {
        let item = lock(&self.items).pop();
        let n = if item.is_some() { &self.hits } else { &self.misses };
        n.fetch_add(1, Ordering::Relaxed);
        item
    }

    fn give(&self, item: T) {
        let mut items = lock(&self.items);
        if items.len() < self.cap {
            items.push(item);
            drop(items);
            self.returns.fetch_add(1, Ordering::Relaxed);
        } else {
            // Drop the item after the unlock: the drop can cost.
            drop(items);
            drop(item);
            self.dropped_at_cap.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn stats(&self) -> PoolStats {
        PoolStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            returns: self.returns.load(Ordering::Relaxed),
            dropped_at_cap: self.dropped_at_cap.load(Ordering::Relaxed),
            held: lock(&self.items).len() as u64,
        }
    }
}

impl<T: Send> Shrink for BoundedPool<T> {
    fn name(&self) -> &'static str {
        self.name
    }

    fn shrink_to(&self, keep: usize) -> usize {
        let freed = {
            let mut items = lock(&self.items);
            let keep = keep.min(items.len());
            items.split_off(keep)
        };
        freed.len()
    }
}

/// A pool that keeps nothing: each take is a miss, and each item given back
/// is dropped (counted as dropped at a cap of 0).
pub struct NoPool<T> {
    misses: AtomicU64,
    dropped: AtomicU64,
    _items: std::marker::PhantomData<fn() -> T>,
}

impl<T> NoPool<T> {
    pub fn new() -> Self {
        NoPool { misses: AtomicU64::new(0), dropped: AtomicU64::new(0), _items: std::marker::PhantomData }
    }
}

impl<T> Default for NoPool<T> {
    fn default() -> Self {
        NoPool::new()
    }
}

impl<T: Send> Pool<T> for NoPool<T> {
    fn take(&self) -> Option<T> {
        self.misses.fetch_add(1, Ordering::Relaxed);
        None
    }

    fn give(&self, item: T) {
        drop(item);
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    fn stats(&self) -> PoolStats {
        PoolStats { misses: self.misses.load(Ordering::Relaxed), dropped_at_cap: self.dropped.load(Ordering::Relaxed), ..PoolStats::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// An item that counts its drops.
    struct Item {
        n: u32,
        drops: Arc<AtomicU64>,
    }

    impl Drop for Item {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn item(n: u32, drops: &Arc<AtomicU64>) -> Item {
        Item { n, drops: Arc::clone(drops) }
    }

    #[test]
    fn the_pool_keeps_at_most_cap_items() {
        let drops = Arc::new(AtomicU64::new(0));
        let pool = BoundedPool::new("test", 2);
        for n in 0..5 {
            pool.give(item(n, &drops));
        }
        let s = pool.stats();
        assert_eq!((s.held, s.returns, s.dropped_at_cap), (2, 2, 3));
        assert_eq!(drops.load(Ordering::Relaxed), 3, "the items past the cap are dropped");
        assert_eq!(pool.cap(), 2);
    }

    #[test]
    fn no_pool_never_reuses() {
        let drops = Arc::new(AtomicU64::new(0));
        let pool = NoPool::new();
        pool.give(item(1, &drops));
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        assert!(pool.take().is_none());
        {
            let g = take_or(&pool, || item(2, &drops));
            assert_eq!(g.n, 2);
        }
        assert!(pool.take().is_none());
        assert_eq!(pool.stats(), PoolStats { misses: 3, dropped_at_cap: 2, ..PoolStats::default() });
    }

    #[test]
    fn the_guard_gives_the_item_back_on_drop() {
        let drops = Arc::new(AtomicU64::new(0));
        let pool = BoundedPool::new("test", 4);
        {
            let mut g = take_or(&pool, || item(7, &drops));
            g.n += 1;
        }
        assert_eq!(pool.stats().held, 1);
        let g = take_or(&pool, || item(99, &drops));
        assert_eq!(g.n, 8, "the same item comes back");
        drop(g);
        assert_eq!(pool.stats(), PoolStats { hits: 1, misses: 1, returns: 2, dropped_at_cap: 0, held: 1 });
        assert_eq!(drops.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn the_guard_gives_the_item_back_when_a_panic_unwinds() {
        let drops = Arc::new(AtomicU64::new(0));
        let pool = BoundedPool::new("test", 4);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = take_or(&pool, || item(3, &drops));
            panic!("a panic while the item is taken");
        }));
        assert!(r.is_err());
        assert_eq!(pool.stats().held, 1);
        assert_eq!(pool.take().map(|i| i.n), Some(3));
    }

    #[test]
    fn into_inner_does_not_give_the_item_back() {
        let drops = Arc::new(AtomicU64::new(0));
        let pool = BoundedPool::new("test", 4);
        let g = take_or(&pool, || item(5, &drops));
        let i = g.into_inner();
        assert_eq!(i.n, 5);
        drop(i);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        assert_eq!(pool.stats(), PoolStats { misses: 1, ..PoolStats::default() });
    }

    #[test]
    fn a_failed_make_gives_its_error_and_no_item() {
        let pool: BoundedPool<u32> = BoundedPool::new("test", 4);
        let r = try_take_or(&pool, || Err::<u32, _>("no"));
        assert_eq!(r.err(), Some("no"));
        assert_eq!(pool.stats(), PoolStats { misses: 1, ..PoolStats::default() });
        let g = try_take_or(&pool, || Ok::<_, ()>(4)).unwrap();
        assert_eq!(*g, 4);
    }

    #[test]
    fn the_stats_count_and_show() {
        let pool = BoundedPool::new("test", 1);
        assert!(pool.take().is_none());
        pool.give(1u32);
        pool.give(2u32);
        assert_eq!(pool.take(), Some(1));
        let s = pool.stats();
        assert_eq!(s, PoolStats { hits: 1, misses: 1, returns: 1, dropped_at_cap: 1, held: 0 });
        assert_eq!(s.to_string(), "hits=1 misses=1 returns=1 dropped=1 held=0");
    }

    #[test]
    fn shrink_to_frees_down_to_keep() {
        let drops = Arc::new(AtomicU64::new(0));
        let pool = BoundedPool::new("compressors", 8);
        for n in 0..6 {
            pool.give(item(n, &drops));
        }
        let s: &dyn Shrink = &pool;
        assert_eq!(s.name(), "compressors");
        assert_eq!(s.shrink_to(2), 4);
        assert_eq!(drops.load(Ordering::Relaxed), 4);
        assert_eq!(pool.stats().held, 2);
        assert_eq!(s.shrink_to(5), 0, "fewer than keep: nothing to free");
        assert_eq!(s.shrink_to(0), 2);
        assert_eq!(pool.stats().held, 0);
    }

    #[test]
    fn many_threads_take_and_give_at_once() {
        const THREADS: u64 = 8;
        const ROUNDS: u64 = 1000;
        let pool: Arc<dyn Pool<Vec<u8>>> = Arc::new(BoundedPool::new("test", 4));
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let pool = Arc::clone(&pool);
                s.spawn(move || {
                    for r in 0..ROUNDS {
                        let mut g = take_or(&*pool, Vec::new);
                        g.clear();
                        g.extend_from_slice(&(t * ROUNDS + r).to_le_bytes());
                        assert_eq!(&g[..], &(t * ROUNDS + r).to_le_bytes(), "no other thread has this item");
                    }
                });
            }
        });
        let s = pool.stats();
        assert_eq!(s.hits + s.misses, THREADS * ROUNDS);
        assert_eq!(s.returns + s.dropped_at_cap, THREADS * ROUNDS);
        assert!(s.held <= 4);
        assert!(s.hits > 0, "items are reused");
    }
}
