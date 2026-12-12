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
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{Listed, PackKey, PackName, SharedPacks, SnapName};
use storage_engine::build::{BuildRefs, get_dir, put_dir};
use storage_engine::snapshot::SnapshotReader;
use storage_engine::{Clock, CollectOptions, ManualClock, Reader, Store, Writer, collect};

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
fn snaps(p: &dyn SharedPacks) -> Vec<SnapName> {
    let mut out = Vec::new();
    p.snap_each(&mut |n| {
        out.push(n);
        Ok(())
    })
    .unwrap();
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
    let tag = w.publish_with_snapshot("t", root, storage_engine::build::DIR, b"", &BuildRefs).unwrap();
    w.close().unwrap();

    let name = tag.snap.expect("the tag has a snapshot object");
    assert_eq!(snaps(&*c), vec![name], "one snapshot object, at the key of the commit");
    let object = open_snap(&*c, &s, name);
    assert_eq!(tag.packs, dictionary(&object), "the packs of the commit are the dictionary of the object");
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
    let head = b.commit(root, storage_engine::build::DIR, b"").unwrap();
    b.close().unwrap();
    assert_eq!(head.snap, None);

    let w = Writer::open(&s).unwrap();
    let root = put_dir(&w, src.path()).unwrap();
    let tag = w.publish("plain", root, storage_engine::build::DIR, b"").unwrap();
    w.close().unwrap();
    assert_eq!(tag.snap, None);
    assert!(snaps(&*m).is_empty(), "no snapshot object");
}

/// D-01, D-10: a pack of the location table that the collector moved is found
/// through its moved/ record. The branch of the tag has dead objects in the
/// packs of the tag, so a round copies the live objects and deletes the packs.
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
    for n in 200..400 {
        b.put(&noise(50_000 + n, 2000)).unwrap();
    }
    let tag = b.publish_with_snapshot("t", root, storage_engine::build::DIR, b"", &BuildRefs).unwrap();
    b.close().unwrap();
    s.delete_branch("b").unwrap();

    let before: Vec<PackName> = tag.packs.clone();
    let opts = CollectOptions { dead_one_of: u64::MAX, ..CollectOptions::default() };
    let done = collect(&s, &BuildRefs, &opts).unwrap();
    assert!(done.copied > 0, "the round copied the live objects: {done:?}");
    let mut there = Vec::new();
    m.each(&mut |l| {
        there.push(l.name);
        Ok(())
    })
    .unwrap();
    let gone = before.iter().filter(|p| !there.contains(p)).count();
    assert!(gone > 0, "a pack of the location table is gone");

    let r = Reader::open_tag(&s, "t", true).unwrap();
    let out = tempfile::tempdir().unwrap();
    let got = read_back(&r, out.path());
    r.close().unwrap();
    assert!(got == want, "the files read back the same through the moved records");
}
