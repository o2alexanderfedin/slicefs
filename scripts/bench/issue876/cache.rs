use super::{Cached, Node, NodeCache, NODE_OVERHEAD};
use chunk_store::{ObjectId, ID_LEN};
use std::sync::Arc;
#[path = "issue876_measure.rs"]
mod measure;

fn id(n: usize) -> ObjectId {
    let mut b = [0u8; ID_LEN];
    b[0] = 0x12;
    b[1..9].copy_from_slice(&(n as u64).to_le_bytes());
    ObjectId(b)
}

#[test]
fn issue876_node_cache() {
    let cached = Cached { node: Arc::new(Node::Leaf(Vec::new())), bytes: 32, max_key: 0, max_entry: 0 };
    let charge = NODE_OVERHEAD + cached.bytes;
    for n in [64usize, 4096, 16_384] {
        let make = |_| {
            let c = NodeCache::new(n * charge);
            for i in 0..n {
                c.insert(id(i), cached.clone());
            }
            c
        };
        // Relatively prime stride, deterministic access across the same slots.
        measure::measure(&format!("node_hit_{n}"), 100, 512, make,
            |c, sample| {
                for i in 0..512 {
                    assert!(std::hint::black_box(c.get(&id((sample * 512 + i * 53) % n))).is_some());
                }
            }, |c| assert_eq!(c.stats().entries, n));
        measure::measure(&format!("node_churn_{n}"), 100, 512, make,
            |c, sample| {
                for i in 0..512 {
                    c.insert(id(n + sample * 512 + i), cached.clone());
                }
            }, |c| assert_eq!(c.stats().entries, n));
    }

    // Contention: identical cache, four threads, distinct deterministic keys.
    // Thread startup is included and reported explicitly.
    let n = 4096usize;
    measure::measure("node_4thread_hit_4096_including_spawn", 20, 4 * 4096, |_| {
        let c = NodeCache::new(n * charge);
        for i in 0..n {
            c.insert(id(i), cached.clone());
        }
        c
    }, |c, _| {
        let c = &*c;
        std::thread::scope(|scope| {
            for worker in 0..4 {
                scope.spawn(move || {
                    for i in 0..4096 {
                        assert!(std::hint::black_box(c.get(&id((i * 53 + worker * 31) % n))).is_some());
                    }
                });
            }
        });
    }, |c| assert_eq!(c.stats().entries, n));
}
