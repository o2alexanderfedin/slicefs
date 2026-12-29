//! A bounded cache of decoded nodes, and `Ctx`, the handle every reader and
//! `apply` takes: the store plus an optional cache.
//!
//! The cache has a fixed byte cap and holds decoded nodes by `ObjectId`.
//! Phase 24 (D-17) forbids a cache that grows with the map; a cache of
//! fixed size is allowed. A node is charged its encoded length, plus 64
//! bytes per entry and 128 (the cost of the decoded form). The oldest node
//! (by last use) goes first when a new one does not fit.
//!
//! Only a node that came from the hash-verified `ChunkStore::read` and
//! passed decode is inserted, and it is keyed by its content ID, so a hit
//! is the node of that ID. The checks of a loaded node against its parent
//! entry run on every load, hit or not (see `node::load_child`).

use crate::node::Node;
use chunk_store::sync::{Mutex, Rank};
use chunk_store::{ChunkStore, ObjectId};
use std::collections::HashMap;
use std::sync::Arc;

/// Fixed cost of a cached node, and the cost of each of its entries.
const NODE_OVERHEAD: usize = 128;
const ENTRY_OVERHEAD: usize = 64;

/// A decoded node with what a load needs to know about it.
#[derive(Clone)]
pub(crate) struct Cached {
    pub node: Arc<Node>,
    /// Encoded bytes of the node.
    pub bytes: usize,
    /// Largest key, and largest encoded entry, in the node: a hit is
    /// checked against the limits of the config that asks.
    pub max_key: usize,
    pub max_entry: usize,
}

const NIL: usize = usize::MAX;

struct Slot {
    id: ObjectId,
    cached: Option<Cached>,
    charge: usize,
    prev: usize,
    /// Next in recency order, or the next free slot when vacant.
    next: usize,
}

struct Inner {
    map: HashMap<ObjectId, usize>,
    slots: Vec<Slot>,
    free: usize,
    /// Least and most recently used, respectively.
    head: usize,
    tail: usize,
    bytes: usize,
    hits: u64,
    misses: u64,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            slots: Vec::new(),
            free: NIL,
            head: NIL,
            tail: NIL,
            bytes: 0,
            hits: 0,
            misses: 0,
        }
    }
}

impl Inner {
    fn unlink(&mut self, i: usize) {
        let (prev, next) = (self.slots[i].prev, self.slots[i].next);
        if prev == NIL {
            self.head = next;
        } else {
            self.slots[prev].next = next;
        }
        if next == NIL {
            self.tail = prev;
        } else {
            self.slots[next].prev = prev;
        }
    }

    fn push_back(&mut self, i: usize) {
        self.slots[i].prev = self.tail;
        self.slots[i].next = NIL;
        if self.tail == NIL {
            self.head = i;
        } else {
            self.slots[self.tail].next = i;
        }
        self.tail = i;
    }

    fn touch(&mut self, i: usize) {
        if self.tail != i {
            self.unlink(i);
            self.push_back(i);
        }
    }

    fn evict_head(&mut self) {
        let i = self.head;
        self.unlink(i);
        let slot = &mut self.slots[i];
        let removed = self.map.remove(&slot.id);
        debug_assert_eq!(removed, Some(i));
        self.bytes -= slot.charge;
        slot.cached = None;
        slot.charge = 0;
        slot.prev = NIL;
        slot.next = self.free;
        self.free = i;
    }

    fn insert(&mut self, id: ObjectId, cached: Cached, charge: usize) {
        let slot = Slot { id, cached: Some(cached), charge, prev: NIL, next: NIL };
        let i = if self.free == NIL {
            self.slots.push(slot);
            self.slots.len() - 1
        } else {
            let i = self.free;
            self.free = self.slots[i].next;
            self.slots[i] = slot;
            i
        };
        self.map.insert(id, i);
        self.bytes += charge;
        self.push_back(i);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.slots = Vec::new();
        self.head = NIL;
        self.tail = NIL;
        self.free = NIL;
        self.bytes = 0;
    }
}

/// Counts and size of a `NodeCache`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Lookups that found the node.
    pub hits: u64,
    /// Lookups that did not.
    pub misses: u64,
    /// Nodes held.
    pub entries: usize,
    /// Bytes charged for the nodes held (never above `cap`).
    pub bytes: usize,
    /// The byte cap.
    pub cap: usize,
}

/// A cache of decoded nodes with a fixed byte cap. It is the only shared
/// state of this crate; it holds immutable content-addressed nodes behind
/// one lock, held only for map operations.
pub struct NodeCache {
    cap: usize,
    inner: Mutex<Inner>,
}

impl NodeCache {
    /// A cache that holds at most `cap_bytes` of charged node bytes. With
    /// 0 it keeps nothing.
    pub fn new(cap_bytes: usize) -> Self {
        Self { cap: cap_bytes, inner: Mutex::new(Rank::Store, Inner::default()) }
    }

    /// Counts and size now.
    pub fn stats(&self) -> CacheStats {
        let g = self.inner.lock();
        CacheStats { hits: g.hits, misses: g.misses, entries: g.map.len(), bytes: g.bytes, cap: self.cap }
    }

    /// Drops every node (the counts stay).
    pub fn clear(&self) {
        let mut g = self.inner.lock();
        g.clear();
    }

    /// The node `id`, if held; counts a hit or a miss.
    pub(crate) fn get(&self, id: &ObjectId) -> Option<Cached> {
        let mut g = self.inner.lock();
        if let Some(&i) = g.map.get(id) {
            g.touch(i);
            let c = g.slots[i].cached.as_ref().expect("a used slot holds a node").clone();
            g.hits += 1;
            Some(c)
        } else {
            g.misses += 1;
            None
        }
    }

    /// Keeps `cached` under `id`, evicting the oldest nodes to fit. A node
    /// that is larger than the cap is not kept.
    pub(crate) fn insert(&self, id: ObjectId, cached: Cached) {
        let charge = cached.bytes + ENTRY_OVERHEAD * cached.node.len() + NODE_OVERHEAD;
        if charge > self.cap {
            return;
        }
        let mut g = self.inner.lock();
        if let Some(&i) = g.map.get(&id) {
            g.touch(i);
            return;
        }
        while charge > self.cap - g.bytes {
            g.evict_head();
        }
        g.insert(id, cached, charge);
    }
}

/// What a read or an `apply` needs: the store, and a node cache if there
/// is one. `Copy`, so it passes down freely.
#[derive(Clone, Copy)]
pub struct Ctx<'s> {
    pub(crate) store: &'s ChunkStore,
    pub(crate) cache: Option<&'s NodeCache>,
    /// The engine kind of the nodes that a write makes (`ChunkStore::put_kind`).
    /// 0 is a plain tree, as in the tests of this crate; the four maps of
    /// `metadata` have kinds 4, 6, 7 and 8.
    pub(crate) kind: u8,
}

impl<'s> Ctx<'s> {
    /// A context with an optional cache.
    pub fn new(store: &'s ChunkStore, cache: Option<&'s NodeCache>) -> Self {
        Self { store, cache, kind: 0 }
    }

    /// A context without a cache: every load reads the store.
    pub fn uncached(store: &'s ChunkStore) -> Self {
        Self { store, cache: None, kind: 0 }
    }

    /// The same context, with the nodes of a write made as objects of `kind`:
    /// the engine records the links of each node with it.
    #[must_use]
    pub fn with_kind(self, kind: u8) -> Self {
        Self { kind, ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{apply_in, build, get_in, iter_in, Config, Edit};
    use chunk_store::Options;
    use storage::mem_shared::MemShared;

    fn mem_store() -> ChunkStore {
        ChunkStore::on_mem(Arc::new(MemShared::new()), Options { zstd_level: 0, ..Options::default() }).unwrap()
    }

    fn entries(n: usize, stride: usize) -> Vec<(Vec<u8>, Vec<u8>)> {
        (0..n)
            .map(|i| {
                let k = ((i * stride + 3) as u64).to_be_bytes().to_vec();
                let mut v = vec![0x1e];
                v.extend_from_slice(&blake3::hash(&k).as_bytes()[..32]);
                (k, v)
            })
            .collect()
    }

    fn xorshift(s: &mut u64) -> u64 {
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        *s
    }

    #[test]
    fn second_get_hits() {
        let s = mem_store();
        let es = entries(5_000, 3);
        let (root, _) = build(&s, Config::DEFAULT, es.iter().map(|(k, v)| (k, v))).unwrap();
        let cache = NodeCache::new(1 << 20);
        let ctx = Ctx::new(&s, Some(&cache));
        let (k, v) = &es[1_234];
        assert_eq!(get_in(&ctx, &root, k).unwrap().as_ref(), Some(v));
        let first = cache.stats();
        assert_eq!((first.hits, first.misses > 0), (0, true));
        assert_eq!(get_in(&ctx, &root, k).unwrap().as_ref(), Some(v));
        let second = cache.stats();
        assert!(second.hits > 0, "{second:?}");
        assert_eq!(second.misses, first.misses, "the second get reads nothing");
    }

    #[test]
    fn bytes_stay_under_the_cap() {
        let s = mem_store();
        let es = entries(5_000, 3);
        let (root, _) = build(&s, Config::SMALL, es.iter().map(|(k, v)| (k, v))).unwrap();
        let cache = NodeCache::new(64 * 1024);
        let ctx = Ctx::new(&s, Some(&cache));
        let mut rng = 0x1234_5678_9abc_def1u64;
        for _ in 0..2_000 {
            let (k, v) = &es[(xorshift(&mut rng) % 5_000) as usize];
            assert_eq!(get_in(&ctx, &root, k).unwrap().as_ref(), Some(v));
            assert!(cache.stats().bytes <= 64 * 1024);
        }
        let st = cache.stats();
        assert!(st.entries > 0 && st.hits > 0, "{st:?}");
    }

    #[test]
    fn cap_zero_keeps_nothing() {
        let s = mem_store();
        let es = entries(2_000, 3);
        let (root, _) = build(&s, Config::SMALL, es.iter().map(|(k, v)| (k, v))).unwrap();
        let cache = NodeCache::new(0);
        let ctx = Ctx::new(&s, Some(&cache));
        for (k, v) in es.iter().step_by(37) {
            assert_eq!(get_in(&ctx, &root, k).unwrap().as_ref(), Some(v));
        }
        let st = cache.stats();
        assert_eq!((st.entries, st.bytes, st.hits), (0, 0, 0));
    }

    #[test]
    fn clear_empties_it() {
        let s = mem_store();
        let es = entries(2_000, 3);
        let (root, _) = build(&s, Config::SMALL, es.iter().map(|(k, v)| (k, v))).unwrap();
        let cache = NodeCache::new(1 << 20);
        let ctx = Ctx::new(&s, Some(&cache));
        get_in(&ctx, &root, &es[5].0).unwrap();
        assert!(cache.stats().entries > 0);
        cache.clear();
        let st = cache.stats();
        assert_eq!((st.entries, st.bytes), (0, 0));
        assert_eq!(get_in(&ctx, &root, &es[5].0).unwrap().as_ref(), Some(&es[5].1));
    }

    #[test]
    fn cached_equals_uncached() {
        let s = mem_store();
        let es = entries(5_000, 3);
        let (root, _) = build(&s, Config::SMALL, es.iter().map(|(k, v)| (k, v))).unwrap();
        let cache = NodeCache::new(32 * 1024);
        let cached = Ctx::new(&s, Some(&cache));
        let plain = Ctx::uncached(&s);
        for (k, v) in es.iter().step_by(11) {
            assert_eq!(get_in(&cached, &root, k).unwrap().as_ref(), Some(v));
        }
        let a: Vec<_> = iter_in(&cached, &root).unwrap().collect::<crate::Result<_>>().unwrap();
        let b: Vec<_> = iter_in(&plain, &root).unwrap().collect::<crate::Result<_>>().unwrap();
        assert_eq!(a, b);
        assert_eq!(a, es);
        // 200 edits: puts of new keys, replacements and deletes.
        let mut batch = Vec::new();
        for i in 0..200usize {
            let k = ((i * 75 + 4) as u64).to_be_bytes().to_vec();
            batch.push(match i % 3 {
                0 => Edit::Put { key: k, value: vec![i as u8; 5] },
                1 => Edit::Delete { key: es[i * 20].0.clone() },
                _ => Edit::Put { key: es[i * 20].0.clone(), value: vec![9; 7] },
            });
        }
        batch.sort_by(|x, y| x.key().cmp(y.key()));
        batch.dedup_by(|x, y| x.key() == y.key());
        let (r1, st1) = apply_in(&cached, Config::SMALL, &root, &batch).unwrap();
        let (r2, st2) = apply_in(&plain, Config::SMALL, &root, &batch).unwrap();
        assert_eq!(r1, r2);
        assert_eq!(st1.nodes_read, st2.nodes_read, "nodes_read counts hits too");
        assert_eq!(st2.cache_hits, 0);
        assert!(cache.stats().bytes <= 32 * 1024);
    }

    #[test]
    fn warm_apply_counts_hits_and_same_reads() {
        let s = mem_store();
        let es = entries(5_000, 3);
        let (root, _) = build(&s, Config::SMALL, es.iter().map(|(k, v)| (k, v))).unwrap();
        let cache = NodeCache::new(4 << 20);
        let ctx = Ctx::new(&s, Some(&cache));
        let batch = [Edit::Put { key: es[2_500].0.clone(), value: b"new".to_vec() }];
        let (_, cold) = apply_in(&ctx, Config::SMALL, &root, &batch).unwrap();
        let (_, warm) = apply_in(&ctx, Config::SMALL, &root, &batch).unwrap();
        // A cold apply can hit too: each level pass reads the upper path again.
        assert!(cold.cache_hits < cold.nodes_read, "{cold:?}");
        assert!(warm.cache_hits > cold.cache_hits, "{warm:?} vs {cold:?}");
        assert_eq!(cold.nodes_read, warm.nodes_read);
        assert_eq!(warm.cache_hits, warm.nodes_read, "everything was cached");
    }

    #[test]
    fn a_hit_is_checked_against_the_config_of_the_apply() {
        // A node a reader accepted (Config::READ limits) is still refused by
        // an apply of a smaller config, hit or not.
        let s = mem_store();
        let (root, _) = build(&s, Config::DEFAULT, [(b"k".to_vec(), vec![7; 300])]).unwrap();
        let cache = NodeCache::new(1 << 20);
        let ctx = Ctx::new(&s, Some(&cache));
        assert_eq!(get_in(&ctx, &root, b"k").unwrap(), Some(vec![7; 300]));
        assert_eq!(cache.stats().entries, 1);
        let batch = [Edit::Put { key: b"a".to_vec(), value: b"1".to_vec() }];
        let got = apply_in(&ctx, Config::SMALL, &root, &batch);
        assert!(matches!(got, Err(crate::Error::Corrupt(_))), "{:?}", got.map(|_| ()));
        assert!(apply_in(&ctx, Config::DEFAULT, &root, &batch).is_ok());
    }

    #[test]
    fn a_bad_node_is_not_cached() {
        use crate::node::{encode_internal, Child};
        let s = mem_store();
        let leaf = s.put(&crate::node::encode_leaf(&[(b"a".to_vec(), b"1".to_vec())])).unwrap();
        // The parent entry has the wrong last key, so the leaf fails the check.
        let root = s.put(&encode_internal(1, &[Child { last_key: b"q".to_vec(), id: leaf, count: 1 }])).unwrap();
        let cache = NodeCache::new(1 << 20);
        let ctx = Ctx::new(&s, Some(&cache));
        let got = get_in(&ctx, &root, b"a");
        assert!(matches!(got, Err(crate::Error::Corrupt(_))), "{got:?}");
        // The wrong-level case: the leaf as a level-2 child is refused before insert.
        let wrong = s.put(&encode_internal(2, &[Child { last_key: b"a".to_vec(), id: leaf, count: 1 }])).unwrap();
        let before = cache.stats().entries;
        let got = get_in(&ctx, &wrong, b"a");
        assert!(matches!(got, Err(crate::Error::Corrupt(_))), "{got:?}");
        assert_eq!(cache.stats().entries, before + 1, "only the root of `wrong` (it decoded) was kept");
    }

    fn cache_id(n: u8) -> ObjectId {
        let mut id = [0; chunk_store::ID_LEN];
        id[0] = 0x12;
        id[1] = n;
        ObjectId(id)
    }

    fn cached_node(bytes: usize) -> Cached {
        Cached { node: Arc::new(Node::Leaf(Vec::new())), bytes, max_key: 0, max_entry: 0 }
    }

    fn assert_inner(g: &Inner, expected: &std::collections::VecDeque<(ObjectId, usize)>) {
        let mut seen = vec![false; g.slots.len()];
        let mut i = g.head;
        let mut prev = NIL;
        let mut bytes = 0;
        for &(id, charge) in expected {
            assert_ne!(i, NIL);
            assert!(!seen[i]);
            seen[i] = true;
            let slot = &g.slots[i];
            assert_eq!((slot.id, slot.charge, slot.prev), (id, charge, prev));
            assert!(slot.cached.is_some());
            assert_eq!(g.map.get(&id), Some(&i));
            bytes += charge;
            prev = i;
            i = slot.next;
        }
        assert_eq!((prev, i, bytes, g.map.len()), (g.tail, NIL, g.bytes, expected.len()));
        i = g.free;
        while i != NIL {
            assert!(!seen[i]);
            seen[i] = true;
            assert!(g.slots[i].cached.is_none());
            assert_eq!(g.slots[i].prev, NIL);
            i = g.slots[i].next;
        }
        assert!(seen.into_iter().all(|v| v));
    }

    #[test]
    fn intrusive_cache_matches_reference_lru() {
        use std::collections::VecDeque;
        let cap = 8 * NODE_OVERHEAD;
        let c = NodeCache::new(cap);
        let mut expected: VecDeque<(ObjectId, usize)> = VecDeque::new();
        let mut rng = 0x1234_5678_9abc_def1u64;
        let (mut hits, mut misses) = (0, 0);
        for _ in 0..10_000 {
            let r = xorshift(&mut rng);
            let id = cache_id((r % 23) as u8);
            let pos = expected.iter().position(|(k, _)| *k == id);
            match (r >> 8) % 8 {
                0 => {
                    c.clear();
                    expected.clear();
                }
                1..=4 => {
                    let got = c.get(&id);
                    if let Some(i) = pos {
                        let item = expected.remove(i).unwrap();
                        assert_eq!(got.unwrap().bytes + NODE_OVERHEAD, item.1);
                        expected.push_back(item);
                        hits += 1;
                    } else {
                        assert!(got.is_none());
                        misses += 1;
                    }
                }
                _ => {
                    let bytes = ((r >> 16) % (cap as u64 + 1)) as usize;
                    let charge = bytes + NODE_OVERHEAD;
                    c.insert(id, cached_node(bytes));
                    if charge <= cap {
                        if let Some(i) = pos {
                            let item = expected.remove(i).unwrap();
                            expected.push_back(item);
                        } else {
                            while expected.iter().map(|(_, n)| n).sum::<usize>() + charge > cap {
                                expected.pop_front().unwrap();
                            }
                            expected.push_back((id, charge));
                        }
                    }
                }
            }
            let g = c.inner.lock();
            assert_inner(&g, &expected);
            assert_eq!((g.hits, g.misses), (hits, misses));
            assert!(g.slots.len() <= cap / NODE_OVERHEAD);
        }
    }

    #[test]
    fn eviction_does_not_invalidate_readers() {
        let c = NodeCache::new(NODE_OVERHEAD + 32);
        let first = cached_node(32);
        let reader = first.node.clone();
        c.insert(cache_id(1), first);
        let hit = c.get(&cache_id(1)).unwrap();
        c.insert(cache_id(2), cached_node(32));
        assert!(c.get(&cache_id(1)).is_none());
        assert!(Arc::ptr_eq(&reader, &hit.node));
        assert_eq!(Arc::strong_count(&reader), 2);
        c.clear();
        assert!(Arc::ptr_eq(&reader, &hit.node));
    }

    #[test]
    fn concurrent_cache_hits_and_evictions_keep_links_consistent() {
        let cap = 16 * (NODE_OVERHEAD + 32);
        let c = NodeCache::new(cap);
        std::thread::scope(|scope| {
            for thread in 0..4u8 {
                let c = &c;
                scope.spawn(move || {
                    for step in 0..2_000u32 {
                        let id = cache_id(((step * 7 + u32::from(thread)) % 29) as u8);
                        if c.get(&id).is_none() {
                            c.insert(id, cached_node(32));
                        }
                        assert!(c.stats().bytes <= cap);
                    }
                });
            }
        });
        let g = c.inner.lock();
        let mut order = std::collections::VecDeque::new();
        let mut i = g.head;
        while i != NIL {
            let slot = &g.slots[i];
            order.push_back((slot.id, slot.charge));
            assert!(order.len() <= g.map.len());
            i = slot.next;
        }
        assert_inner(&g, &order);
    }

}
