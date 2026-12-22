//! The copies of objects that this process found bad (#719).
//!
//! A copy is one stored instance of an object: an object ID in a pack. Damage
//! is a property of one copy, not of the ID: another pack can have a good copy
//! of the same object, and all files, tags and pins refer to the ID. So a bad
//! copy is kept by its object ID and its pack key.
//!
//! - A put does not count a bad copy as a hit: it stores a new copy, and the
//!   new copy is then the place of the object.
//! - A read that finds a bad copy notes it and tries another copy.
//! - The tables that a writer, a reader or a snapshot build adds to an index
//!   skip a bad copy.
//! - A pin still takes a bad copy: the object is in the store.
//!
//! The clones of a [`crate::Store`] share one set, as they share
//! [`crate::HoldWatch`]. The set has a limit: past it, a bad copy is not noted,
//! and the next read of it fails and looks again.
//!
//! Scrub writes a durable record of each bad copy that it found
//! ([`crate::Store::record_bad_copies`]): the key `<pack key>-<object id>` in
//! hex ([`record_key`]) in the space [`storage::Space::BadCopy`], with an empty
//! value. A writer reads the records at its open and at each full refresh
//! ([`crate::Store::load_bad_copies`]), so a put in another process does not
//! hit a copy that scrub found bad, also before any read. The collector
//! removes the record of a pack that is gone.

use object_core::ObjectId;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use storage::PackKey;

/// The most copies in the set of a process: about 100 bytes each in RAM. A
/// bad copy is damage, so a normal count is far below this.
pub const MOST_BAD_COPIES: usize = 1 << 14;

#[derive(Default)]
struct Inner {
    /// The count of `set`: the normal path (no bad copy) reads only this.
    count: AtomicUsize,
    set: Mutex<HashSet<(ObjectId, PackKey)>>,
}

const _: () = assert!(object_core::ID_LEN == storage::PACK_KEY, "an id and a pack key have one hex length");

/// The key of the record of a bad copy: `<pack key>-<object id>` in hex.
pub fn record_key(id: &ObjectId, pack: &PackKey) -> String {
    format!("{pack}-{}", id.to_hex())
}

/// The copy of a record key, or `None` for a key of another form.
pub fn parse_record(key: &str) -> Option<(ObjectId, PackKey)> {
    let (pack, id) = key.split_once('-')?;
    Some((ObjectId(PackKey::parse(id)?.0), PackKey::parse(pack)?))
}

/// The bad copies that this process knows; see the module docs.
#[derive(Clone, Default)]
pub struct BadCopies(Arc<Inner>);

impl BadCopies {
    /// Notes a bad copy. False when the set is full and the copy is not in it.
    pub fn add(&self, id: ObjectId, pack: PackKey) -> bool {
        let mut set = self.0.set.lock().unwrap_or_else(|e| e.into_inner());
        if set.len() >= MOST_BAD_COPIES && !set.contains(&(id, pack)) {
            return false;
        }
        set.insert((id, pack));
        self.0.count.store(set.len(), Ordering::Release);
        true
    }

    /// The copy of the object in the pack is known to be bad. With no bad
    /// copy this is one load of an integer.
    pub fn has(&self, id: &ObjectId, pack: &PackKey) -> bool {
        if self.is_empty() {
            return false;
        }
        let set = self.0.set.lock().unwrap_or_else(|e| e.into_inner());
        set.contains(&(*id, *pack))
    }

    /// No copy is known to be bad.
    pub fn is_empty(&self) -> bool {
        self.0.count.load(Ordering::Acquire) == 0
    }

    /// The count of the bad copies.
    pub fn len(&self) -> usize {
        self.0.count.load(Ordering::Acquire)
    }

    /// All bad copies, in no order.
    pub fn list(&self) -> Vec<(ObjectId, PackKey)> {
        let set = self.0.set.lock().unwrap_or_else(|e| e.into_inner());
        set.iter().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_with_a_limit() {
        let bad = BadCopies::default();
        let id = |n: u8| ObjectId([n; object_core::ID_LEN]);
        let pack = |n: u8| PackKey([n; storage::PACK_KEY]);
        assert!(bad.is_empty() && !bad.has(&id(1), &pack(1)));
        assert!(bad.add(id(1), pack(1)));
        assert!(bad.has(&id(1), &pack(1)), "the copy");
        assert!(!bad.has(&id(1), &pack(2)), "another copy of the same id");
        assert!(!bad.has(&id(2), &pack(1)), "another id in the same pack");
        // The clones share the set.
        let other = bad.clone();
        assert!(other.add(id(1), pack(1)), "again: no change");
        assert_eq!((bad.len(), bad.list()), (1, vec![(id(1), pack(1))]));
        for n in 0..MOST_BAD_COPIES as u32 {
            let mut i = [0; object_core::ID_LEN];
            i[..4].copy_from_slice(&n.to_le_bytes());
            i[4] = 9;
            bad.add(ObjectId(i), pack(3));
        }
        assert_eq!(bad.len(), MOST_BAD_COPIES);
        assert!(!bad.add(id(7), pack(7)), "full");
        assert!(bad.add(id(1), pack(1)), "a known one is still there");
        assert!(!bad.has(&id(7), &pack(7)));
    }
}
