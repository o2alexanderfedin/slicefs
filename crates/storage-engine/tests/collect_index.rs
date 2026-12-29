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
use storage_engine::store_index::{IndexCfg, Probe, StoreIndex, delta_key, manifest_key, shard_of, write_delta};
use storage_engine::{
    Clock, CollectOptions, Collected, IndexBuild, Loc, ManualClock, ObjectId, Store, Tuning, WriterId, Writer, collect, read_table,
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

/// Values that run a hook after each LIST, and fail the next `fail` removes
/// of a manifest key.
struct Hooked {
    inner: Arc<dyn Values>,
    hook: Mutex<Option<Hook>>,
    fail: Mutex<u32>,
}

impl Values for Hooked {
    fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
        self.inner.get(space, key)
    }
    fn swap(&self, space: Space, key: &str, expected: Option<&Version>, new: &[u8]) -> storage::Result<Version> {
        self.inner.swap(space, key, expected, new)
    }
    fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
        let mut fail = self.fail.lock().unwrap();
        if space == Space::Index && key.starts_with("m-") && *fail > 0 {
            *fail -= 1;
            return Err(storage::StoreError::new(storage::ErrorKind::Io, "a fault of the test"));
        }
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
    s.values = Arc::new(Hooked { inner: p.store.values.clone(), hook: Mutex::new(Some(hook)), fail: Mutex::new(0) });
    s
}

/// `p.store` with values that fail the next `n` removes of a manifest key.
fn failing(p: &Packed, n: u32) -> Store {
    let mut s = p.store.clone();
    s.values = Arc::new(Hooked { inner: p.store.values.clone(), hook: Mutex::new(None), fail: Mutex::new(n) });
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
    // The tag writer writes the delta of its tag too (plan 57-09, D12).
    let (late, tag_deltas) = {
        let w = Writer::open(&p.store).unwrap();
        let ids: Vec<ObjectId> = (0..20).map(|k| w.put(&blob_bytes(10_000 + k, BLOB)).unwrap()).collect();
        let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
        let root = w.put_node(&node(&ids), &refs).unwrap();
        w.publish("late", root, 1, b"").unwrap();
        let n = w.delta_writes();
        w.close().unwrap();
        (ids, n)
    };
    assert_eq!(tag_deltas, 1);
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
    eprintln!("collect-index new_packs={} deltas={} round_two={two:?} round_one_objects={}", new.len(), deltas.len(), objects1.len());
    let extra = after.lock().unwrap().expect("the hook wrote a delta");
    assert_eq!(two.index, IndexBuild::Built, "{two:?}");
    let listed = deltas.len() as u64 + tag_deltas;
    assert_eq!(two.index_deltas, listed, "{two:?}");
    assert_eq!(two.index_merged, listed, "{two:?}");
    assert_eq!(two.index_deleted, listed + objects1.len() as u64, "{two:?}");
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

/// A round with a writer that renews on the clock while the round runs, so
/// that its lease (and its floor) stays (the pattern of
/// `collect_snapshots.rs`, #581).
fn round_beside(s: &Store, clock: &ManualClock, o: &CollectOptions, w: &Writer) -> Collected {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = AtomicBool::new(false);
    let ended = AtomicBool::new(false);
    let (ready, started) = mpsc::channel();
    std::thread::scope(|sc| {
        sc.spawn(|| {
            let _track = s.clock.track("renewer");
            ready.send(()).unwrap();
            while !stop.load(Ordering::SeqCst) {
                s.clock.sleep(Duration::from_secs(5));
                w.renew().unwrap();
            }
            ended.store(true, Ordering::SeqCst);
        });
        started.recv().unwrap();
        let done = round(s, clock, o);
        stop.store(true, Ordering::SeqCst);
        clock.advance_until(STEP, ROUND, || ended.load(Ordering::SeqCst));
        done
    })
}

/// A run object with one entry and no key: a writer wrote it and died
/// before its key (the floor rule of research 3.5).
fn orphan_run(p: &Packed, origin: Origin) -> SnapName {
    let pack = places(p)[&p.ids[0]];
    let mut e = entries_of(p, pack);
    e.truncate(1);
    let name = write_delta(&p.store, origin, e).unwrap().unwrap();
    p.store.values.remove(Space::Index, &delta_key(name)).unwrap();
    name
}

/// An index object that no key names is a snapshot object with no name: one
/// whose origin is below the floor of its writer (here: a writer with no
/// lease) is condemned and deleted after the grace; one above the floor of a
/// live writer stays, and goes when that writer has ended.
#[test]
fn an_index_object_that_no_key_names_follows_the_floor_rule() {
    let _dog = watchdog("an_index_object_that_no_key_names_follows_the_floor_rule", LIMIT);
    let (p, clock) = packed(20);
    let o = CollectOptions { grace: Duration::from_secs(30), ..low() };
    round(&p.store, &clock, &o);
    let w = Writer::open(&p.store).unwrap();
    let below = orphan_run(&p, origin(5));
    let above = orphan_run(&p, Origin { writer: w.id(), num: 1 << 40 });
    for _ in 0..2 {
        round_beside(&p.store, &clock, &o, &w);
        assert!(!has_snap(&p, below), "below the floor: condemned and deleted");
        assert!(has_snap(&p, above), "above the floor of a live writer: it stays");
    }
    w.close().unwrap();
    let done = round(&p.store, &clock, &o);
    assert!(!has_snap(&p, above), "its writer ended: it goes, {done:?}");
    assert_eq!((done.snaps_damaged, done.index_damaged), (0, 0), "{done:?}");
}

/// Research C6, R5: the index keys are not live names. A round during whose
/// step 8 delta keys appear (one after each LIST of the names) still dooms
/// the packs that it condemned. The control: a new tag in the same place
/// makes the round skip (#325), so the hook runs in the window of step 8.
#[test]
fn a_delta_key_made_during_step_8_does_not_stop_the_doom() {
    let _dog = watchdog("a_delta_key_made_during_step_8_does_not_stop_the_doom", LIMIT);
    for control in [false, true] {
        let (p, clock) = packed(20);
        let o = CollectOptions { grace: Duration::from_secs(30), ..low() };
        round(&p.store, &clock, &o);
        // A tag over 10 blobs, then the snapshot tag goes: 10 packs are dead.
        tag_over(&p, "half", &p.ids[..10]);
        p.store.delete_tag(&p.tag).unwrap();
        let (s, root) = (p.store.clone(), p.ids[0]);
        let mut n = 0u64;
        let hs = hooked(
            &p,
            Box::new(move |space, _| {
                if space != Space::Name {
                    return;
                }
                n += 1;
                match control {
                    false => {
                        let mut key = [0u8; 33];
                        key[0] = s.hasher.tag();
                        key[1..9].copy_from_slice(&n.to_le_bytes());
                        let name = SnapName { key: storage::PackKey(key), len: 100 };
                        s.values.swap(Space::Index, &delta_key(name), None, &[]).unwrap();
                    }
                    true => {
                        let w = Writer::open(&s).unwrap();
                        w.publish(&format!("x{n}"), root, 0, b"").unwrap();
                        w.close().unwrap();
                    }
                }
            }),
        );
        let done = round(&hs, &clock, &o);
        match control {
            false => {
                assert_eq!(done.skipped, 0, "delta keys are no live names: {done:?}");
                assert!(done.packs >= 10, "{done:?}");
            }
            true => assert_eq!((done.skipped, done.packs), (1, 0), "{done:?}"),
        }
    }
}

/// Research R7: on a store of more packs than `max_packs`, a round that
/// dooms nothing, finds a base and has no delta writes no new base, and one
/// with deltas below the limit neither. Each limit of D7 starts a rebuild on
/// its own: the bytes of the deltas, and their count.
#[test]
fn a_round_rebuilds_only_by_the_rule_of_d7() {
    let _dog = watchdog("a_round_rebuilds_only_by_the_rule_of_d7", LIMIT);
    let (p, clock) = packed(200);
    let o = CollectOptions { max_packs: 16, ..CollectOptions { index_build: true, ..CollectOptions::default() } };
    let first = round(&p.store, &clock, &o);
    assert_eq!(first.index, IndexBuild::Built, "{first:?}");
    let number = || StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap().number();
    let n1 = number();
    for _ in 0..2 {
        let c = round(&p.store, &clock, &o);
        assert_eq!((c.index, c.index_shards), (IndexBuild::Current, 0), "{c:?}");
        assert_eq!(number(), n1, "no new base");
    }
    // One delta of one entry: far below an eighth of the base, and 1 key.
    let pack = places(&p)[&p.ids[3]];
    let d = write_delta(&p.store, origin(1), entries_of(&p, pack)).unwrap().unwrap();
    let base: u64 = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap().manifest().shards.iter().filter_map(|s| s.run).map(|r| r.len).sum();
    assert!(d.len * 8 < base, "delta {} bytes, base {base}", d.len);
    let c = round(&p.store, &clock, &o);
    assert_eq!((c.index, c.index_deltas), (IndexBuild::BelowLimit, 1), "{c:?}");
    assert_eq!(number(), n1);
    assert!(has_key(&p, &delta_key(d)) && has_snap(&p, d), "a delta below the limit stays");
    // The bytes rule: one part in a million of the base.
    let bytes = CollectOptions { index_rebuild_part: 1_000_000, ..o.clone() };
    let c = round(&p.store, &clock, &bytes);
    assert_eq!((c.index, c.index_merged), (IndexBuild::Built, 1), "{c:?}");
    assert!(!has_key(&p, &delta_key(d)) && !has_snap(&p, d));
    // The key rule: one key.
    let d = write_delta(&p.store, origin(2), entries_of(&p, pack)).unwrap().unwrap();
    let keys = CollectOptions { index_rebuild_keys: 1, ..o.clone() };
    let c = round(&p.store, &clock, &keys);
    assert_eq!((c.index, c.index_merged), (IndexBuild::Built, 1), "{c:?}");
    assert!(!has_key(&p, &delta_key(d)));
    // The build is off: the round says so and builds nothing.
    let off = CollectOptions { index_build: false, ..o };
    assert_eq!(round(&p.store, &clock, &off).index, IndexBuild::Off);
}

/// Junk bytes under their own hash key in `snap/`: an object whose tail does
/// not read.
fn junk_object(p: &Packed, seed: u64) -> SnapName {
    let bytes = blob_bytes(seed, 3000);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("junk");
    std::fs::write(&path, &bytes).unwrap();
    let name = SnapName { key: storage::PackKey(storage_engine::key_of(p.store.hasher, &bytes).0), len: bytes.len() as u64 };
    p.store.packs.snap_write(name, &std::fs::File::open(&path).unwrap()).unwrap();
    name
}

/// A damaged index object that a rebuild finds is counted and kept, as a
/// damaged snapshot object is: its delta key goes (the base has the packs
/// from the pack list), and later rounds count it in `snaps_damaged`. A
/// manifest key whose value is of this version and does not read is counted
/// and removed by the rebuild. Keys that name objects that are no index
/// objects (the snapshot object of a live tag) never remove them. An older
/// manifest of an unknown version stops the build and every delete. A
/// manifest key of the last number leaves no number for a build.
#[test]
fn damaged_and_hostile_index_keys_remove_no_other_object() {
    let _dog = watchdog("damaged_and_hostile_index_keys_remove_no_other_object", LIMIT);
    let (p, clock) = packed(20);
    let o = CollectOptions { index_rebuild_keys: 1, ..low() };
    round(&p.store, &clock, &o);
    let top = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap().number();
    // A delta key that names junk, a delta key and an older manifest that
    // name the snapshot object of the live tag, and a damaged newest manifest.
    let junk = junk_object(&p, 77);
    p.store.values.swap(Space::Index, &delta_key(junk), None, &[]).unwrap();
    let snap = p.store.tag(&p.tag).unwrap().snap.expect("a snapshot tag");
    p.store.values.swap(Space::Index, &delta_key(snap), None, &[]).unwrap();
    let hostile = storage_engine::store_index::Manifest { bits: 0, shards: vec![storage_engine::store_index::Shard { run: Some(snap), filter: Some(snap) }] };
    p.store.values.swap(Space::Index, &manifest_key(0), None, &hostile.to_bytes()).unwrap_or_else(|_| {
        // Build 0 is there: replace it.
        let (_, v) = p.store.values.get(Space::Index, &manifest_key(0)).unwrap().unwrap();
        p.store.values.swap(Space::Index, &manifest_key(0), Some(&v), &hostile.to_bytes()).unwrap()
    });
    p.store.values.swap(Space::Index, &manifest_key(top + 1), None, &[1, 0]).unwrap();

    let c = round(&p.store, &clock, &o);
    assert_eq!(c.index, IndexBuild::Built, "the newest manifest does not read: no base, {c:?}");
    assert_eq!(c.index_damaged, 2, "the damaged manifest and the junk object: {c:?}");
    assert!(has_snap(&p, junk), "a damaged object stays");
    assert!(!has_key(&p, &delta_key(junk)) && !has_key(&p, &manifest_key(top + 1)), "their keys go");
    assert!(has_snap(&p, snap), "a key never removes the object of a live commit");
    assert!(p.store.tag(&p.tag).is_ok());
    let r = storage_engine::Reader::open_tag(&p.store, &p.tag, false).unwrap();
    assert!(storage_engine::conformance::read_all(&r).unwrap() > 0, "the tag reads whole");
    r.close().unwrap();
    // Later rounds: the junk object is a damaged snapshot object.
    let c = round(&p.store, &clock, &o);
    assert_eq!((c.snaps_damaged, c.index_damaged), (1, 0), "{c:?}");
    assert!(has_snap(&p, junk));

    // An older manifest of an unknown version: no build and no delete.
    let now = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    let named: Vec<SnapName> = now.manifest().objects().collect();
    p.store.values.swap(Space::Index, &manifest_key(1), None, &[9, 9, 9]).unwrap();
    let c = round(&p.store, &clock, &o);
    assert_eq!((c.index, c.index_deleted), (IndexBuild::Foreign, 0), "{c:?}");
    assert!(named.iter().all(|n| has_snap(&p, *n)) && has_key(&p, &manifest_key(1)));
    p.store.values.remove(Space::Index, &manifest_key(1)).unwrap();

    // A manifest key of the last number: no number is left.
    p.store.values.swap(Space::Index, &manifest_key(u64::MAX), None, &[1, 0]).unwrap();
    let c = round(&p.store, &clock, &o);
    assert_eq!(c.index, IndexBuild::NoNumber, "{c:?}");
    assert!(named.iter().all(|n| has_snap(&p, *n)), "no build, no delete");
}

/// A round whose index step fails after its manifest and before its deletes
/// (here: the remove of the older manifest key fails) leaves the older base;
/// the round counts the error and ends with Ok (WR-03). The next
/// round has a base and nothing to build, and still removes the older key
/// and its objects; the newest base stays.
#[test]
fn an_older_base_that_a_round_left_goes_in_the_next_round() {
    let _dog = watchdog("an_older_base_that_a_round_left_goes_in_the_next_round", LIMIT);
    let (p, clock) = packed(20);
    round(&p.store, &clock, &low());
    let old = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    let old_objects: Vec<SnapName> = old.manifest().objects().collect();
    assert!(!old_objects.is_empty());
    let forced = CollectOptions { index_rebuild_keys: 0, ..low() };
    let s = failing(&p, 1);
    let failed = round(&s, &clock, &forced);
    assert_eq!((failed.index, failed.index_errors), (IndexBuild::Built, 1), "the remove of the older manifest key failed: {failed:?}");
    let new = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert!(new.number() > old.number(), "the new manifest was written first");
    assert!(has_key(&p, &manifest_key(old.number())) && old_objects.iter().all(|o| has_snap(&p, *o)));
    let c = round(&p.store, &clock, &low());
    assert_eq!(c.index, IndexBuild::Current, "{c:?}");
    assert_eq!(c.index_deleted, old_objects.len() as u64, "{c:?}");
    assert!(!has_key(&p, &manifest_key(old.number())) && old_objects.iter().all(|o| !has_snap(&p, *o)));
    assert!(new.manifest().objects().all(|o| has_snap(&p, o)), "the newest base stays");
    let c = round(&p.store, &clock, &low());
    assert_eq!((c.index, c.index_deleted), (IndexBuild::Current, 0), "{c:?}");
}

/// Keys that name a gone object or an object that is no index object: a
/// rebuild removes the keys and no object. An object that no commit names
/// then has no name, and a later round collects it by the floor rule. A
/// manifest key that is removed between the LIST and the GET of a round is
/// no manifest.
#[test]
fn index_keys_of_gone_or_other_objects_remove_only_the_keys() {
    let _dog = watchdog("index_keys_of_gone_or_other_objects_remove_only_the_keys", LIMIT);
    let (p, clock) = packed(20);
    let o = CollectOptions { index_rebuild_keys: 1, ..low() };
    round(&p.store, &clock, &o);
    // A key of an object that is not there.
    let mut fake = [0u8; 33];
    fake[0] = p.store.hasher.tag();
    fake[1] = 0xab;
    let gone = SnapName { key: storage::PackKey(fake), len: 999 };
    p.store.values.swap(Space::Index, &delta_key(gone), None, &[]).unwrap();
    // A key of an ordinary snapshot object (role 0) of a writer with no
    // lease, that no commit names.
    let cfg = storage_engine::snapshot::SnapshotCfg { page_bytes: storage_engine::store_index::RUN_PAGE_BYTES, ..p.store.t.snapshot };
    let mut b = storage_engine::snapshot::SnapshotBuilder::new(&p.store.scratch, p.store.hasher, cfg, origin(7)).unwrap();
    let pack = places(&p)[&p.ids[2]];
    let (id, loc) = read_table(&*p.counting, pack).unwrap().entries[0];
    b.add_location(id, ObjectId(pack.key.0), pack.len, loc).unwrap();
    let spool = b.finish().unwrap();
    let plain = SnapName { key: storage::PackKey(spool.key.0), len: spool.len };
    p.store.packs.snap_write(plain, spool.file()).unwrap();
    p.store.values.swap(Space::Index, &delta_key(plain), None, &[]).unwrap();

    let c = round(&p.store, &clock, &o);
    assert_eq!((c.index, c.index_merged, c.index_damaged), (IndexBuild::Built, 2, 0), "{c:?}");
    assert!(!has_key(&p, &delta_key(gone)) && !has_key(&p, &delta_key(plain)), "both keys go");
    assert!(has_snap(&p, plain), "a key never removes an object that is no index object");
    let c = round(&p.store, &clock, &o);
    assert!(!has_snap(&p, plain) && c.snaps == 1, "with no key, the floor rule collects it: {c:?}");

    // A newer copy of the manifest under another key, removed right after
    // the LIST of the manifest keys.
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    let extra = manifest_key(ix.number() + 5);
    p.store.values.swap(Space::Index, &extra, None, &ix.manifest().to_bytes()).unwrap();
    let (s, k) = (p.store.clone(), extra.clone());
    let mut done = false;
    let hs = hooked(
        &p,
        Box::new(move |space, prefix| {
            if space == Space::Index && prefix == "m-" && !done {
                done = true;
                s.values.remove(Space::Index, &k).unwrap();
            }
        }),
    );
    let c = round(&hs, &clock, &o);
    assert_eq!((c.index, c.index_damaged), (IndexBuild::Current, 0), "the removed key is no manifest: {c:?}");
    assert!(!has_key(&p, &extra));
    assert!(ix.manifest().objects().all(|n| has_snap(&p, n)));
}

/// Plan 57-09 (57-08 finding): a round keeps the objects of at most
/// `index_keep_keys` delta keys by name, so a writer that floods keys does
/// not grow the RAM of a round. Here 8 deltas of a writer with no lease and
/// a cap of 5: the round says that its keep list was full, the objects of
/// the first 5 keys (in the order of the keys) stay, and those of the other
/// 3 follow the floor rule and go. With the default cap nothing more goes.
#[test]
fn a_flood_of_delta_keys_keeps_a_bounded_list() {
    let _dog = watchdog("a_flood_of_delta_keys_keeps_a_bounded_list", LIMIT);
    let (p, clock) = packed(200);
    round(&p.store, &clock, &low());
    let one = entries_of(&p, places(&p)[&p.ids[0]]);
    let mut names: Vec<SnapName> = (0..8).map(|k| write_delta(&p.store, origin(500 + k), one.clone()).unwrap().unwrap()).collect();
    names.sort_by_key(|n| delta_key(*n));
    // No rebuild: the key limit is high, and the deltas hold less bytes
    // than the base.
    let keep = CollectOptions { grace: Duration::from_secs(30), index_rebuild_keys: 1000, index_rebuild_part: 1, ..low() };
    let done = round(&p.store, &clock, &CollectOptions { index_keep_keys: 5, ..keep.clone() });
    assert_eq!(done.index, IndexBuild::BelowLimit, "{done:?}");
    assert!(done.index_keep_full, "{done:?}");
    for n in &names[..5] {
        assert!(has_snap(&p, *n), "a kept key keeps its object");
    }
    for n in &names[5..] {
        assert!(!has_snap(&p, *n), "past the cap: the floor rule, and its writer has no lease");
    }
    let done = round(&p.store, &clock, &keep);
    assert!(!done.index_keep_full, "{done:?}");
    assert!(names[..5].iter().all(|n| has_snap(&p, *n)));
}

/// Packs whose `snap_write` fails (a backend that refuses the objects of
/// the index build), and that pass each other call.
struct NoSnapWrites(Arc<dyn SharedPacks>);

impl SharedPacks for NoSnapWrites {
    fn max_pack(&self) -> u64 {
        self.0.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.0.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.0.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.0.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.0.each(f)
    }
    fn snap_write(&self, _name: SnapName, _from: &std::fs::File) -> storage::Result<()> {
        Err(storage::StoreError::new(storage::ErrorKind::Io, "a fault of the test"))
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.0.snap_read(name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.0.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.0.snap_remove(names)
    }
}

/// WR-03 of the phase 57 review: the store index is advisory, so an error of
/// its step does not fail the round. A round that dooms the packs of a
/// deleted tag and whose index build fails (each `snap_write` fails) still
/// deletes those packs, ends with Ok, says that its index step failed, and
/// keeps the old base. The next round on the good backend has no error.
#[test]
fn a_failed_index_step_does_not_stop_the_deletes_of_the_round() {
    let _dog = watchdog("a_failed_index_step_does_not_stop_the_deletes_of_the_round", LIMIT);
    let (p, clock) = packed(100);
    assert_eq!(round(&p.store, &clock, &low()).index, IndexBuild::Built);
    let before = packs(&p);
    let w = Writer::open(&p.store).unwrap();
    let ids: Vec<ObjectId> = (60_000..60_010u64).map(|k| w.put(&blob_bytes(k, BLOB)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.publish("ten", root, 1, b"").unwrap();
    w.close().unwrap();
    let ten: Vec<PackName> = packs(&p).difference(&before).copied().collect();
    assert!(ten.len() >= 10, "{} new packs", ten.len());
    let number = || StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap().number();
    let n1 = number();
    p.store.delete_tag("ten").unwrap();
    let mut bad = p.store.clone();
    bad.packs = Arc::new(NoSnapWrites(p.store.packs.clone()));
    let o = CollectOptions { grace: Duration::from_secs(60), ..low() };
    let c = round(&bad, &clock, &o);
    assert_eq!((c.index, c.index_errors), (IndexBuild::Failed, 1), "{c:?}");
    let left = packs(&p);
    assert!(ten.iter().all(|t| !left.contains(t)), "the doomed packs went in the same round: {c:?}");
    assert!(c.packs >= 10, "{c:?}");
    assert_eq!(number(), n1, "the old base stays");
    let c = round(&p.store, &clock, &low());
    assert_eq!(c.index_errors, 0, "{c:?}");
    assert!(number() >= n1);
}

/// WR-04 of the phase 57 review: with more than one shard, a pack of many
/// objects has objects in most shards, so the runs of the other shards name
/// it when the run of one shard is gone. The coverage count is then 0, but
/// the round must still build. Here 300 blobs in packs of many objects and a
/// base of 4 or more shards; the run of a shard whose packs all have objects
/// in other shards too is deleted. The next round builds a new base that
/// finds every blob of that shard, and the round after it builds nothing.
#[test]
fn a_lost_run_of_a_sharded_base_makes_the_next_round_rebuild() {
    let _dog = watchdog("a_lost_run_of_a_sharded_base_makes_the_next_round_rebuild", LIMIT);
    let (p, clock) = packed(1);
    let mut many = p.store.clone();
    many.t = Tuning::default();
    let w = Writer::open(&many).unwrap();
    let ids: Vec<ObjectId> = (61_000..61_300u64).map(|k| w.put(&blob_bytes(k, BLOB)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.publish("many", root, 1, b"").unwrap();
    w.close().unwrap();
    let o = CollectOptions { index_shard_bytes: 2048, ..low() };
    assert_eq!(round(&p.store, &clock, &o).index, IndexBuild::Built);
    let m = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap().manifest().clone();
    assert!(m.bits >= 2, "bits {}", m.bits);
    // The shards of the objects of each pack.
    let mut shards: BTreeMap<PackName, BTreeSet<usize>> = BTreeMap::new();
    for name in packs(&p) {
        let set = shards.entry(name).or_default();
        for (id, _) in read_table(&*p.counting, name).unwrap().entries {
            set.insert(shard_of(&id, m.bits));
        }
    }
    let s = (0..m.shards.len())
        .find(|s| m.shards[*s].run.is_some() && shards.values().all(|set| !set.contains(s) || set.len() >= 2))
        .expect("a shard whose packs all have objects in other shards");
    let lost: Vec<ObjectId> = ids.iter().copied().filter(|id| shard_of(id, m.bits) == s).collect();
    assert!(!lost.is_empty());
    p.store.packs.snap_remove(&[m.shards[s].run.unwrap()]).unwrap();
    let c = round(&p.store, &clock, &o);
    assert_eq!((c.index, c.index_lost_runs, c.index_uncovered), (IndexBuild::Built, 1, 0), "{c:?}");
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert!(lost.iter().all(|id| found(&ix, &p, id)), "the new base finds the blobs of the lost shard");
    let c = round(&p.store, &clock, &o);
    assert_eq!((c.index, c.index_lost_runs), (IndexBuild::Current, 0), "{c:?}");
}

/// WR-07 of the phase 57 review: a later build of manifest version 1 can
/// reuse an unchanged run in its next manifest. Here a newer manifest key
/// holds the same bytes as the base, so the older key and the newest one
/// name the same objects. The round removes the older key, keeps each
/// object that the newest manifest names, and the index still finds every
/// blob.
#[test]
fn an_object_that_the_newest_manifest_names_stays() {
    let _dog = watchdog("an_object_that_the_newest_manifest_names_stays", LIMIT);
    let (p, clock) = packed(30);
    assert_eq!(round(&p.store, &clock, &low()).index, IndexBuild::Built);
    let old = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    let shared: Vec<SnapName> = old.manifest().objects().collect();
    assert!(!shared.is_empty());
    let newer = old.number() + 1;
    p.store.values.swap(Space::Index, &manifest_key(newer), None, &old.manifest().to_bytes()).unwrap();
    let c = round(&p.store, &clock, &low());
    assert_eq!((c.index, c.index_deleted, c.index_errors), (IndexBuild::Current, 0, 0), "{c:?}");
    assert!(!has_key(&p, &manifest_key(old.number())), "the older key goes");
    assert!(shared.iter().all(|o| has_snap(&p, *o)), "the objects of the newest manifest stay");
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert_eq!(ix.number(), newer);
    assert!(p.ids.iter().all(|id| found(&ix, &p, id)), "the index finds every blob");
}

/// WR-08 of the phase 57 review: `usize::MAX` is a natural value for "no
/// cap" of the paged key lists (`CollectOptions::index_keep_keys`,
/// `Tuning::index_keys_max`). It must not overflow: a round keeps every
/// delta object, and an open of the index reads every delta.
#[test]
fn a_key_cap_of_usize_max_does_not_overflow() {
    let _dog = watchdog("a_key_cap_of_usize_max_does_not_overflow", LIMIT);
    let (p, clock) = packed(50);
    round(&p.store, &clock, &low());
    let one = entries_of(&p, places(&p)[&p.ids[0]]);
    let names: Vec<SnapName> = (0..3).map(|k| write_delta(&p.store, origin(700 + k), one.clone()).unwrap().unwrap()).collect();
    let keep = CollectOptions { index_rebuild_keys: 1000, index_rebuild_part: 1, index_keep_keys: usize::MAX, ..low() };
    let done = round(&p.store, &clock, &keep);
    assert_eq!(done.index, IndexBuild::BelowLimit, "{done:?}");
    assert!(!done.index_keep_full, "{done:?}");
    assert!(names.iter().all(|n| has_snap(&p, *n)), "each delta object stays");
    let cfg = IndexCfg { keys_max: usize::MAX, ..IndexCfg::default() };
    let ix = StoreIndex::open(&p.store, cfg).unwrap().expect("an index with no key cap");
    assert_eq!(ix.deltas(), 3);
}

/// D7, owner answer of 2026-12-20: a commit that lands between the LIST of
/// the delta keys of step 3 and the LIST of the packs has packs in the pack
/// list of the round and a delta key that step 3 did not list. The coverage
/// check lists the delta keys one more time, finds that delta, and builds
/// nothing. The delta key stays for a later merge.
#[test]
fn a_commit_between_the_key_list_and_the_pack_list_makes_no_build() {
    let _dog = watchdog("a_commit_between_the_key_list_and_the_pack_list_makes_no_build", LIMIT);
    let (p, clock) = packed(50);
    assert_eq!(round(&p.store, &clock, &low()).index, IndexBuild::Built);
    // The hook runs inside `round`, on the thread of the closure of
    // `ManualClock::drive`: the pump of `drive` moves the clock each time
    // that thread waits on the clock. An upload thread of the writer is not
    // a thread of the clock. So with background uploads, the flush of
    // `publish` waits on the clock for an upload of another thread, the pump
    // moves the clock in real time while that upload runs, and on a slow
    // machine the flush gives `Busy` at `slot_stall` with no fault of the
    // store (the 71-14 Linux run). With no background uploads, the writer
    // uploads each pack on the thread of the hook: the hook never waits on
    // the clock, and the clock does not move while it runs.
    let mut s = p.store.clone();
    s.t.background_uploads = false;
    let pump = clock.clone();
    let mut done = false;
    let hs = hooked(
        &p,
        Box::new(move |space, prefix| {
            if done || space != Space::Index || prefix != "d-" {
                return;
            }
            done = true;
            let stops = pump.stops();
            // A tag writer on an indexed store writes a delta at its tag.
            let w = Writer::open(&s).unwrap();
            assert!(w.writes_deltas());
            let ids: Vec<ObjectId> = (90_000..90_004u64).map(|k| w.put(&blob_bytes(k, BLOB)).unwrap()).collect();
            let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
            let root = w.put_node(&node(&ids), &refs).unwrap();
            w.publish("late", root, 1, b"").unwrap();
            assert_eq!(w.delta_writes(), 1);
            w.close().unwrap();
            assert_eq!(pump.stops(), stops, "the clock moved while the hook ran: the writer of the hook waited on the clock");
        }),
    );
    let c = round(&hs, &clock, &low());
    assert_eq!((c.index, c.index_deltas, c.index_uncovered), (IndexBuild::Current, 0, 0), "{c:?}");
    let keys = p.store.values.list(Space::Index, "d-", None, 100).unwrap();
    assert_eq!(keys.len(), 1, "the delta of the late tag stays: {keys:?}");
    // The next round lists that delta: below the limits (the bytes rule at
    // the whole base), and no build.
    let c = round(&p.store, &clock, &CollectOptions { index_rebuild_part: 1, ..low() });
    assert_eq!((c.index, c.index_deltas, c.index_uncovered), (IndexBuild::BelowLimit, 1, 0), "{c:?}");
}
