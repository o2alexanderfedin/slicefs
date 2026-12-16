//! [`Buffers`]: the reply and extent buffers of the reads of a store, from a
//! pool that the composition root gives.
//!
//! A read takes a buffer, writes the bytes of its reply into it and gives it
//! back when the guard drops. Only the bytes written since the take are
//! readable (see [`PooledBuf`]), so a reused buffer never shows the bytes of
//! an earlier read.
//!
//! The decoded-chunk slot of each file is an entry of the read buffers too:
//! [`Buffers::slots`], one [`Slots`] service with one byte cap for all files.
//! [`Buffers::none`] (the key `pools = false`) keeps no idle buffer but keeps
//! the slots.

use std::fmt;
use std::sync::Arc;

use pools::{BufferPool, BufferStats, ByteClasses, NoBuffers, PooledBuf};

use crate::slots::{Slots, DEFAULT_SLOT_BYTES};

/// The size classes of [`Buffers::pooled`], in bytes:
///
/// - 192 KiB: a 128 KiB Linux FUSE READ, plus one 32 KiB chunk (the largest
///   chunk of the default 4/8/32 KiB profile; a READ that starts or ends in a
///   chunk decodes the whole chunk), plus 32 KiB of slack.
/// - 1152 KiB: a 1 MiB READ (or a 1 MiB chunk) plus 128 KiB.
///
/// A buffer above the largest class (for example one for a 16 MiB chunk) is
/// a big buffer: [`Buffers::pooled`] keeps it in a big set of at most
/// [`DEFAULT_BIG_BUFFER_BYTES`] of idle buffers.
pub const BUFFER_CLASSES: [usize; 2] = [192 << 10, 1152 << 10];

/// The most bytes of idle buffers that [`Buffers::pooled`] keeps: 2 MiB.
///
/// It is about (workers + 2) x (128 KiB + the largest chunk): with 8 workers
/// (the most on Linux) and the 4/8/32 KiB profile, 10 x 160 KiB = 1600 KiB,
/// and 10 buffers of the small class (1920 KiB) also fit. It is a constant,
/// not a config key, because the chunk profile of a store is not known when
/// `App` makes the pool.
pub const DEFAULT_BUFFER_BYTES: usize = 2 << 20;

/// The most bytes of idle big buffers that [`Buffers::pooled`] keeps (the
/// buffers above the largest class, for chunks of more than 1 MiB): 64 MiB,
/// the cap of the slots ([`DEFAULT_SLOT_BYTES`]).
///
/// A big buffer comes back when a slot lets its chunk go, or at the end of
/// a READ whose chunk did not go into a slot. The slots hold at most
/// [`DEFAULT_SLOT_BYTES`], so a set of that size takes back every buffer
/// that they let go, and the next fetch reuses one of them: a long read
/// makes a few big buffers, not one for each chunk (plan 55-07; on macOS
/// the allocator kept the freed blocks, so the memory grew with the count
/// of chunks read). The big buffers of the daemon are then at most the
/// slots, this set and the buffers of the READs in flight.
pub const DEFAULT_BIG_BUFFER_BYTES: usize = DEFAULT_SLOT_BYTES;

/// The read buffers of a store, and the decoded-chunk slots of its readers.
pub struct Buffers {
    pool: Arc<dyn BufferPool>,
    slots: Arc<Slots>,
}

impl fmt::Debug for Buffers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Buffers").field("stats", &self.stats()).field("slots", &self.slots.stats()).finish()
    }
}

/// [`Buffers::pooled`].
impl Default for Buffers {
    fn default() -> Self {
        Buffers::pooled()
    }
}

impl Buffers {
    /// Buffers from the given pool, with slots of [`DEFAULT_SLOT_BYTES`].
    pub fn new(pool: Arc<dyn BufferPool>) -> Self {
        Buffers::with_slot_bytes(pool, DEFAULT_SLOT_BYTES)
    }

    /// Buffers from the given pool, with slots that hold at most
    /// `slot_bytes` together.
    pub fn with_slot_bytes(pool: Arc<dyn BufferPool>, slot_bytes: usize) -> Self {
        Buffers::with_slots(pool, Arc::new(Slots::new(slot_bytes)))
    }

    /// Buffers from the given pool, with the given slots.
    pub fn with_slots(pool: Arc<dyn BufferPool>, slots: Arc<Slots>) -> Self {
        Buffers { pool, slots }
    }

    /// Buffers in the classes [`BUFFER_CLASSES`] that keep at most
    /// [`DEFAULT_BUFFER_BYTES`] of idle buffers and a big set of at most
    /// [`DEFAULT_BIG_BUFFER_BYTES`], with slots of [`DEFAULT_SLOT_BYTES`].
    pub fn pooled() -> Self {
        Buffers::new(Arc::new(ByteClasses::new("read buffers", &BUFFER_CLASSES, DEFAULT_BUFFER_BYTES).with_big(DEFAULT_BIG_BUFFER_BYTES)))
    }

    /// Buffers that keep no idle buffer: each take makes a new buffer. The
    /// slots stay, with [`DEFAULT_SLOT_BYTES`]: a kept chunk is then in a
    /// plain allocation, freed when its slot lets it go. `App` picks it for
    /// the key `pools = false`, so that key never makes a READ inside a big
    /// chunk fetch and check the chunk again. For A/B runs of the pools.
    /// Buffers with no slot: [`Buffers::with_slot_bytes`] with 0.
    pub fn none() -> Self {
        Buffers::new(Arc::new(NoBuffers::new()))
    }

    /// A buffer with a capacity of at least `min_len` and no readable byte.
    pub fn take(&self, min_len: usize) -> PooledBuf {
        PooledBuf::take(&self.pool, min_len)
    }

    /// The counters of the pool.
    pub fn stats(&self) -> BufferStats {
        self.pool.stats()
    }

    /// The decoded-chunk slots of the readers: each reader takes an owner.
    pub fn slots(&self) -> &Arc<Slots> {
        &self.slots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pooled_buffers_start_empty_with_a_cap_of_2_mib() {
        let b = Buffers::default();
        let s = b.stats();
        let big = pools::BigStats { cap_bytes: 64 << 20, ..pools::BigStats::default() };
        assert_eq!(s, BufferStats { cap_bytes: 2 << 20, big, ..BufferStats::default() });
        let slots = b.slots().stats();
        assert_eq!(format!("{b:?}"), format!("Buffers {{ stats: {s:?}, slots: {slots:?} }}"));
    }

    fn chunk(b: &Buffers, bytes: &[u8]) -> crate::SharedChunk {
        let mut buf = b.take(bytes.len());
        buf.extend_from_slice(bytes);
        crate::SharedChunk::new(Arc::new(buf), 0..bytes.len())
    }

    #[test]
    fn pooled_buffers_have_slots_of_64_mib() {
        let b = Buffers::pooled();
        assert_eq!(b.slots().cap_bytes(), 64 << 20);
        assert_eq!(b.slots().stats(), crate::SlotStats { cap_bytes: 64 << 20, ..crate::SlotStats::default() });
        let n = Buffers::new(Arc::new(ByteClasses::new("test buffers", &BUFFER_CLASSES, DEFAULT_BUFFER_BYTES)));
        assert_eq!(n.slots().cap_bytes(), DEFAULT_SLOT_BYTES);
        let owner = b.slots().owner();
        owner.put(object_core::ObjectId([1; object_core::ID_LEN]), chunk(&b, b"abc"));
        assert_eq!(b.slots().stats().held_bytes, 192 << 10, "the capacity of the class buffer, not its 3 bytes");
    }

    /// The key `pools = false` keeps the slots: only the idle buffers go.
    #[test]
    fn no_buffers_keep_the_slots() {
        let b = Buffers::none();
        assert_eq!(b.slots().cap_bytes(), DEFAULT_SLOT_BYTES);
        let owner = b.slots().owner();
        let id = object_core::ObjectId([1; object_core::ID_LEN]);
        owner.put(id, chunk(&b, b"abc"));
        assert_eq!(owner.get(&id).expect("a hit").bytes(), b"abc");
        let s = b.slots().stats();
        assert_eq!((s.hits, s.kept, s.held, s.held_bytes), (1, 1, 1, 3), "a plain allocation of 3 bytes: {s}");
        drop(owner);
        assert_eq!(b.stats().pool.dropped_at_cap, 1, "the buffer of the slot is freed, not kept");
    }

    #[test]
    fn a_slot_cap_of_0_keeps_no_chunk() {
        let b = Buffers::with_slot_bytes(Arc::new(NoBuffers::new()), 0);
        let owner = b.slots().owner();
        let id = object_core::ObjectId([1; object_core::ID_LEN]);
        owner.put(id, chunk(&b, b"abc"));
        assert!(owner.get(&id).is_none());
        let s = b.slots().stats();
        assert_eq!((s.misses, s.kept, s.held, s.held_bytes), (1, 0, 0, 0), "{s}");
    }

    #[test]
    fn with_slot_bytes_sets_the_cap() {
        let b = Buffers::with_slot_bytes(Arc::new(NoBuffers::new()), 5);
        assert_eq!(b.slots().cap_bytes(), 5);
        assert_eq!(b.slots().stats().cap_bytes, 5);
    }

    #[test]
    fn pooled_buffers_are_reused() {
        let b = Buffers::pooled();
        for n in [100, 128 << 10, 192 << 10, 1 << 20] {
            let mut buf = b.take(n);
            buf.extend_from_slice(&vec![1; n]);
            assert_eq!(buf.len(), n);
        }
        let mut again = b.take(4096);
        assert!(again.is_empty());
        again.extend_from_slice(b"new");
        assert_eq!(&*again, b"new");
        let s = b.stats();
        assert_eq!((s.pool.hits, s.pool.misses), (3, 2), "{s}");
    }

    /// A buffer for a 16 MiB chunk goes back to the big set, and the next
    /// take of a big buffer reuses it.
    #[test]
    fn a_buffer_for_a_16_mib_chunk_is_kept_in_the_big_set() {
        let b = Buffers::pooled();
        drop(b.take(16 << 20));
        drop(b.take(3 << 20));
        let s = b.stats();
        assert_eq!((s.pool.misses, s.pool.hits, s.pool.dropped_at_cap, s.pool.held, s.held_bytes), (1, 1, 0, 0, 0), "{s}");
        assert_eq!((s.big.pool.held, s.big.held_bytes, s.big.live_bytes), (1, 16 << 20, 0), "{s}");
        let none = Buffers::none();
        drop(none.take(16 << 20));
        assert_eq!(none.stats().pool.dropped_at_cap, 1, "pools off: no big set");
    }

    #[test]
    fn no_buffers_never_reuse() {
        let b = Buffers::none();
        for _ in 0..3 {
            let mut buf = b.take(100);
            buf.extend_from_slice(b"abc");
        }
        let s = b.stats();
        assert_eq!((s.pool.hits, s.pool.misses, s.pool.dropped_at_cap, s.held_bytes), (0, 3, 3, 0), "{s}");
    }

    /// The stale-bytes test through the service: under a poison pool, a
    /// reused buffer reads only the bytes of its own use.
    #[test]
    fn a_reused_buffer_of_the_service_shows_no_stale_byte() {
        let b = Buffers::new(Arc::new(crate::Poison::new(ByteClasses::new("test buffers", &BUFFER_CLASSES, DEFAULT_BUFFER_BYTES), crate::POISON)));
        let mut old = b.take(4096);
        old.area(4096).fill(0x11);
        old.commit(4096);
        drop(old);
        let mut buf = b.take(4096);
        // The area holds the old bytes, now poison: the test pool shows them.
        assert!(buf.area(4096).iter().all(|&x| x == crate::POISON));
        buf.area(4096)[..100].fill(0x22);
        buf.commit(100);
        assert_eq!(buf.filled(), &[0x22; 100]);
        assert_eq!(&*buf, &[0x22; 100]);
        assert_eq!(buf.len(), 100);
        assert_eq!(b.stats().pool.hits, 1);
        assert_eq!(buf.into_vec(), vec![0x22; 100]);
    }
}
