//! The decoded-chunk cache of spike #685: a [`WeakCache`] of checked chunks
//! keyed by chunk id, shared by all files and handles of an `App`.
//!
//! It is the other arm of an A/B against the per-reader slot ([`crate::Slots`]):
//! `Buffers::pooled_weak()` gives it, `Buffers::pooled()` (the default) does
//! not. The tail has the cap of the slots ([`crate::DEFAULT_SLOT_BYTES`],
//! 64 MiB), and the slots of such `Buffers` keep nothing.
//!
//! A cached chunk is a [`SharedChunk`]: a range of a shared pooled buffer. Its
//! charge is the capacity of the whole buffer, grouped by the buffer, so the
//! chunks of one batch buffer count the buffer once. The buffer goes back to
//! its pool when the last chunk of it drops.

use std::sync::Arc;

use object_core::ObjectId;
use pools::{Charge, WeakCache};

use crate::slots::SharedChunk;

/// The decoded-chunk cache.
pub type ChunkCache = WeakCache<ObjectId, SharedChunk>;

/// A holder of one cached chunk: while it lives, the chunk stays in the
/// index, so other READs find it and do not decode a second copy.
pub type ChunkHandle = pools::Handle<ObjectId, SharedChunk>;

/// The index shards of [`new_chunk_cache`].
pub const CHUNK_CACHE_SHARDS: usize = 16;

/// A cache with a tail of at most `cap_bytes`.
pub fn new_chunk_cache(cap_bytes: usize) -> ChunkCache {
    WeakCache::new("decoded chunks", CHUNK_CACHE_SHARDS, cap_bytes)
}

/// The charge of `c`: the capacity of its buffer, grouped by the buffer.
pub fn chunk_charge(c: &SharedChunk) -> Charge {
    Charge { bytes: c.held_bytes(), group: Some(Arc::as_ptr(c.buf()) as usize) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Buffers;

    fn id(n: u8) -> ObjectId {
        ObjectId([n; object_core::ID_LEN])
    }

    #[test]
    fn chunks_of_one_buffer_count_it_once_and_it_goes_back_to_the_pool() {
        let b = Buffers::pooled();
        let mut buf = b.take(1000);
        buf.extend_from_slice(&[7; 1000]);
        let buf = Arc::new(buf);
        let cap = buf.capacity();
        let cache = new_chunk_cache(4 * cap);
        let parts: Vec<_> = (0..4u8)
            .map(|k| {
                let c = SharedChunk::new(Arc::clone(&buf), (k as usize * 250)..(k as usize + 1) * 250);
                cache.get_or_load(&id(k), || Ok((c.clone(), chunk_charge(&c)))).unwrap()
            })
            .collect();
        drop(buf);
        let s = cache.stats();
        assert_eq!((s.tail_len, s.tail_bytes), (4, cap as u64), "{s}");
        drop(parts);
        assert_eq!(b.stats().pool.returns, 0, "the tail keeps the buffer");
        pools::Relieve::relieve(&cache, pools::Pressure::Critical);
        assert_eq!(b.stats().pool.returns, 1, "the last chunk gives the buffer back");
        assert_eq!(cache.stats().index_len, 0);
    }
}
