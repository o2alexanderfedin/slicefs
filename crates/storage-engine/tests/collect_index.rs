//! The collector and the store index (#709, D7, D8): a round lists the index
//! keys before the packs, rebuilds the base by the rule of D7, writes the
//! manifest last and only then deletes the deltas that it merged and the
//! older bases. An index object is kept and pins no pack, the index keys are
//! not live names, and an index object that no key names follows the floor
//! rule of snapshot objects.
//!
//! Each test runs on the memory backend and on a `ManualClock`: no test waits
//! for real time. Each has a real-time watchdog.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use storage::{PackName, SharedPacks, SnapName, Space, Values, Version};
use storage_engine::conformance::counting::{Packed, blob_bytes, store_with_packs};
use storage_engine::conformance::{TestRefs, node};
use storage_engine::store_index::{IndexCfg, Probe, StoreIndex, delta_key, manifest_key, write_delta};
use storage_engine::{
    Clock, CollectOptions, Collected, IndexBuild, Loc, ManualClock, ObjectId, Store, WriterId, Writer, collect, read_table,
};
use storage_engine::snapshot::Origin;

const LIMIT: Duration = Duration::from_secs(120);
const STEP: Duration = Duration::from_secs(1);
const ROUND: Duration = Duration::from_secs(3600);
/// The size of a blob of `store_with_packs`.
const BLOB: usize = 2 << 10;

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

/// The options of a round with the index build on and low rebuild limits.
fn low() -> CollectOptions {
    CollectOptions { index_build: true, index_rebuild_keys: 4, ..CollectOptions::default() }
}

fn round(s: &Store, clock: &ManualClock, o: &CollectOptions) -> Collected {
    clock.drive(STEP, ROUND, || collect(s, &TestRefs, o).unwrap())
}

/// A hook that runs after each LIST of the values, with the space and the
/// prefix of the LIST.
type Hook = Box<dyn FnMut(Space, &str) + Send>;

/// Values that run a hook after each LIST.
struct Hooked {
    inner: Arc<dyn Values>,
    hook: Mutex<Option<Hook>>,
}

impl Values for Hooked {
    fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
        self.inner.get(space, key)
    }
    fn swap(&self, space: Space, key: &str, expected: Option<&Version>, new: &[u8]) -> storage::Result<Version> {
        self.inner.swap(space, key, expected, new)
    }
    fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
        self.inner.remove(space, key)
    }
    fn remove_if(&self, space: Space, key: &str, version: &Version) -> storage::Result<()> {
        self.inner.remove_if(space, key, version)
    }
    fn list(&self, space: Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
        let got = self.inner.list(space, prefix, after, limit)?;
        if let Some(h) = self.hook.lock().unwrap().as_mut() {
            h(space, prefix);
        }
        Ok(got)
    }
}

/// `p.store` with values that run `hook` after each LIST. The hook works on
/// `p.store`, which has no hook.
fn hooked(p: &Packed, hook: Hook) -> Store {
    let mut s = p.store.clone();
    s.values = Arc::new(Hooked { inner: p.store.values.clone(), hook: Mutex::new(Some(hook)) });
    s
}

/// The listed packs.
fn packs(p: &Packed) -> BTreeSet<PackName> {
    let mut out = BTreeSet::new();
    p.counting
        .each(&mut |l| {
            out.insert(l.name);
            Ok(())
        })
        .unwrap();
    out
}

/// The pack of each object, from the tables of all packs.
fn places(p: &Packed) -> BTreeMap<ObjectId, PackName> {
    let mut out = BTreeMap::new();
    for name in packs(p) {
        for (id, _) in read_table(&*p.counting, name).unwrap().entries {
            out.insert(id, name);
        }
    }
    out
}

/// The entries of `pack`, for a delta.
fn entries_of(p: &Packed, pack: PackName) -> Vec<(ObjectId, PackName, Loc)> {
    let mut e: Vec<(ObjectId, PackName, Loc)> =
        read_table(&*p.counting, pack).unwrap().entries.into_iter().map(|(id, l)| (id, pack, l)).collect();
    e.sort_by_key(|x| x.0);
    e
}

/// An origin of a writer that has no lease.
fn origin(num: u64) -> Origin {
    Origin { writer: WriterId(0x5eed), num }
}

fn has_snap(p: &Packed, n: SnapName) -> bool {
    let mut b = [0u8; 4];
    p.store.packs.snap_read(n, 0, &mut b).is_ok()
}

fn has_key(p: &Packed, key: &str) -> bool {
    p.store.values.get(Space::Index, key).unwrap().is_some()
}

/// Publishes the tag `name` over a node of `ids` (the objects are there).
fn tag_over(p: &Packed, name: &str, ids: &[ObjectId]) -> ObjectId {
    let w = Writer::open(&p.store).unwrap();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(ids), &refs).unwrap();
    w.publish(name, root, 1, b"").unwrap();
    w.close().unwrap();
    root
}

/// The base finds `id` in a pack that has it.
fn found(ix: &StoreIndex, p: &Packed, id: &ObjectId) -> bool {
    match ix.lookup(id).unwrap() {
        Probe::Found(pack, _) => read_table(&*p.counting, pack).is_ok_and(|t| t.entries.iter().any(|(i, _)| i == id)),
        _ => false,
    }
}

/// The tracer of plan 57-08. Round 1 builds the base of 200 one-entry packs.
/// A tag writer adds 20 packs, and a delta is written for each new pack;
/// with low limits, round 2 rebuilds: the new base finds all 220 blobs, the
/// merged delta keys and objects and the objects of round 1 are gone, and a
/// delta that was written after the key list of round 2 stays. Then the tag
/// that keeps 10 of the 200 packs goes: although the base names those packs,
/// the next round condemns and dooms them after the grace.
#[test]
fn gc_merges_deltas_and_an_index_run_pins_no_pack() {
    let _dog = watchdog("gc_merges_deltas_and_an_index_run_pins_no_pack", LIMIT);
    let (p, clock) = packed(200);
    let blobs: Vec<ObjectId> = p.ids[..200].to_vec();
    // Two plain tags: `ten` keeps 10 packs, `rest` the other 190. The
    // snapshot tag of the store goes: round 1 dooms its node pack.
    tag_over(&p, "ten", &blobs[..10]);
    tag_over(&p, "rest", &blobs[10..]);
    p.store.delete_tag(&p.tag).unwrap();

    let one = round(&p.store, &clock, &low());
    assert_eq!(one.index, IndexBuild::Built, "no base: round 1 builds, {one:?}");
    let ix1 = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().expect("a base");
    let objects1: Vec<SnapName> = ix1.manifest().objects().collect();
    assert!(blobs.iter().all(|id| found(&ix1, &p, id)), "the base finds the 200 blobs");

    // 20 new one-entry packs, and a delta for each new pack.
    let before = packs(&p);
    let late: Vec<ObjectId> = {
        let w = Writer::open(&p.store).unwrap();
        let ids: Vec<ObjectId> = (0..20).map(|k| w.put(&blob_bytes(10_000 + k, BLOB)).unwrap()).collect();
        let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
        let root = w.put_node(&node(&ids), &refs).unwrap();
        w.publish("late", root, 1, b"").unwrap();
        w.close().unwrap();
        ids
    };
    let new: Vec<PackName> = packs(&p).difference(&before).copied().collect();
    assert!(new.len() >= 20, "{} new packs", new.len());
    let mut deltas = Vec::new();
    for (k, pack) in new.iter().enumerate() {
        let name = write_delta(&p.store, origin(100 + k as u64), entries_of(&p, *pack)).unwrap().unwrap();
        deltas.push(name);
    }

    // A delta that comes after the key list of round 2 (after the first LIST
    // of the delta keys): the round does not merge it.
    let extra_pack = new[0];
    let after = Arc::new(Mutex::new(None));
    let (s, a) = (p.store.clone(), after.clone());
    let mut done = false;
    let hs = hooked(
        &p,
        Box::new(move |space, prefix| {
            if space == Space::Index && prefix == "d-" && !done {
                done = true;
                let mut e = entries_of_store(&s, extra_pack);
                e.sort_by_key(|x| x.0);
                *a.lock().unwrap() = write_delta(&s, origin(999), e).unwrap();
            }
        }),
    );
    let two = round(&hs, &clock, &low());
    let extra = after.lock().unwrap().expect("the hook wrote a delta");
    assert_eq!(two.index, IndexBuild::Built, "{two:?}");
    assert_eq!(two.index_deltas, deltas.len() as u64, "{two:?}");
    assert_eq!(two.index_merged, deltas.len() as u64, "{two:?}");
    assert_eq!(two.index_deleted, (deltas.len() + objects1.len()) as u64, "{two:?}");
    assert_eq!(two.index_damaged, 0);
    let ix2 = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().expect("a base");
    assert!(ix2.number() > ix1.number());
    assert!(blobs.iter().chain(&late).all(|id| found(&ix2, &p, id)), "the new base finds all 220 blobs");
    for d in &deltas {
        assert!(!has_key(&p, &delta_key(*d)) && !has_snap(&p, *d), "a merged delta goes, key and object");
    }
    assert!(!has_key(&p, &manifest_key(ix1.number())), "the manifest of round 1 goes");
    assert!(objects1.iter().all(|o| !has_snap(&p, *o)), "and its objects");
    assert!(ix2.manifest().objects().all(|o| has_snap(&p, o)), "the new base stays");
    assert!(has_key(&p, &delta_key(extra)) && has_snap(&p, extra), "a delta after the key list stays");

    // The tag of 10 packs goes. The base still names them; a round with a
    // grace condemns and dooms them.
    let ten: BTreeSet<PackName> = {
        let at = places(&p);
        blobs[..10].iter().map(|id| at[id]).collect()
    };
    assert!(blobs[..10].iter().all(|id| found(&ix2, &p, id)));
    p.store.delete_tag("ten").unwrap();
    let o = CollectOptions { grace: Duration::from_secs(60), ..low() };
    let three = round(&p.store, &clock, &o);
    let left = packs(&p);
    assert!(ten.iter().all(|t| !left.contains(t)), "a pack that only the index names is doomed: {three:?}");
    assert!(three.packs >= 10, "{three:?}");
    assert_eq!(three.index, IndexBuild::Built, "a round that doomed packs rebuilds: {three:?}");
    let ix3 = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().expect("a base");
    assert!(blobs[..10].iter().all(|id| !found(&ix3, &p, id)), "the new base names no doomed pack");
    assert!(blobs[10..].iter().chain(&late).all(|id| found(&ix3, &p, id)));
}

/// The entries of `pack` of the store `s`, for a delta.
fn entries_of_store(s: &Store, pack: PackName) -> Vec<(ObjectId, PackName, Loc)> {
    read_table(&*s.packs, pack).unwrap().entries.into_iter().map(|(id, l)| (id, pack, l)).collect()
}
