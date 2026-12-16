//! [`Slots`]: the decoded-chunk slots of the readers of an `App`, under one
//! byte cap.
//!
//! A reader of a file keeps the last checked chunk that it read, so that the
//! next READ that starts in the same chunk does not read and check it again.
//! Each reader is a [`SlotOwner`] and keeps at most one chunk. The chunk is a
//! [`SharedChunk`]: a range of a shared pooled buffer, so a second READ in
//! flight can use the same bytes with no copy and no lock of the reader.
//!
//! The held bytes of all owners together stay at or below one cap. A put that
//! would pass the cap first removes the least recently used chunks of other
//! owners. An owner finds only its own chunk: there is no lookup by chunk id
//! across owners.
//!
//! The service is an entry of [`crate::Buffers`]: `Buffers::none()` (the key
//! `pools = false`) gives [`Slots::none`], which keeps nothing.

use std::collections::HashMap;
use std::fmt;
use std::ops::{Deref, Range};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use object_core::ObjectId;
use pools::PooledBuf;

/// The cap of the slots of [`crate::Buffers::pooled`]: 64 MiB.
///
/// It is 4 x 16 MiB (`ChunkProfile::MAX_LIMIT`, the largest chunk of any
/// profile): four files with 16 MiB chunks that are read at the same time
/// each keep their chunk. A reader keeps a chunk only when the chunk is
/// larger than the READ, so with the default 4/8/32 KiB profile and 128 KiB
/// READs the slots hold nothing. It is a part of the pools budget, next to
/// [`crate::DEFAULT_BUFFER_BYTES`] of the idle read buffers. It is a constant,
/// not a config key: the key `pools` turns the slots off as a whole.
pub const DEFAULT_SLOT_BYTES: usize = 64 << 20;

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

    /// The bytes that the chunk keeps alive: the filled length of the whole
    /// buffer. The capacity of a pooled buffer can be larger (a class buffer
    /// is at least 192 KiB); `PooledBuf` does not show it.
    pub fn held_bytes(&self) -> usize {
        self.buf.len()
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
}

impl fmt::Display for SlotStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "hits={} misses={} kept={} evicted={} held={} held_bytes={}",
            self.hits, self.misses, self.kept, self.evicted, self.held, self.held_bytes
        )
    }
}

/// The chunk of one owner.
struct Entry {
    id: ObjectId,
    chunk: SharedChunk,
    /// `chunk.held_bytes()` at the put.
    bytes: usize,
    /// The tick of the last put or hit: the smallest is the least recently
    /// used entry.
    tick: u64,
}

/// The entries, keyed by owner id, and the sum of their held bytes. One lock
/// covers both, so the cap check and the insert are one step.
#[derive(Default)]
struct Table {
    entries: HashMap<u64, Entry>,
    bytes: usize,
    tick: u64,
}

impl Table {
    /// Removes the entry of `owner` and gives its chunk.
    fn remove(&mut self, owner: u64) -> Option<SharedChunk> {
        let e = self.entries.remove(&owner)?;
        self.bytes -= e.bytes;
        Some(e.chunk)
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
    next_owner: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
    kept: AtomicU64,
    evicted: AtomicU64,
    table: Mutex<Table>,
}

impl fmt::Debug for Slots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slots").field("stats", &self.stats()).finish()
    }
}

impl Slots {
    /// Slots whose chunks hold at most `cap_bytes` together.
    pub fn new(cap_bytes: usize) -> Slots {
        Slots {
            cap_bytes,
            next_owner: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            kept: AtomicU64::new(0),
            evicted: AtomicU64::new(0),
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

    /// The counters; `held` and `held_bytes` are read in one step.
    pub fn stats(&self) -> SlotStats {
        let (held, held_bytes) = {
            let t = lock(&self.table);
            (t.entries.len() as u64, t.bytes as u64)
        };
        SlotStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            kept: self.kept.load(Ordering::Relaxed),
            evicted: self.evicted.load(Ordering::Relaxed),
            held,
            held_bytes,
            cap_bytes: self.cap_bytes as u64,
        }
    }
}

/// The slot of one reader: at most one chunk, found only through this owner.
/// The drop removes the chunk.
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
    /// The chunk `id` when this owner holds it (a hit), else `None` (a miss).
    pub fn get(&self, id: &ObjectId) -> Option<SharedChunk> {
        let found = {
            let mut t = lock(&self.slots.table);
            let tick = t.next_tick();
            match t.entries.get_mut(&self.id) {
                Some(e) if e.id == *id => {
                    e.tick = tick;
                    Some(e.chunk.clone())
                }
                _ => None,
            }
        };
        let counter = if found.is_some() { &self.slots.hits } else { &self.slots.misses };
        counter.fetch_add(1, Ordering::Relaxed);
        found
    }

    /// Keeps `chunk` as the chunk `id` of this owner, in place of its old
    /// chunk. When the held bytes of all chunks would pass the cap, the least
    /// recently used chunks of other owners go first. A chunk that holds more
    /// bytes than the cap is not kept (and the old chunk is gone too).
    pub fn put(&self, id: ObjectId, chunk: SharedChunk) {
        let cap = self.slots.cap_bytes;
        let held = chunk.held_bytes();
        let mut gone: Vec<SharedChunk> = Vec::new();
        let mut evicted = 0;
        let rejected = {
            let mut t = lock(&self.slots.table);
            gone.extend(t.remove(self.id));
            if cap == 0 || held > cap {
                Some(chunk)
            } else {
                // This owner has no entry now, so each loop removes an entry
                // of another owner; with no entry left, `held <= cap` holds.
                while t.bytes + held > cap {
                    let oldest = t.entries.iter().min_by_key(|(_, e)| e.tick).map(|(k, _)| *k);
                    let oldest = oldest.expect("held bytes above zero are held by an entry");
                    gone.extend(t.remove(oldest));
                    evicted += 1;
                }
                let tick = t.next_tick();
                t.bytes += held;
                t.entries.insert(self.id, Entry { id, chunk, bytes: held, tick });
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

    /// Removes the chunk of this owner. A clone that a caller holds stays
    /// readable; the buffer goes back to its pool when the last clone drops.
    pub fn clear(&self) {
        let gone = lock(&self.slots.table).remove(self.id);
        drop(gone);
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
        a.put(id(1), chunk(&b, 100, 7));
        let got = a.get(&id(1)).expect("a hit");
        assert_eq!(got.bytes(), &[7; 100]);
        assert!(a.get(&id(2)).is_none(), "another chunk id is a miss");
        assert!(other.get(&id(1)).is_none(), "another owner finds nothing");
        let s = slots.stats();
        assert_eq!((s.hits, s.misses, s.kept, s.held, s.held_bytes), (1, 2, 1, 1, 100), "{s}");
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
    fn a_put_replaces_the_entry_of_its_owner() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::new(1 << 20));
        let a = slots.owner();
        a.put(id(1), chunk(&b, 100, 1));
        a.put(id(2), chunk(&b, 300, 2));
        let s = slots.stats();
        assert_eq!((s.kept, s.evicted, s.held, s.held_bytes), (2, 0, 1, 300), "{s}");
        assert!(a.get(&id(1)).is_none());
        assert_eq!(a.get(&id(2)).unwrap().len(), 300);
    }
}
