//! The advisory dedup map (OBJ-03, D-11): a lean writer reads no pack table
//! at its open. It gets a map from the location tables of the snapshot
//! objects that its caller gives. A small object in that map is not stored
//! again. A missing entry only stores a duplicate, never wrong bytes.
//!
//! Each test runs on the memory backend, on a `ManualClock` (or on the
//! simulator, which has its own time), and has a real-time watchdog.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{Listed, PackKey, PackName, SharedPacks, SnapName};
use storage_engine::conformance::model::{Shared, check_end, options};
use storage_engine::conformance::sim::{Fate, Host, Sim};
use storage_engine::conformance::{TestRefs, blob, node};
use storage_engine::dedup::{BaseLookup, ENTRY_BYTES, PACK_BYTES};
use storage_engine::snapshot::{Origin, SnapshotBuilder, SnapshotCfg, SnapshotReader};
use storage_engine::{Clock, Commit, DedupMap, ManualClock, ObjectId, Reader, Store, Tuning, Writer, WriterId, collect, read_table};

const LIMIT: Duration = Duration::from_secs(120);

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

/// The memory backend, with a count of the reads of pack tables (a read that
/// ends at the end of a pack), when `armed`.
struct Counting {
    m: Arc<MemShared>,
    armed: AtomicBool,
    table_reads: AtomicUsize,
}

impl Counting {
    fn new() -> Arc<Counting> {
        Arc::new(Counting { m: Arc::new(MemShared::new()), armed: AtomicBool::new(false), table_reads: AtomicUsize::new(0) })
    }

    fn arm(&self) {
        self.table_reads.store(0, Ordering::SeqCst);
        self.armed.store(true, Ordering::SeqCst);
    }

    fn tables(&self) -> usize {
        self.table_reads.load(Ordering::SeqCst)
    }
}

impl SharedPacks for Counting {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        if self.armed.load(Ordering::SeqCst) && off + buf.len() as u64 >= name.len {
            self.table_reads.fetch_add(1, Ordering::SeqCst);
        }
        self.m.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.m.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.m.each(f)
    }
    fn snap_write(&self, name: SnapName, from: &fs::File) -> storage::Result<()> {
        self.m.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.m.snap_read(name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.m.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.m.snap_remove(names)
    }
}

/// A store on `packs`, with the values of `m`, on `clock`.
fn store(packs: Arc<dyn SharedPacks>, m: &Arc<MemShared>, clock: &Arc<ManualClock>) -> Store {
    let mut s = Store::new(packs, m.clone(), std::env::temp_dir());
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s
}

/// Bytes that do not compress.
fn noise(n: u64, len: usize) -> Vec<u8> {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// The small objects of a test: 2 KiB each, below `small_object_max`.
fn small(n: u64) -> Vec<u8> {
    noise(n, 2 << 10)
}

/// Puts `objects` and one node (kind 1 of `TestRefs`) over them. Gives the
/// node.
fn put_tree(w: &Writer, objects: &[Vec<u8>]) -> ObjectId {
    let ids: Vec<ObjectId> = objects.iter().map(|o| w.put(o).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    w.put_node(&node(&ids), &refs).unwrap()
}

/// Publishes tag `tag` with a snapshot object over `objects`. Gives the
/// commit; its snapshot object is in `snap`.
fn publish_snapshot(s: &Store, tag: &str, objects: &[Vec<u8>]) -> Commit {
    let w = Writer::open(s).unwrap();
    let root = put_tree(&w, objects);
    let c = w.publish_with_snapshot(tag, root, 1, b"", &TestRefs).unwrap();
    w.close().unwrap();
    assert!(c.snap.is_some(), "the tag has a snapshot object");
    c
}

/// The packs whose table lists `id`.
fn packs_with(p: &dyn SharedPacks, id: &ObjectId) -> Vec<PackName> {
    let mut names = Vec::new();
    p.each(&mut |l: Listed| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    names.into_iter().filter(|n| read_table(p, *n).unwrap().entries.iter().any(|(e, _)| e == id)).collect()
}

/// A reader of a stored snapshot object.
fn open_snap<'a>(p: &'a dyn SharedPacks, s: &Store, name: SnapName) -> SnapshotReader<impl Fn(u64, &mut [u8]) -> storage_engine::Result<()> + 'a> {
    let read = move |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
        let n = p.snap_read(name, off, buf)?;
        assert_eq!(n, buf.len(), "a short read of a snapshot object");
        Ok(())
    };
    SnapshotReader::open(read, name.len, s.hasher).unwrap()
}

/// A real snapshot object with all nodes and locations of `from` except the
/// location of `cut` (built with the builder of plan 48-04). Gives its name.
fn without(p: &dyn SharedPacks, s: &Store, from: SnapName, cut: &ObjectId) -> SnapName {
    let r = open_snap(p, s, from);
    let dir = tempfile::tempdir().unwrap();
    let origin = Origin { writer: WriterId(0xdead), num: 1 };
    let mut b = SnapshotBuilder::new(dir.path(), s.hasher, SnapshotCfg::default(), origin).unwrap();
    let mut nodes = Vec::new();
    r.each_node_id(|id| nodes.push(*id)).unwrap();
    for id in nodes {
        let (kind, bytes) = r.node(&id).unwrap().expect("a node of the object");
        b.add_node(id, kind, &bytes).unwrap();
    }
    let mut locs = Vec::new();
    r.each_location(|id, loc| locs.push((*id, *loc))).unwrap();
    let before = locs.len();
    locs.retain(|(id, _)| id != cut);
    assert_eq!(locs.len() + 1, before, "the object had one location of the cut id");
    for (id, loc) in locs {
        let (key, len) = r.pack(loc.pack as u32).unwrap();
        b.add_location(id, key, len, loc).unwrap();
    }
    let spool = b.finish().unwrap();
    let name = SnapName { key: PackKey(spool.key.0), len: spool.len };
    p.snap_write(name, &fs::File::open(spool.path()).unwrap()).unwrap();
    name
}

/// D-11, OBJ-03 (tracer): (a) a lean writer with the map of S1 puts F again
/// and stores no second copy; (b) with the map of S1b (S1 with the location
/// of F cut) it stores a second copy, and a reader reads F's exact bytes.
#[test]
fn dedup_advisory() {
    let _dog = watchdog("dedup_advisory", LIMIT);
    let c = Counting::new();
    let clock = ManualClock::new();
    let s = store(c.clone(), &c.m, &clock);
    let objects: Vec<Vec<u8>> = (0..50).map(small).collect();
    let f = objects[7].clone();
    let f_id = s.object_id(&f);
    let s1 = publish_snapshot(&s, "s1", &objects);
    let s1_name = s1.snap.unwrap();
    let first = packs_with(&*c, &f_id);
    assert_eq!(first.len(), 1, "F is in one pack");

    // (a) A map hit: no second copy.
    c.arm();
    let lean = Writer::open_lean(&s, &[s1_name]).unwrap();
    assert_eq!(c.tables(), 0, "a lean writer reads no pack table at its open");
    assert_eq!(lean.put(&f).unwrap(), f_id);
    assert_eq!(c.tables(), 1, "the first hit in a pack reads the table of that pack, one time");
    let root = lean.put_node(&node(&[f_id]), &[(f_id, 0)]).unwrap();
    let a = lean.publish("a", root, 1, b"").unwrap();
    lean.close().unwrap();
    assert_eq!(packs_with(&*c, &f_id), first, "a map hit stores no second copy");
    assert!(storage_engine::pack_list::commit_pack_vec(&s, &a).unwrap().contains(&first[0]), "the commit keeps the pack of the hit");
    let r = Reader::open_tag(&s, "a", false).unwrap();
    assert_eq!(r.get(&f_id).unwrap(), f);
    r.close().unwrap();

    // (b) S1b: the location of F is cut, so F is stored again.
    let s1b = without(&*c, &s, s1_name, &f_id);
    let lean = Writer::open_lean(&s, &[s1b]).unwrap();
    assert_eq!(lean.put(&f).unwrap(), f_id);
    let root = lean.put_node(&node(&[f_id]), &[(f_id, 0)]).unwrap();
    lean.publish("b", root, 1, b"").unwrap();
    lean.close().unwrap();
    let now = packs_with(&*c, &f_id);
    assert_eq!(now.len(), 2, "a cut entry stores a duplicate of F");
    let r = Reader::open_tag(&s, "b", false).unwrap();
    assert_eq!(r.get(&f_id).unwrap(), f, "a reader reads F's exact bytes");
    r.close().unwrap();
}

/// The number of packs that list each id.
fn census(p: &dyn SharedPacks) -> HashMap<ObjectId, usize> {
    let mut names = Vec::new();
    p.each(&mut |l: Listed| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    let mut out = HashMap::new();
    for n in names {
        for (id, _) in read_table(p, n).unwrap().entries {
            *out.entry(id).or_insert(0) += 1;
        }
    }
    out
}

/// D-11, T-48-22: a map whose budget fits about 500 entries of 2,000 small
/// objects holds at most its budget and counts the dropped entries. A lean
/// writer that puts all 2,000 again finds each dropped entry in the base
/// snapshot (D-9 of Phase 49), so it stores no duplicate (each small pack
/// has one object, so the table of a hit pack adds no other object), and
/// every object reads back right.
#[test]
fn the_map_stays_in_its_budget() {
    let _dog = watchdog("the_map_stays_in_its_budget", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let mut s = store(m.clone(), &m, &clock);
    let budget = 500 * (ENTRY_BYTES + PACK_BYTES);
    s.t = Tuning { pack_objects: 1, dedup_map_bytes: budget, ..Tuning::default() };
    let objects: Vec<Vec<u8>> = (0..2_000).map(|n| small(1_000 + n)).collect();
    let ids: Vec<ObjectId> = objects.iter().map(|o| s.object_id(o)).collect();
    let s1 = publish_snapshot(&s, "s1", &objects);
    let name = s1.snap.unwrap();

    let map = DedupMap::build(&s, &[name], &s.t).unwrap();
    eprintln!(
        "map: {} entries, {} packs, {} dropped, {} of {budget} bytes ({ENTRY_BYTES} B an entry, {PACK_BYTES} B a pack)",
        map.len(),
        map.pack_count(),
        map.dropped(),
        map.bytes()
    );
    assert!(map.bytes() <= budget, "the map holds {} bytes, more than its budget {budget}", map.bytes());
    assert!((400..=500).contains(&map.len()), "about 500 entries, not {}", map.len());
    assert_eq!(map.len() as u64 + map.dropped(), 2_000, "each small object is an entry or is dropped");
    assert_eq!(map.unread(), 0);

    let lean = Writer::open_lean(&s, &[name]).unwrap();
    let root = put_tree(&lean, &objects);
    let found = lean.base_lookup().unwrap().found();
    lean.publish("again", root, 1, b"").unwrap();
    lean.close().unwrap();
    let copies = census(&*m);
    for id in &ids {
        assert_eq!(copies[id], 1, "a map entry and a dropped one store no copy");
    }
    // The root node is not small: only the base has it.
    assert_eq!(found, map.dropped() + 1, "the base lookup found the dropped entries and the root node");
    let r = Reader::open_tag(&s, "again", false).unwrap();
    for (id, o) in ids.iter().zip(&objects) {
        assert_eq!(&r.get(id).unwrap(), o, "every object reads back right");
    }
    r.close().unwrap();
}

/// One second of the simulator.
const SEC: Duration = Duration::from_secs(1);

/// D-10, D-11, T-48-21: the collector has condemned the pack of F (the tag
/// of S1 is deleted, and its doom waits). A lean writer that opens then sees
/// that in `gc/state`: its map hit into that pack is refused, it stores F
/// again, and its commit does not name the condemned pack.
#[test]
fn a_map_hit_into_a_condemned_pack_is_refused() {
    let _dog = watchdog("a_map_hit_into_a_condemned_pack_is_refused", LIMIT);
    // The collector lists the packs (step 3), condemns (step 6, a swap of
    // `gc/state`) and dooms (step 10, the next swap). The doom sleeps: until
    // then the packs are condemned.
    let (mut listed, mut swaps) = (false, 0);
    let sim = Sim::new(1, move |c, _| {
        if c.actor == 1 && c.op == "each" {
            listed = true;
        }
        if c.actor == 1 && listed && c.op == "swap" && c.key == "gc/state" {
            swaps += 1;
            if swaps == 2 {
                return Fate::Stall(60 * SEC);
            }
        }
        Fate::Go
    });
    let objects: Vec<Vec<u8>> = (0..8).map(blob).collect();
    let f = objects[3].clone();
    let (name, old, f_id) = {
        let s = storage_engine::conformance::model::store(&sim.outside());
        let c = publish_snapshot(&s, "s1", &objects);
        s.delete_tag("s1").unwrap();
        let f_id = s.object_id(&f);
        let old = packs_with(&*s.packs, &f_id);
        assert_eq!(old.len(), 1, "F is in one pack");
        (c.snap.unwrap(), old[0], f_id)
    };
    let f2 = f.clone();
    sim.run(vec![
        Box::new(move |h: Arc<Host>| {
            let s = storage_engine::conformance::model::store(&h);
            // The collector has condemned the packs of S1 by now.
            s.clock.sleep(10 * SEC);
            let lean = Writer::open_lean(&s, &[name]).unwrap();
            assert_eq!(lean.put(&f2).unwrap(), f_id);
            let root = lean.put_node(&node(&[f_id]), &[(f_id, 0)]).unwrap();
            let t = lean.publish("t", root, 1, b"").unwrap();
            lean.close().unwrap();
            assert!(!storage_engine::pack_list::commit_pack_vec(&s, &t).unwrap().contains(&old), "no hit on the condemned pack");
        }),
        Box::new(|h: Arc<Host>| {
            collect(&storage_engine::conformance::model::store(&h), &TestRefs, &options()).unwrap();
        }),
    ]);
    let wrong = check_end(&sim, &Shared::default());
    assert!(wrong.is_empty(), "{wrong:#?}");
    let s = storage_engine::conformance::model::store(&sim.outside());
    let now = packs_with(&*s.packs, &f_id);
    assert!(!now.is_empty() && !now.contains(&old), "F has a new copy, and the condemned pack is gone");
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(r.get(&f_id).unwrap(), f);
    r.close().unwrap();
}

/// D-10, D-11: the pack of a map hit is kept by the commit that used it.
/// After S1 is deleted, collector rounds may copy F out of that pack (the
/// pack has dead objects), and a reader of the new commit still reads F's
/// exact bytes.
#[test]
fn a_map_hit_keeps_its_pack() {
    let _dog = watchdog("a_map_hit_keeps_its_pack", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);
    let objects: Vec<Vec<u8>> = (0..50).map(|n| small(5_000 + n)).collect();
    let f = objects[11].clone();
    let f_id = s.object_id(&f);
    let s1 = publish_snapshot(&s, "s1", &objects);
    let old = packs_with(&*m, &f_id);

    let lean = Writer::open_lean(&s, &[s1.snap.unwrap()]).unwrap();
    assert_eq!(lean.put(&f).unwrap(), f_id);
    let root = lean.put_node(&node(&[f_id]), &[(f_id, 0)]).unwrap();
    let t = lean.publish("t", root, 1, b"").unwrap();
    lean.close().unwrap();
    assert!(storage_engine::pack_list::commit_pack_vec(&s, &t).unwrap().contains(&old[0]), "the commit names the pack of the hit");
    assert_eq!(packs_with(&*m, &f_id), old, "the hit stored no copy");

    s.delete_tag("s1").unwrap();
    for _ in 0..3 {
        collect(&s, &TestRefs, &options()).unwrap();
    }
    let now = packs_with(&*m, &f_id);
    eprintln!("F was in {} pack(s), is now in {} pack(s); moved: {}", old.len(), now.len(), !now.contains(&old[0]));
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(r.get(&f_id).unwrap(), f, "a reader of the new commit reads F's exact bytes");
    r.close().unwrap();
}

/// A7 for a lean writer: the pack of F is gone before the lean writer opens,
/// and `gc/state` does not name it (as after a whole round). The map still
/// names that pack. The read of the table at the first hit finds the pack
/// gone: no hit, F is stored again, and the new tag reads F.
#[test]
fn a_map_entry_of_a_gone_pack_gives_no_hit() {
    let _dog = watchdog("a_map_entry_of_a_gone_pack_gives_no_hit", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);
    let objects: Vec<Vec<u8>> = (0..20).map(|n| small(9_000 + n)).collect();
    let f = objects[4].clone();
    let f_id = s.object_id(&f);
    let s1 = publish_snapshot(&s, "s1", &objects);
    let name = s1.snap.unwrap();
    let old = packs_with(&*m, &f_id);
    assert_eq!(old.len(), 1, "F is in one pack");
    s.delete_tag("s1").unwrap();
    m.remove(&old).unwrap();
    assert!(packs_with(&*m, &f_id).is_empty(), "the pack of F is gone");
    let map = DedupMap::build(&s, &[name], &s.t).unwrap();
    assert_eq!(map.find(&f_id), Some(old[0]), "the map still names the gone pack");

    let lean = Writer::open_lean(&s, &[name]).unwrap();
    assert_eq!(lean.put(&f).unwrap(), f_id);
    let root = lean.put_node(&node(&[f_id]), &[(f_id, 0)]).unwrap();
    let t = lean.publish("t", root, 1, b"").unwrap();
    lean.close().unwrap();
    assert!(!storage_engine::pack_list::commit_pack_vec(&s, &t).unwrap().contains(&old[0]), "the commit does not name the gone pack");
    assert_eq!(packs_with(&*m, &f_id).len(), 1, "F is stored again");
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(r.get(&f_id).unwrap(), f);
    r.close().unwrap();
}

/// D-11: the map reads only the first `dedup_snapshots` objects of the list,
/// joins them (an id of two snapshots is one entry), and skips a snapshot
/// object that is gone (counted in `unread`).
#[test]
fn the_map_reads_the_first_snapshots_and_skips_a_gone_one() {
    let _dog = watchdog("the_map_reads_the_first_snapshots_and_skips_a_gone_one", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);
    let set = |r: std::ops::Range<u64>| -> Vec<Vec<u8>> { r.map(small).collect() };
    let id = |n: u64| s.object_id(&small(n));
    let s1 = publish_snapshot(&s, "s1", &set(0..10)).snap.unwrap();
    let s2 = publish_snapshot(&s, "s2", &set(5..15)).snap.unwrap();
    let s3 = publish_snapshot(&s, "s3", &set(20..25)).snap.unwrap();
    assert_eq!(s.t.dedup_snapshots, 2);

    let map = DedupMap::build(&s, &[s2, s1, s3], &s.t).unwrap();
    for n in 0..15 {
        assert!(map.find(&id(n)).is_some(), "object {n} of s1 or s2 is in the map");
    }
    for n in 20..25 {
        assert!(map.find(&id(n)).is_none(), "object {n} is only in s3, the third snapshot");
    }
    // 15 objects and the root nodes of s2 and s1 (small nodes are in the
    // location table too): an object of s1 and s2 is one entry.
    assert_eq!(map.len(), 15 + 2, "an object of s1 and s2 is one entry");
    assert_eq!((map.dropped(), map.unread()), (0, 0));

    let gone = SnapName { key: PackKey([7; storage::PACK_KEY]), len: 4096 };
    let map = DedupMap::build(&s, &[gone, s1], &s.t).unwrap();
    assert_eq!(map.unread(), 1, "the gone snapshot object is counted");
    assert_eq!(map.len(), 10 + 1, "the objects and the root node of s1 are there");
    for n in 0..10 {
        assert!(map.find(&id(n)).is_some(), "object {n} of s1 is in the map");
    }
}

// ── D-9 of Phase 49: the base lookup ─────────────────────────────────────────

/// Objects of the middle size (8 KiB, above `small_object_max`): the map
/// never has them, so only the base lookup finds them.
fn middle(n: u64) -> Vec<u8> {
    noise(n, 8 << 10)
}

/// A lean writer with `bases` puts `f` and publishes tag `tag` over it.
/// Gives the writer's counts of found lookups and unread bases, and the
/// commit.
fn lean_put(s: &Store, bases: &[SnapName], f: &[u8], tag: &str, between: impl FnOnce()) -> (u64, u64, Commit) {
    let lean = Writer::open_lean(s, bases).unwrap();
    between();
    let id = lean.put(f).unwrap();
    let b = lean.base_lookup().unwrap();
    let counts = (b.found(), b.unread());
    let root = lean.put_node(&node(&[id]), &[(id, 0)]).unwrap();
    let c = lean.publish(tag, root, 1, b"").unwrap();
    lean.close().unwrap();
    (counts.0, counts.1, c)
}

/// D-9 (T-49-36): a base snapshot object that is gone gives no entry, is
/// counted as unread, and gives no error: the writer stores a copy. Gone
/// before the open of the writer, and gone after the open of a base that is
/// read by ranges (no map: the first lookup reads its first page then).
#[test]
fn a_gone_base_gives_no_entry() {
    let _dog = watchdog("a_gone_base_gives_no_entry", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let mut s = store(m.clone(), &m, &clock);
    s.t = Tuning { dedup_map_bytes: 0, snapshot_whole_max: 0, ..Tuning::default() };
    let objects: Vec<Vec<u8>> = (0..2_000).map(middle).collect();
    let f = objects[42].clone();
    let f_id = s.object_id(&f);
    let name = publish_snapshot(&s, "s1", &objects).snap.unwrap();
    assert!(name.len > 64 << 10, "the base is longer than the first read of an open");
    assert_eq!(packs_with(&*m, &f_id).len(), 1);

    // The base is there: the lookup finds F, and no copy is stored.
    let (found, unread, _) = lean_put(&s, &[name], &f, "there", || {});
    assert_eq!((found, unread), (1, 0), "the base finds F");
    assert_eq!(packs_with(&*m, &f_id).len(), 1, "a base hit stores no copy");

    // Gone after the open of the writer.
    s.delete_tag("s1").unwrap();
    s.delete_tag("there").unwrap();
    let (found, unread, _) = lean_put(&s, &[name], &f, "after", || m.snap_remove(&[name]).unwrap());
    assert_eq!((found, unread), (0, 1), "a base gone after the open gives no entry and is counted");
    assert_eq!(packs_with(&*m, &f_id).len(), 2, "F is stored again");

    // Gone before the open of the writer.
    let (found, unread, _) = lean_put(&s, &[name], &f, "before", || {});
    assert_eq!((found, unread), (0, 1), "a base gone before the open gives no entry and is counted");
    assert_eq!(packs_with(&*m, &f_id).len(), 3, "F is stored again");
    for tag in ["after", "before"] {
        let r = Reader::open_tag(&s, tag, false).unwrap();
        assert_eq!(r.get(&f_id).unwrap(), f, "the tag {tag} reads F's exact bytes");
        r.close().unwrap();
    }
}

/// D-9, A7: the pack that the base names for F is gone before the writer
/// reads its table. The table read finds no pack: no hit, F is stored
/// again, the commit does not name the gone pack, and F reads back.
#[test]
fn a_base_hit_after_the_pack_is_gone_stores_a_copy() {
    let _dog = watchdog("a_base_hit_after_the_pack_is_gone_stores_a_copy", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let mut s = store(m.clone(), &m, &clock);
    s.t = Tuning { dedup_map_bytes: 0, ..Tuning::default() };
    let objects: Vec<Vec<u8>> = (0..20).map(|n| middle(100 + n)).collect();
    let f = objects[5].clone();
    let f_id = s.object_id(&f);
    let name = publish_snapshot(&s, "s1", &objects).snap.unwrap();
    let old = packs_with(&*m, &f_id);
    assert_eq!(old.len(), 1, "F is in one pack");
    s.delete_tag("s1").unwrap();
    m.remove(&old).unwrap();

    let (found, unread, t) = lean_put(&s, &[name], &f, "t", || {});
    assert_eq!((found, unread), (1, 0), "the base still names the gone pack");
    assert!(!storage_engine::pack_list::commit_pack_vec(&s, &t).unwrap().contains(&old[0]), "the commit does not name the gone pack");
    assert_eq!(packs_with(&*m, &f_id).len(), 1, "F is stored again");
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(r.get(&f_id).unwrap(), f);
    r.close().unwrap();
}

/// The base of plan 49-16: 200 location pages of `page` bytes (83 locations
/// of 49 bytes fit a page of 4 KiB) in 10 packs, so its dictionary is one
/// page. Gives the name of the object, its location count and its packs.
fn page_base(s: &Store, m: &MemShared, page: usize) -> (SnapName, u64, Vec<PackName>) {
    let count: u64 = 200 * (page / storage_engine::snapshot::LOC_ENTRY) as u64;
    let id = |n: u64| s.object_id(&n.to_le_bytes());
    let packs: Vec<PackName> = (0..10u8).map(|k| PackName { key: PackKey(s.object_id(&[k]).0), len: (1 << 20) + u64::from(k) }).collect();
    let dir = tempfile::tempdir().unwrap();
    let cfg = SnapshotCfg { page_bytes: page, ..SnapshotCfg::default() };
    let mut b = SnapshotBuilder::new(dir.path(), s.hasher, cfg, Origin { writer: WriterId(0xbeef), num: 1 }).unwrap();
    let root = b"a root".to_vec();
    b.add_node(s.object_id(&root), 0, &root).unwrap();
    for n in 0..count {
        let p = packs[(n % 10) as usize];
        let loc = storage_engine::Loc { pack: 0, off: (n % 1_000) as u32 * 10, stored: 10, raw: 10, kind: 0 };
        b.add_location(id(n), ObjectId(p.key.0), p.len, loc).unwrap();
    }
    let spool = b.finish().unwrap();
    let name = SnapName { key: PackKey(spool.key.0), len: spool.len };
    m.snap_write(name, &fs::File::open(spool.path()).unwrap()).unwrap();
    assert_eq!(open_snap(m, s, name).location_count(), count);
    (name, count, packs)
}

/// The lookups of plan 49-16: `n` numbers of a xorshift from a fixed seed,
/// each below `below`.
fn lookups(n: usize, below: u64) -> impl Iterator<Item = u64> {
    let mut x = 0x5eed_u64;
    (0..n).map(move |_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % below
    })
}

/// The reads of the 49-16 test with the FIFO page cache of plan 49-03
/// (measured before Phase 66).
const FIFO_READS: u64 = 11_816;

/// The reads of the dictionary page again in the mixed lookups of 49-16 with
/// the FIFO page cache (measured before Phase 66).
const FIFO_DICT_AGAIN: u32 = 1_965;

/// D-9 (T-49-37): a base of 200 location pages (pages of 4 KiB) and a page
/// cache of 4 pages. 10,000 random lookups (half of ids that the base has)
/// keep the cache at most 4 pages, and every found pack is right. SNAPC-02:
/// the LRU cache reads less than the FIFO cache did.
#[test]
fn the_page_cache_stays_in_its_budget() {
    let _dog = watchdog("the_page_cache_stays_in_its_budget", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let mut s = store(m.clone(), &m, &clock);
    let page = 4096;
    s.t = Tuning { snapshot_whole_max: 0, base_page_cache_bytes: 4 * page, ..Tuning::default() };
    let (name, count, packs) = page_base(&s, &m, page);
    let id = |n: u64| s.object_id(&n.to_le_bytes());

    let bases = BaseLookup::open(&s, &[name], &s.t).unwrap();
    let (mut found, mut most) = (0, 0);
    for n in lookups(10_000, 2 * count) {
        let want = (n < count).then(|| packs[(n % 10) as usize]);
        assert_eq!(bases.find(&id(n)).unwrap(), want, "object {n}");
        found += u64::from(want.is_some());
        most = most.max(bases.cache_bytes());
        assert!(bases.cache_bytes() <= 4 * page, "the cache holds {} bytes", bases.cache_bytes());
    }
    eprintln!("10,000 lookups: {found} found, {} reads of the base, cache peak {} of {} bytes", bases.reads(), bases.cache_peak(), 4 * page);
    assert_eq!(bases.found(), found);
    assert_eq!(bases.cache_peak(), most);
    assert!(most > 2 * page, "the cache is used: {most} bytes");
    assert_eq!(bases.unread(), 0);
    assert!(bases.reads() < FIFO_READS, "{} reads, FIFO made {FIFO_READS}", bases.reads());
}

/// SNAPC-02 (#573): in the base of plan 49-16 with a cache of 4 pages, the
/// dictionary page stays in the cache while lookups use it. The reads of the
/// base are counted for each offset.
#[test]
fn the_dictionary_page_stays_in_the_cache() {
    let _dog = watchdog("the_dictionary_page_stays_in_the_cache", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);
    let page = 4096;
    let (name, count, packs) = page_base(&s, &m, page);
    let id = |n: u64| s.object_id(&n.to_le_bytes());
    let reads: RefCell<Vec<u64>> = RefCell::new(Vec::new());
    let open = |cache: usize| {
        let read = |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
            reads.borrow_mut().push(off);
            assert_eq!(m.snap_read(name, off, buf)?, buf.len(), "a short read of a snapshot object");
            Ok(())
        };
        let r = SnapshotReader::open(read, name.len, s.hasher).unwrap();
        let r = if cache > 0 { r.with_cache(cache) } else { r };
        reads.borrow_mut().clear();
        r
    };

    // A found lookup with no cache reads its location page, then the
    // dictionary page.
    let r = open(0);
    r.location(&id(0)).unwrap().unwrap();
    let first = reads.borrow().clone();
    assert_eq!(first.len(), 2, "a location page and the dictionary page: {first:?}");
    let dict = first[1];
    drop(r);

    // Lookups that all use the dictionary page read it one time.
    let r = open(4 * page);
    for n in lookups(10_000, 2 * count).map(|n| n % count) {
        let (key, len, _) = r.location(&id(n)).unwrap().unwrap();
        assert_eq!(PackName { key: PackKey(key.0), len }, packs[(n % 10) as usize], "object {n}");
    }
    let all = reads.borrow().len();
    let at_dict = reads.borrow().iter().filter(|&&o| o == dict).count();
    eprintln!("10,000 found lookups: {all} reads, {at_dict} of the dictionary page");
    drop(r);

    // The mixed lookups of 49-16 (half not in the base). A lookup reads at
    // most one page other than the dictionary page, so the dictionary page
    // can only go after 3 lookups in a row that did not use it, and a 4th
    // page that the next found lookup reads.
    let r = open(4 * page);
    let (mut idle, mut found, mut again, mut too_soon) = (0, 0, 0, 0);
    for n in lookups(10_000, 2 * count) {
        let before = reads.borrow().len();
        let got = r.location(&id(n)).unwrap();
        assert_eq!(got.is_some(), n < count, "object {n}");
        if found > 0 && reads.borrow()[before..].contains(&dict) {
            again += 1;
            too_soon += u32::from(idle < 3);
        }
        match got {
            Some(_) => (idle, found) = (0, found + 1),
            None => idle += 1,
        }
    }
    let mixed = reads.borrow().len();
    let mixed_dict = reads.borrow().iter().filter(|&&o| o == dict).count();
    eprintln!("10,000 mixed lookups: {found} found, {mixed} reads, {mixed_dict} of the dictionary page ({again} again, {too_soon} after fewer than 3 lookups that did not use it)");
    assert_eq!(at_dict, 1, "found lookups read the dictionary page one time");
    assert_eq!(too_soon, 0, "the dictionary page is read again only after 3 lookups that did not use it");
    assert!(again < FIFO_DICT_AGAIN, "{again} reads of the dictionary page again, FIFO made {FIFO_DICT_AGAIN}");
}

/// D-9, D-10: objects of the large class (1 MiB and 16 MiB, each a pack of
/// its own) are found in the base: no copy is stored, and the commit names
/// their one-entry packs.
#[test]
fn a_base_finds_objects_of_every_size() {
    let _dog = watchdog("a_base_finds_objects_of_every_size", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let mut s = store(m.clone(), &m, &clock);
    s.t = Tuning::for_chunk_max(16 << 20);
    let objects = vec![small(1), middle(2), noise(3, 1 << 20), noise(4, 16 << 20)];
    let name = publish_snapshot(&s, "s1", &objects).snap.unwrap();
    let ids: Vec<ObjectId> = objects.iter().map(|o| s.object_id(o)).collect();
    let before: Vec<Vec<PackName>> = ids.iter().map(|id| packs_with(&*m, id)).collect();
    for (p, o) in before.iter().zip(&objects).skip(2) {
        assert_eq!(read_table(&*m, p[0]).unwrap().entries.len(), 1, "an object of {} bytes is a pack of its own", o.len());
    }

    let lean = Writer::open_lean(&s, &[name]).unwrap();
    let root = put_tree(&lean, &objects);
    // The small object is in the map; the others (and no root: it is new)
    // only in the base.
    assert_eq!(lean.base_lookup().unwrap().found(), 3, "the middle and the two large objects");
    let t = lean.publish("t", root, 1, b"").unwrap();
    lean.close().unwrap();
    let listed = storage_engine::pack_list::commit_pack_vec(&s, &t).unwrap();
    for (id, p) in ids.iter().zip(&before) {
        assert_eq!(&packs_with(&*m, id), p, "no copy of {id:?}");
        assert!(listed.contains(&p[0]), "the commit names the pack of {id:?}");
    }
}

/// D-9: the pack of a base hit is kept through collector rounds during the
/// life of the writer: the hit pack is saved in the lease, as for a map hit.
/// The base tag is deleted after the hit, so the round finds that pack dead.
#[test]
fn a_base_hit_keeps_its_pack_through_a_round() {
    let _dog = watchdog("a_base_hit_keeps_its_pack_through_a_round", LIMIT);
    let sim = Sim::new(1, |_, _| Fate::Go);
    // Small objects (the model store has small sizes); the writer has no
    // map, so only the base lookup finds F.
    let objects: Vec<Vec<u8>> = (0..8).map(|n| blob(700 + n)).collect();
    let f = objects[2].clone();
    let (name, f_id) = {
        let s = storage_engine::conformance::model::store(&sim.outside());
        (publish_snapshot(&s, "s1", &objects).snap.unwrap(), s.object_id(&f))
    };
    let f2 = f.clone();
    sim.run(vec![
        Box::new(move |h: Arc<Host>| {
            let mut s = storage_engine::conformance::model::store(&h);
            s.t.dedup_map_bytes = 0;
            let lean = Writer::open_lean(&s, &[name]).unwrap();
            assert_eq!(lean.put(&f2).unwrap(), f_id);
            assert_eq!(lean.base_lookup().unwrap().found(), 1, "a base hit");
            // Collector rounds run now.
            for _ in 0..120 {
                s.clock.sleep(SEC);
                lean.renew().unwrap();
            }
            let root = lean.put_node(&node(&[f_id]), &[(f_id, 0)]).unwrap();
            lean.publish("t", root, 1, b"").unwrap();
            lean.close().unwrap();
        }),
        Box::new(|h: Arc<Host>| {
            let s = storage_engine::conformance::model::store(&h);
            s.clock.sleep(5 * SEC);
            s.delete_tag("s1").unwrap();
            for _ in 0..2 {
                collect(&s, &TestRefs, &options()).unwrap();
            }
        }),
    ]);
    let wrong = check_end(&sim, &Shared::default());
    assert!(wrong.is_empty(), "{wrong:#?}");
    let s = storage_engine::conformance::model::store(&sim.outside());
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(r.get(&f_id).unwrap(), f, "a reader of the new commit reads F's exact bytes");
    r.close().unwrap();
}
