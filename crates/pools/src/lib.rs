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
//! - [`BufferPool`]: a pool of byte buffers with a cap in bytes;
//!   [`ByteClasses`] keeps them by size class, [`NoBuffers`] keeps nothing,
//!   [`PooledBuf`] is the guard of a taken buffer, and [`Poison`] is a test
//!   decorator that fills each returned buffer with a fixed byte.
//!
//! Only the standard library: no new dependency.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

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

/// A pool of byte buffers (`Vec<u8>`) with a cap in bytes. A service keeps
/// an `Arc<dyn BufferPool>`; [`PooledBuf`] is the guard of a taken buffer.
///
/// A buffer goes back with its length: the bytes that an earlier use wrote
/// (the high-water mark). [`PooledBuf`] shows only the bytes written since
/// its take, so those old bytes are never readable, and they need no zero
/// fill again.
pub trait BufferPool: Shrink {
    /// A buffer with a capacity of at least `min_len`: an idle one (a hit),
    /// or a new one (a miss). It always gives a buffer.
    fn take(&self, min_len: usize) -> Vec<u8>;
    /// Gives a buffer back. The pool drops it when it is too large, too
    /// small or when the pool is at its cap.
    fn give(&self, buf: Vec<u8>);
    /// The counters of the pool.
    fn stats(&self) -> BufferStats;
}

/// The counters of a [`BufferPool`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BufferStats {
    /// The counters of a pool of items, for every take and give (the big
    /// buffers too); `held` is the count of idle buffers of the classes.
    pub pool: PoolStats,
    /// The sum of the capacities of the idle buffers of the classes.
    pub held_bytes: u64,
    /// The most bytes of idle buffers of the classes that the pool keeps.
    pub cap_bytes: u64,
    /// The buffers above the largest class ([`ByteClasses::with_big`]).
    pub big: BigStats,
}

impl fmt::Display for BufferStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} held_bytes={}", self.pool, self.held_bytes)?;
        if self.big.cap_bytes > 0 {
            write!(f, " big {}", self.big)?;
        }
        Ok(())
    }
}

/// The counters of the big buffers of a [`ByteClasses`]: the buffers above
/// its largest class.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BigStats {
    /// `hits`: takes that reused an idle big buffer; `misses`: new big
    /// buffers (each one a malloc); `returns`: big buffers kept idle;
    /// `dropped_at_cap`: big buffers freed; `held`: idle big buffers.
    pub pool: PoolStats,
    /// The sum of the capacities of the idle big buffers.
    pub held_bytes: u64,
    /// The most bytes of idle big buffers that the pool keeps.
    pub cap_bytes: u64,
    /// The sum of the capacities of the big buffers out of the pool now.
    pub live_bytes: u64,
    /// The most `live_bytes` so far.
    pub live_peak: u64,
}

impl fmt::Display for BigStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} held_bytes={} live_peak={}", self.pool, self.held_bytes, self.live_peak)
    }
}

/// The idle buffers of a [`ByteClasses`], one list for each class, and the
/// sum of their capacities. One lock covers both, so the cap check and the
/// push are one step.
struct Idle {
    lists: Vec<Vec<Vec<u8>>>,
    bytes: usize,
}

impl Idle {
    fn count(&self) -> usize {
        self.lists.iter().map(Vec::len).sum()
    }
}

/// A [`BufferPool`] with size classes and a cap in bytes.
///
/// A take of `min_len` uses the smallest class whose limit is at least
/// `min_len`: an idle buffer of that class, else a new buffer with the
/// capacity of the class limit. A buffer given back goes to the largest class
/// whose limit is at most its capacity. A buffer below the smallest class is
/// dropped, and so is a buffer that would put the idle bytes past the cap.
///
/// A take above the largest class is a big buffer (for example one for a
/// 16 MiB chunk). With no big set (the default) it is a new buffer of
/// `min_len`, dropped when it comes back. With a big set
/// ([`ByteClasses::with_big`]) it is the smallest idle big buffer that is
/// large enough, else a new one with a capacity of the next power of two,
/// and at least the capacity of the largest big buffer made so far; it
/// comes back to the set. So the big buffers soon have one size (that of
/// the largest chunk), each one fits every big take, and a new one is made
/// only when all are in use: a long read reuses a few big buffers in place
/// of a malloc and a free for each big chunk. An allocator can keep the
/// freed blocks, and the memory then grows with the count of reads (the
/// macOS allocator does so, plan 55-07).
pub struct ByteClasses {
    name: &'static str,
    /// The class limits, ascending.
    classes: Vec<usize>,
    cap_bytes: usize,
    idle: Mutex<Idle>,
    hits: AtomicU64,
    misses: AtomicU64,
    returns: AtomicU64,
    dropped_at_cap: AtomicU64,
    /// The most bytes of idle big buffers (0: no big set).
    big_cap_bytes: usize,
    big: Mutex<BigIdle>,
    big_hits: AtomicU64,
    big_misses: AtomicU64,
    big_returns: AtomicU64,
    big_dropped: AtomicU64,
    big_live: AtomicU64,
    big_peak: AtomicU64,
    /// The capacity of the largest big buffer made so far: a new big buffer
    /// has at least this capacity.
    big_size: AtomicUsize,
}

/// The idle big buffers of a [`ByteClasses`] and the sum of their
/// capacities.
#[derive(Default)]
struct BigIdle {
    bufs: Vec<Vec<u8>>,
    bytes: usize,
}

impl BigIdle {
    /// Removes the idle buffer `k` and gives it.
    fn take(&mut self, k: usize) -> Vec<u8> {
        let b = self.bufs.swap_remove(k);
        self.bytes -= b.capacity();
        b
    }

    /// The index of the smallest idle buffer with a capacity of at least
    /// `min_len`, or of the smallest one with `min_len` 0.
    fn smallest(&self, min_len: usize) -> Option<usize> {
        (0..self.bufs.len()).filter(|&k| self.bufs[k].capacity() >= min_len).min_by_key(|&k| self.bufs[k].capacity())
    }
}

impl ByteClasses {
    /// An empty pool named `name` (for [`Shrink::name`]) with the class
    /// limits `classes` (in bytes, not empty, ascending) that keeps at most
    /// `cap_bytes` of idle buffers.
    pub fn new(name: &'static str, classes: &[usize], cap_bytes: usize) -> Self {
        assert!(!classes.is_empty(), "a pool of buffers needs a class");
        assert!(classes.windows(2).all(|w| w[0] < w[1]), "the class limits are ascending");
        ByteClasses {
            name,
            classes: classes.to_vec(),
            cap_bytes,
            idle: Mutex::new(Idle { lists: vec![Vec::new(); classes.len()], bytes: 0 }),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            returns: AtomicU64::new(0),
            dropped_at_cap: AtomicU64::new(0),
            big_cap_bytes: 0,
            big: Mutex::new(BigIdle::default()),
            big_hits: AtomicU64::new(0),
            big_misses: AtomicU64::new(0),
            big_returns: AtomicU64::new(0),
            big_dropped: AtomicU64::new(0),
            big_live: AtomicU64::new(0),
            big_peak: AtomicU64::new(0),
            big_size: AtomicUsize::new(0),
        }
    }

    /// This pool with a big set that keeps at most `cap_bytes` of idle big
    /// buffers (the buffers above the largest class). A big buffer that
    /// comes back to a full set frees smaller idle big buffers to make room,
    /// or is freed itself when they are not enough.
    pub fn with_big(mut self, cap_bytes: usize) -> Self {
        self.big_cap_bytes = cap_bytes;
        self
    }

    /// A take above the largest class with a big set.
    fn take_big(&self, min_len: usize) -> Vec<u8> {
        let reused = {
            let mut big = lock(&self.big);
            big.smallest(min_len).map(|k| big.take(k))
        };
        let buf = match reused {
            Some(buf) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                self.big_hits.fetch_add(1, Ordering::Relaxed);
                buf
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                self.big_misses.fetch_add(1, Ordering::Relaxed);
                let size = min_len.checked_next_power_of_two().unwrap_or(min_len);
                let size = size.max(self.big_size.fetch_max(size, Ordering::Relaxed));
                Vec::with_capacity(size)
            }
        };
        let live = self.big_live.fetch_add(buf.capacity() as u64, Ordering::Relaxed) + buf.capacity() as u64;
        self.big_peak.fetch_max(live, Ordering::Relaxed);
        buf
    }

    /// A give of a buffer above the largest class with a big set.
    fn give_big(&self, buf: Vec<u8>) {
        let cap = buf.capacity();
        // A buffer that grew after its take counts its new capacity; the
        // count does not go below 0.
        let _ = self.big_live.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |l| Some(l.saturating_sub(cap as u64)));
        let mut freed: Vec<Vec<u8>> = Vec::new();
        let kept = {
            let mut big = lock(&self.big);
            let smaller: usize = big.bufs.iter().map(Vec::capacity).filter(|&c| c < cap).sum();
            if cap <= self.big_cap_bytes && big.bytes - smaller + cap <= self.big_cap_bytes {
                while big.bytes + cap > self.big_cap_bytes {
                    let k = big.smallest(0).expect("smaller idle buffers make the room");
                    freed.push(big.take(k));
                }
                big.bytes += cap;
                big.bufs.push(buf);
                None
            } else {
                Some(buf)
            }
        };
        let dropped = freed.len() as u64 + u64::from(kept.is_some());
        if kept.is_none() {
            self.returns.fetch_add(1, Ordering::Relaxed);
            self.big_returns.fetch_add(1, Ordering::Relaxed);
        }
        self.dropped_at_cap.fetch_add(dropped, Ordering::Relaxed);
        self.big_dropped.fetch_add(dropped, Ordering::Relaxed);
        // The frees after the unlock.
        drop(freed);
        drop(kept);
    }
}

impl Shrink for ByteClasses {
    fn name(&self) -> &'static str {
        self.name
    }

    fn shrink_to(&self, keep: usize) -> usize {
        let mut freed = Vec::new();
        {
            // The big buffers first: they free the most bytes.
            let mut big = lock(&self.big);
            let mut idle = lock(&self.idle);
            let mut count = idle.count() + big.bufs.len();
            while count > keep && !big.bufs.is_empty() {
                let k = (0..big.bufs.len()).max_by_key(|&k| big.bufs[k].capacity()).expect("not empty");
                freed.push(big.take(k));
                count -= 1;
            }
            // The largest class first: it frees the most bytes.
            for c in (0..self.classes.len()).rev() {
                while count > keep {
                    let Some(buf) = idle.lists[c].pop() else { break };
                    idle.bytes -= buf.capacity();
                    count -= 1;
                    freed.push(buf);
                }
            }
        }
        // The frees happen after the unlock.
        freed.len()
    }
}

impl BufferPool for ByteClasses {
    fn take(&self, min_len: usize) -> Vec<u8> {
        let Some(c) = self.classes.iter().position(|&limit| limit >= min_len) else {
            if self.big_cap_bytes > 0 {
                return self.take_big(min_len);
            }
            self.misses.fetch_add(1, Ordering::Relaxed);
            return Vec::with_capacity(min_len);
        };
        let buf = {
            let mut idle = lock(&self.idle);
            let buf = idle.lists[c].pop();
            if let Some(b) = &buf {
                idle.bytes -= b.capacity();
            }
            buf
        };
        match buf {
            Some(buf) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                buf
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                Vec::with_capacity(self.classes[c])
            }
        }
    }

    fn give(&self, buf: Vec<u8>) {
        let cap = buf.capacity();
        if self.big_cap_bytes > 0 && cap > self.classes[self.classes.len() - 1] {
            return self.give_big(buf);
        }
        let class = self.classes.iter().rposition(|&limit| limit <= cap);
        let kept = match class {
            Some(c) if cap <= self.classes[self.classes.len() - 1] => {
                let mut idle = lock(&self.idle);
                if idle.bytes + cap <= self.cap_bytes {
                    idle.bytes += cap;
                    idle.lists[c].push(buf);
                    None
                } else {
                    Some(buf)
                }
            }
            _ => Some(buf),
        };
        // A dropped buffer is freed after the unlock: the free can cost.
        match kept {
            None => self.returns.fetch_add(1, Ordering::Relaxed),
            Some(buf) => {
                drop(buf);
                self.dropped_at_cap.fetch_add(1, Ordering::Relaxed)
            }
        };
    }

    fn stats(&self) -> BufferStats {
        let (held, held_bytes) = {
            let idle = lock(&self.idle);
            (idle.count() as u64, idle.bytes as u64)
        };
        BufferStats {
            pool: PoolStats {
                hits: self.hits.load(Ordering::Relaxed),
                misses: self.misses.load(Ordering::Relaxed),
                returns: self.returns.load(Ordering::Relaxed),
                dropped_at_cap: self.dropped_at_cap.load(Ordering::Relaxed),
                held,
            },
            held_bytes,
            cap_bytes: self.cap_bytes as u64,
            big: self.big_stats(),
        }
    }
}

impl ByteClasses {
    fn big_stats(&self) -> BigStats {
        let (held, held_bytes) = {
            let big = lock(&self.big);
            (big.bufs.len() as u64, big.bytes as u64)
        };
        BigStats {
            pool: PoolStats {
                hits: self.big_hits.load(Ordering::Relaxed),
                misses: self.big_misses.load(Ordering::Relaxed),
                returns: self.big_returns.load(Ordering::Relaxed),
                dropped_at_cap: self.big_dropped.load(Ordering::Relaxed),
                held,
            },
            held_bytes,
            cap_bytes: self.big_cap_bytes as u64,
            live_bytes: self.big_live.load(Ordering::Relaxed),
            live_peak: self.big_peak.load(Ordering::Relaxed),
        }
    }
}

/// A [`BufferPool`] that keeps nothing: each take is a miss with a new
/// buffer, and each buffer given back is dropped (counted as dropped at a
/// cap of 0). For A/B runs and as the reference of tests.
pub struct NoBuffers {
    misses: AtomicU64,
    dropped: AtomicU64,
}

impl NoBuffers {
    pub fn new() -> Self {
        NoBuffers { misses: AtomicU64::new(0), dropped: AtomicU64::new(0) }
    }
}

impl Default for NoBuffers {
    fn default() -> Self {
        NoBuffers::new()
    }
}

impl Shrink for NoBuffers {
    fn name(&self) -> &'static str {
        "no buffers"
    }

    fn shrink_to(&self, _keep: usize) -> usize {
        0
    }
}

impl BufferPool for NoBuffers {
    fn take(&self, min_len: usize) -> Vec<u8> {
        self.misses.fetch_add(1, Ordering::Relaxed);
        Vec::with_capacity(min_len)
    }

    fn give(&self, buf: Vec<u8>) {
        drop(buf);
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    fn stats(&self) -> BufferStats {
        BufferStats {
            pool: PoolStats { misses: self.misses.load(Ordering::Relaxed), dropped_at_cap: self.dropped.load(Ordering::Relaxed), ..PoolStats::default() },
            ..BufferStats::default()
        }
    }
}

/// A buffer taken from a [`BufferPool`]. It gives the buffer back when it
/// drops, also when a panic unwinds. It owns an `Arc` of its pool, so it has
/// no lifetime and can go from one layer to the next.
///
/// Only the bytes written since the take are readable: [`PooledBuf::filled`],
/// `Deref`, [`PooledBuf::len`] and [`PooledBuf::into_vec`] cover
/// `[0, filled)`. A write goes through [`PooledBuf::area`] and
/// [`PooledBuf::commit`], or through [`PooledBuf::extend_from_slice`]. The
/// length of the `Vec` is the high-water mark of the bytes that a use
/// initialized; it changes only through `resize` and `truncate` (safe Rust).
pub struct PooledBuf {
    /// `Some` until the drop or [`PooledBuf::into_vec`].
    buf: Option<Vec<u8>>,
    /// The bytes written since the take.
    filled: usize,
    /// The bytes of the last [`PooledBuf::area`] that are not committed yet.
    area: usize,
    pool: Arc<dyn BufferPool>,
}

impl PooledBuf {
    /// A buffer of `pool` with a capacity of at least `min_len` and no
    /// readable byte.
    pub fn take(pool: &Arc<dyn BufferPool>, min_len: usize) -> PooledBuf {
        let buf = pool.take(min_len);
        PooledBuf { buf: Some(buf), filled: 0, area: 0, pool: Arc::clone(pool) }
    }

    fn vec(&self) -> &Vec<u8> {
        self.buf.as_ref().expect("a guard holds its buffer until the drop")
    }

    /// The `len` writable bytes after the filled bytes. Bytes past the
    /// high-water mark are zeroed once; the bytes of an earlier use are not
    /// zeroed again, so the area can hold them. Commit only the bytes that
    /// the caller wrote: [`PooledBuf::commit`] makes them readable.
    pub fn area(&mut self, len: usize) -> &mut [u8] {
        let (start, end) = (self.filled, self.filled + len);
        let buf = self.buf.as_mut().expect("a guard holds its buffer until the drop");
        if buf.len() < end {
            buf.resize(end, 0);
        }
        self.area = len;
        &mut buf[start..end]
    }

    /// `n` bytes at the start of the last area are written: they become
    /// readable. `n` above the length of the area is a bug of the caller.
    pub fn commit(&mut self, n: usize) {
        assert!(n <= self.area, "commit of {n} bytes, but the area has {}", self.area);
        self.area -= n;
        self.filled += n;
    }

    /// Writes `b` after the filled bytes.
    pub fn extend_from_slice(&mut self, b: &[u8]) {
        let filled = self.filled;
        let buf = self.buf.as_mut().expect("a guard holds its buffer until the drop");
        // Over the old bytes first, then past the high-water mark.
        let over = (buf.len() - filled).min(b.len());
        buf[filled..filled + over].copy_from_slice(&b[..over]);
        buf.extend_from_slice(&b[over..]);
        self.filled += b.len();
        self.area = 0;
    }

    /// The bytes written since the take.
    pub fn filled(&self) -> &[u8] {
        &self.vec()[..self.filled]
    }

    /// The count of bytes written since the take.
    pub fn len(&self) -> usize {
        self.filled
    }

    pub fn is_empty(&self) -> bool {
        self.filled == 0
    }

    /// The bytes of memory that the buffer holds: the capacity of its `Vec`.
    /// It can be much more than [`PooledBuf::len`] (a class buffer has the
    /// size of its class). A holder that keeps buffers under a byte cap
    /// counts this, not the filled bytes.
    pub fn capacity(&self) -> usize {
        self.vec().capacity()
    }

    /// The written bytes as a `Vec`, which does not go back to the pool.
    pub fn into_vec(mut self) -> Vec<u8> {
        let mut buf = self.buf.take().expect("a guard holds its buffer until the drop");
        buf.truncate(self.filled);
        buf
    }
}

impl Deref for PooledBuf {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.filled()
    }
}

/// Only the count of written bytes: the bytes can be those of a file.
impl fmt::Debug for PooledBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PooledBuf").field("filled", &self.filled).finish()
    }
}

impl Drop for PooledBuf {
    fn drop(&mut self) {
        if let Some(buf) = self.buf.take() {
            self.pool.give(buf);
        }
    }
}

/// The fill byte of [`Poison`] in tests.
pub const POISON: u8 = 0xA5;

/// A test decorator of a [`BufferPool`]: before it gives a buffer to the
/// inner pool, it fills every initialized byte (the whole length of the
/// `Vec`) with a fixed byte. A read of stale bytes then shows that byte, and
/// a test fails.
pub struct Poison<P> {
    inner: P,
    byte: u8,
}

impl<P: BufferPool> Poison<P> {
    /// `inner` with the fill byte `byte` (tests use [`POISON`]).
    pub fn new(inner: P, byte: u8) -> Self {
        Poison { inner, byte }
    }
}

impl<P: BufferPool> Shrink for Poison<P> {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn shrink_to(&self, keep: usize) -> usize {
        self.inner.shrink_to(keep)
    }
}

impl<P: BufferPool> BufferPool for Poison<P> {
    fn take(&self, min_len: usize) -> Vec<u8> {
        self.inner.take(min_len)
    }

    fn give(&self, mut buf: Vec<u8>) {
        buf.fill(self.byte);
        self.inner.give(buf);
    }

    fn stats(&self) -> BufferStats {
        self.inner.stats()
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

    /// A pool of buffers of tests: classes of 1 KiB and 4 KiB, 8 KiB idle.
    fn classes() -> Arc<dyn BufferPool> {
        Arc::new(ByteClasses::new("test buffers", &[1024, 4096], 8192))
    }

    /// `n` bytes of an xorshift from `seed`.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    #[test]
    fn a_take_uses_the_smallest_class_that_fits() {
        let pool = classes();
        let small = pool.take(0);
        let big = pool.take(1025);
        assert!(small.capacity() >= 1024 && small.capacity() < 4096, "{}", small.capacity());
        assert!(big.capacity() >= 4096, "{}", big.capacity());
        let bytes = (small.capacity() + big.capacity()) as u64;
        pool.give(small);
        pool.give(big);
        let s = pool.stats();
        assert_eq!((s.pool.misses, s.pool.returns, s.pool.held, s.held_bytes), (2, 2, 2, bytes));
        assert!(pool.take(10).capacity() < 4096, "a small take gets the buffer of the small class");
        assert!(pool.take(2000).capacity() >= 4096, "a take above the small class gets the big buffer");
        assert_eq!(pool.stats().pool.hits, 2);
        // A buffer between two limits goes to the lower class.
        pool.give(Vec::with_capacity(2000));
        let mid = pool.take(1024);
        assert!(mid.capacity() >= 2000);
        assert_eq!(pool.stats().pool.hits, 3);
        assert_eq!(pool.stats().held_bytes, 0);
    }

    #[test]
    fn a_take_above_the_largest_class_is_a_miss_and_its_give_is_dropped() {
        let pool = classes();
        let huge = pool.take(5000);
        assert!(huge.capacity() >= 5000);
        pool.give(huge);
        // Below the smallest class: dropped too.
        pool.give(Vec::with_capacity(10));
        let s = pool.stats();
        assert_eq!((s.pool.misses, s.pool.returns, s.pool.dropped_at_cap, s.pool.held, s.held_bytes), (1, 0, 2, 0, 0));
    }

    #[test]
    fn the_idle_bytes_never_pass_the_cap() {
        let pool = classes();
        for _ in 0..3 {
            pool.give(Vec::with_capacity(4096));
            assert!(pool.stats().held_bytes <= 8192);
        }
        pool.give(Vec::with_capacity(1024));
        let s = pool.stats();
        assert_eq!((s.pool.returns, s.pool.dropped_at_cap, s.pool.held), (2, 2, 2));
        assert_eq!((s.held_bytes, s.cap_bytes), (8192, 8192));
    }

    #[test]
    fn a_buffer_guard_gives_the_buffer_back_on_drop_and_when_a_panic_unwinds() {
        let pool = classes();
        {
            let mut b = PooledBuf::take(&pool, 100);
            b.extend_from_slice(b"abc");
        }
        assert_eq!(pool.stats().pool.held, 1);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _b = PooledBuf::take(&pool, 100);
            let _c = PooledBuf::take(&pool, 100);
            panic!("a panic while the buffers are taken");
        }));
        assert!(r.is_err());
        let s = pool.stats();
        assert_eq!((s.pool.hits, s.pool.misses, s.pool.returns, s.pool.held), (1, 2, 3, 2));
    }

    #[test]
    fn into_vec_gives_the_written_bytes_and_does_not_give_the_buffer_back() {
        let pool = classes();
        // An earlier use leaves 600 bytes in the buffer.
        let mut a = PooledBuf::take(&pool, 600);
        a.extend_from_slice(&[7; 600]);
        drop(a);
        let mut b = PooledBuf::take(&pool, 600);
        b.extend_from_slice(b"xyz");
        assert_eq!(b.into_vec(), b"xyz");
        let s = pool.stats();
        assert_eq!((s.pool.hits, s.pool.returns, s.pool.held), (1, 1, 0));
    }

    #[test]
    fn area_and_commit_show_only_the_committed_bytes() {
        let pool = classes();
        let mut b = PooledBuf::take(&pool, 64);
        assert!(b.is_empty());
        let a = b.area(10);
        assert_eq!(a, &[0; 10], "new bytes past the high-water mark are zeroed");
        a[..4].copy_from_slice(b"abcd");
        b.commit(2);
        assert_eq!(b.filled(), b"ab");
        // The rest of the area stays writable.
        b.commit(2);
        assert_eq!(&*b, b"abcd");
        b.extend_from_slice(b"ef");
        assert_eq!((b.len(), b.is_empty()), (6, false));
        assert_eq!(format!("{b:?}"), "PooledBuf { filled: 6 }", "the bytes are not printed");
        drop(b);
        // The next use sees the old bytes only through an area, which is
        // writable: they are not zeroed again and not readable.
        let mut c = PooledBuf::take(&pool, 64);
        assert_eq!(&c.area(4)[..], b"abcd", "no zero fill of a reused buffer");
        assert!(c.filled().is_empty());
        // extend_from_slice writes over the old bytes and past them.
        c.extend_from_slice(&[9; 12]);
        assert_eq!(c.filled(), &[9; 12]);
    }

    #[test]
    fn capacity_is_the_memory_of_the_buffer_not_the_filled_bytes() {
        let pool = classes();
        let mut b = PooledBuf::take(&pool, 100);
        b.extend_from_slice(b"abc");
        assert_eq!((b.len(), b.capacity()), (3, 1024), "a class buffer holds its class");
        let big = PooledBuf::take(&pool, 5000);
        assert!(big.capacity() >= 5000 && big.is_empty(), "above the classes: at least the asked size");
        let none: Arc<dyn BufferPool> = Arc::new(NoBuffers::new());
        assert!(PooledBuf::take(&none, 10).capacity() >= 10);
    }

    #[test]
    #[should_panic(expected = "commit of 5 bytes, but the area has 4")]
    fn a_commit_past_the_area_is_a_bug() {
        let pool = classes();
        let mut b = PooledBuf::take(&pool, 64);
        b.area(4);
        b.commit(5);
    }

    #[test]
    fn shrink_to_frees_the_largest_class_first() {
        let pool = ByteClasses::new("read buffers", &[1024, 4096], 1 << 20);
        for _ in 0..2 {
            pool.give(Vec::with_capacity(4096));
            pool.give(Vec::with_capacity(1024));
        }
        let s: &dyn Shrink = &pool;
        assert_eq!(s.name(), "read buffers");
        assert_eq!(s.shrink_to(2), 2);
        assert_eq!((pool.stats().pool.held, pool.stats().held_bytes), (2, 2048), "the two big buffers went first");
        assert_eq!(s.shrink_to(5), 0, "fewer than keep: nothing to free");
        assert_eq!(s.shrink_to(0), 2);
        assert_eq!(pool.stats().held_bytes, 0);
    }

    const MIB: usize = 1 << 20;

    /// A take above the largest class with a big set gets a buffer with a
    /// capacity of the next power of two, which comes back to the set; a
    /// later take of any size up to that capacity reuses it, with no new
    /// buffer. The live bytes count the big buffers out of the pool.
    #[test]
    fn a_big_set_reuses_its_buffers() {
        let pool = ByteClasses::new("read buffers", &[1024, 4096], 8192).with_big(64 * MIB);
        let a = pool.take(5 * MIB + 3);
        assert_eq!(a.capacity(), 8 * MIB);
        let b = pool.take(16 * MIB);
        assert_eq!(b.capacity(), 16 * MIB, "a power of two stays its size");
        let s = pool.stats().big;
        assert_eq!((s.pool.misses, s.live_bytes, s.live_peak), (2, 24 * MIB as u64, 24 * MIB as u64), "{s}");
        pool.give(a);
        pool.give(b);
        let s = pool.stats().big;
        assert_eq!((s.pool.returns, s.pool.held, s.held_bytes, s.live_bytes), (2, 2, 24 * MIB as u64, 0), "{s}");
        for n in [2 * MIB, 7 * MIB, 9 * MIB, 16 * MIB] {
            let x = pool.take(n);
            assert!(x.capacity() >= n);
            pool.give(x);
        }
        let s = pool.stats();
        assert_eq!((s.big.pool.hits, s.big.pool.misses, s.big.pool.dropped_at_cap), (4, 2, 0), "only the first two takes made a buffer: {s}");
        assert_eq!((s.pool.hits, s.pool.misses), (4, 2), "the counters of all takes count the big ones too: {s}");
        let c = pool.take(3 * MIB);
        assert_eq!(c.capacity(), 8 * MIB, "the smallest idle buffer that is large enough");
        pool.give(c);
        assert!(pool.stats().to_string().ends_with("big hits=5 misses=2 returns=7 dropped=0 held=2 held_bytes=25165824 live_peak=25165824"), "{}", pool.stats());
    }

    /// A full big set frees smaller idle buffers to make room for a larger
    /// one, and frees a buffer that does not fit.
    #[test]
    fn a_full_big_set_frees_the_smaller_buffers() {
        let pool = ByteClasses::new("read buffers", &[1024, 4096], 8192).with_big(16 * MIB);
        let (a, b) = (pool.take(4 * MIB), pool.take(8 * MIB));
        pool.give(a);
        pool.give(b);
        assert_eq!(pool.stats().big.held_bytes, 12 * MIB as u64);
        let c = pool.take(16 * MIB);
        let d = pool.take(16 * MIB - 1);
        pool.give(c);
        let s = pool.stats().big;
        assert_eq!((s.pool.held, s.held_bytes, s.pool.dropped_at_cap), (1, 16 * MIB as u64, 2), "the two smaller buffers made room: {s}");
        assert_eq!(d.capacity(), 16 * MIB);
        pool.give(d);
        let s = pool.stats().big;
        assert_eq!((s.pool.held, s.held_bytes), (1, 16 * MIB as u64), "{s}");
        assert_eq!(s.pool.dropped_at_cap, 3, "4 MiB and 8 MiB made room, then the second 16 MiB did not fit: {s}");
        pool.give(Vec::with_capacity(32 * MIB));
        assert_eq!(pool.stats().big.pool.dropped_at_cap, 4, "a buffer above the cap of the set is freed");
        let s: &dyn Shrink = &pool;
        assert_eq!(s.shrink_to(0), 1, "the shrink frees the big buffers too");
        assert_eq!(pool.stats().big.held_bytes, 0);
    }

    #[test]
    fn with_no_big_set_a_big_buffer_is_dropped() {
        let pool = classes();
        let b = pool.take(1 << 20);
        assert_eq!(b.capacity(), 1 << 20);
        pool.give(b);
        let s = pool.stats();
        assert_eq!((s.pool.misses, s.pool.dropped_at_cap, s.big), (1, 1, BigStats::default()), "{s}");
    }

    #[test]
    fn the_buffer_stats_count_and_show() {
        let pool = classes();
        let b = pool.take(10);
        pool.give(b);
        let _b = pool.take(10);
        pool.give(Vec::with_capacity(1 << 20));
        let s = pool.stats();
        assert_eq!(s, BufferStats { pool: PoolStats { hits: 1, misses: 1, returns: 1, dropped_at_cap: 1, held: 0 }, held_bytes: 0, cap_bytes: 8192, big: BigStats::default() });
        assert_eq!(s.to_string(), "hits=1 misses=1 returns=1 dropped=1 held=0 held_bytes=0");
    }

    #[test]
    fn no_buffers_never_reuses() {
        let pool: Arc<dyn BufferPool> = Arc::new(NoBuffers::default());
        for _ in 0..3 {
            let mut b = PooledBuf::take(&pool, 100);
            b.extend_from_slice(b"abc");
        }
        assert_eq!(pool.stats(), BufferStats { pool: PoolStats { misses: 3, dropped_at_cap: 3, ..PoolStats::default() }, ..BufferStats::default() });
        assert_eq!((pool.name(), pool.shrink_to(0)), ("no buffers", 0));
        assert!(NoBuffers::new().take(70).capacity() >= 70);
    }

    #[test]
    fn many_threads_get_their_own_buffers() {
        const THREADS: u64 = 8;
        const ROUNDS: u64 = 500;
        let pool = classes();
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let pool = Arc::clone(&pool);
                s.spawn(move || {
                    for r in 0..ROUNDS {
                        let seed = t * ROUNDS + r;
                        let want = noise(1 + (seed as usize * 131) % 3000, seed);
                        let mut b = PooledBuf::take(&pool, want.len());
                        b.area(want.len()).copy_from_slice(&want);
                        b.commit(want.len());
                        assert_eq!(b.filled(), &want[..], "no other thread wrote this buffer");
                    }
                });
            }
        });
        let s = pool.stats();
        assert_eq!(s.pool.hits + s.pool.misses, THREADS * ROUNDS);
        assert_eq!(s.pool.returns + s.pool.dropped_at_cap, THREADS * ROUNDS);
        assert!(s.held_bytes <= 8192);
        assert!(s.pool.hits > 0, "buffers are reused");
    }

    #[test]
    fn poison_fills_a_returned_buffer() {
        let pool = Poison::new(ByteClasses::new("test buffers", &[1024, 4096], 8192), POISON);
        let mut b = pool.take(4096);
        b.extend_from_slice(&[0x11; 4096]);
        pool.give(b);
        let again = pool.take(4096);
        assert_eq!(again.len(), 4096, "the initialized length comes back");
        assert!(again.iter().all(|&x| x == POISON), "every initialized byte is poison");
        assert_eq!((pool.name(), pool.stats().pool.hits), ("test buffers", 1));
        pool.give(again);
        assert_eq!(pool.shrink_to(0), 1);
    }

    /// A reused buffer with old bytes of 0x11 under the poison: a use that
    /// writes 100 bytes of 0x22 reads exactly those, by every accessor.
    fn take_after_an_earlier_use(pool: &Arc<dyn BufferPool>) -> PooledBuf {
        let mut old = PooledBuf::take(pool, 4096);
        old.area(4096).fill(0x11);
        old.commit(4096);
        drop(old);
        let mut b = PooledBuf::take(pool, 4096);
        b.area(4096)[..100].fill(0x22);
        b.commit(100);
        b
    }

    #[test]
    fn a_reused_buffer_shows_no_stale_byte() {
        let pool: Arc<dyn BufferPool> = Arc::new(Poison::new(ByteClasses::new("test buffers", &[1024, 4096], 8192), POISON));
        let b = take_after_an_earlier_use(&pool);
        assert_eq!(pool.stats().pool.hits, 1, "the second take reused the buffer");
        assert_eq!(b.filled(), &[0x22; 100]);
        assert_eq!(&*b, &[0x22; 100]);
        assert_eq!(b.len(), 100);
        assert_eq!(b.into_vec(), vec![0x22; 100]);
    }

    #[test]
    fn many_threads_over_poison_see_only_their_own_bytes() {
        const THREADS: u64 = 8;
        const ROUNDS: u64 = 300;
        let pool: Arc<dyn BufferPool> = Arc::new(Poison::new(ByteClasses::new("test buffers", &[1024, 4096], 8192), POISON));
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let pool = Arc::clone(&pool);
                s.spawn(move || {
                    for r in 0..ROUNDS {
                        let seed = t * ROUNDS + r;
                        // The bytes of this thread: never POISON, never those of another thread.
                        let fill = 1 + t as u8;
                        let len = 1 + noise(2, seed).iter().map(|&x| x as usize).sum::<usize>() * 8;
                        let mut b = PooledBuf::take(&pool, len);
                        b.area(len).fill(fill);
                        b.commit(len);
                        assert!(b.filled().iter().all(|&x| x == fill), "thread {t} sees only its bytes");
                        assert_eq!(b.len(), len);
                    }
                });
            }
        });
        let s = pool.stats();
        assert_eq!(s.pool.hits + s.pool.misses, THREADS * ROUNDS);
        assert!(s.pool.hits > 0, "buffers are reused");
    }
}
