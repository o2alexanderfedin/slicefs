//! One snapshot metadata object per published snapshot (OBJ-02, D-09, D-10,
//! D-16): a tag published with a snapshot gets one object with all tree nodes
//! of its commit and the location table, and a reader of the tag reads from
//! that object and reads no pack table.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, OnceLock, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{Listed, PackKey, PackName, SharedPacks, SnapName, Space};
use storage_engine::build::{BuildRefs, DIR, get_dir, put_dir};
use storage_engine::conformance::model;
use storage_engine::conformance::sim::{Fate, Host, Sim};
use storage_engine::conformance::{Rng, TestRefs, blob, move_pack, node, put_tree, read_all, shape};
use storage_engine::snap_make;
use storage_engine::snapshot::{Origin, ROLE_SNAP, SnapshotCfg, SnapshotReader};
use storage_engine::{Clock, CollectOptions, Collected, ManualClock, ObjectId, Reader, Store, Take, Tuning, Writer, WriterId, collect};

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
/// ends at the end of a pack) and of snapshot objects, when `armed`.
struct Counting {
    m: Arc<MemShared>,
    armed: AtomicBool,
    table_reads: AtomicUsize,
    snap_reads: AtomicUsize,
}

impl Counting {
    fn new() -> Arc<Counting> {
        Arc::new(Counting {
            m: Arc::new(MemShared::new()),
            armed: AtomicBool::new(false),
            table_reads: AtomicUsize::new(0),
            snap_reads: AtomicUsize::new(0),
        })
    }

    fn arm(&self) {
        self.table_reads.store(0, Ordering::SeqCst);
        self.snap_reads.store(0, Ordering::SeqCst);
        self.armed.store(true, Ordering::SeqCst);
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
        if self.armed.load(Ordering::SeqCst) {
            self.snap_reads.fetch_add(1, Ordering::SeqCst);
        }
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

/// A folder of `small` small files in folders of 50, and `large` files of
/// 3 MiB.
fn make_tree(dir: &Path, small: u64, large: u64) {
    for n in 0..small {
        let sub = dir.join(format!("d{}", n / 50));
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join(format!("f{n}")), noise(n, 100 + (n as usize * 37) % 3000)).unwrap();
    }
    for n in 0..large {
        fs::write(dir.join(format!("large{n}")), noise(10_000 + n, 3 << 20)).unwrap();
    }
}

/// The files below `dir`, as (path, bytes), in order.
fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().display().to_string();
                out.push((rel, fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// The snapshot objects of the store.
/// The snapshot objects of the store: the objects of the snap/ key space
/// with role 0 (a pack-list object of a commit has role 1 or 2, D-10).
fn snaps(p: &dyn SharedPacks) -> Vec<SnapName> {
    let mut out = Vec::new();
    p.snap_each(&mut |n| {
        out.push(n);
        Ok(())
    })
    .unwrap();
    let role = |name: SnapName| {
        let read = |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
            p.snap_read(name, off, buf)?;
            Ok(())
        };
        SnapshotReader::open(read, name.len, object_core::hash::DEFAULT_HASHER).unwrap().role()
    };
    out.retain(|n| role(*n) == ROLE_SNAP);
    out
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

/// The packs of the dictionary of an object, in its order.
fn dictionary<R: Fn(u64, &mut [u8]) -> storage_engine::Result<()>>(r: &SnapshotReader<R>) -> Vec<PackName> {
    let mut out = Vec::new();
    r.packs(|_, key, len| out.push(PackName { key: PackKey(key.0), len })).unwrap();
    out
}

/// Writes the tree of a commit to a new folder below `to` and gives its files.
fn read_back(r: &Reader, to: &Path) -> Vec<(String, Vec<u8>)> {
    let out = to.join("out");
    get_dir(r, &r.commit().root, &out, 4).unwrap();
    files(&out)
}

/// D-09, OBJ-02: a tag published with a snapshot has one object, and a reader
/// of the tag reads every file from it with no read of a pack table.
#[test]
fn a_tag_reader_reads_from_the_snapshot_object() {
    let _dog = watchdog("a_tag_reader_reads_from_the_snapshot_object", LIMIT);
    let src = tempfile::tempdir().unwrap();
    make_tree(src.path(), 300, 2);
    let want = files(src.path());
    let c = Counting::new();
    let clock = ManualClock::new();
    let s = store(c.clone(), &c.m, &clock);

    let w = Writer::open(&s).unwrap();
    let root = put_dir(&w, src.path()).unwrap();
    let tag = w.publish_with_snapshot("t", root, DIR, b"", &BuildRefs).unwrap();
    w.close().unwrap();

    let name = tag.snap.expect("the tag has a snapshot object");
    assert_eq!(snaps(&*c), vec![name], "one snapshot object, at the key of the commit");
    let object = open_snap(&*c, &s, name);
    assert_eq!(storage_engine::pack_list::commit_pack_vec(&s, &tag).unwrap(), dictionary(&object), "the packs of the commit are the dictionary of the object");
    assert!(object.node_count() > 300, "{} nodes", object.node_count());
    assert!(object.location_count() > object.node_count(), "the locations have nodes and data");
    assert_eq!(s.tag("t").unwrap(), tag);

    c.arm();
    let r = Reader::open_tag(&s, "t", true).unwrap();
    let out = tempfile::tempdir().unwrap();
    let got = read_back(&r, out.path());
    r.close().unwrap();
    assert_eq!(got.len(), want.len());
    assert!(got == want, "the files read back the same");
    let (tables, snap_reads) = (c.table_reads.load(Ordering::SeqCst), c.snap_reads.load(Ordering::SeqCst));
    eprintln!("reads: {tables} of pack tables, {snap_reads} of the snapshot object");
    assert_eq!(tables, 0, "a reader of a snapshot commit reads no pack table");
    assert!(snap_reads >= 1, "the reader read the snapshot object");
}

/// D-16: a commit of a branch and a plain publish get no snapshot object.
#[test]
fn a_branch_commit_has_no_snapshot_object() {
    let _dog = watchdog("a_branch_commit_has_no_snapshot_object", LIMIT);
    let src = tempfile::tempdir().unwrap();
    make_tree(src.path(), 40, 0);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);

    let b = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = put_dir(&b, src.path()).unwrap();
    let head = b.commit(root, DIR, b"").unwrap();
    b.close().unwrap();
    assert_eq!(head.snap, None);

    let w = Writer::open(&s).unwrap();
    let root = put_dir(&w, src.path()).unwrap();
    let tag = w.publish("plain", root, DIR, b"").unwrap();
    w.close().unwrap();
    assert_eq!(tag.snap, None);
    assert!(snaps(&*m).is_empty(), "no snapshot object");
}

/// The memory backend, where each read of a snapshot object gives one byte
/// changed at `at`.
struct Flip {
    m: Arc<MemShared>,
    at: u64,
    /// Changes the byte in this many reads (that hold it), then no more.
    times: AtomicUsize,
}

impl SharedPacks for Flip {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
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
        let n = self.m.snap_read(name, off, buf)?;
        if (off..off + n as u64).contains(&self.at) && take_one(&self.times) {
            buf[(self.at - off) as usize] ^= 0x5a;
        }
        Ok(n)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.m.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.m.snap_remove(names)
    }
}

/// Takes one from `times` if it is above zero, with no lock. (`fetch_update`
/// is deprecated on the pinned toolchain, and `try_update` is not on older
/// toolchains, so this is a plain compare-exchange loop.)
fn take_one(times: &AtomicUsize) -> bool {
    let mut t = times.load(Ordering::SeqCst);
    while t > 0 {
        match times.compare_exchange(t, t - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(now) => t = now,
        }
    }
    false
}

/// T-48-17: a changed byte in a node page of the stored object makes the read
/// of a node of that page `Corrupt`, never other bytes; one wrong read alone
/// is no damage. (A node whose bytes
/// do not match its id in a well-made object: the unit test
/// `snap_make::tests::a_bad_node_in_the_object_is_damaged`.)
#[test]
fn a_bad_node_in_the_object_is_damaged() {
    let _dog = watchdog("a_bad_node_in_the_object_is_damaged", LIMIT);
    let src = tempfile::tempdir().unwrap();
    make_tree(src.path(), 5, 0);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);
    let w = Writer::open(&s).unwrap();
    let root = put_dir(&w, src.path()).unwrap();
    w.publish_with_snapshot("t", root, DIR, b"", &BuildRefs).unwrap();
    w.close().unwrap();

    // The first node page starts after the head of 64 bytes.
    let bad = store(Arc::new(Flip { m: m.clone(), at: 64 + 40, times: AtomicUsize::new(usize::MAX) }), &m, &clock);
    let r = Reader::open_tag(&bad, "t", false).unwrap();
    match r.get(&root) {
        Err(storage_engine::Error::Corrupt(_)) => {}
        other => panic!("a changed node page gives Corrupt, not {:?}", other.map(|b| b.len())),
    }
    // One wrong read is no damage: the reader reads the object again.
    let once = store(Arc::new(Flip { m: m.clone(), at: 64 + 40, times: AtomicUsize::new(1) }), &m, &clock);
    let r = Reader::open_tag(&once, "t", false).unwrap();
    let good = Reader::open_tag(&s, "t", false).unwrap().get(&root).unwrap();
    assert_eq!(r.get(&root).unwrap(), good, "one wrong read gives the right bytes");
}

/// D-01, D-10: a pack of the location table that was moved is found through
/// its moved/ record. The collector does not move a pack of a live snapshot
/// (O1, plan 48-12), so a test seam moves it: it writes a copy under another
/// key and a moved/ record, and removes the pack. The collector then walks the
/// tag (its packs are not all there), so the objects of the copy stay live
/// over rounds.
#[test]
fn a_moved_pack_is_found_through_its_record() {
    let _dog = watchdog("a_moved_pack_is_found_through_its_record", LIMIT);
    let src = tempfile::tempdir().unwrap();
    make_tree(src.path(), 120, 0);
    let want = files(src.path());
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);

    let b = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    // Dead objects in the same packs as the tree.
    for n in 0..200 {
        b.put(&noise(50_000 + n, 2000)).unwrap();
    }
    let root = put_dir(&b, src.path()).unwrap();
    let tag = b.publish_with_snapshot("t", root, DIR, b"", &BuildRefs).unwrap();
    b.close().unwrap();
    s.delete_branch("b").unwrap();

    // The pack of the tag with the most objects.
    let entries = |p: &PackName| storage_engine::read_table(&*m, *p).unwrap().entries.len();
    let from = *storage_engine::pack_list::commit_pack_vec(&s, &tag).unwrap().iter().max_by_key(|p| entries(p)).unwrap();
    let to = move_pack(&s, from, storage_engine::Origin { writer: WriterId(0x5eed), num: 1 }).unwrap();
    let there = || {
        let mut there = Vec::new();
        m.each(&mut |l| {
            there.push(l.name);
            Ok(())
        })
        .unwrap();
        there
    };
    assert!(!there().contains(&from) && there().contains(&to), "the pack is moved");

    let read = || {
        let r = Reader::open_tag(&s, "t", true).unwrap();
        let out = tempfile::tempdir().unwrap();
        let got = read_back(&r, out.path());
        r.close().unwrap();
        got
    };
    assert!(read() == want, "the files read back the same through the moved record");
    for _ in 0..2 {
        clock.drive(Duration::from_secs(1), Duration::from_secs(3600), || collect(&s, &BuildRefs, &CollectOptions::default()).unwrap());
    }
    // The copy is not in the pack list of the tag, so a round can move it
    // again (it has dead objects); its objects stay live by the walk.
    assert!(read() == want, "the files read back the same after the rounds");
}

/// The memory backend, where the first two reads of the pack `gated` wait for
/// each other. Thus two threads both find the pack gone before one of them
/// follows its moved/ record. Later reads do not wait.
struct Gate {
    m: Arc<MemShared>,
    gated: OnceLock<PackName>,
    arrived: AtomicUsize,
    both: Barrier,
}

impl SharedPacks for Gate {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        if self.gated.get() == Some(&name) && self.arrived.fetch_add(1, Ordering::SeqCst) < 2 {
            self.both.wait();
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

/// #542: two threads of one reader read two objects of a pack that moved
/// three times (`from` to a copy, to a copy of the copy, and to a third copy).
/// Both threads find `from` gone before one of them follows the moved/
/// records. The second thread must find its object too, although the first
/// thread read the tables of the chain already.
fn two_reads_of_a_pack_that_moved_three_times(snapshot: bool) {
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);
    let gate = Arc::new(Gate { m: m.clone(), gated: OnceLock::new(), arrived: AtomicUsize::new(0), both: Barrier::new(2) });
    let g = store(gate.clone(), &m, &clock);

    let w = Writer::open(&s).unwrap();
    let (a, b) = (noise(1, 3000), noise(2, 3000));
    let (x, y) = (w.put(&a).unwrap(), w.put(&b).unwrap());
    let root = w.put_node(&node(&[x, y]), &[(x, 0), (y, 0)]).unwrap();
    let tag = match snapshot {
        true => w.publish_with_snapshot("t", root, 1, b"", &TestRefs),
        false => w.publish("t", root, 1, b""),
    }
    .unwrap();
    w.close().unwrap();
    assert_eq!(tag.snap.is_some(), snapshot);
    let has = |p: &PackName, id: &ObjectId| storage_engine::read_table(&*m, *p).unwrap().entries.iter().any(|(i, _)| i == id);
    let from = *storage_engine::pack_list::commit_pack_vec(&s, &tag).unwrap().iter().find(|p| has(p, &x) && has(p, &y)).expect("x and y are in one pack");

    // A reader with no snapshot object reads the tables of the commit when it
    // opens, so it opens before the moves.
    let r = Reader::open_tag(&g, "t", false).unwrap();
    let mut to = from;
    for num in 1..=3 {
        to = move_pack(&s, to, storage_engine::Origin { writer: WriterId(0x5eed), num }).unwrap();
    }
    gate.gated.set(from).unwrap();
    let (got_a, got_b) = std::thread::scope(|t| {
        let ta = t.spawn(|| r.get(&x));
        let tb = t.spawn(|| r.get(&y));
        (ta.join().unwrap(), tb.join().unwrap())
    });
    assert_eq!(gate.arrived.load(Ordering::SeqCst), 2, "each thread read the gone pack once");
    assert!(got_a.unwrap() == a, "the first object reads back the same");
    assert!(got_b.unwrap() == b, "the second object reads back the same");
}

/// #542, with a snapshot object: the place of an object comes from the object.
#[test]
fn two_reads_of_a_pack_that_moved_three_times_find_it() {
    let _dog = watchdog("two_reads_of_a_pack_that_moved_three_times_find_it", LIMIT);
    two_reads_of_a_pack_that_moved_three_times(true);
}

/// #542, with no snapshot object: the place of an object comes from the
/// tables of the packs.
#[test]
fn two_reads_of_a_pack_that_moved_three_times_find_it_with_no_snapshot() {
    let _dog = watchdog("two_reads_of_a_pack_that_moved_three_times_find_it_with_no_snapshot", LIMIT);
    two_reads_of_a_pack_that_moved_three_times(false);
}

/// The node ids of a snapshot object, in order.
fn node_ids<R: Fn(u64, &mut [u8]) -> storage_engine::Result<()>>(r: &SnapshotReader<R>) -> Vec<ObjectId> {
    let mut out = Vec::new();
    r.each_node_id(|id| out.push(*id)).unwrap();
    out
}

/// The ids of `a` that `b` does not have (both sorted).
fn minus(a: &[ObjectId], b: &[ObjectId]) -> Vec<ObjectId> {
    a.iter().filter(|id| b.binary_search(id).is_err()).copied().collect()
}

/// A tree of 3 levels of folders (2 at each level) with 25 files in each of
/// the 8 lowest folders: 200 files.
fn deep_tree(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut leaves = Vec::new();
    for a in 0..2 {
        for b in 0..2 {
            for c in 0..2 {
                let d = dir.join(format!("a{a}")).join(format!("b{b}")).join(format!("c{c}"));
                fs::create_dir_all(&d).unwrap();
                for f in 0..25 {
                    let n = (a * 4 + b * 2 + c) * 25 + f;
                    let p = d.join(format!("f{f}"));
                    fs::write(&p, noise(n, 200 + n as usize)).unwrap();
                    leaves.push(p);
                }
            }
        }
    }
    leaves
}

/// D-09: the tree is content-addressed. Two snapshots of a tree with one
/// changed file differ only in the nodes on the path of that file: its file
/// node and each folder above it (3 levels and the root).
#[test]
fn two_snapshots_differ_only_on_the_changed_path() {
    let _dog = watchdog("two_snapshots_differ_only_on_the_changed_path", LIMIT);
    let src = tempfile::tempdir().unwrap();
    let leaves = deep_tree(src.path());
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);

    let w = Writer::open(&s).unwrap();
    let one = w.publish_with_snapshot("s1", put_dir(&w, src.path()).unwrap(), DIR, b"", &BuildRefs).unwrap();
    // The same length, other bytes, deep in the tree.
    let changed = &leaves[leaves.len() - 3];
    let len = fs::metadata(changed).unwrap().len() as usize;
    fs::write(changed, noise(99_999, len)).unwrap();
    let two = w.publish_with_snapshot("s2", put_dir(&w, src.path()).unwrap(), DIR, b"", &BuildRefs).unwrap();
    w.close().unwrap();

    let a = node_ids(&open_snap(&*m, &s, one.snap.unwrap()));
    let b = node_ids(&open_snap(&*m, &s, two.snap.unwrap()));
    assert_eq!(a.len(), b.len());
    // The file node, its 3 folders and the root.
    let depth = 4;
    assert_eq!(minus(&b, &a).len(), depth + 1, "new nodes of s2");
    assert_eq!(minus(&a, &b).len(), depth + 1, "old nodes of s1");
    assert!(minus(&b, &a).contains(&two.root) && minus(&a, &b).contains(&one.root));
}

/// D-10: a branch that starts at a snapshot tag writes on: its commit has the
/// packs of the tag (the dictionary) and its own, and no snapshot object.
#[test]
fn a_branch_from_a_snapshot_tag_writes_on() {
    let _dog = watchdog("a_branch_from_a_snapshot_tag_writes_on", LIMIT);
    let src = tempfile::tempdir().unwrap();
    make_tree(src.path(), 60, 0);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);
    let w = Writer::open(&s).unwrap();
    let root = put_dir(&w, src.path()).unwrap();
    w.publish_with_snapshot("s2", root, DIR, b"", &BuildRefs).unwrap();
    w.close().unwrap();

    let held = Reader::open_tag(&s, "s2", true).unwrap();
    let b = Writer::open_branch_from(&s, "b", &held, (root, DIR), b"fork", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    held.close().unwrap();
    fs::write(src.path().join("new"), noise(77, 5000)).unwrap();
    let head = b.commit(put_dir(&b, src.path()).unwrap(), DIR, b"").unwrap();
    b.close().unwrap();
    assert_eq!(head.snap, None, "a branch commit has no snapshot object");

    let r = Reader::open_branch(&s, "b", true).unwrap();
    let out = tempfile::tempdir().unwrap();
    let got = read_back(&r, out.path());
    r.close().unwrap();
    assert!(got == files(src.path()), "the branch reads all files, the new one too");
    assert_eq!(snaps(&*m).len(), 1, "only the tag has an object");
}

/// A tree of `nodes` nodes of `TestRefs`: a root, nodes of 100 leaf nodes,
/// and leaf nodes of one blob each. Gives the root, its kind, the count of
/// nodes and the count of blobs.
fn wide_tree(w: &Writer, nodes: u64) -> (ObjectId, u8, u64, u64) {
    let leaves = nodes - 1 - nodes / 101;
    let mut mids = Vec::new();
    let mut part = Vec::new();
    for n in 0..leaves {
        let blob = w.put(&noise(n, 40)).unwrap();
        part.push(w.put_node(&node(&[blob]), &[(blob, 0)]).unwrap());
        if part.len() == 100 || n + 1 == leaves {
            let refs: Vec<(ObjectId, u8)> = part.iter().map(|id| (*id, 1)).collect();
            mids.push(w.put_node(&node(&part), &refs).unwrap());
            part.clear();
        }
    }
    let refs: Vec<(ObjectId, u8)> = mids.iter().map(|id| (*id, 2)).collect();
    let count = 1 + mids.len() as u64 + leaves;
    (w.put_node(&node(&mids), &refs).unwrap(), 3, count, leaves)
}

/// D-18: the RAM of a build does not grow with the nodes. The sort buffers
/// are small (64 KiB, 8 runs in a merge) and the packs are full, so both
/// trees fill each buffer; the peak of the RAM model of the build of a tree
/// of 20,000 nodes is less than 1.25 times that of 2,000 nodes.
#[test]
fn the_build_ram_does_not_grow_with_the_nodes() {
    let _dog = watchdog("the_build_ram_does_not_grow_with_the_nodes", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let mut s = store(m.clone(), &m, &clock);
    s.t = Tuning {
        pack_objects: 512,
        snapshot: SnapshotCfg { sort_bytes: 64 << 10, fan_in: 8, ..SnapshotCfg::default() },
        ..Tuning::default()
    };
    let mut peaks = Vec::new();
    for (n, nodes) in [2_000u64, 20_000].into_iter().enumerate() {
        let branch = format!("b{n}");
        let w = Writer::open_branch(&s, &branch, &mut |_, _| Ok(())).unwrap();
        let (root, kind, count, blobs) = wide_tree(&w, nodes);
        assert!(count.abs_diff(nodes) <= 1, "{count} nodes");
        w.commit(root, kind, b"").unwrap();
        w.close().unwrap();
        let r = Reader::open_branch(&s, &branch, true).unwrap();
        let origin = Origin { writer: WriterId(7), num: n as u64 };
        let get = |ids: &[ObjectId]| r.get_many(ids);
        let packs = storage_engine::pack_list::commit_pack_vec(&s, r.commit()).unwrap();
        let built = snap_make::make(&s, origin, (root, kind), &TestRefs, &packs, &get, &mut || Ok(())).unwrap();
        r.close().unwrap();
        assert_eq!(built.nodes, count);
        assert_eq!(built.locations, count + blobs, "each node and each blob has a place");
        peaks.push(built.peak_bytes);
    }
    let ratio = peaks[1] as f64 / peaks[0] as f64;
    eprintln!("build peak bytes: {} at 2,000 nodes, {} at 20,000 nodes, ratio {ratio:.3}", peaks[0], peaks[1]);
    assert!(ratio < 1.25, "the build RAM grew {ratio:.3} times");
}

/// A store of the simulator, with packs that hold many objects: the dead
/// objects and the tree of a commit share a pack, so a round copies the live
/// objects out of it and condemns it.
fn sim_store(host: &Arc<Host>) -> Store {
    let mut s = model::store(host);
    s.t = Tuning {
        pack_bytes: 1 << 20,
        max_object: 64 << 10,
        large_object_min: 64 << 10,
        small_pack_bytes: 512 << 10,
        parallel: 1,
        expire: Duration::from_secs(60),
        renew: Duration::from_secs(5),
        poll: Duration::from_secs(1),
        ..Tuning::default()
    };
    s
}

/// #531: a snapshot tag made from a held plain commit
/// (`publish_from_with_snapshot`) names no pack that a collector round dooms.
/// The round condemns a pack of the source while the build reads the tree.
/// The writer answers the round from the beat of the build; then the round
/// dooms what no lease saved, and deletes it, before the tag is there. The
/// writer holds the packs of the source from the build to the tag swap, so
/// the pack stays, and later rounds keep it whole.
#[test]
fn adopted_snapshot_tag_keeps_its_packs() {
    let _dog = watchdog("adopted_snapshot_tag_keeps_its_packs", LIMIT);
    const S: Duration = Duration::from_secs(1);
    let go = Arc::new(AtomicBool::new(false));
    let started = go.clone();
    let (mut stalled, mut removed) = (false, false);
    // Actor 0 publishes, actor 1 collects. The first read of the build stalls,
    // so the round condemns meanwhile and waits for the writer. The delete of
    // the doomed packs stalls until the build has read the tables, and the
    // write of the snapshot object stalls until the round has deleted them.
    let sim = Sim::new(1, move |c, _| match c.actor {
        0 if started.load(Ordering::SeqCst) => match c.op {
            "read" if !stalled => {
                stalled = true;
                Fate::Stall(45 * S)
            }
            "snap_write" => Fate::Stall(40 * S),
            _ => Fate::Go,
        },
        1 if c.op == "delete" && !removed => {
            removed = true;
            Fate::Stall(30 * S)
        }
        _ => Fate::Go,
    });
    let s = sim_store(&sim.outside());
    let w = Writer::open_branch(&s, "a", &mut |_, _| Ok(())).unwrap();
    for n in 0..30 {
        w.put(&blob(1000 + n)).unwrap();
    }
    let root = put_tree(&w, &shape(&mut Rng::new(15), 40), &mut || Ok(())).unwrap();
    let source = w.commit(root, 2, b"source").unwrap();
    let source_packs = storage_engine::pack_list::commit_pack_vec(&s, &source).unwrap();
    w.close().unwrap();

    let done = Arc::new(std::sync::Mutex::new(Collected::default()));
    let got = done.clone();
    sim.run(vec![
        Box::new(move |h| {
            let s = sim_store(&h);
            let from = Reader::open_branch(&s, "a", true).unwrap();
            let w = Writer::open_bare(&s).unwrap();
            go.store(true, Ordering::SeqCst);
            w.publish_from_with_snapshot("t", &from, root, 2, b"tag", &TestRefs).unwrap();
            w.close().unwrap();
            from.close().unwrap();
        }),
        Box::new(move |h| {
            *got.lock().unwrap() = collect(&sim_store(&h), &TestRefs, &model::options()).unwrap();
        }),
    ]);
    let round = *done.lock().unwrap();
    assert!(round.copied > 0, "the round copied the live objects of a pack of the source: {round:?}");

    let tag = s.tag("t").unwrap();
    let name = tag.snap.expect("the tag has a snapshot object");
    let object = open_snap(&*s.packs, &s, name);
    let dict = dictionary(&object);
    assert_eq!(storage_engine::pack_list::commit_pack_vec(&s, &tag).unwrap(), dict, "the packs of the tag are the dictionary of the object");
    let whole = |when: &str| {
        for p in &dict {
            assert!(storage_engine::read_table(&*s.packs, *p).is_ok(), "{when}: the pack {p} of the dictionary is gone");
            let moved = s.values.get(Space::Moved, &p.key.to_string()).unwrap();
            assert!(moved.is_none(), "{when}: the pack {p} of the dictionary has a moved/ record");
        }
    };
    whole("after the round");
    // The source goes; the tag alone keeps its packs over more rounds.
    s.delete_branch("a").unwrap();
    for n in 0..2 {
        collect(&s, &TestRefs, &model::options()).unwrap();
        s.clock.sleep(s.t.expire + s.t.poll);
        whole(&format!("after round {}", n + 2));
    }
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert!(read_all(&r).unwrap() > 0);
    assert!(source_packs.iter().any(|p| dict.contains(p)), "the tag names a pack of the source");
}

/// #531 and #540, a pack that a round condemned before the writer held it,
/// with a collector `--grace` longer than `expire` and `renew`: the writer
/// cannot save the pack, and the round writes no moved/ record for a long
/// time. The build does not wait for the round: it copies the objects that
/// it needs to new packs of the writer, at once. The tag names no pack of a
/// moved/ record and no condemned pack.
#[test]
fn an_adopted_snapshot_tag_does_not_wait_for_a_round_that_condemned_its_pack() {
    let _dog = watchdog("an_adopted_snapshot_tag_does_not_wait_for_a_round_that_condemned_its_pack", LIMIT);
    const S: Duration = Duration::from_secs(1);
    // The writer starts after the round has condemned; the round waits its
    // grace between its condemn and its doom.
    let sim = Sim::new(1, move |c, _| match c.actor {
        0 if c.number == 0 => Fate::Stall(5 * S),
        _ => Fate::Go,
    });
    let s = sim_store(&sim.outside());
    let w = Writer::open_branch(&s, "a", &mut |_, _| Ok(())).unwrap();
    for n in 0..30 {
        w.put(&blob(1000 + n)).unwrap();
    }
    let root = put_tree(&w, &shape(&mut Rng::new(16), 40), &mut || Ok(())).unwrap();
    let source = w.commit(root, 2, b"source").unwrap();
    let source_packs = storage_engine::pack_list::commit_pack_vec(&s, &source).unwrap();
    w.close().unwrap();

    let grace = 2 * (s.t.expire + s.t.renew);
    let opts = CollectOptions { grace, ..model::options() };
    let done = Arc::new(std::sync::Mutex::new(Collected::default()));
    let got = done.clone();
    let took = Arc::new(std::sync::Mutex::new((Duration::MAX, WriterId(0))));
    let time = took.clone();
    sim.run(vec![
        Box::new(move |h| {
            let s = sim_store(&h);
            let from = Reader::open_branch(&s, "a", true).unwrap();
            let w = Writer::open_bare(&s).unwrap();
            let start = s.clock.now();
            w.publish_from_with_snapshot("t", &from, root, 2, b"tag", &TestRefs).unwrap();
            *time.lock().unwrap() = (s.clock.now() - start, w.id());
            w.close().unwrap();
            from.close().unwrap();
        }),
        Box::new(move |h| {
            *got.lock().unwrap() = collect(&sim_store(&h), &TestRefs, &opts).unwrap();
        }),
    ]);
    let round = *done.lock().unwrap();
    assert!(round.copied > 0 && round.packs > 0, "the round moved a pack of the source: {round:?}");
    let moved = |p: &PackName| s.values.get(Space::Moved, &p.key.to_string()).unwrap().is_some();
    assert!(source_packs.iter().any(moved), "a pack of the source has a moved/ record");
    let (took, writer) = *took.lock().unwrap();
    assert!(took < s.t.poll, "the publish did not wait for the round: {took:?}");

    let tag = s.tag("t").unwrap();
    let object = open_snap(&*s.packs, &s, tag.snap.expect("the tag has a snapshot object"));
    let dict = dictionary(&object);
    assert_eq!(storage_engine::pack_list::commit_pack_vec(&s, &tag).unwrap(), dict);
    for p in &dict {
        assert!(storage_engine::read_table(&*s.packs, *p).is_ok(), "the pack {p} of the dictionary is gone");
        assert!(!moved(p), "the pack {p} of the dictionary has a moved/ record");
    }
    let own = |p: &&PackName| storage_engine::read_table(&*s.packs, **p).unwrap().origin.writer == writer;
    assert!(dict.iter().any(|p| own(&p)), "the tag names a new pack of the writer: {dict:?}");
    s.delete_branch("a").unwrap();
    collect(&s, &TestRefs, &model::options()).unwrap();
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert!(read_all(&r).unwrap() > 0);
}
