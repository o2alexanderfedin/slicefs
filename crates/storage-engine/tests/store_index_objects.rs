//! The objects of the store index (#709) in the approved layout B: a sharded
//! base with one filter object for each shard, commit deltas and their keys,
//! and the checks against hostile or damaged bytes of each object kind.
//!
//! Each test runs on the memory backend and, where a round of the collector
//! runs, on a `ManualClock`: no test waits for real time. Each has a
//! real-time watchdog.

use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage_engine::conformance::TestRefs;
use storage_engine::conformance::counting::{Packed, store_with_packs};
use storage_engine::store_index::{IndexCfg, Probe, StoreIndex};
use storage_engine::{Clock, CollectOptions, ManualClock, ObjectId, collect, read_table};

const LIMIT: Duration = Duration::from_secs(120);
const STEP: Duration = Duration::from_secs(1);
const ROUND: Duration = Duration::from_secs(3600);

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// A store of `n` one-entry packs on a manual clock, and the clock.
fn packed(n: u64) -> (Packed, Arc<ManualClock>) {
    let clock = ManualClock::new();
    let c: Arc<dyn Clock> = clock.clone();
    (store_with_packs(n, c), clock)
}

/// One round of the collector with the index build on, and a shard target of
/// `shard_bytes`.
fn gc_index(p: &Packed, clock: &ManualClock, shard_bytes: u64) {
    let o = CollectOptions { index_build: true, index_shard_bytes: shard_bytes, ..CollectOptions::default() };
    clock.drive(STEP, ROUND, || collect(&p.store, &TestRefs, &o).unwrap());
}

/// `n` ids that the store does not have.
fn absent(p: &Packed, n: u64) -> Vec<ObjectId> {
    let ids: Vec<ObjectId> = (0..n).map(|k| p.store.hasher.id(format!("absent {k}").as_bytes())).collect();
    assert!(ids.iter().all(|i| !p.ids.contains(i)));
    ids
}

/// GC writes a base of at least 4 shards, each with a run and a filter. On a
/// fresh handle, 1,000 ids that the store does not have cost at most one
/// filter GET for each shard, and the filters answer "no" for nearly all of
/// them (a run is read only for a false positive, 0.82% expected). Then every
/// one of the 5,001 objects of the store is found in the pack that has it.
#[test]
fn a_sharded_base_with_filters_answers_every_id() {
    let _dog = watchdog("a_sharded_base_with_filters_answers_every_id", LIMIT);
    let (p, clock) = packed(5000);
    // About 250 KB of entries: a target of 50 KB gives 8 shards.
    gc_index(&p, &clock, 50_000);
    let cfg = IndexCfg::default();
    let ix = StoreIndex::open(&p.store, cfg).unwrap().expect("a manifest");
    let shards = ix.manifest().shards.len() as u64;
    assert!((4..=cfg.open_runs as u64).contains(&shards), "{shards} shards");
    assert!(ix.manifest().shards.iter().all(|s| s.run.is_some() && s.filter.is_some()), "{:?}", ix.manifest());

    // Misses first, on the fresh handle.
    let misses = absent(&p, 1000);
    let (_, miss) = p.counting.count(|| {
        for id in &misses {
            assert_eq!(ix.lookup(id).unwrap(), Probe::Miss);
        }
    });
    let (fetches, no, runs) = (ix.filter_fetches(), ix.filter_no(), ix.run_lookups());
    eprintln!(
        "store-index-objects shards={shards} miss_ids=1000 filter_gets={fetches} filter_no={no} run_lookups={runs} run_gets={} snap_gets={} damaged={}",
        ix.run_reads(),
        miss.snap_gets,
        ix.damaged()
    );
    assert!(fetches <= shards, "at most one filter GET for each shard: {fetches}");
    assert_eq!(no + runs, 1000);
    assert!(runs <= 30, "a run is read only for a false positive of a filter: {runs}");
    assert!(ix.run_reads() <= runs.min(shards), "a run GET only after a filter said maybe");
    assert_eq!(miss.snap_gets, fetches + ix.run_reads(), "no other GET");
    assert_eq!((miss.value_gets, miss.value_lists, miss.pack_gets), (0, 0, 0));
    assert_eq!(ix.damaged(), 0);

    // Every object is found, in the pack that has it.
    for id in &p.ids {
        let Probe::Found(pack, _) = ix.lookup(id).unwrap() else {
            panic!("{id:?} is not found");
        };
        let table = read_table(&*p.counting, pack).unwrap();
        assert!(table.entries.iter().any(|(i, _)| i == id), "{pack:?} has no {id:?}");
    }
    assert_eq!(ix.filter_fetches(), shards, "one filter GET for each shard in all");
    assert_eq!(ix.run_reads(), shards, "one run GET for each shard in all");
    assert!(ix.filter_cache_bytes() <= cfg.filter_cache);
    assert_eq!(ix.damaged(), 0);
}
