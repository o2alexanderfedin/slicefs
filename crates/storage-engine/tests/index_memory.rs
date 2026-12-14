//! The memory test of the engine index at two store sizes (ARCH-02, #227).
//!
//! The RAM of the index is a budget, not a count of objects: at most
//! `Tuning::index_in_ram` entries in a map in RAM, a page cache of at most
//! `Tuning::index_cache` bytes, and a few fixed bytes for each run. The
//! filter parts and the fence pages of the runs are in the scratch file.
//! Thus the peak at 200,000 ids is at most `INDEX_RAM_MARGIN` times the peak
//! at 20,000 ids.
//!
//! The test reads `Index::peak_bytes`: a model of the capacities of the
//! structures, with the transient of each merge. A model does not change with
//! the allocator or the load, so the test is deterministic.
//! `benchmarks/index-bench` checks the model against the real heap. The index
//! before the redesign failed this ratio by far (`benchmarks/index-bench/BASELINE.md`).

use std::sync::Arc;
use storage::TempScratch;
use storage_engine::index::{INDEX_RAM_MARGIN, Index};
use storage_engine::{Loc, ObjectId, Tuning, object_id};

fn id(n: u64) -> ObjectId {
    object_id(&n.to_le_bytes())
}

fn loc(n: u64) -> Loc {
    Loc {
        pack: n,
        off: n as u32,
        stored: 1,
        raw: 2,
        kind: 0,
    }
}

/// The lookups after the adds: this many hits and this many misses.
const LOOKUPS: u64 = 2_000;

/// Builds an index of `n` ids with the values of `t`, looks up hits and
/// misses (the cache fills to its budget), and gives the structural peak.
/// Checks that the scratch folder is empty after the index is dropped.
fn peak(t: &Tuning, n: u64) -> usize {
    let ids: Vec<ObjectId> = (0..n).map(id).collect();
    let dir = tempfile::tempdir().unwrap();
    let mut ix = Index::new(Arc::new(TempScratch::new(dir.path())), t.index_in_ram, t.index_cache);
    ix.reset_peak();
    for (i, x) in ids.iter().enumerate() {
        ix.add(*x, loc(i as u64)).unwrap();
    }
    let step = n / LOOKUPS;
    for k in 0..LOOKUPS {
        let i = k * step;
        assert_eq!(ix.find(&ids[i as usize]).unwrap(), Some(loc(i)), "hit {i} of {n}");
        assert_eq!(ix.find(&id(n + k)).unwrap(), None, "miss {} of {n}", n + k);
    }
    let p = ix.peak_bytes();
    drop(ix);
    let left = std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(left, 0, "{left} scratch files stay after the index of {n} ids is dropped");
    p
}

#[test]
fn the_index_ram_does_not_grow_with_the_ids() {
    let t = Tuning {
        index_in_ram: 1024,
        index_cache: 32 << 10,
        ..Tuning::default()
    };
    let small = peak(&t, 20_000);
    let big = peak(&t, 200_000);
    let ratio = big as f64 / small as f64;
    println!("peak bytes: {small} at 20,000 ids, {big} at 200,000 ids, ratio {ratio:.3}, margin {INDEX_RAM_MARGIN}");
    assert!(
        big as f64 <= INDEX_RAM_MARGIN * small as f64,
        "the index RAM grows with the ids: peak {small} at 20,000 ids, {big} at 200,000 ids, ratio {ratio:.3} > {INDEX_RAM_MARGIN}"
    );
}
