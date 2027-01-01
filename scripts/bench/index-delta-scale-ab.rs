use std::sync::Arc;
use std::time::Instant;
use storage::{mem_shared::MemShared, PackName};
use storage_engine::conformance::counting::{CountingStore, synthetic_index};
use storage_engine::snapshot::Origin;
use storage_engine::store_index::{IndexCfg, Probe, StoreIndex, write_delta};
use storage_engine::{Loc, Store, Tuning, WriterId};

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status").unwrap().lines()
        .find_map(|l| l.strip_prefix("VmRSS:").and_then(|s| s.split_whitespace().next()).and_then(|n| n.parse().ok())).unwrap()
}

#[test]
fn index_delta_scale_ab() {
    let keys: usize = std::env::var("DELTA_SCALE_KEYS").unwrap().parse().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mem = Arc::new(MemShared::new());
    let counting = CountingStore::new(mem.clone(), mem);
    let mut store = Store::new(counting.clone(), counting.clone(), scratch.path().to_path_buf());
    store.t = Tuning { parallel: 16, ..Tuning::default() };
    let base = synthetic_index(&store, 0, 10, 10, 1).unwrap();
    let pack: PackName = base[0].1;
    let loc = Loc { pack: 0, off: 0, stored: 10, raw: 10, kind: 0 };
    let mut target = None;
    let mut delta_bytes = 0u64;
    for k in 0..keys {
        let mut ids: Vec<_> = (0..300).map(|i| store.object_id(format!("ab-delta-{k}-{i}").as_bytes())).collect();
        if k == keys / 2 { target = Some(ids[150]); }
        ids.sort_unstable();
        let name = write_delta(&store, Origin { writer: WriterId(4), num: k as u64 }, ids.into_iter().map(|id| (id, pack, loc))).unwrap().unwrap();
        delta_bytes += name.len;
    }
    let before = rss_kib();
    let start = Instant::now();
    let (ix, open) = counting.count(|| StoreIndex::open(&store, IndexCfg::of(&store.t)).unwrap().unwrap());
    let open_us = start.elapsed().as_micros();
    assert_eq!(ix.deltas(), keys);
    let start = Instant::now();
    let (probe, cold) = counting.count(|| ix.lookup(&target.unwrap()).unwrap());
    let first_us = start.elapsed().as_micros();
    assert!(matches!(probe, Probe::Found(p, _) if p == pack));
    let after_cold = rss_kib();
    let delta_gets_cold = ix.delta_fetches();
    let start = Instant::now();
    let (_, warm) = counting.count(|| {
        for i in 0..100 {
            let id = store.object_id(format!("ab-negative-{i}").as_bytes());
            assert_eq!(ix.lookup(&id).unwrap(), Probe::Miss);
        }
    });
    let warm_us = start.elapsed().as_micros();
    let after_warm = rss_kib();
    println!("DELTA_AB keys={keys} records_per_delta=300 serialized_delta_bytes={delta_bytes} parallel=16 open_us={open_us} first_us={first_us} warm_100_misses_us={warm_us} rss_before_kib={before} rss_cold_kib={after_cold} rss_warm_kib={after_warm} retained_page_cache_bytes={} cold_delta_gets={delta_gets_cold} all_delta_gets={} open_requests={open:?} first_requests={cold:?} warm_requests={warm:?}", ix.cache_bytes(), ix.delta_fetches());
}

