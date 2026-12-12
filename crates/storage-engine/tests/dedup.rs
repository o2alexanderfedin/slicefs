//! The advisory dedup map (OBJ-03, D-11): a lean writer reads no pack table
//! at its open. It gets a map from the location tables of the snapshot
//! objects that its caller gives. A small object in that map is not stored
//! again. A missing entry only stores a duplicate, never wrong bytes.
//!
//! Each test runs on the memory backend, on a `ManualClock` (or on the
//! simulator, which has its own time), and has a real-time watchdog.

use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{Listed, PackKey, PackName, SharedPacks, SnapName};
use storage_engine::conformance::{TestRefs, node};
use storage_engine::snapshot::{Origin, SnapshotBuilder, SnapshotCfg, SnapshotReader};
use storage_engine::{Clock, Commit, ManualClock, ObjectId, Reader, Store, Writer, WriterId, read_table};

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
    assert!(a.packs.contains(&first[0]), "the commit keeps the pack of the hit");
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
