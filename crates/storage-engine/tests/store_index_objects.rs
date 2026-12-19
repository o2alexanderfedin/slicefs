//! The objects of the store index (#709) in the approved layout B: a sharded
//! base with one filter object for each shard, commit deltas and their keys,
//! and the checks against hostile or damaged bytes of each object kind.
//!
//! Each test runs on the memory backend and, where a round of the collector
//! runs, on a `ManualClock`: no test waits for real time. Each has a
//! real-time watchdog.

use std::io::Write;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::{ErrorKind, PackKey, PackName, SnapName, Space};
use storage_engine::conformance::TestRefs;
use storage_engine::conformance::counting::{Packed, store_with_packs};
use storage_engine::snapshot::{Origin, SnapshotBuilder, SnapshotCfg};
use storage_engine::store_index::{
    DELTA_PREFIX, FILTER_TAIL, IndexCfg, Manifest, Probe, RUN_PAGE_BYTES, StoreIndex, delta_key, manifest_key, write_delta,
};
use storage_engine::{Clock, CollectOptions, Collected, Error, IndexBuild, Loc, ManualClock, ObjectId, WriterId, collect, read_table};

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
    // Each filter has one page (about 626 ids for 4080 bytes of bits): its
    // tail and its page are one ranged GET each (plan 57-09 Task 4).
    assert!(fetches <= 2 * shards, "at most the tail and the page of each filter: {fetches}");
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
    assert_eq!(ix.filter_fetches(), 2 * shards, "the tail and the one page of each filter in all");
    assert_eq!(ix.filter_bytes(), shards * (FILTER_TAIL as u64 + 4096), "no filter is read whole but by its pages");
    assert_eq!(ix.run_reads(), shards, "one run GET for each shard in all (a run of 31 KB is in its first read)");
    assert!(ix.filter_cache_bytes() <= cfg.filter_disk);
    assert_eq!(ix.damaged(), 0);
}

/// A pack name that no pack has, for an entry of a delta.
fn fake_pack(n: u8) -> PackName {
    let mut key = [0u8; 33];
    key[0] = object_core::hash::DEFAULT_HASHER.tag();
    key[1] = 0xee;
    key[2] = n;
    PackName { key: PackKey(key), len: 4096 }
}

fn loc() -> Loc {
    Loc { pack: 0, off: 0, stored: 100, raw: 100, kind: 0 }
}

fn origin(num: u64) -> Origin {
    Origin { writer: WriterId(0x5eed), num }
}

/// The delta keys of the store.
fn delta_keys(p: &Packed) -> Vec<String> {
    p.store.values.list(Space::Index, DELTA_PREFIX, None, 1000).unwrap().into_iter().map(|(k, _)| k).collect()
}

/// A delta of one object is written as one run object and then its key; a
/// second write of the same delta fails as `AlreadyExists` and changes
/// nothing. A handle lists the delta keys at its open (one more LIST), reads
/// each delta whole one time at its first lookup, and looks in the deltas,
/// newest first, before the base.
#[test]
fn deltas_are_written_once_and_read_newest_first_before_the_base() {
    let _dog = watchdog("deltas_are_written_once_and_read_newest_first_before_the_base", LIMIT);
    let (p, clock) = packed(40);
    gc_index(&p, &clock, storage_engine::store_index::SHARD_TARGET);
    let (in_base, other) = (p.ids[3], p.ids[5]);
    let fresh = p.store.hasher.id(b"only in a delta");
    let mut first = vec![(in_base, fake_pack(1), loc()), (fresh, fake_pack(1), loc()), (other, fake_pack(1), loc())];
    first.sort_by_key(|e| e.0);
    let older = write_delta(&p.store, origin(10), first.clone()).unwrap().expect("a delta");
    assert_eq!(delta_keys(&p), [delta_key(older)]);
    // The same delta again: the object is there, so nothing changes.
    let again = write_delta(&p.store, origin(10), first.clone());
    assert!(matches!(again, Err(Error::Store(ref e)) if e.kind == ErrorKind::AlreadyExists), "{again:?}");
    assert_eq!(delta_keys(&p), [delta_key(older)]);
    // A newer delta of the same writer names another pack for one id.
    let newer = write_delta(&p.store, origin(20), [(other, fake_pack(2), loc())]).unwrap().expect("a delta");
    assert_eq!(delta_keys(&p).len(), 2);
    // No entry, no object and no key.
    assert_eq!(write_delta(&p.store, origin(30), []).unwrap(), None);
    assert_eq!(delta_keys(&p).len(), 2);
    // The key is there and the object is not (a collector removed it): the
    // object is written again, and the key, which names it, stays.
    let keyed = vec![(p.store.hasher.id(b"keyed"), fake_pack(3), loc())];
    let name = write_delta(&p.store, origin(40), keyed.clone()).unwrap().unwrap();
    p.store.packs.snap_remove(&[name]).unwrap();
    assert_eq!(write_delta(&p.store, origin(40), keyed).unwrap(), Some(name));
    assert_eq!(delta_keys(&p).len(), 3);
    // A key with another value (another writer, or another version of the
    // key): AlreadyExists, and the value stays.
    let valued = vec![(p.store.hasher.id(b"other value"), fake_pack(4), loc())];
    let name = write_delta(&p.store, origin(60), valued.clone()).unwrap().unwrap();
    p.store.packs.snap_remove(&[name]).unwrap();
    p.store.values.remove(Space::Index, &delta_key(name)).unwrap();
    storage::swap_sure(&*p.store.values, Space::Index, &delta_key(name), None, b"x").unwrap();
    let again = write_delta(&p.store, origin(60), valued);
    assert!(matches!(again, Err(Error::Store(ref e)) if e.kind == ErrorKind::AlreadyExists), "{again:?}");
    assert_eq!(p.store.values.get(Space::Index, &delta_key(name)).unwrap().unwrap().0, b"x");
    p.store.values.remove(Space::Index, &delta_key(name)).unwrap();
    p.store.packs.snap_remove(&[name]).unwrap();
    assert_eq!(delta_keys(&p).len(), 3);
    // Ids out of order, or one id twice: refused, and nothing is written.
    let (a, b) = (first[0], first[1]);
    for bad in [vec![b, a], vec![a, a]] {
        assert!(matches!(write_delta(&p.store, origin(50), bad), Err(Error::BadInput(_))));
    }
    assert_eq!(delta_keys(&p).len(), 3);

    let (ix, open) = p.counting.count(|| StoreIndex::open(&p.store, IndexCfg::default()).unwrap().expect("a manifest"));
    assert_eq!(open.value_lists, 2, "the manifest key and the delta keys: {open:?}");
    assert_eq!((open.value_gets, open.snap_gets), (1, 0), "the manifest only: {open:?}");
    assert_eq!(ix.deltas(), 3);
    let (_, look) = p.counting.count(|| {
        assert_eq!(ix.lookup(&other).unwrap(), Probe::Found(fake_pack(2), loc()), "the newest delta first");
        assert_eq!(ix.lookup(&in_base).unwrap(), Probe::Found(fake_pack(1), loc()), "a delta before the base");
        assert_eq!(ix.lookup(&fresh).unwrap(), Probe::Found(fake_pack(1), loc()));
        assert!(matches!(ix.lookup(&p.ids[7]).unwrap(), Probe::Found(pack, _) if pack != fake_pack(1)), "then the base");
        assert_eq!(ix.lookup(&p.store.hasher.id(b"nowhere")).unwrap(), Probe::Miss);
    });
    assert_eq!(ix.delta_fetches(), 3, "each delta is read whole one time");
    assert_eq!(look.value_lists, 0);
    assert_eq!(ix.damaged(), 0);
    let _ = newer;
}

/// Writes `bytes` as a snapshot object under the store hash of the bytes.
fn put_object(p: &Packed, bytes: &[u8]) -> SnapName {
    let name = SnapName { key: PackKey(p.store.hasher.id(bytes).0), len: bytes.len() as u64 };
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(bytes).unwrap();
    match p.store.packs.snap_write(name, &f) {
        Err(e) if e.kind == ErrorKind::AlreadyExists => {}
        r => r.unwrap(),
    }
    name
}

/// The bytes of a snapshot object.
fn object(p: &Packed, name: SnapName) -> Vec<u8> {
    let mut bytes = vec![0u8; name.len as usize];
    assert_eq!(p.store.packs.snap_read(name, 0, &mut bytes).unwrap(), bytes.len());
    bytes
}

fn short_hash(b: &[u8]) -> [u8; 16] {
    blake3::hash(b).as_bytes()[..16].try_into().unwrap()
}

/// Changes the tail of a filter object with `f`, and puts the right tail hash
/// in again: a tail that a writer made on purpose.
fn retail(bytes: &[u8], f: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut b = bytes.to_vec();
    let at = b.len() - FILTER_TAIL;
    f(&mut b[at..]);
    let hash = short_hash(&b[at..at + 44]);
    b[at + 44..at + 60].copy_from_slice(&hash);
    b
}

/// A store with a base of 2 shards, each with a run and a filter, and the
/// manifest number of that base.
fn two_shards() -> (Packed, Manifest, u64) {
    let (p, clock) = packed(300);
    gc_index(&p, &clock, 10_000);
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().expect("a manifest");
    assert_eq!(ix.manifest().bits, 1);
    assert!(ix.manifest().shards.iter().all(|s| s.run.is_some() && s.filter.is_some()));
    let (m, n) = (ix.manifest().clone(), ix.number());
    drop(ix);
    (p, m, n)
}

/// Publishes a manifest of `bits` 1 with the runs of `base` and `filter` in
/// place of the filter of shard 0, as build `n`.
fn with_filter(p: &Packed, base: &Manifest, filter: SnapName, n: u64) {
    let mut m = base.clone();
    m.shards[0].filter = Some(filter);
    storage::swap_sure(&*p.store.values, Space::Index, &manifest_key(n), None, &m.to_bytes()).unwrap();
}

/// Each object of the store is found in its pack on the newest manifest.
fn all_found(p: &Packed, ix: &StoreIndex, what: &str) {
    for id in &p.ids {
        match ix.lookup(id).unwrap() {
            Probe::Found(pack, _) => {
                let table = read_table(&*p.counting, pack).unwrap();
                assert!(table.entries.iter().any(|(i, _)| i == id), "{what}: {pack:?} has no {id:?}");
            }
            other => panic!("{what}: {id:?} gives {other:?}"),
        }
    }
}

/// A filter object that is cut short, has another role, version or shard
/// bits, a page count or an id count that does not fit, a page with a bad
/// hash, or junk bytes is no filter: each object of the store is still found
/// (a run is read), the filter is counted as damaged one time, and no lookup
/// panics. A length that no filter has costs no GET.
#[test]
fn a_hostile_filter_is_no_filter() {
    let _dog = watchdog("a_hostile_filter_is_no_filter", LIMIT);
    let (p, base, number) = two_shards();
    let good = object(&p, base.shards[0].filter.unwrap());
    let len = good.len();
    let mut junk = vec![0u8; 4096 + FILTER_TAIL];
    junk.iter_mut().enumerate().for_each(|(i, b)| *b = (i * 7) as u8);
    let cases: Vec<(&str, Vec<u8>, bool)> = vec![
        ("cut by one byte", good[..len - 1].to_vec(), false),
        ("one page more", [vec![0u8; 4096], good.clone()].concat(), true),
        ("no page", good[len - FILTER_TAIL..].to_vec(), false),
        ("role 3", retail(&good, |t| t[1] = 3), true),
        ("version 2", retail(&good, |t| t[0] = 2), true),
        ("another hash tag", retail(&good, |t| t[2] ^= 0xff), true),
        ("other shard bits", retail(&good, |t| t[3] = 2), true),
        ("shard bits above the most", retail(&good, |t| t[3] = 200), true),
        ("pages past the length", retail(&good, |t| t[36..44].copy_from_slice(&u64::MAX.to_le_bytes())), true),
        ("zero pages", retail(&good, |t| t[36..44].fill(0)), true),
        ("more ids than bits", retail(&good, |t| t[28..36].copy_from_slice(&u64::MAX.to_le_bytes())), true),
        ("bad tail hash", { let mut b = good.clone(); b[len - FILTER_TAIL + 30] ^= 1; b }, true),
        ("bad magic", { let mut b = good.clone(); b[len - 1] ^= 1; b }, true),
        ("bad page hash", { let mut b = good.clone(); b[10] ^= 0x40; b }, true),
        ("junk", junk, true),
    ];
    for (k, (what, bytes, fetched)) in cases.into_iter().enumerate() {
        let n = number + 1 + k as u64;
        with_filter(&p, &base, put_object(&p, &bytes), n);
        let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().expect("a manifest");
        assert_eq!(ix.number(), n);
        all_found(&p, &ix, what);
        assert_eq!(ix.damaged(), 1, "{what}: one damaged filter");
        // The good filter of the other shard: its tail and its one page
        // (plan 57-09 Task 4). The bad one: no GET when its length fits no
        // filter, one GET of a tail that does not read, or the tail and
        // the page whose hash is wrong.
        let bad = match (fetched, what) {
            (false, _) => 0,
            (true, "bad page hash") => 2,
            (true, _) => 1,
        };
        assert_eq!(ix.filter_fetches(), 2 + bad, "{what}: GETs of filters");
    }
    // A filter that is gone: no filter, and one fetch that found nothing.
    let gone = SnapName { key: PackKey([9; 33]), len: (4096 + FILTER_TAIL) as u64 };
    with_filter(&p, &base, gone, number + 100);
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    all_found(&p, &ix, "gone");
    assert_eq!(ix.damaged(), 1);
}

/// A run cut short and a run of role 0 under a manifest are lost (each
/// lookup there is a miss, never a wrong pack), and a manifest with shard
/// bits above the most or a length that does not fit its bits is no
/// manifest.
#[test]
fn a_hostile_run_or_manifest_gives_no_wrong_answer() {
    let _dog = watchdog("a_hostile_run_or_manifest_gives_no_wrong_answer", LIMIT);
    let (p, base, number) = two_shards();
    let run = object(&p, base.shards[0].run.unwrap());
    let cut = put_object(&p, &run[..run.len() - 1]);
    let mut m = base.clone();
    m.shards[0].run = Some(cut);
    storage::swap_sure(&*p.store.values, Space::Index, &manifest_key(number + 1), None, &m.to_bytes()).unwrap();
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    let shard0 = |id: &ObjectId| id.0[1] >> 7 == 0;
    let mut lost = 0;
    for id in &p.ids {
        match ix.lookup(id).unwrap() {
            Probe::Found(pack, _) => {
                assert!(!shard0(id));
                assert!(read_table(&*p.counting, pack).unwrap().entries.iter().any(|(i, _)| i == id));
            }
            Probe::Lost => lost += 1,
            Probe::Miss => assert!(shard0(id), "a miss only in the lost shard"),
        }
    }
    assert_eq!((lost, ix.damaged()), (1, 1));
    // Manifests that do not read: the open finds no index.
    for bytes in [
        {
            let mut b = vec![1u8, 17];
            b.resize(2 + (82 << 17), 0);
            b
        },
        {
            let mut b = base.to_bytes();
            b.pop();
            b
        },
        vec![1u8],
    ] {
        let n = number + 10 + bytes.len() as u64;
        storage::swap_sure(&*p.store.values, Space::Index, &manifest_key(n), None, &bytes).unwrap();
        assert!(StoreIndex::open(&p.store, IndexCfg::default()).unwrap().is_none());
        p.store.values.remove(Space::Index, &manifest_key(n)).unwrap();
    }
}

/// Delta keys that do not read are skipped and the good deltas are read: a
/// key that does not parse (not counted), and a key whose length field does
/// not fit its object, that names no object, that names a filter object or
/// an ordinary snapshot object, whose object is cut short, or whose object
/// has a page with a bad hash (each counted one time).
#[test]
fn a_hostile_delta_is_skipped() {
    let _dog = watchdog("a_hostile_delta_is_skipped", LIMIT);
    let (p, base, _) = two_shards();
    let id = p.store.hasher.id(b"in the good delta");
    let good = write_delta(&p.store, origin(1), [(id, fake_pack(7), loc())]).unwrap().unwrap();
    let key = |name: SnapName| storage::swap_sure(&*p.store.values, Space::Index, &delta_key(name), None, b"").unwrap();
    for junk in ["d-junk", "d-", "d-00-0000000000000001"] {
        storage::swap_sure(&*p.store.values, Space::Index, junk, None, b"").unwrap();
    }
    let longer = SnapName { len: good.len + 1, ..good };
    let shorter = SnapName { len: good.len - 1, ..good };
    let missing = SnapName { key: PackKey([3; 33]), len: good.len };
    let bytes = object(&p, good);
    let cut = put_object(&p, &bytes[..bytes.len() - 1]);
    // A page with a bad hash: the object opens, and the lookup finds the
    // damage (the first page starts right after the 64-byte head).
    let mut paged = bytes.clone();
    paged[70] ^= 0xff;
    let paged = put_object(&p, &paged);
    // An ordinary snapshot object with one location.
    let mut b = SnapshotBuilder::new(&p.store.scratch, p.store.hasher, SnapshotCfg { page_bytes: RUN_PAGE_BYTES, ..p.store.t.snapshot }, origin(2)).unwrap();
    b.add_location(id, ObjectId(fake_pack(8).key.0), 4096, loc()).unwrap();
    let spool = b.finish().unwrap();
    let plain = SnapName { key: PackKey(spool.key.0), len: spool.len };
    p.store.packs.snap_write(plain, spool.file()).unwrap();
    for name in [longer, shorter, missing, cut, plain, base.shards[0].filter.unwrap(), paged] {
        key(name);
    }
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert_eq!(ix.deltas(), 8, "the keys that parse");
    // The id is in the good delta and in the delta with the bad page; the
    // order of the two is by their keys (same origin number 1).
    assert_eq!(ix.lookup(&id).unwrap(), Probe::Found(fake_pack(7), loc()));
    all_found(&p, &ix, "after hostile deltas");
    assert_eq!(ix.lookup(&id).unwrap(), Probe::Found(fake_pack(7), loc()));
    assert_eq!(ix.damaged(), 7, "each delta that does not read, one time");
    assert_eq!(ix.delta_fetches(), 8, "each delta is fetched one time");
}

/// The objects of an older build (runs and filters) are deleted by the
/// round that rebuilds: the collector reads the role of a filter from its
/// tail and does not count it as damage. With a newest manifest of an unknown
/// version, no run and no filter is collected.
#[test]
fn rounds_collect_older_filters_and_keep_them_under_an_unknown_manifest() {
    let _dog = watchdog("rounds_collect_older_filters_and_keep_them_under_an_unknown_manifest", LIMIT);
    let (p, clock) = packed(300);
    // A rebuild limit of 0 keys: each round rebuilds.
    let o = CollectOptions { index_build: true, index_shard_bytes: 10_000, index_rebuild_keys: 0, ..CollectOptions::default() };
    let round = || -> Collected { clock.drive(STEP, ROUND, || collect(&p.store, &TestRefs, &o).unwrap()) };
    let snaps = || {
        let mut v = Vec::new();
        p.store.packs.snap_each(&mut |n| {
            v.push(n);
            Ok(())
        }).unwrap();
        v
    };
    let before = snaps().len();
    let mut out = Vec::new();
    for _ in 0..4 {
        out.push(round());
    }
    assert!(out.iter().all(|c| c.snaps_damaged == 0 && c.index_damaged == 0), "{out:?}");
    assert!(out.iter().all(|c| c.index == IndexBuild::Built), "{out:?}");
    assert_eq!(out.iter().map(|c| c.index_deleted).sum::<u64>(), 12, "the runs and filters of 3 older builds go: {out:?}");
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    let named: Vec<SnapName> = ix.manifest().objects().collect();
    assert_eq!(named.len(), 4, "2 runs and 2 filters");
    let now = snaps();
    assert!(now.len() <= before + 2 * named.len(), "{} objects, {before} before", now.len());
    // A manifest of another version is the newest: nothing of the index goes.
    let mut foreign = ix.manifest().to_bytes();
    foreign[0] = 2;
    storage::swap_sure(&*p.store.values, Space::Index, &manifest_key(ix.number() + 1), None, &foreign).unwrap();
    let kept = round();
    assert_eq!((kept.snaps, kept.snaps_damaged, kept.index_deleted), (0, 0, 0), "{kept:?}");
    assert_eq!(kept.index, IndexBuild::Foreign);
    assert_eq!(snaps().len(), now.len());
}
