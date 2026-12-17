//! [`Relieve`] for [`Slots`] (spike #685): a per-reader slot keeps a chunk
//! only as a cache, so it lets go on pressure. `Warning` removes the least
//! recently used chunks until at most half of the cap is held; `Critical`
//! removes all. The cap itself does not change: the next puts can fill the
//! slots again. The removed chunks drop after the unlock.

use pools::{Pressure, Relief, Relieve};

use super::{lock, SharedChunk, Slots};

impl Relieve for Slots {
    fn name(&self) -> &'static str {
        "decoded-chunk slots"
    }

    fn relieve(&self, level: Pressure) -> Relief {
        let keep = match level {
            Pressure::Normal => return Relief::default(),
            Pressure::Warning => self.cap_bytes / 2,
            Pressure::Critical => 0,
        };
        let mut gone: Vec<SharedChunk> = Vec::new();
        let before = {
            let mut t = lock(&self.table);
            let before = t.bytes;
            while t.bytes > keep {
                let oldest = t.entries.iter().min_by_key(|(_, e)| e.tick).map(|(k, _)| *k);
                let Some(oldest) = oldest else { break };
                gone.extend(t.remove(oldest));
            }
            if keep == 0 {
                t.entries.shrink_to_fit();
            }
            before - t.bytes
        };
        let items = gone.len() as u64;
        drop(gone);
        Relief { bytes: before as u64, items }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::Buffers;

    #[test]
    fn critical_frees_every_slot_and_warning_half() {
        let b = Buffers::pooled();
        let slots = Arc::new(Slots::new(8 << 20));
        let owners: Vec<_> = (0..4).map(|_| slots.owner()).collect();
        for (n, o) in owners.iter().enumerate() {
            let mut buf = b.take(1 << 20);
            buf.extend_from_slice(&[n as u8; 1 << 20]);
            o.put(object_core::ObjectId([n as u8; object_core::ID_LEN]), SharedChunk::new(Arc::new(buf), 0..1 << 20));
        }
        assert_eq!(slots.stats().held, 4);
        let r = slots.relieve(Pressure::Warning);
        assert!(slots.stats().held_bytes <= 4 << 20 && r.items > 0, "{r}");
        let r = slots.relieve(Pressure::Critical);
        assert_eq!(slots.stats().held, 0, "{r}");
        let p = b.stats().pool;
        assert_eq!(p.returns + p.dropped_at_cap, 4, "every buffer went back: {p}");
    }
}
