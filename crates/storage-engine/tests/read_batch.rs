//! One batched read of many objects (READ-01 to READ-03): near objects of one
//! pack are one pread of at most `limit` bytes, into pooled buffers; each
//! object is checked where it lies.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog. A counting wrapper of the backend records each pack
//! read when it is armed.

use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{Listed, PackName, SharedPacks, SnapName};
use storage_engine::{Clock, Loc, ManualClock, ObjectId, Reader, Store, Tuning, Writer, read_table};

const LIMIT: Duration = Duration::from_secs(120);
const KIB8: usize = 8 << 10;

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

/// The memory backend. When `armed`, it records each pack read as (pack,
/// offset, length).
struct Counting {
    m: Arc<MemShared>,
    armed: AtomicBool,
    reads: Mutex<Vec<(PackName, u64, usize)>>,
}

impl Counting {
    fn new() -> Arc<Counting> {
        Arc::new(Counting { m: Arc::new(MemShared::new()), armed: AtomicBool::new(false), reads: Mutex::new(Vec::new()) })
    }

    fn arm(&self) {
        self.reads.lock().unwrap().clear();
        self.armed.store(true, Ordering::SeqCst);
    }

    fn reads(&self) -> Vec<(PackName, u64, usize)> {
        self.reads.lock().unwrap().clone()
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
        if self.armed.load(Ordering::SeqCst) {
            self.reads.lock().unwrap().push((name, off, buf.len()));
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

/// A store on the wrapper, with the values of its backend, on a `ManualClock`.
fn store(c: &Arc<Counting>, t: Tuning) -> Store {
    let mut s = Store::new(c.clone(), c.m.clone(), std::env::temp_dir());
    let clock: Arc<dyn Clock> = ManualClock::new();
    s.clock = clock;
    s.t = t;
    s
}

/// Bytes that do not compress: stored as they are (kind 0).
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

/// Text of words that `seed` picks: it compresses (kind 1), and each seed
/// gives other bytes.
fn text(n: usize, seed: u64) -> Vec<u8> {
    const WORDS: [&[u8]; 8] = [b"pack ", b"read ", b"chunk ", b"slice ", b"store ", b"object ", b"extent ", b"buffer "];
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(n + 8);
    while out.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(WORDS[(x >> 60) as usize % WORDS.len()]);
    }
    out.truncate(n);
    out
}

/// Object `k` of a set: noise for an even `k`, text for an odd `k`.
fn object(k: usize, seed: u64) -> Vec<u8> {
    match k % 2 {
        0 => noise(KIB8, seed + k as u64),
        _ => text(KIB8, seed + k as u64),
    }
}

/// The packs of the backend.
fn packs_of(m: &MemShared) -> Vec<PackName> {
    let mut names = Vec::new();
    m.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    names
}

/// The pack and the place of an object.
fn place_of(m: &MemShared, id: &ObjectId) -> (PackName, Loc) {
    for name in packs_of(m) {
        if let Some((_, loc)) = read_table(m, name).unwrap().entries.into_iter().find(|(i, _)| i == id) {
            return (name, loc);
        }
    }
    panic!("no pack has the object");
}

/// A writer of branch "b" that put `n` objects (see [`object`]), flushed
/// and committed them.
fn committed(s: &Store, n: usize, seed: u64) -> (Writer, Vec<(ObjectId, Vec<u8>)>) {
    let w = Writer::open_branch(s, "b", &mut |_, _| Ok(())).unwrap();
    let objects: Vec<(ObjectId, Vec<u8>)> = (0..n)
        .map(|k| {
            let data = object(k, seed);
            (w.put(&data).unwrap(), data)
        })
        .collect();
    w.flush().unwrap();
    let root = w.put(b"root").unwrap();
    w.commit(root, 0, b"").unwrap();
    (w, objects)
}

fn ids(objects: &[(ObjectId, Vec<u8>)]) -> Vec<ObjectId> {
    objects.iter().map(|(id, _)| *id).collect()
}

/// The bytes of each part are those of the data that was put.
fn assert_bytes(f: &storage_engine::Fetched, objects: &[(ObjectId, Vec<u8>)]) {
    assert_eq!(f.len(), objects.len());
    for (k, (_, data)) in objects.iter().enumerate() {
        assert_eq!(f.bytes(k), &data[..], "object {k}");
    }
}

#[test]
fn contiguous_objects_of_one_pack_are_one_pread() {
    let _dog = watchdog("contiguous_objects_of_one_pack_are_one_pread", LIMIT);
    let c = Counting::new();
    let s = store(&c, Tuning::default());
    let (_w, objects) = committed(&s, 32, 1);
    assert_eq!(ids(&objects).into_iter().collect::<HashSet<_>>().len(), 32, "32 distinct ids");
    let places: Vec<(PackName, Loc)> = objects.iter().map(|(id, _)| place_of(&c.m, id)).collect();
    let pack = places[0].0;
    for (k, (p, l)) in places.iter().enumerate() {
        assert_eq!(*p, pack, "one pack has all objects");
        assert_eq!(l.kind as usize, k % 2, "noise as it is, text as one zstd frame");
    }

    let r = Reader::open_branch(&s, "b", false).unwrap();
    c.arm();
    let want = &objects[8..24];
    let limit = (16 * KIB8 + (32 << 10)) as u64;
    let f = r.get_many_into(&ids(want), limit).unwrap();
    assert_bytes(&f, want);
    let reads = c.reads();
    assert_eq!(reads.len(), 1, "one read of the pack: {reads:?}");
    assert_eq!(reads[0].0, pack);
    assert_eq!(f.preads(), 1);
    assert!(f.extent_bytes() <= limit, "{} <= {limit}", f.extent_bytes());
    // An object as it is stays in the extent buffer; only text is decoded.
    let extent = f.part(0).0;
    for k in (0..16).step_by(2) {
        assert_eq!(f.part(k).0, extent, "object {k} is in the extent buffer");
    }
    assert_eq!(f.decoded_bytes(), 8 * KIB8 as u64);
    assert_eq!(f.bufs().len(), 2, "one extent buffer and one decode buffer");

    // The Vec call gives the same bytes.
    let datas: Vec<Vec<u8>> = want.iter().map(|(_, d)| d.clone()).collect();
    assert_eq!(r.get_many(&ids(want)).unwrap(), datas);
    assert_eq!(f.into_vecs(), datas);
}

#[test]
fn writer_reads_open_pack_objects_with_no_pread() {
    let _dog = watchdog("writer_reads_open_pack_objects_with_no_pread", LIMIT);
    let c = Counting::new();
    let s = store(&c, Tuning::default());
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let objects: Vec<(ObjectId, Vec<u8>)> = (0..8)
        .map(|k| {
            let data = object(k, 20);
            (w.put(&data).unwrap(), data)
        })
        .collect();
    // A small object goes to the other open pack.
    let small = b"a small object".to_vec();
    let objects: Vec<(ObjectId, Vec<u8>)> = objects.into_iter().chain([(w.put(&small).unwrap(), small)]).collect();
    c.arm();
    let f = w.get_many_into(&ids(&objects), 1 << 20).unwrap();
    assert_bytes(&f, &objects);
    assert_eq!(c.reads(), [], "no pack read");
    assert_eq!((f.preads(), f.extent_bytes()), (0, 0));
    let copied: usize = objects.iter().map(|(_, d)| d.len()).sum();
    assert_eq!(f.decoded_bytes(), copied as u64, "each object is copied once");
}

#[test]
fn writer_reads_sealed_objects_in_one_pread() {
    let _dog = watchdog("writer_reads_sealed_objects_in_one_pread", LIMIT);
    let c = Counting::new();
    let s = store(&c, Tuning::default());
    let (w, objects) = committed(&s, 32, 30);
    c.arm();
    let want = &objects[4..20];
    let f = w.get_many_into(&ids(want), (16 * KIB8) as u64).unwrap();
    assert_bytes(&f, want);
    let reads = c.reads();
    assert_eq!(reads.len(), 1, "one read of the pack: {reads:?}");
    assert_eq!(reads[0].0, place_of(&c.m, &want[0].0).0);
    assert_eq!(f.preads(), 1);
    let datas: Vec<Vec<u8>> = want.iter().map(|(_, d)| d.clone()).collect();
    assert_eq!(w.get_many(&ids(want)).unwrap(), datas, "the Vec call gives the same bytes");
}

#[test]
fn writer_batch_mixes_open_and_sealed() {
    let _dog = watchdog("writer_batch_mixes_open_and_sealed", LIMIT);
    let c = Counting::new();
    let s = store(&c, Tuning::default());
    let (w, sealed) = committed(&s, 6, 40);
    let open: Vec<(ObjectId, Vec<u8>)> = (0..6)
        .map(|k| {
            let data = object(k, 50);
            (w.put(&data).unwrap(), data)
        })
        .collect();
    // In turn: sealed, open, sealed, open, ...
    let mixed: Vec<(ObjectId, Vec<u8>)> = sealed.iter().zip(&open).flat_map(|(a, b)| [a.clone(), b.clone()]).collect();
    c.arm();
    let f = w.get_many_into(&ids(&mixed), 1 << 20).unwrap();
    assert_bytes(&f, &mixed);
    assert_eq!(c.reads().len(), 1, "one read for the sealed pack");
}

#[test]
fn writer_reads_a_damaged_sealed_object_as_corrupt() {
    let _dog = watchdog("writer_reads_a_damaged_sealed_object_as_corrupt", LIMIT);
    for k in [0, 1] {
        let c = Counting::new();
        let s = store(&c, Tuning::default());
        let (w, objects) = committed(&s, 4, 60);
        let (pack, loc) = place_of(&c.m, &objects[k].0);
        assert_eq!(loc.kind as usize, k);
        c.m.damage(pack, u64::from(loc.off) + u64::from(loc.stored) / 2);
        let e = w.get_many_into(&ids(&objects), 1 << 20).unwrap_err();
        assert!(matches!(e, storage_engine::Error::Corrupt(_)), "kind {k}: {e}");
        // The other objects still read.
        let rest: Vec<_> = objects.iter().enumerate().filter(|(j, _)| *j != k).map(|(_, o)| o.clone()).collect();
        assert_bytes(&w.get_many_into(&ids(&rest), 1 << 20).unwrap(), &rest);
    }
}
