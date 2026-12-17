//! Spike #685: the extra parts of the `pools:` line at unmount, for the A/B
//! of the decoded-chunk caches: the READ counters of the store, the slot
//! lock counters, and the weak cache counters when it is on.

use chunk_store::engine::ReadCounts;
use storage_engine::Buffers;

/// Appends ` reads reads=.. decodes=.. slot_lock[..]` and, with the weak
/// cache, ` chunks ..` to `line`.
pub(crate) fn append(line: &mut String, c: &ReadCounts, buffers: &Buffers) {
    line.push_str(&format!(" reads reads={} decodes={} preads={} slot_lock[{}]", c.reads, c.decodes, c.preads, storage_engine::slot_lock_stats()));
    if let Some(cache) = buffers.chunks() {
        line.push_str(&format!(" chunks {}", cache.stats()));
    }
}
