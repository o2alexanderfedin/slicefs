//! [`Slots`]: the decoded-chunk slots of the readers of an `App`, under one
//! byte cap.
//!
//! A reader of a file keeps the last checked chunks that it read, so that the
//! next READ that starts in one of them does not read and check it again.
//! Each reader is a [`SlotOwner`] and keeps at most a few chunks
//! ([`DEFAULT_SLOT_CHUNKS`]: a READ can come after the READs of the next
//! chunks). A chunk is a [`SharedChunk`]: a range of a shared pooled buffer,
//! so a second READ in flight can use the same bytes with no copy and no lock
//! of the reader.
//!
//! The held bytes of all owners together stay at or below one cap (a buffer
//! that two chunks share counts once). A put that would pass the cap first
//! removes the least recently used chunks. An owner finds only its own
//! chunks: there is no lookup by chunk id across owners.
//!
//! The service is an entry of [`crate::Buffers`]. The key `pools = false`
//! (`Buffers::none()`) keeps it too, with [`DEFAULT_SLOT_BYTES`]: its chunks
//! are then plain allocations. [`Slots::none`] (a cap of 0) keeps nothing.

use std::collections::HashMap;
use std::fmt;
use std::ops::{Deref, Range};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use object_core::ObjectId;
use pools::PooledBuf;

/// The cap of the slots of [`crate::Buffers::pooled`]: 64 MiB.
///
/// It is 4 x 16 MiB (`ChunkProfile::MAX_LIMIT`, the largest chunk of any
/// profile). The cap counts the capacity of the buffers that the chunks keep
/// alive ([`SharedChunk::held_bytes`]), so the memory of the slots stays at
/// or below 64 MiB. A 16 MiB chunk that is stored as it is (kind 0) and
/// fetched alone stays in the extent buffer of its read, which has the exact
/// size of the chunk (a lone object has no gap): 16 MiB. A decompressed
/// 16 MiB chunk (kind 1) fetched alone holds exactly 16 MiB too. So four
/// such chunks fit, and a fifth one evicts the least recently used. A READ
/// that fetches two big chunks keeps one of them in a buffer of both (about
/// 32 MiB). A reader keeps a chunk only when the chunk is larger than the
/// READ, so with the default 4/8/32 KiB profile and 128 KiB READs the slots
/// hold nothing. It is a part of the pools budget, next to
/// [`crate::DEFAULT_BUFFER_BYTES`] of the idle read buffers. It is a constant,
/// not a config key, and the key `pools = false` keeps it too: before the
/// slots, each reader kept its last chunk in every config, so no config may
/// fetch a big chunk again for each READ.
pub const DEFAULT_SLOT_BYTES: usize = 64 << 20;

/// The most chunks of one owner of [`Slots::new`]: 8, the most request
/// workers of a mount (on Linux; 4 on macOS).
///
/// An owner is the slot of one file. The READs of a file come out of order:
/// the workers run them in parallel, and on macOS FSKit (through FUSE-T)
/// sends a READ after the READs of the next megabytes. A kept chunk is
/// larger than the READ, so `n` READs in flight start in at most `n` kept
/// chunks, and an owner that keeps that many chunks still has the chunk of
/// a late READ. With one chunk for each owner, the late READ put its chunk
/// in place of the next one, and the READ after it fetched that chunk again
/// (32 fetches for 14 chunks in the macOS order of plan 55-07). The byte cap
/// stays the bound of the memory: the chunks of one owner count against it
/// as all chunks do, and a sequential reader holds at most 8 of them.
pub const DEFAULT_SLOT_CHUNKS: usize = 8;

/// Locks `m`; a panic of another holder does not make the lock unusable (the
/// table is consistent after each step of a holder).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The checked bytes of one chunk: a range of a shared pooled buffer.
///
/// The range lies inside the filled bytes of the buffer, so a reused buffer
/// shows no byte of an earlier use. The buffer goes back to its pool when the
/// last clone drops.
#[derive(Clone)]
pub struct SharedChunk {
    buf: Arc<PooledBuf>,
    range: Range<usize>,
}

impl SharedChunk {
    /// The bytes `range` of `buf`. A range past the filled bytes of `buf` is
    /// a bug of the caller: it panics.
    pub fn new(buf: Arc<PooledBuf>, range: Range<usize>) -> SharedChunk {
        assert!(
            range.start <= range.end && range.end <= buf.len(),
            "the range {range:?} is not inside the {} filled bytes of the buffer",
            buf.len()
        );
        SharedChunk { buf, range }
    }

    /// The bytes of the chunk.
    pub fn bytes(&self) -> &[u8] {
        &self.buf[self.range.clone()]
    }

    /// The count of bytes of the chunk.
    pub fn len(&self) -> usize {
        self.range.len()
    }

    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// The whole buffer. Only the range of the chunk holds its checked bytes:
    /// a buffer of a batch read also holds the bytes of other objects, which
    /// can be unchecked bytes of other files. A caller must slice only the
    /// range, and must never send the buffer as a whole. Use
    /// [`SharedChunk::bytes`] for the bytes.
    pub fn buf(&self) -> &Arc<PooledBuf> {
        &self.buf
    }

    /// The range of the chunk in [`SharedChunk::buf`].
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    /// The bytes of memory that the chunk keeps alive: the capacity of the
    /// whole buffer, not the bytes of the chunk. A class buffer has the size
    /// of its class (at least 192 KiB) also for a small chunk, and the extent
    /// buffer of a batch read of more than one object also holds the other
    /// objects of the batch and up to `read_gap` (64 KiB) of gap (the buffer
    /// of a lone object has its exact size). [`Slots`] counts this against its
    /// cap, so the memory of the held chunks stays at or below the cap.
    pub fn held_bytes(&self) -> usize {
        self.buf.capacity()
    }
}

impl Deref for SharedChunk {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.bytes()
    }
}

/// The range and the held bytes only: the bytes can be those of a file.
impl fmt::Debug for SharedChunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedChunk").field("range", &self.range).field("held_bytes", &self.held_bytes()).finish()
    }
}

/// The counters of a [`Slots`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlotStats {
    /// Gets that found the chunk of their owner.
    pub hits: u64,
    /// Gets that found nothing or another chunk.
    pub misses: u64,
    /// Puts that kept their chunk.
    pub kept: u64,
    /// Chunks that a put removed to stay at or below the cap.
    pub evicted: u64,
    /// The count of chunks held now.
    pub held: u64,
    /// The sum of the held bytes of the chunks held now.
    pub held_bytes: u64,
    /// The most held bytes of all chunks together.
    pub cap_bytes: u64,
    /// Lookups that waited for the fetch of the same chunk by another READ
    /// of the owner.
    pub waits: u64,
}

impl fmt::Display for SlotStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "hits={} misses={} kept={} evicted={} held={} held_bytes={} waits={}",
            self.hits, self.misses, self.kept, self.evicted, self.held, self.held_bytes, self.waits
        )
    }
}

/// A chunk of one owner.
struct Entry {
    id: ObjectId,
    chunk: SharedChunk,
    /// The address of the buffer of the chunk: two chunks of one batch read
    /// share a buffer, which counts once.
    buf: usize,
    /// `chunk.held_bytes()` at the put: the capacity of its buffer.
    bytes: usize,
    /// The tick of the last put or hit: the smallest is the least recently
    /// used entry.
    tick: u64,
}

/// A fetch in flight of one chunk of one owner: the READs of the owner that
/// miss the chunk meanwhile wait for it, in place of a second fetch.
#[derive(Default)]
struct Flight {
    /// `None` while the fetch runs; then the chunk of the fetch, or `None`
    /// inside when the fetch failed.
    done: Mutex<Option<Option<SharedChunk>>>,
    cv: Condvar,
}

impl Flight {
    /// Waits until the fetcher drops its [`FetchClaim`], and gives the chunk
    /// of the fetch (`None`: the fetch failed). The claim drops at the end of
    /// the READ of the fetcher, also on an error or a panic, so this wait is
    /// as long as that one fetch.
    fn wait(&self) -> Option<SharedChunk> {
        let mut done = lock(&self.done);
        loop {
            if let Some(result) = &*done {
                return result.clone();
            }
            done = self.cv.wait(done).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// The entries, by owner id (at most the chunks per owner of the [`Slots`]
/// for each), the count of entries and the sum of the held bytes of their
/// distinct buffers, and the fetches in flight. One lock covers all, so the
/// cap check and the insert are one step.
#[derive(Default)]
struct Table {
    /// The fetches in flight, by owner id and chunk id.
    flights: HashMap<(u64, ObjectId), Arc<Flight>>,
    entries: HashMap<u64, Vec<Entry>>,
    count: usize,
    /// The entries that hold each buffer, by its address.
    bufs: HashMap<usize, usize>,
    bytes: usize,
    tick: u64,
}

impl Table {
    /// Removes the entry `k` of `owner` and gives its chunk.
    fn take(&mut self, owner: u64, k: usize) -> SharedChunk {
        let list = self.entries.get_mut(&owner).expect("the owner has the entry");
        let e = list.swap_remove(k);
        if list.is_empty() {
            self.entries.remove(&owner);
        }
        self.forget(&e);
        e.chunk
    }

    /// Removes every entry of `owner` and gives their chunks.
    fn remove_owner(&mut self, owner: u64) -> Vec<SharedChunk> {
        let list = self.entries.remove(&owner).unwrap_or_default();
        for e in &list {
            self.forget(e);
        }
        list.into_iter().map(|e| e.chunk).collect()
    }

    /// The counts of an entry that left the table: its buffer stops
    /// counting when no other entry holds it.
    fn forget(&mut self, e: &Entry) {
        self.count -= 1;
        let n = self.bufs.get_mut(&e.buf).expect("a held buffer is counted");
        *n -= 1;
        if *n == 0 {
            self.bufs.remove(&e.buf);
            self.bytes -= e.bytes;
        }
    }

    /// The bytes that a new entry of the buffer `buf` adds: 0 when another
    /// entry holds that buffer.
    fn adds(&self, buf: usize, held: usize) -> usize {
        if self.bufs.contains_key(&buf) {
            0
        } else {
            held
        }
    }

    /// The index of the entry `id` of `owner`.
    fn find(&self, owner: u64, id: &ObjectId) -> Option<usize> {
        self.entries.get(&owner)?.iter().position(|e| e.id == *id)
    }

    /// The least recently used entry of `owner`, or of all owners with
    /// `None`.
    fn oldest(&self, owner: Option<u64>) -> Option<(u64, usize)> {
        let mut best: Option<(u64, usize, u64)> = None;
        for (o, list) in &self.entries {
            if owner.is_some_and(|x| x != *o) {
                continue;
            }
            for (k, e) in list.iter().enumerate() {
                if best.is_none_or(|(_, _, t)| e.tick < t) {
                    best = Some((*o, k, e.tick));
                }
            }
        }
        best.map(|(o, k, _)| (o, k))
    }

    fn len_of(&self, owner: u64) -> usize {
        self.entries.get(&owner).map_or(0, Vec::len)
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }
}

/// The decoded-chunk slots of many owners, under one byte cap.
///
/// The table lock is a leaf lock: no other lock and no callback runs while it
/// is held. A removed chunk is dropped after the unlock, because its drop can
/// give a buffer back to a pool, which takes the pool lock.
pub struct Slots {
    cap_bytes: usize,
    /// The most chunks of one owner.
    per_owner: usize,
    next_owner: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
    kept: AtomicU64,
    evicted: AtomicU64,
    waits: AtomicU64,
    table: Mutex<Table>,
}

impl fmt::Debug for Slots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slots").field("stats", &self.stats()).finish()
    }
}

impl Slots {
    /// Slots whose chunks hold at most `cap_bytes` together, with at most
    /// [`DEFAULT_SLOT_CHUNKS`] chunks for each owner.
    pub fn new(cap_bytes: usize) -> Slots {
        Slots::with_chunks(cap_bytes, DEFAULT_SLOT_CHUNKS)
    }

    /// Slots whose chunks hold at most `cap_bytes` together, with at most
    /// `per_owner` chunks (at least 1) for each owner.
    pub fn with_chunks(cap_bytes: usize, per_owner: usize) -> Slots {
        assert!(per_owner >= 1, "an owner keeps at least one chunk");
        Slots {
            cap_bytes,
            per_owner,
            next_owner: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            kept: AtomicU64::new(0),
            evicted: AtomicU64::new(0),
            waits: AtomicU64::new(0),
            table: Mutex::new(Table::default()),
        }
    }

    /// Slots that keep nothing (a cap of 0): each get is a miss.
    pub fn none() -> Slots {
        Slots::new(0)
    }

    /// A new owner with no chunk.
    pub fn owner(self: &Arc<Self>) -> SlotOwner {
        SlotOwner { slots: Arc::clone(self), id: self.next_owner.fetch_add(1, Ordering::Relaxed) }
    }

    /// The most held bytes of all chunks together.
    pub fn cap_bytes(&self) -> usize {
        self.cap_bytes
    }

    /// The count of owners made so far.
    pub fn owners_made(&self) -> u64 {
        self.next_owner.load(Ordering::Relaxed)
    }

    /// The most chunks of one owner.
    pub fn per_owner(&self) -> usize {
        self.per_owner
    }

    /// The counters; `held` and `held_bytes` are read in one step.
    pub fn stats(&self) -> SlotStats {
        let (held, held_bytes) = {
            let t = lock(&self.table);
            (t.count as u64, t.bytes as u64)
        };
        SlotStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            kept: self.kept.load(Ordering::Relaxed),
            evicted: self.evicted.load(Ordering::Relaxed),
            held,
            held_bytes,
            cap_bytes: self.cap_bytes as u64,
            waits: self.waits.load(Ordering::Relaxed),
        }
    }
}

/// The slot of one reader: at most the chunks per owner of its [`Slots`],
/// found only through this owner. The drop removes the chunks.
pub struct SlotOwner {
    slots: Arc<Slots>,
    id: u64,
}

/// The id only.
impl fmt::Debug for SlotOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotOwner").field("id", &self.id).finish()
    }
}

impl SlotOwner {
    /// The lookup of a READ: the chunk `id` when this owner holds it (a
    /// hit), else a miss, which the READ fetches.
    ///
    /// When another READ of this owner fetches `id` now, the lookup waits for
    /// that fetch and gives its chunk (a hit), also when the chunk did not
    /// stay in the slots (a put that the cap rejects, or an eviction), in
    /// place of a second fetch of the same chunk. When that fetch failed,
    /// the lookup looks again. Else a miss gives a [`FetchClaim`]: the READ
    /// is the fetcher of `id` for this owner; it gives the chunk to the claim
    /// ([`FetchClaim::publish`]) and drops the claim after its puts (or on
    /// an error, with no chunk: a failed fetch). With `may_wait` false (the READ holds a claim already, so
    /// a wait could close a circle of two READs) or with a cap of 0, a miss
    /// never waits and gives no claim.
    pub fn lookup(&self, id: &ObjectId, may_wait: bool) -> Lookup {
        loop {
            let flight = {
                let mut t = lock(&self.slots.table);
                let tick = t.next_tick();
                if let Some(k) = t.find(self.id, id) {
                    let e = &mut t.entries.get_mut(&self.id).expect("found")[k];
                    e.tick = tick;
                    self.slots.hits.fetch_add(1, Ordering::Relaxed);
                    return Lookup::Hit(e.chunk.clone());
                }
                let key = (self.id, *id);
                match t.flights.get(&key) {
                    Some(f) if may_wait => Arc::clone(f),
                    _ if !may_wait || self.slots.cap_bytes == 0 => {
                        self.slots.misses.fetch_add(1, Ordering::Relaxed);
                        return Lookup::Miss(None);
                    }
                    _ => {
                        let flight = Arc::new(Flight::default());
                        t.flights.insert(key, Arc::clone(&flight));
                        self.slots.misses.fetch_add(1, Ordering::Relaxed);
                        return Lookup::Miss(Some(FetchClaim { slots: Arc::clone(&self.slots), key, flight, chunk: None }));
                    }
                }
            };
            self.slots.waits.fetch_add(1, Ordering::Relaxed);
            if let Some(chunk) = flight.wait() {
                self.slots.hits.fetch_add(1, Ordering::Relaxed);
                return Lookup::Hit(chunk);
            }
        }
    }

    /// The chunk `id` when this owner holds it (a hit), else `None` (a
    /// miss). It never waits.
    pub fn get(&self, id: &ObjectId) -> Option<SharedChunk> {
        let found = {
            let mut t = lock(&self.slots.table);
            let tick = t.next_tick();
            match t.find(self.id, id) {
                Some(k) => {
                    let e = &mut t.entries.get_mut(&self.id).expect("found")[k];
                    e.tick = tick;
                    Some(e.chunk.clone())
                }
                None => None,
            }
        };
        let counter = if found.is_some() { &self.slots.hits } else { &self.slots.misses };
        counter.fetch_add(1, Ordering::Relaxed);
        found
    }

    /// Keeps `chunk` as the chunk `id` of this owner, next to its other
    /// chunks. An old entry of `id` goes, and when the owner already has the
    /// most chunks of an owner, its least recently used one goes. When the
    /// held bytes of all chunks would pass the cap, the least recently used
    /// chunks (of any owner) go first. A chunk that holds more bytes than
    /// the cap is not kept.
    pub fn put(&self, id: ObjectId, chunk: SharedChunk) {
        let cap = self.slots.cap_bytes;
        let held = chunk.held_bytes();
        let mut gone: Vec<SharedChunk> = Vec::new();
        let mut evicted = 0;
        let rejected = {
            let mut t = lock(&self.slots.table);
            if let Some(k) = t.find(self.id, &id) {
                gone.push(t.take(self.id, k));
            }
            if t.len_of(self.id) >= self.slots.per_owner {
                let (o, k) = t.oldest(Some(self.id)).expect("the owner has entries");
                gone.push(t.take(o, k));
            }
            if cap == 0 || held > cap {
                Some(chunk)
            } else {
                let buf = Arc::as_ptr(chunk.buf()) as usize;
                // With no entry left, `held <= cap` holds.
                while t.bytes + t.adds(buf, held) > cap {
                    let (o, k) = t.oldest(None).expect("held bytes above zero are held by an entry");
                    gone.push(t.take(o, k));
                    evicted += 1;
                }
                let tick = t.next_tick();
                t.bytes += t.adds(buf, held);
                *t.bufs.entry(buf).or_default() += 1;
                t.count += 1;
                t.entries.entry(self.id).or_default().push(Entry { id, chunk, buf, bytes: held, tick });
                None
            }
        };
        // The drops after the unlock: a drop can give a buffer back to a pool.
        if rejected.is_none() {
            self.slots.kept.fetch_add(1, Ordering::Relaxed);
        }
        self.slots.evicted.fetch_add(evicted, Ordering::Relaxed);
        drop(rejected);
        drop(gone);
    }

    /// Removes the chunks of this owner. A clone that a caller holds stays
    /// readable; the buffer goes back to its pool when the last clone drops.
    pub fn clear(&self) {
        let gone = lock(&self.slots.table).remove_owner(self.id);
        drop(gone);
    }
}

/// What [`SlotOwner::lookup`] found.
pub enum Lookup {
    /// The chunk was in the slot.
    Hit(SharedChunk),
    /// A miss: the READ fetches the chunk. With a claim, the READ is the one
    /// fetcher of the chunk for the owner; it drops the claim after the put.
    Miss(Option<FetchClaim>),
}

/// The claim of the one fetch in flight of a chunk of an owner. The drop
/// ends the fetch: the READs that wait for it get the chunk of
/// [`FetchClaim::publish`], or look again when there is none (the fetch
/// failed).
pub struct FetchClaim {
    slots: Arc<Slots>,
    key: (u64, ObjectId),
    flight: Arc<Flight>,
    chunk: Option<SharedChunk>,
}

impl FetchClaim {
    /// The id of the claimed chunk.
    pub fn id(&self) -> &ObjectId {
        &self.key.1
    }

    /// The checked bytes of the fetched chunk, for the READs that wait.
    pub fn publish(&mut self, chunk: SharedChunk) {
        self.chunk = Some(chunk);
    }
}

/// The chunk id is no secret, but the claim needs no more.
impl fmt::Debug for FetchClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchClaim").field("owner", &self.key.0).finish()
    }
}

impl Drop for FetchClaim {
    fn drop(&mut self) {
        {
            let mut t = lock(&self.slots.table);
            if t.flights.get(&self.key).is_some_and(|f| Arc::ptr_eq(f, &self.flight)) {
                t.flights.remove(&self.key);
            }
        }
        *lock(&self.flight.done) = Some(self.chunk.take());
        self.flight.cv.notify_all();
    }
}

impl Drop for SlotOwner {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Buffers;

    fn id(n: u8) -> ObjectId {
        ObjectId([n; object_core::ID_LEN])
    }

    /// A chunk over the whole of a new buffer of `b` with `len` bytes of
    /// `byte`.
    fn chunk(b: &Buffers, len: usize, byte: u8) -> SharedChunk {
        let mut buf = b.take(len);
        buf.area(len).fill(byte);
        buf.commit(len);
        SharedChunk::new(Arc::new(buf), 0..len)
    }

    #[test]
    fn a_put_chunk_is_a_hit_for_its_owner_only() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::new(1 << 20));
        let a = slots.owner();
        let other = slots.owner();
        let c = chunk(&b, 100, 7);
        let held = c.held_bytes() as u64;
        assert_eq!(held, 192 << 10, "a class buffer counts its class, not its 100 bytes");
        a.put(id(1), c);
        let got = a.get(&id(1)).expect("a hit");
        assert_eq!(got.bytes(), &[7; 100]);
        assert!(a.get(&id(2)).is_none(), "another chunk id is a miss");
        assert!(other.get(&id(1)).is_none(), "another owner finds nothing");
        let s = slots.stats();
        assert_eq!((s.hits, s.misses, s.kept, s.held, s.held_bytes), (1, 2, 1, 1, held), "{s}");
        assert_eq!(format!("{a:?}"), format!("SlotOwner {{ id: {} }}", a.id));
        assert_eq!(format!("{slots:?}"), format!("Slots {{ stats: {s:?} }}"));
    }

    #[test]
    fn none_keeps_nothing() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::none());
        assert_eq!(slots.cap_bytes(), 0);
        let a = slots.owner();
        a.put(id(1), chunk(&b, 10, 1));
        assert!(a.get(&id(1)).is_none());
        let s = slots.stats();
        assert_eq!(s, SlotStats { misses: 1, ..SlotStats::default() });
    }

    #[test]
    fn a_put_replaces_the_entry_of_an_owner_of_one_chunk() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::with_chunks(2 << 20, 1));
        let a = slots.owner();
        a.put(id(1), chunk(&b, 100, 1));
        let c = chunk(&b, 300 << 10, 2);
        let held = c.held_bytes() as u64;
        a.put(id(2), c);
        let s = slots.stats();
        assert_eq!((s.kept, s.evicted, s.held, s.held_bytes), (2, 0, 1, held), "{s}");
        assert!(a.get(&id(1)).is_none());
        assert_eq!(a.get(&id(2)).unwrap().len(), 300 << 10);
    }

    #[test]
    fn the_cap_evicts_the_least_recently_used_owner_first() {
        const MIB: usize = 1 << 20;
        let b = Buffers::pooled();
        let chunks: Vec<SharedChunk> = (1..=4).map(|n| chunk(&b, MIB, n)).collect();
        // Each 1 MiB chunk is in a buffer of the 1152 KiB class: room for
        // three of them.
        let held = chunks[0].held_bytes();
        assert!(chunks.iter().all(|c| c.held_bytes() == held), "{chunks:?}");
        let slots = Arc::new(Slots::new(3 * held + 1));
        let (a, bb, c, d) = (slots.owner(), slots.owner(), slots.owner(), slots.owner());
        let under_cap = || {
            let s = slots.stats();
            assert!(s.held_bytes <= s.cap_bytes, "{s}");
        };
        let mut chunks = chunks.into_iter();
        a.put(id(1), chunks.next().unwrap());
        under_cap();
        bb.put(id(2), chunks.next().unwrap());
        under_cap();
        c.put(id(3), chunks.next().unwrap());
        under_cap();
        assert!(a.get(&id(1)).is_some(), "A is now the newest");
        d.put(id(4), chunks.next().unwrap());
        under_cap();
        let s = slots.stats();
        assert_eq!((s.kept, s.evicted, s.held, s.held_bytes), (4, 1, 3, 3 * held as u64), "{s}");
        assert!(bb.get(&id(2)).is_none(), "B was the least recently used");
        assert_eq!(a.get(&id(1)).unwrap().bytes()[0], 1);
        assert_eq!(c.get(&id(3)).unwrap().bytes()[0], 3);
        assert_eq!(d.get(&id(4)).unwrap().bytes()[0], 4);
    }

    #[test]
    fn a_chunk_larger_than_the_cap_is_not_kept() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::with_chunks(1 << 20, 1));
        let a = slots.owner();
        a.put(id(1), chunk(&b, 100, 1));
        a.put(id(2), chunk(&b, 2 << 20, 2));
        let s = slots.stats();
        assert_eq!((s.kept, s.evicted, s.held, s.held_bytes), (1, 0, 0, 0), "only the first put is kept: {s}");
        assert!(a.get(&id(1)).is_none(), "the old entry of an owner of one chunk is gone too");
        assert!(a.get(&id(2)).is_none());

        let slots = Arc::new(Slots::new(1 << 20));
        let a = slots.owner();
        a.put(id(1), chunk(&b, 100, 1));
        a.put(id(2), chunk(&b, 2 << 20, 2));
        assert!(a.get(&id(1)).is_some(), "an owner of more chunks keeps its old entry");
        assert!(a.get(&id(2)).is_none());
    }

    /// An owner keeps up to its count of chunks; its next put removes its
    /// least recently used chunk, not the chunk of another owner.
    #[test]
    fn an_owner_keeps_its_count_of_chunks() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::with_chunks(64 << 20, 3));
        assert_eq!((slots.per_owner(), Slots::new(1).per_owner()), (3, DEFAULT_SLOT_CHUNKS));
        let (a, other) = (slots.owner(), slots.owner());
        other.put(id(9), chunk(&b, 100, 9));
        for n in 1..=3 {
            a.put(id(n), chunk(&b, 100, n));
        }
        assert!(a.get(&id(1)).is_some(), "1 is now newer than 2");
        a.put(id(4), chunk(&b, 100, 4));
        let s = slots.stats();
        assert_eq!((s.kept, s.evicted, s.held), (5, 0, 4), "{s}");
        assert!(a.get(&id(2)).is_none(), "2 was the least recently used chunk of the owner");
        for n in [1, 3, 4] {
            assert_eq!(a.get(&id(n)).expect("kept").bytes(), &[n; 100]);
        }
        assert_eq!(other.get(&id(9)).expect("the other owner keeps its chunk").bytes(), &[9; 100]);
        a.put(id(3), chunk(&b, 200, 33));
        assert_eq!(a.get(&id(3)).unwrap().len(), 200, "a put of a held id replaces it");
        assert_eq!(slots.stats().held, 4);
        a.clear();
        let s = slots.stats();
        assert_eq!((s.held, s.held_bytes), (1, 192 << 10), "the clear removes all chunks of the owner: {s}");
    }

    /// Two chunks of one buffer (the two big chunks of one batch read) count
    /// the buffer once, and the buffer stops counting with its last chunk.
    #[test]
    fn a_shared_buffer_counts_once() {
        let b = Buffers::pooled();
        let mut buf = b.take(4096);
        buf.extend_from_slice(&[7; 4096]);
        let buf = Arc::new(buf);
        let cap = buf.capacity();
        let slots = Arc::new(Slots::new(cap));
        let a = slots.owner();
        a.put(id(1), SharedChunk::new(Arc::clone(&buf), 0..2048));
        a.put(id(2), SharedChunk::new(Arc::clone(&buf), 2048..4096));
        let s = slots.stats();
        assert_eq!((s.kept, s.evicted, s.held, s.held_bytes), (2, 0, 2, cap as u64), "{s}");
        assert!(a.get(&id(1)).is_some() && a.get(&id(2)).is_some());
        let x = slots.owner();
        x.put(id(3), chunk(&b, 100, 3));
        let s = slots.stats();
        assert_eq!((s.evicted, s.held, s.held_bytes), (2, 1, cap as u64), "the buffer went with both chunks: {s}");
    }

    #[test]
    fn drop_and_clear_free_the_entry() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::new(1 << 20));
        let x = slots.owner();
        x.put(id(1), chunk(&b, 4096, 9));
        let held = x.get(&id(1)).unwrap();
        x.clear();
        let s = slots.stats();
        assert_eq!((s.held, s.held_bytes), (0, 0), "{s}");
        assert!(x.get(&id(1)).is_none());
        assert_eq!(held.bytes(), &[9; 4096], "a clone stays readable after the clear");
        assert_eq!(b.stats().pool.returns, 0, "the clone keeps the buffer");
        drop(held);
        assert_eq!(b.stats().pool.returns, 1, "the last clone gives the buffer back");

        let y = slots.owner();
        y.put(id(2), chunk(&b, 4096, 8));
        assert_eq!(slots.stats().held, 1);
        drop(y);
        let s = slots.stats();
        assert_eq!((s.held, s.held_bytes), (0, 0), "{s}");
        assert_eq!(b.stats().pool.returns, 2, "the drop of the owner gives the buffer back");
    }

    #[test]
    fn the_stats_display() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::new(1 << 20));
        let a = slots.owner();
        let mut buf = b.take(100);
        buf.extend_from_slice(&[5; 100]);
        a.put(id(1), SharedChunk::new(Arc::new(buf), 10..20));
        assert!(a.get(&id(1)).is_some());
        assert!(a.get(&id(2)).is_none());
        assert_eq!(slots.stats().to_string(), "hits=1 misses=1 kept=1 evicted=0 held=1 held_bytes=196608 waits=0");
    }

    #[test]
    fn shared_chunk_shows_only_its_range() {
        let b = Buffers::pooled();
        let mut buf = b.take(100);
        buf.extend_from_slice(&(0..100).collect::<Vec<u8>>());
        let buf = Arc::new(buf);
        let c = SharedChunk::new(Arc::clone(&buf), 10..20);
        let want: Vec<u8> = (10..20).collect();
        assert_eq!(c.bytes(), &want[..]);
        assert_eq!(&*c, &want[..]);
        assert_eq!((c.len(), c.is_empty(), c.range(), c.held_bytes()), (10, false, 10..20, buf.capacity()));
        assert!(Arc::ptr_eq(c.buf(), &buf));
        assert_eq!(format!("{c:?}"), "SharedChunk { range: 10..20, held_bytes: 196608 }");
        assert!(SharedChunk::new(buf, 100..100).is_empty());
    }

    /// The cap counts the memory of a kept chunk: a few bytes in a big
    /// buffer count as the whole buffer, and a cap between the bytes and the
    /// capacity does not keep the chunk.
    #[test]
    fn a_chunk_counts_the_capacity_of_its_buffer() {
        let b = Buffers::pooled();
        let mut buf = b.take(1 << 20);
        buf.extend_from_slice(&[3; 4096]);
        let buf = Arc::new(buf);
        let cap = buf.capacity();
        assert_eq!((buf.len(), cap), (4096, 1152 << 10), "a buffer of the 1152 KiB class");
        let c = SharedChunk::new(Arc::clone(&buf), 0..4096);
        assert_eq!((c.len(), c.held_bytes()), (4096, cap));

        let slots = Arc::new(Slots::new(cap));
        let a = slots.owner();
        a.put(id(1), c.clone());
        let s = slots.stats();
        assert_eq!((s.kept, s.held, s.held_bytes), (1, 1, cap as u64), "{s}");

        let small = Arc::new(Slots::new(cap - 1));
        let x = small.owner();
        x.put(id(1), c);
        assert!(x.get(&id(1)).is_none(), "4096 bytes in a {cap}-byte buffer do not fit a cap of {}", cap - 1);
        let s = small.stats();
        assert_eq!((s.kept, s.held, s.held_bytes), (0, 0, 0), "{s}");
    }

    #[test]
    #[should_panic(expected = "is not inside the 100 filled bytes")]
    fn a_range_past_the_filled_bytes_panics() {
        let b = Buffers::pooled();
        let mut buf = b.take(4096);
        buf.extend_from_slice(&[1; 100]);
        // The Vec of a class buffer can be longer than the filled bytes.
        let _ = SharedChunk::new(Arc::new(buf), 90..101);
    }

    /// Waits until `n` lookups of `slots` wait, at most 5 s.
    fn wait_for_waits(slots: &Slots, n: u64) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while slots.stats().waits < n {
            assert!(std::time::Instant::now() < end, "no waiting lookup: {}", slots.stats());
            // real time: event poll: a lookup of a thread of the test that waits for a claim
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn claim_of(l: Lookup) -> Option<FetchClaim> {
        match l {
            Lookup::Miss(c) => c,
            Lookup::Hit(_) => panic!("a hit, not a miss"),
        }
    }

    /// A miss claims the fetch; a second lookup of the owner waits for it
    /// and is a hit after the put. A lookup that may not wait, a lookup of
    /// another owner and a lookup of slots with a cap of 0 never wait and
    /// get no claim.
    #[test]
    fn a_lookup_waits_for_the_fetch_in_flight_of_its_owner() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::new(1 << 20));
        let (a, other) = (slots.owner(), slots.owner());
        let claim = claim_of(a.lookup(&id(1), true)).expect("the first miss claims the fetch");
        assert!(claim_of(a.lookup(&id(1), false)).is_none(), "a lookup that may not wait gets no claim");
        assert!(claim_of(other.lookup(&id(1), true)).is_some(), "another owner has its own fetch");
        let got = std::thread::scope(|sc| {
            let waiter = sc.spawn(|| match a.lookup(&id(1), true) {
                Lookup::Hit(c) => c.bytes().to_vec(),
                Lookup::Miss(_) => panic!("the waiter found no chunk"),
            });
            wait_for_waits(&slots, 1);
            a.put(id(1), chunk(&b, 100, 7));
            drop(claim);
            waiter.join().unwrap()
        });
        assert_eq!(got, vec![7; 100]);
        let s = slots.stats();
        assert_eq!((s.hits, s.misses, s.waits), (1, 3, 1), "{s}");

        let none = Arc::new(Slots::none());
        let x = none.owner();
        assert!(claim_of(x.lookup(&id(1), true)).is_none(), "a cap of 0 claims nothing");
        assert!(claim_of(x.lookup(&id(1), true)).is_none());
        assert_eq!(none.stats().waits, 0);
    }

    /// A waiter gets the chunk that the fetcher published, also when the
    /// slots do not hold it (here: a cap of 1 byte rejects every put).
    #[test]
    fn a_waiter_gets_the_published_chunk() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::new(1));
        let a = slots.owner();
        let mut claim = claim_of(a.lookup(&id(1), true)).expect("a claim");
        assert_eq!(claim.id(), &id(1));
        let got = std::thread::scope(|sc| {
            let waiter = sc.spawn(|| match a.lookup(&id(1), true) {
                Lookup::Hit(c) => c.bytes().to_vec(),
                Lookup::Miss(_) => panic!("the waiter got no chunk"),
            });
            wait_for_waits(&slots, 1);
            let c = chunk(&b, 100, 5);
            a.put(id(1), c.clone());
            claim.publish(c);
            drop(claim);
            waiter.join().unwrap()
        });
        assert_eq!(got, vec![5; 100]);
        let s = slots.stats();
        assert_eq!((s.kept, s.hits, s.misses, s.waits), (0, 1, 1, 1), "the put was rejected, the waiter got the chunk: {s}");
    }

    /// A claim that drops with no put (the fetch failed) wakes the waiter,
    /// which then claims the fetch itself.
    #[test]
    fn a_failed_fetch_hands_the_claim_to_a_waiter() {
        let slots = Arc::new(Slots::new(1 << 20));
        let a = slots.owner();
        let claim = claim_of(a.lookup(&id(1), true)).expect("a claim");
        let second = std::thread::scope(|sc| {
            let waiter = sc.spawn(|| claim_of(a.lookup(&id(1), true)).is_some());
            wait_for_waits(&slots, 1);
            drop(claim);
            waiter.join().unwrap()
        });
        assert!(second, "the waiter claimed the fetch after the failed one");
        assert!(lock(&slots.table).flights.is_empty(), "no fetch is in flight");
        let s = slots.stats();
        assert_eq!((s.hits, s.misses, s.waits), (0, 2, 1), "{s}");
    }

    #[test]
    fn many_owners_on_threads_stay_under_the_cap() {
        const THREADS: usize = 8;
        const OWNERS: usize = 4;
        const ROUNDS: usize = 500;
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::new(4 << 20));
        let owners: Vec<Vec<SlotOwner>> = (0..THREADS).map(|_| (0..OWNERS).map(|_| slots.owner()).collect()).collect();
        let gets: u64 = std::thread::scope(|scope| {
            let threads: Vec<_> = owners.iter().enumerate().map(|(t, mine)| {
                let (b, slots) = (&b, &slots);
                scope.spawn(move || {
                    let mut gets = 0u64;
                    let mut x: u64 = 0x9E37_79B9_7F4A_7C15 ^ t as u64;
                    let mut next = || {
                        x ^= x << 13;
                        x ^= x >> 7;
                        x ^= x << 17;
                        x
                    };
                    // The last put of each owner: id, length, fill byte.
                    let mut last: Vec<Option<(ObjectId, usize, u8)>> = vec![None; OWNERS];
                    for round in 0..ROUNDS {
                        let k = round % OWNERS;
                        let len = 1 + (next() % (1 << 20)) as usize;
                        let byte = (t * OWNERS + k + round) as u8;
                        let mut raw = [0u8; object_core::ID_LEN];
                        raw[..8].copy_from_slice(&((t * ROUNDS + round) as u64).to_le_bytes());
                        let oid = ObjectId(raw);
                        mine[k].put(oid, chunk(b, len, byte));
                        last[k] = Some((oid, len, byte));
                        let s = slots.stats();
                        assert!(s.held_bytes <= s.cap_bytes, "{s}");
                        let j = (next() % OWNERS as u64) as usize;
                        if let Some((oid, len, byte)) = last[j] {
                            gets += 1;
                            if let Some(got) = mine[j].get(&oid) {
                                assert_eq!(got.len(), len);
                                assert_eq!((got[0], got[len - 1]), (byte, byte));
                            }
                        }
                    }
                    gets
                })
            }).collect();
            threads.into_iter().map(|h| h.join().unwrap()).sum()
        });
        let s = slots.stats();
        assert!(s.held as usize <= THREADS * OWNERS && s.held > 0, "{s}");
        assert!(s.held_bytes <= s.cap_bytes, "{s}");
        assert_eq!(s.hits + s.misses, gets, "{s}");
        assert!(s.evicted > 0 && s.hits > 0, "{s}");
        drop(owners);
        let s = slots.stats();
        assert_eq!((s.held, s.held_bytes), (0, 0), "{s}");
    }
}
