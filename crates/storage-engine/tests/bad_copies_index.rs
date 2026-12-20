//! #719 and the store index (#709): a known bad copy is never the entry of
//! the store index when another copy is there, and a lazy writer does not
//! dedup to a bad copy that the index names: it stores a new copy.
//!
//! Each test runs on the memory backend and on a `ManualClock`: no test waits
//! for real time. Each has a real-time watchdog. Each new `Store` value is a
//! new process.

use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{PackName, SharedPacks, Space, Values};
use storage_engine::bad_copies::record_key;
use storage_engine::conformance::{TestRefs, node};
use storage_engine::store_index::{IndexCfg, Probe, StoreIndex};
use storage_engine::{Clock, CollectOptions, IndexBuild, ManualClock, ObjectId, Store, Writer, collect, object_id, read_table};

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

/// A new process on the backend, on the shared manual clock.
fn process(m: &Arc<MemShared>, clock: &Arc<ManualClock>) -> Store {
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s
}

/// Bytes that do not compress: stored as they are.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// The pack of the store whose table has the object.
fn pack_of(m: &MemShared, id: &ObjectId, not: &[PackName]) -> PackName {
    let mut found = Vec::new();
    m.each(&mut |l| {
        if !not.contains(&l.name) && read_table(m, l.name).is_ok_and(|t| t.entries.iter().any(|(i, _)| i == id)) {
            found.push(l.name);
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(found.len(), 1, "one pack has the object: {found:?}");
    found[0]
}

fn pack_count(m: &MemShared) -> usize {
    let mut n = 0;
    m.each(&mut |_| {
        n += 1;
        Ok(())
    })
    .unwrap();
    n
}

fn branch(s: &Store, name: &str) -> Writer {
    Writer::open_branch(s, name, &mut |_, _| Ok(())).unwrap()
}

/// One round of the collector (the index build is on) that condemns only a
/// pack with no live byte: no merge of small packs and no condemn by the dead
/// part, so both copies of X stay where they are.
fn gc(s: &Store, clock: &ManualClock) {
    let o = CollectOptions { dead_one_of: 0, small_packs: usize::MAX, ..CollectOptions::default() };
    let out = clock.drive(STEP, ROUND, || collect(s, &TestRefs, &o).unwrap());
    assert_eq!(out.index, IndexBuild::Built, "the round built the index");
}

/// The pack that the newest store index names for the object.
fn index_names(s: &Store, id: &ObjectId) -> PackName {
    let index = StoreIndex::open(s, IndexCfg::of(&s.t)).unwrap().expect("a manifest");
    match index.lookup(id).unwrap() {
        Probe::Found(pack, _) => pack,
        other => panic!("the index has no entry for the object: {other:?}"),
    }
}

/// Writes the record of a bad copy as scrub does.
fn record(m: &MemShared, id: &ObjectId, pack: PackName) {
    m.swap(Space::BadCopy, &record_key(id, &pack.key), None, b"").unwrap();
}

/// Two copies of X: branch "a" and branch "b" each store X with an object of
/// their own of the same size in one pack (two writers that opened before either
/// stored, so neither dedups to the other), and commit a node of both. Both
/// packs stay live. Gives X, its id and the two packs.
fn two_copies(m: &Arc<MemShared>, clock: &Arc<ManualClock>) -> (Vec<u8>, ObjectId, [PackName; 2]) {
    let x = noise(600, 1);
    let id = object_id(&x);
    let (sa, sb) = (process(m, clock), process(m, clock));
    let (wa, wb) = (branch(&sa, "a"), branch(&sb, "b"));
    let mut packs = Vec::new();
    for (w, seed) in [(wa, 2u64), (wb, 3)] {
        let own = w.put(&noise(600, seed)).unwrap();
        assert_eq!(w.put(&x).unwrap(), id);
        w.flush().unwrap();
        let root = w.put_node(&node(&[own, id]), &[(own, 0), (id, 0)]).unwrap();
        w.commit(root, 1, b"").unwrap();
        w.close().unwrap();
        packs.push(pack_of(m, &id, &packs));
    }
    (x, id, [packs[0], packs[1]])
}

/// Test (a): a round builds the index on a store that has a record of a bad
/// copy for one of the two copies of X: the index names the other copy. The
/// record is on the copy that the build picks with no record (a first round
/// shows which), so the test fails when the build does not skip it.
#[test]
fn the_index_build_names_the_good_copy() {
    let _dog = watchdog("the_index_build_names_the_good_copy", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let (x, id, packs) = two_copies(&m, &clock);
    let s = process(&m, &clock);
    gc(&s, &clock);
    let first = index_names(&s, &id);
    assert!(packs.contains(&first));
    let good = if first == packs[0] { packs[1] } else { packs[0] };
    record(&m, &id, first);
    // A store with no index keys: the next round builds a new base (the
    // objects of the old one are unnamed now, and a later round collects
    // them).
    for (key, _) in m.list(Space::Index, "", None, 1000).unwrap() {
        Values::remove(&*m, Space::Index, &key).unwrap();
    }
    // A new process: the round reads the record.
    let s = process(&m, &clock);
    gc(&s, &clock);
    assert!(s.bad.has(&id, &first.key), "the round read the record");
    assert_eq!(index_names(&s, &id), good, "the index names the good copy");
    // A lazy writer of a new process finds X through the index, in the good
    // copy, and reads it.
    let s = process(&m, &clock);
    let w = branch(&s, "a");
    assert!(w.is_lazy());
    assert_eq!(w.get(&id).unwrap(), x);
    w.close().unwrap();
}

/// With only a bad copy, the index still names it (as the index of places of
/// a writer does): the object is in the store, and a read of it is Corrupt.
#[test]
fn with_only_a_bad_copy_the_index_names_it() {
    let _dog = watchdog("with_only_a_bad_copy_the_index_names_it", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let x = noise(600, 5);
    let id = object_id(&x);
    let s = process(&m, &clock);
    let w = branch(&s, "b");
    w.put(&x).unwrap();
    w.commit(id, 0, b"").unwrap();
    w.close().unwrap();
    let p = pack_of(&m, &id, &[]);
    record(&m, &id, p);
    let s = process(&m, &clock);
    gc(&s, &clock);
    assert_eq!(index_names(&s, &id), p);
}

/// Test (b): a lazy writer (opened through the store index) puts X, whose
/// index entry is a copy with a record of a bad copy (and damaged bytes, as
/// scrub found them): the put stores a new copy, and a read gives the right
/// bytes, in the same writer and after a new open.
#[test]
fn a_lazy_writer_stores_a_new_copy_of_a_recorded_bad_copy() {
    let _dog = watchdog("a_lazy_writer_stores_a_new_copy_of_a_recorded_bad_copy", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let x = noise(600, 7);
    let id = object_id(&x);
    let s = process(&m, &clock);
    let w = branch(&s, "b");
    let own = w.put(&noise(20_000, 8)).unwrap();
    w.put(&x).unwrap();
    w.flush().unwrap();
    let root = w.put_node(&node(&[own, id]), &[(own, 0), (id, 0)]).unwrap();
    w.commit(root, 1, b"").unwrap();
    w.close().unwrap();
    let p = pack_of(&m, &id, &[]);
    let s = process(&m, &clock);
    gc(&s, &clock);
    assert_eq!(index_names(&s, &id), p);
    // Scrub found the copy bad and wrote its record.
    let at = read_table(&*m, p).unwrap().entries.into_iter().find(|(i, _)| *i == id).unwrap().1;
    m.damage(p, u64::from(at.off));
    record(&m, &id, p);

    let s = process(&m, &clock);
    let w = branch(&s, "b");
    assert!(w.is_lazy(), "the writer opened through the store index");
    assert!(s.bad.has(&id, &p.key), "the open read the record");
    let before = pack_count(&m);
    assert_eq!(w.put(&x).unwrap(), id);
    w.flush().unwrap();
    assert_eq!(pack_count(&m), before + 1, "a new copy");
    assert_eq!(w.get(&id).unwrap(), x);
    let root = w.put_node(&node(&[own, id]), &[(own, 0), (id, 0)]).unwrap();
    w.commit(root, 1, b"").unwrap();
    w.close().unwrap();

    // A new open is lazy again. A put of X first: the delta of the commit
    // names the new copy, so the put stores nothing and the writer stays
    // lazy (no full refresh). Then a read gives X, still lazy.
    let s = process(&m, &clock);
    let w = branch(&s, "b");
    assert!(w.is_lazy());
    let count = pack_count(&m);
    w.put(&x).unwrap();
    w.flush().unwrap();
    assert_eq!(pack_count(&m), count, "no third copy");
    assert!(w.is_lazy(), "the put found the new copy through the index");
    assert_eq!(w.get(&id).unwrap(), x);
    assert!(w.is_lazy(), "the read found the new copy through the index");
    w.close().unwrap();
    // After a round, the index names the new copy.
    let s = process(&m, &clock);
    gc(&s, &clock);
    assert_ne!(index_names(&s, &id), p);
    let w = branch(&s, "b");
    assert_eq!(w.get(&id).unwrap(), x);
    w.close().unwrap();
}
