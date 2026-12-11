//! The CI gate on the scratch reads per lookup of the engine index (#227).
//!
//! The test counts reads, not time: a count does not change with the load of
//! the machine. `benchmarks/index-bench` measures the time by hand.
//!
//! A warm lookup finds the filter parts and the fence pages in the cache: a
//! hit reads its block, a miss reads nothing. A false positive of a filter
//! adds one block read. A cold lookup (an empty cache) reads at most the
//! filter part, the fence pages and the block of each run: depth + 2.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use storage::{Result, Scratch, TempScratch};
use storage_engine::index::Index;
use storage_engine::{Loc, ObjectId, object_id};

/// A scratch that counts its reads.
struct CountReads {
    inner: TempScratch,
    reads: AtomicU64,
}

impl Scratch for CountReads {
    fn create(&self, name: &str) -> Result<()> {
        self.inner.create(name)
    }

    fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        self.inner.write(name, off, data)
    }

    fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.inner.read(name, off, buf)
    }

    fn remove(&self, name: &str) -> Result<()> {
        self.inner.remove(name)
    }
}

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

/// The reads of each lookup, after `before` ran. Checks each answer.
fn reads(ix: &Index, s: &CountReads, ns: &[u64], want: impl Fn(u64) -> Option<Loc>, before: impl Fn()) -> Vec<u64> {
    ns.iter()
        .map(|&n| {
            before();
            let at = s.reads.load(Ordering::Relaxed);
            assert_eq!(ix.find(&id(n)).unwrap(), want(n), "id {n}");
            s.reads.load(Ordering::Relaxed) - at
        })
        .collect()
}

fn mean(v: &[u64]) -> f64 {
    v.iter().sum::<u64>() as f64 / v.len() as f64
}

#[test]
fn the_reads_per_lookup_stay_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(CountReads {
        inner: TempScratch::new(dir.path()),
        reads: AtomicU64::new(0),
    });
    let mut ix = Index::new(s.clone(), 4_096, 4 << 20);
    for n in 0..50_000 {
        ix.add(id(n), loc(n)).unwrap();
    }
    let (r, d) = (ix.run_count(), ix.max_depth());
    assert!(r >= 2 && d >= 1, "runs {r}, depth {d}");
    // The first 40,000 ids are in the runs in files; the map in RAM has the
    // newest ids.
    let hits: Vec<u64> = (0..40_000).collect();
    let misses: Vec<u64> = (50_000..90_000).collect();
    let hit = |n| Some(loc(n));
    let miss = |_| None;

    // One pass fills the cache.
    reads(&ix, &s, &hits, hit, || {});
    reads(&ix, &s, &misses, miss, || {});
    let warm_hit = reads(&ix, &s, &hits, hit, || {});
    let warm_miss = reads(&ix, &s, &misses, miss, || {});
    let cold_hit = reads(&ix, &s, &hits, hit, || ix.clear_cache());
    let cold_miss = reads(&ix, &s, &misses, miss, || ix.clear_cache());

    let rf = r as f64;
    let means = [mean(&warm_hit), mean(&warm_miss), mean(&cold_hit), mean(&cold_miss)];
    let text = format!("runs {r}, depth {d}, means (warm hit, warm miss, cold hit, cold miss) {means:?}");
    println!("{text}");
    assert!(warm_hit.iter().all(|&n| n >= 1), "a warm hit with no read: {text}");
    assert!(means[0] <= 1.0 + 0.03 * rf, "warm hits read too much: {text}");
    assert!(means[1] <= 0.03 * rf, "warm misses read too much: {text}");
    let most = (r * (d + 2)) as u64;
    let worst = cold_hit.iter().chain(&cold_miss).max().unwrap();
    assert!(*worst <= most, "a cold lookup read {worst} times, more than {most}: {text}");
    assert!(means[3] <= rf * (1.0 + 0.03 * (d + 1) as f64), "cold misses read too much: {text}");
}
