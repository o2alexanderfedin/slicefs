//! The collector and snapshot objects (D-01, D-16, owner answer O1): a pack
//! that a live snapshot commit names stays whole, the collector does not walk
//! the nodes of such a commit, and a snapshot object that nothing names goes
//! through condemn, doom and delete.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{Listed, PackKey, PackName, SharedPacks, SnapName, Space, Values};
use storage_engine::build::{BuildRefs, DIR, get_dir, put_dir};
use storage_engine::snapshot::{Origin, SnapshotBuilder, SnapshotCfg};
use storage_engine::{
    Clock, CollectOptions, Collected, ManualClock, Reader, Store, Writer, collect, key_of, object_id, read_table,
};

const LIMIT: Duration = Duration::from_secs(300);
const STEP: Duration = Duration::from_secs(1);
/// The most virtual time of one collector round.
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

/// A folder of `small` small files in folders of 50.
fn make_tree(dir: &Path, small: u64) {
    for n in 0..small {
        let sub = dir.join(format!("d{}", n / 50));
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join(format!("f{n}")), noise(n, 100 + (n as usize * 37) % 3000)).unwrap();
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

/// Writes the tree of a tag to a new folder and gives its files.
fn read_tag(s: &Store, tag: &str) -> Vec<(String, Vec<u8>)> {
    let r = Reader::open_tag(s, tag, true).unwrap();
    let out = tempfile::tempdir().unwrap();
    let to = out.path().join("out");
    get_dir(&r, &r.commit().root, &to, 4).unwrap();
    r.close().unwrap();
    files(&to)
}

/// The listed packs.
fn listed(p: &dyn SharedPacks) -> Vec<PackName> {
    let mut out = Vec::new();
    p.each(&mut |l| {
        out.push(l.name);
        Ok(())
    })
    .unwrap();
    out
}

/// The keys of the moved/ records.
fn moved(m: &MemShared) -> Vec<String> {
    m.list(Space::Moved, "", None, 10_000).unwrap().into_iter().map(|(k, _)| k).collect()
}

/// One collector round, with the clock moved while it waits.
fn round(s: &Store, clock: &ManualClock, o: &CollectOptions) -> Collected {
    clock.drive(STEP, ROUND, || collect(s, &BuildRefs, o).unwrap())
}

/// D-01, D-16 (O1), OBJ-08: a pack that a live snapshot tag names stays whole
/// over collector rounds. Its packs have many dead bytes (the branch that
/// wrote the tag put objects that nothing names), and a live branch shares
/// some of its objects. No pack of the tag is copied, moved or deleted, and a
/// reader of the tag reads every file.
#[test]
fn a_snapshot_tag_keeps_its_packs_whole() {
    let _dog = watchdog("a_snapshot_tag_keeps_its_packs_whole", LIMIT);
    let src = tempfile::tempdir().unwrap();
    make_tree(src.path(), 300);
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
    for n in 200..400 {
        b.put(&noise(50_000 + n, 2000)).unwrap();
    }
    let tag = b.publish_with_snapshot("t", root, DIR, b"", &BuildRefs).unwrap();
    b.close().unwrap();
    s.delete_branch("b").unwrap();
    assert!(tag.snap.is_some(), "the tag has a snapshot object");
    let tag_packs = storage_engine::pack_list::commit_pack_vec(&s, &tag).unwrap();

    // A live branch that has some of the same files: its walk reaches objects
    // in the packs of the tag.
    let c = Writer::open_branch(&s, "c", &mut |_, _| Ok(())).unwrap();
    let head = put_dir(&c, &src.path().join("d0")).unwrap();
    c.commit(head, DIR, b"").unwrap();
    c.close().unwrap();

    let o = CollectOptions { grace: Duration::from_secs(30), ..CollectOptions::default() };
    let mut all = Vec::new();
    for _ in 0..4 {
        all.push(round(&s, &clock, &o));
    }
    eprintln!("rounds: {all:?}");
    let bytes: u64 = tag_packs.iter().map(|p| p.len).sum();
    for c in &all {
        assert_eq!((c.frozen, c.frozen_bytes), (tag_packs.len() as u64, bytes), "each round counts the frozen packs");
        assert_eq!(c.copied, 0, "no round copies objects out of a frozen pack");
    }
    let there = listed(&*m);
    for p in &tag_packs {
        assert!(there.contains(p), "the pack {p} of the tag is still there");
    }
    let records = moved(&m);
    for p in &tag_packs {
        assert!(!records.contains(&p.key.to_string()), "no moved/ record names the pack {p} of the tag");
    }
    assert!(read_tag(&s, "t") == want, "a reader of the tag reads every file");
}

/// The memory backend, with a count of the reads that touch the bytes of the
/// objects of `ranges` (pack, start, end), when armed. A read of a pack table
/// (a read that ends at the end of the pack) does not count.
struct Counting {
    m: Arc<MemShared>,
    armed: AtomicBool,
    ranges: Mutex<Vec<(PackName, u64, u64)>>,
    object_reads: AtomicUsize,
}

impl SharedPacks for Counting {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        if self.armed.load(Ordering::SeqCst) {
            let end = off + buf.len() as u64;
            // A table read ends at the end of the pack.
            let table = end == name.len;
            let ranges = self.ranges.lock().unwrap();
            if !table && ranges.iter().any(|(p, a, b)| *p == name && off < *b && *a < end) {
                self.object_reads.fetch_add(1, Ordering::SeqCst);
            }
        }
        self.m.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        SharedPacks::remove(&*self.m, names)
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

/// D-01: a round with only a snapshot tag live reads no object in the packs
/// of the tag: it reads their tables and does not walk the tree.
#[test]
fn the_collector_reads_no_node_of_a_snapshot_tag() {
    let _dog = watchdog("the_collector_reads_no_node_of_a_snapshot_tag", LIMIT);
    let src = tempfile::tempdir().unwrap();
    make_tree(src.path(), 120);
    let m = Arc::new(MemShared::new());
    let c = Arc::new(Counting {
        m: m.clone(),
        armed: AtomicBool::new(false),
        ranges: Mutex::new(Vec::new()),
        object_reads: AtomicUsize::new(0),
    });
    let clock = ManualClock::new();
    let s = store(c.clone(), &m, &clock);

    let w = Writer::open(&s).unwrap();
    let root = put_dir(&w, src.path()).unwrap();
    let tag = w.publish_with_snapshot("t", root, DIR, b"", &BuildRefs).unwrap();
    w.close().unwrap();
    let mut ranges = Vec::new();
    for p in &storage_engine::pack_list::commit_pack_vec(&s, &tag).unwrap() {
        for (_, l) in read_table(&*m, *p).unwrap().entries {
            ranges.push((*p, u64::from(l.off), u64::from(l.off) + u64::from(l.stored)));
        }
    }
    assert!(ranges.len() > 120, "{} objects in the packs of the tag", ranges.len());
    *c.ranges.lock().unwrap() = ranges;

    c.armed.store(true, Ordering::SeqCst);
    let done = round(&s, &clock, &CollectOptions::default());
    c.armed.store(false, Ordering::SeqCst);
    let reads = c.object_reads.load(Ordering::SeqCst);
    eprintln!("round: {done:?}; reads of objects of the tag: {reads}");
    assert_eq!(reads, 0, "the collector reads no object of a snapshot tag");
    assert!(read_tag(&s, "t") == files(src.path()), "a reader of the tag reads every file");
}

/// The snapshot objects of the store, but for those of the store index.
fn snaps(s: &Store) -> Vec<SnapName> {
    let mut out = Vec::new();
    s.packs
        .snap_each(&mut |n| {
            out.push(n);
            Ok(())
        })
        .unwrap();
    // The store index is on by default (D8): the runs and filters of its base
    // are in snap/ too. They are no objects of commits.
    let ix = storage_engine::store_index::StoreIndex::open(s, storage_engine::store_index::IndexCfg::default()).unwrap();
    let index: Vec<SnapName> = ix.iter().flat_map(|ix| ix.manifest().objects()).collect();
    out.retain(|n| !index.contains(n));
    out.sort();
    out
}

/// D-01, D-16: when the last commit that names a snapshot object goes, the
/// object and the packs that nothing else needs are deleted by the normal
/// steps. Another snapshot tag that shares some packs keeps them.
#[test]
fn a_deleted_snapshot_tag_frees_its_object_and_packs() {
    let _dog = watchdog("a_deleted_snapshot_tag_frees_its_object_and_packs", LIMIT);
    let src = tempfile::tempdir().unwrap();
    make_tree(&src.path().join("shared"), 100);
    make_tree(&src.path().join("only"), 100);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);

    // The shared part first, in packs of its own.
    let w = Writer::open(&s).unwrap();
    put_dir(&w, &src.path().join("shared")).unwrap();
    w.flush().unwrap();
    let root = put_dir(&w, src.path()).unwrap();
    let t = w.publish_with_snapshot("t", root, DIR, b"", &BuildRefs).unwrap();
    w.close().unwrap();
    let w = Writer::open(&s).unwrap();
    let root = put_dir(&w, &src.path().join("shared")).unwrap();
    let u = w.publish_with_snapshot("u", root, DIR, b"", &BuildRefs).unwrap();
    w.close().unwrap();
    let (t_snap, u_snap) = (t.snap.unwrap(), u.snap.unwrap());
    let (t_packs, u_packs) = (storage_engine::pack_list::commit_pack_vec(&s, &t).unwrap(), storage_engine::pack_list::commit_pack_vec(&s, &u).unwrap());
    let only_t: Vec<PackName> = t_packs.iter().filter(|p| !u_packs.contains(p)).copied().collect();
    assert!(!only_t.is_empty(), "the tag t has packs of its own");
    assert!(u_packs.iter().all(|p| t_packs.contains(p)), "the tag u shares its packs with t");

    let o = CollectOptions { grace: Duration::from_secs(30), ..CollectOptions::default() };
    let done = round(&s, &clock, &o);
    assert_eq!(snaps(&s), { let mut both = vec![t_snap, u_snap]; both.sort(); both }, "both objects stay");
    assert_eq!((done.snaps, done.packs), (0, 0), "{done:?}");

    s.delete_tag("t").unwrap();
    let mut all = Vec::new();
    for _ in 0..3 {
        all.push(round(&s, &clock, &o));
    }
    eprintln!("rounds: {all:?}");
    assert_eq!(snaps(&s), vec![u_snap], "the object of the deleted tag is gone");
    assert_eq!(all.iter().map(|c| c.snaps).sum::<u64>(), 1, "one round deletes it");
    assert_eq!(all.iter().map(|c| c.snap_bytes).sum::<u64>(), t_snap.len);
    let there = listed(&*m);
    for p in &only_t {
        assert!(!there.contains(p), "the pack {p} that only t needs is gone");
    }
    for p in &u_packs {
        assert!(there.contains(p), "the pack {p} of u stays");
    }
    let mut want = files(&src.path().join("shared"));
    want.sort();
    assert!(read_tag(&s, "u") == want, "a reader of u reads every file");
}

/// Stores a snapshot object with one node and this origin, that no commit
/// names.
fn put_object(s: &Store, origin: Origin, seed: u64) -> SnapName {
    let dir = tempfile::tempdir().unwrap();
    let mut b = SnapshotBuilder::new(dir.path(), s.hasher, SnapshotCfg::default(), origin).unwrap();
    let bytes = noise(seed, 100);
    b.add_node(object_id(&bytes), 1, &bytes).unwrap();
    let spool = b.finish().unwrap();
    let name = SnapName { key: PackKey(spool.key.0), len: spool.len };
    s.packs.snap_write(name, &fs::File::open(spool.path()).unwrap()).unwrap();
    name
}

/// D-16, D-08: an object that no commit names stays while its origin is of a
/// live writer at its floor or above (the writer builds and publishes it
/// now). When that writer ends, the object is condemned and deleted.
#[test]
fn an_object_of_a_live_writer_is_kept() {
    let _dog = watchdog("an_object_of_a_live_writer_is_kept", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);
    let w = Writer::open(&s).unwrap();
    // A number far above the floor of the writer: an object in flight.
    let name = put_object(&s, Origin { writer: w.id(), num: 1 << 40 }, 1);
    let o = CollectOptions { grace: Duration::from_secs(30), ..CollectOptions::default() };

    // The writer renews on the clock while each round runs. The renew thread
    // is a tracked loop (#581): after its sleep ends, the clock does not move
    // until the thread sleeps again or ends. With no track, a late thread
    // could see the clock pass the grace, or the whole limit, before it
    // renews or sees the stop flag. The track starts before the clock moves.
    for _ in 0..2 {
        let stop = AtomicBool::new(false);
        let ended = AtomicBool::new(false);
        let (ready, started) = mpsc::channel();
        let done = std::thread::scope(|sc| {
            sc.spawn(|| {
                let _track = s.clock.track("renewer");
                ready.send(()).unwrap();
                while !stop.load(Ordering::SeqCst) {
                    s.clock.sleep(Duration::from_secs(5));
                    w.renew().unwrap();
                }
                // Before the track ends: when the clock is settled, `ended` is set.
                ended.store(true, Ordering::SeqCst);
            });
            started.recv().unwrap();
            let done = round(&s, &clock, &o);
            stop.store(true, Ordering::SeqCst);
            clock.advance_until(STEP, ROUND, || ended.load(Ordering::SeqCst));
            done
        });
        assert_eq!(done.snaps, 0, "{done:?}");
        assert_eq!(snaps(&s), vec![name], "the object of a live writer stays");
    }
    w.close().unwrap();
    let done = round(&s, &clock, &o);
    assert_eq!((done.snaps, done.snap_bytes), (1, name.len), "{done:?}");
    assert!(snaps(&s).is_empty(), "the object goes when its writer has ended");
}

/// D-16: an object under a valid key whose tail does not read has no known
/// writer. It stays, and each round counts it.
#[test]
fn an_unreadable_snapshot_object_is_kept_and_counted() {
    let _dog = watchdog("an_unreadable_snapshot_object_is_kept_and_counted", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(m.clone(), &m, &clock);
    let bytes = noise(7, 4000);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad");
    fs::write(&path, &bytes).unwrap();
    let name = SnapName { key: PackKey(key_of(s.hasher, &bytes).0), len: bytes.len() as u64 };
    s.packs.snap_write(name, &fs::File::open(&path).unwrap()).unwrap();

    let o = CollectOptions { grace: Duration::from_secs(30), ..CollectOptions::default() };
    for _ in 0..3 {
        let done = round(&s, &clock, &o);
        assert_eq!((done.snaps_damaged, done.snaps), (1, 0), "{done:?}");
        assert_eq!(snaps(&s), vec![name], "the object stays");
    }
}
