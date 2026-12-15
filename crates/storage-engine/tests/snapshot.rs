//! The snapshot metadata object (D-09, OBJ-02): a builder that writes it as a
//! stream to a spool file with bounded RAM, and a reader that reads it by
//! ranges.

use object_core::hash::{Blake3_256, ObjectHasher, Sha256};
use std::cell::Cell;
use storage::ErrorKind;
use storage_engine::snapshot::{HEAD, Origin, SnapshotBuilder, SnapshotCfg, SnapshotReader, Spool, TAIL};
use storage_engine::{Loc, ObjectId, Result, WriterId};

/// A small random generator (xorshift), so a run is the same each time.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }

    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i as u64 + 1) as usize);
        }
    }
}

fn origin() -> Origin {
    Origin { writer: WriterId(0x0123_4567_89ab_cdef_0011_2233_4455_6677), num: 42 }
}

/// A reader over bytes in RAM.
type Snap<'a> = SnapshotReader<Box<dyn Fn(u64, &mut [u8]) -> Result<()> + 'a>>;

/// A reader over the bytes of a spool file; `reads` counts the ranged reads.
fn reader<'a>(
    bytes: &'a [u8],
    reads: &'a Cell<u32>,
    hasher: &'static dyn ObjectHasher,
) -> Result<Snap<'a>> {
    let read = move |off: u64, buf: &mut [u8]| -> Result<()> {
        reads.set(reads.get() + 1);
        let at = off as usize;
        buf.copy_from_slice(&bytes[at..at + buf.len()]);
        Ok(())
    };
    SnapshotReader::open(Box::new(read), bytes.len() as u64, hasher)
}

/// One node: its id (the hash of its bytes), its kind and its bytes.
type Node = (ObjectId, u8, Vec<u8>);
/// One location: the object id, the pack key, the pack length, the place.
type Place = (ObjectId, ObjectId, u64, Loc);

fn small_input(hasher: &dyn ObjectHasher, rng: &mut Rng) -> (Vec<Node>, Vec<Place>, Vec<(ObjectId, u64)>) {
    let nodes: Vec<Node> = (0..100)
        .map(|_| {
            let n = 20 + rng.below(180) as usize;
            let bytes = rng.bytes(n);
            (hasher.id(&bytes), 2 + rng.below(8) as u8, bytes)
        })
        .collect();
    let packs: Vec<(ObjectId, u64)> = (0..3u64)
        .map(|p| (hasher.id(format!("pack {p}").as_bytes()), 8_000_000 + p * 1000))
        .collect();
    let places: Vec<Place> = (0..200u64)
        .map(|i| {
            let (key, len) = packs[rng.below(3) as usize];
            let loc = Loc {
                pack: 0,
                off: rng.below(7_000_000) as u32,
                stored: 1 + rng.below(4000) as u32,
                raw: 1 + rng.below(4000) as u32,
                kind: rng.below(2) as u8,
            };
            (hasher.id(format!("object {i}").as_bytes()), key, len, loc)
        })
        .collect();
    (nodes, places, packs)
}

/// Builds a snapshot of the input, in a shuffled order with repeats.
fn build(
    dir: &std::path::Path,
    hasher: &'static dyn ObjectHasher,
    cfg: SnapshotCfg,
    nodes: &[Node],
    places: &[Place],
    rng: &mut Rng,
) -> Spool {
    let mut b = SnapshotBuilder::new(dir, hasher, cfg, origin()).unwrap();
    let mut n: Vec<&Node> = nodes.iter().chain(nodes.iter().step_by(7)).collect();
    rng.shuffle(&mut n);
    for (id, kind, bytes) in n {
        b.add_node(*id, *kind, bytes).unwrap();
    }
    let mut p: Vec<&Place> = places.iter().chain(places.iter().step_by(5)).collect();
    rng.shuffle(&mut p);
    for (id, key, len, loc) in p {
        b.add_location(*id, *key, *len, *loc).unwrap();
    }
    b.finish().unwrap()
}

/// Tracer (D-09, D-10, D-16, D-17): unordered input with repeats gives one
/// spool file whose key is the store hash of its bytes, and every id reads
/// back through ranged reads.
#[test]
fn a_small_snapshot_reads_back_by_id() {
    let hashers: [&'static dyn ObjectHasher; 2] = [&Blake3_256, &Sha256];
    for hasher in hashers {
        let mut rng = Rng(0x5eed_0001);
        let (nodes, places, packs) = small_input(hasher, &mut rng);
        let dir = tempfile::tempdir().unwrap();
        let spool = build(dir.path(), hasher, SnapshotCfg::default(), &nodes, &places, &mut rng);
        let bytes = std::fs::read(spool.path()).unwrap();
        assert_eq!(bytes.len() as u64, spool.len, "{hasher:?}");
        assert_eq!(spool.key, hasher.id(&bytes), "the key is the store hash of all bytes ({hasher:?})");
        assert!(bytes.len() < 64 << 10, "a small object: {} bytes", bytes.len());

        // Open and one lookup: at most 2 ranged reads.
        let reads = Cell::new(0);
        let r = reader(&bytes, &reads, hasher).unwrap();
        let (id, kind, data) = &nodes[17];
        assert_eq!(r.node(id).unwrap(), Some((*kind, data.clone())));
        assert!(reads.get() <= 2, "{} reads for open and one lookup", reads.get());

        for (id, kind, data) in &nodes {
            assert_eq!(r.node(id).unwrap(), Some((*kind, data.clone())), "node {}", id.to_hex());
        }
        for (id, key, len, loc) in &places {
            let (k, l, got) = r.location(id).unwrap().expect("a location");
            assert_eq!((k, l), (*key, *len));
            assert_eq!((got.off, got.stored, got.raw, got.kind), (loc.off, loc.stored, loc.raw, loc.kind));
        }
        for i in 0..10u64 {
            let missing = hasher.id(format!("not added {i}").as_bytes());
            assert_eq!(r.node(&missing).unwrap(), None);
            assert_eq!(r.location(&missing).unwrap(), None);
        }
        assert_eq!(r.origin(), origin());
        assert_eq!(r.node_count(), 100);
        assert_eq!(r.location_count(), 200);
        let mut want = packs.clone();
        want.sort();
        let mut got = Vec::new();
        r.packs(|i, key, len| got.push((i, *key, len))).unwrap();
        let got_packs: Vec<(ObjectId, u64)> = got.iter().map(|(_, k, l)| (*k, *l)).collect();
        assert_eq!(got_packs, want, "the dictionary in key order");
        assert_eq!(got.iter().map(|(i, _, _)| *i).collect::<Vec<_>>(), vec![0, 1, 2]);
        drop(spool);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "the spool folder goes with the spool");
    }
}

/// A synthetic node `i`: short bytes, the id is their hash.
fn node(i: u64) -> Node {
    let n = 20 + (i * 7919 % 60) as usize;
    let mut bytes = format!("node {i} ").into_bytes();
    bytes.resize(n, (i % 251) as u8);
    (Blake3_256.id(&bytes), 2 + (i % 8) as u8, bytes)
}

/// A synthetic location `i` in one of `packs` packs of 8 MiB.
fn place(i: u64, packs: u64) -> Place {
    let p = i % packs;
    let loc = Loc { pack: 0, off: (i % 4000) as u32 * 2000, stored: 1500, raw: 2000, kind: 1 };
    (Blake3_256.id(format!("object {i}").as_bytes()), Blake3_256.id(format!("pack {p}").as_bytes()), 8 << 20, loc)
}

/// A reader over bytes that are not all in the first read; `reads` counts
/// the reads and `bad` is set by a read past the end or longer than the
/// first read (64 KiB) and the page size.
fn ranged<'a>(
    bytes: &'a [u8],
    reads: &'a Cell<u32>,
    bad: &'a Cell<bool>,
    page: usize,
) -> Result<Snap<'a>> {
    let read = move |off: u64, buf: &mut [u8]| -> Result<()> {
        reads.set(reads.get() + 1);
        let end = off.checked_add(buf.len() as u64);
        if end.is_none_or(|e| e > bytes.len() as u64) || buf.len() > page.max(64 << 10) {
            bad.set(true);
            return Err(storage_engine::Error::BadInput("a read out of range".into()));
        }
        buf.copy_from_slice(&bytes[off as usize..off as usize + buf.len()]);
        Ok(())
    };
    SnapshotReader::open(Box::new(read), bytes.len() as u64, &Blake3_256)
}

/// D-09, D-14: the RAM model of the builder is a budget, not a count. With
/// a sort budget that both sizes fill, the peak at 200,000 nodes (and as
/// many locations) is at most `INDEX_RAM_MARGIN` (the margin rule of Phase
/// 47) times the peak at 20,000.
#[test]
fn the_builder_ram_does_not_grow_with_the_nodes() {
    use storage_engine::index::INDEX_RAM_MARGIN;
    let cfg = SnapshotCfg { sort_bytes: 64 << 10, fan_in: 8, ..SnapshotCfg::default() };
    let peak = |n: u64| {
        let dir = tempfile::tempdir().unwrap();
        let mut b = SnapshotBuilder::new(dir.path(), &Blake3_256, cfg, origin()).unwrap();
        for i in 0..n {
            let (id, kind, bytes) = node(i);
            b.add_node(id, kind, &bytes).unwrap();
            let (id, key, len, loc) = place(i, n / 4000 + 1);
            b.add_location(id, key, len, loc).unwrap();
        }
        let spool = b.finish().unwrap();
        let bytes = std::fs::read(spool.path()).unwrap();
        let (reads, bad) = (Cell::new(0), Cell::new(false));
        let r = ranged(&bytes, &reads, &bad, cfg.page_bytes).unwrap();
        assert_eq!((r.node_count(), r.location_count()), (n, n));
        for i in (0..n).step_by(997) {
            let (id, kind, data) = node(i);
            assert_eq!(r.node(&id).unwrap(), Some((kind, data)), "node {i} of {n}");
            let (id, key, len, loc) = place(i, n / 4000 + 1);
            let (k, l, got) = r.location(&id).unwrap().expect("a location");
            assert_eq!((k, l, got.off, got.stored), (key, len, loc.off, loc.stored), "location {i} of {n}");
        }
        assert!(!bad.get());
        spool.peak_bytes
    };
    let (small, big) = (peak(20_000), peak(200_000));
    let ratio = big as f64 / small as f64;
    println!("builder peak bytes: {small} at 20,000 nodes, {big} at 200,000 nodes, ratio {ratio:.3}, margin {INDEX_RAM_MARGIN}");
    assert!(
        big as f64 <= INDEX_RAM_MARGIN * small as f64,
        "the builder RAM grows with the nodes: {small} at 20,000, {big} at 200,000, ratio {ratio:.3}"
    );
}

/// D-17: with tiny pages and a top limit of 16 pages, all three parts get
/// index pages and a top index. Every node, location and pack reads back;
/// a node lookup takes one index page and one page, and the reader holds
/// the roots and at most one index page and one page.
#[test]
fn a_two_level_index_reads_back() {
    let cfg = SnapshotCfg { page_bytes: 512, top_after: 16, ..SnapshotCfg::default() };
    let dir = tempfile::tempdir().unwrap();
    let nodes: Vec<Node> = (0..5000).map(node).collect();
    let places: Vec<Place> = (0..2000).map(|i| place(i, 600)).collect();
    let mut rng = Rng(0x5eed_0002);
    let spool = build(dir.path(), &Blake3_256, cfg, &nodes, &places, &mut rng);
    let bytes = std::fs::read(spool.path()).unwrap();
    let (reads, bad) = (Cell::new(0), Cell::new(false));
    let r = ranged(&bytes, &reads, &bad, 512).unwrap();
    let mut two = 0;
    for (id, kind, data) in &nodes {
        let before = reads.get();
        assert_eq!(r.node(id).unwrap(), Some((*kind, data.clone())));
        let n = reads.get() - before;
        assert!(n <= 2, "{n} reads for one node");
        two += u32::from(n == 2);
    }
    assert_eq!(two, 5000, "each node lookup reads an index page and a page");
    for (id, key, len, loc) in &places {
        let (k, l, got) = r.location(id).unwrap().expect("a location");
        assert_eq!((k, l, got.off, got.stored, got.raw, got.kind), (*key, *len, loc.off, loc.stored, loc.raw, loc.kind));
    }
    let mut seen = Vec::new();
    r.each_node_id(|id| seen.push(*id)).unwrap();
    let mut want: Vec<ObjectId> = nodes.iter().map(|n| n.0).collect();
    want.sort();
    assert_eq!(seen, want, "the node ids in order");
    let mut packs = 0u32;
    let mut last = None;
    r.packs(|i, key, len| {
        assert_eq!((i, len), (packs, 8 << 20));
        assert!(last < Some(*key));
        last = Some(*key);
        packs += 1;
    })
    .unwrap();
    assert_eq!(packs, 600);
    let mut locs = 0;
    r.each_location(|_, loc| {
        assert!(loc.pack < 600);
        locs += 1;
    })
    .unwrap();
    assert_eq!(locs, 2000);
    assert!(
        r.peak_bytes() <= r.root_bytes() + 3 * 512,
        "the reader holds {} bytes; roots {}",
        r.peak_bytes(),
        r.root_bytes()
    );
    assert!(!bad.get());
}

/// The tail offsets (see the module text of `snapshot`): the root offset of
/// the node part, and the tail hash.
const T_NODE_ROOT: usize = 16;
const T_HASH: usize = TAIL - 8 - 16;

/// Sets the tail hash of `bytes` again after a change of a root.
fn reseal(bytes: &mut [u8]) {
    let len = bytes.len();
    let tail = len - TAIL;
    let roots = u64::from_le_bytes(bytes[tail + T_NODE_ROOT..tail + T_NODE_ROOT + 8].try_into().unwrap()) as usize;
    let mut h = blake3::Hasher::new();
    h.update(&bytes[..HEAD]);
    h.update(&bytes[roots..tail]);
    h.update(&bytes[tail..tail + T_HASH]);
    let sum = h.finalize();
    bytes[tail + T_HASH..tail + T_HASH + 16].copy_from_slice(&sum.as_bytes()[..16]);
}

fn is_corrupt<T>(r: Result<T>) -> bool {
    matches!(r, Err(e) if e.kind() == Some(ErrorKind::Corrupt))
}

/// T-48-05, T-48-06: a changed byte in the head, the roots, the tail or a
/// page gives `Corrupt`, never other bytes. An index entry with an offset or
/// a length past the end gives `Corrupt` before a read or an allocation of
/// that size.
#[test]
fn corrupt_bytes_give_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = Rng(0x5eed_0003);

    // A small object: every byte of the head, the roots and the tail.
    let (nodes, places, _) = small_input(&Blake3_256, &mut rng);
    let spool = build(dir.path(), &Blake3_256, SnapshotCfg::default(), &nodes, &places, &mut rng);
    let good = std::fs::read(spool.path()).unwrap();
    let tail = good.len() - TAIL;
    let roots = u64::from_le_bytes(good[tail + T_NODE_ROOT..tail + T_NODE_ROOT + 8].try_into().unwrap()) as usize;
    for at in (0..HEAD).chain(roots..good.len()) {
        let mut b = good.clone();
        b[at] ^= 0x40;
        let reads = Cell::new(0);
        assert!(is_corrupt(reader(&b, &reads, &Blake3_256)), "a changed byte at {at} of {}", good.len());
    }

    // A larger object with pages of 4 KiB: a changed byte in a page.
    let cfg = SnapshotCfg { page_bytes: 4096, ..SnapshotCfg::default() };
    let nodes: Vec<Node> = (0..3000).map(node).collect();
    let spool = build(dir.path(), &Blake3_256, cfg, &nodes, &[], &mut rng);
    let good = std::fs::read(spool.path()).unwrap();
    assert!(good.len() > 64 << 10);
    let tail = good.len() - TAIL;
    let roots = u64::from_le_bytes(good[tail + T_NODE_ROOT..tail + T_NODE_ROOT + 8].try_into().unwrap()) as usize;
    for at in [HEAD, HEAD + 1000, roots / 2, roots - 1] {
        let mut b = good.clone();
        b[at] ^= 0x01;
        let (reads, bad) = (Cell::new(0), Cell::new(false));
        let r = ranged(&b, &reads, &bad, 4096).unwrap();
        let mut damaged = 0;
        for (id, kind, data) in &nodes {
            match r.node(id) {
                Ok(got) => assert_eq!(got, Some((*kind, data.clone())), "other bytes after a change at {at}"),
                Err(e) => {
                    assert_eq!(e.kind(), Some(ErrorKind::Corrupt), "{e}");
                    damaged += 1;
                }
            }
        }
        assert!(damaged > 0 && damaged < nodes.len(), "{damaged} nodes damaged by a change at {at}");
        let mut walk = 0;
        assert!(is_corrupt(r.each_node_id(|_| walk += 1)), "a walk over a changed page at {at}");
        assert!(!bad.get());
    }

    // A root entry that points past the end, or that is longer than the
    // object, with a right tail hash: Corrupt, and no read of that range.
    let first = nodes.iter().map(|n| n.0).min().unwrap();
    let off = roots + 33;
    let big = (good.len() as u64 + 4096).to_le_bytes();
    let changes: [(usize, &[u8]); 4] = [
        (off, &big),
        (off, &u64::MAX.to_le_bytes()),
        (off + 8, &u32::MAX.to_le_bytes()),
        (off + 12, &u32::MAX.to_le_bytes()),
    ];
    for (at, value) in changes {
        let mut b = good.clone();
        b[at..at + value.len()].copy_from_slice(value);
        reseal(&mut b);
        let (reads, bad) = (Cell::new(0), Cell::new(false));
        let r = ranged(&b, &reads, &bad, 4096).unwrap();
        let opened = reads.get();
        assert!(is_corrupt(r.node(&first)), "an entry changed at {at}");
        assert_eq!(reads.get(), opened, "no read of a bad range");
        assert!(!bad.get());
        assert!(r.peak_bytes() <= r.root_bytes() + (64 << 10), "no allocation of a bad size");
    }
}

/// OBJ-02: node ids stay the ids of the tree, so a merge walk of the sorted
/// ids of two objects gives the ids that changed, with one page of each in
/// RAM.
#[test]
fn two_snapshots_differ_only_in_changed_ids() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = SnapshotCfg { page_bytes: 1024, ..SnapshotCfg::default() };
    let mut rng = Rng(0x5eed_0004);
    let a: Vec<Node> = (0..300).map(node).collect();
    let mut b: Vec<Node> = a.iter().filter(|n| n.0 != a[5].0).cloned().collect();
    b.push(node(1000));
    b.push(node(1001));
    let sa = build(dir.path(), &Blake3_256, cfg, &a, &[], &mut rng);
    let sb = build(dir.path(), &Blake3_256, cfg, &b, &[], &mut rng);
    let (ba, bb) = (std::fs::read(sa.path()).unwrap(), std::fs::read(sb.path()).unwrap());
    let (reads, bad) = (Cell::new(0), Cell::new(false));
    let ra = ranged(&ba, &reads, &bad, 1024).unwrap();
    let rb = ranged(&bb, &reads, &bad, 1024).unwrap();
    let (mut x, mut y) = (ra.node_ids(), rb.node_ids());
    let (mut p, mut q) = (x.next().unwrap(), y.next().unwrap());
    let mut diff = Vec::new();
    loop {
        match (p, q) {
            (None, None) => break,
            (Some(i), Some(j)) if i == j => {
                p = x.next().unwrap();
                q = y.next().unwrap();
            }
            (Some(i), j) if j.is_none_or(|j| i < j) => {
                diff.push(i);
                p = x.next().unwrap();
            }
            (_, Some(j)) => {
                diff.push(j);
                q = y.next().unwrap();
            }
            (Some(_), None) => unreachable!(),
        }
    }
    let mut want = vec![a[5].0, node(1000).0, node(1001).0];
    want.sort();
    diff.sort();
    assert_eq!(diff, want);
    assert!(!bad.get());
}

// ---- #524, D-7: the reader of a snapshot commit (SnapFile) ----

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{Listed, PackName, SharedPacks, SnapName};
use storage_engine::conformance::{TestRefs, node as node_bytes};
use storage_engine::{Clock, ManualClock, Reader, Store, Tuning, Writer};

/// The longest real time that a test waits for another thread. Only a broken
/// reader makes a test wait so long.
const WAIT: Duration = Duration::from_secs(30);

/// The memory backend, with a count of the reads of snapshot objects and of
/// pack tables (a read that ends at the end of a pack), and a gate: when set,
/// the next snapshot read says so on its first channel and waits for the
/// second one.
struct Watched {
    m: Arc<MemShared>,
    snap_reads: AtomicUsize,
    table_reads: AtomicUsize,
    gate: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}

impl Watched {
    fn new() -> Arc<Watched> {
        Arc::new(Watched {
            m: Arc::new(MemShared::new()),
            snap_reads: AtomicUsize::new(0),
            table_reads: AtomicUsize::new(0),
            gate: Mutex::new(None),
        })
    }

    /// The snapshot and table reads since the last call.
    fn reads(&self) -> (usize, usize) {
        (self.snap_reads.swap(0, Ordering::SeqCst), self.table_reads.swap(0, Ordering::SeqCst))
    }
}

impl SharedPacks for Watched {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        if off + buf.len() as u64 >= name.len {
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
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.m.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.snap_reads.fetch_add(1, Ordering::SeqCst);
        let gate = self.gate.lock().unwrap().take();
        if let Some((entered, open)) = gate {
            entered.send(()).unwrap();
            // A bound, so that a broken test ends.
            open.recv_timeout(WAIT).unwrap();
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

/// A store on `packs` and the values of its memory backend, on a manual clock.
fn mem_store(packs: &Arc<Watched>, scratch: &std::path::Path, t: Tuning) -> Store {
    let p: Arc<dyn SharedPacks> = packs.clone();
    let mut s = Store::new(p, packs.m.clone(), scratch.to_path_buf());
    let c: Arc<dyn Clock> = ManualClock::new();
    s.clock = c;
    s.t = t;
    s
}

/// The objects (id and bytes), the nodes from the leaves up, and the root.
type Tree = (Vec<(ObjectId, Vec<u8>)>, Vec<ObjectId>, ObjectId);

/// A tag `t` with a snapshot object over `n` objects, under nodes of at
/// most `fan` ids.
fn tag_tree(s: &Store, n: u64, fan: usize, size: impl Fn(u64) -> usize) -> Tree {
    let mut rng = Rng(0x5eed_0524);
    let w = Writer::open(s).unwrap();
    let objects: Vec<(ObjectId, Vec<u8>)> = (0..n)
        .map(|i| {
            let b = rng.bytes(size(i));
            (w.put(&b).unwrap(), b)
        })
        .collect();
    let mut level: Vec<ObjectId> = objects.iter().map(|(id, _)| *id).collect();
    let (mut kind, mut nodes) = (0u8, Vec::new());
    let root = loop {
        let next: Vec<ObjectId> = level
            .chunks(fan)
            .map(|c| {
                let refs: Vec<(ObjectId, u8)> = c.iter().map(|id| (*id, kind)).collect();
                w.put_node(&node_bytes(c), &refs).unwrap()
            })
            .collect();
        kind += 1;
        nodes.extend(&next);
        if next.len() == 1 {
            break next[0];
        }
        level = next;
    };
    let tag = w.publish_with_snapshot("t", root, kind, b"", &TestRefs).unwrap();
    w.close().unwrap();
    assert!(tag.snap.is_some(), "the tag has a snapshot object");
    (objects, nodes, root)
}

/// The tuning of the tests below: snapshot pages of 4 KiB (one node of 100
/// ids each), a ranged read of the object.
fn ranged_tuning() -> Tuning {
    Tuning {
        snapshot: SnapshotCfg { page_bytes: 4096, ..SnapshotCfg::default() },
        snapshot_whole_max: 0,
        ..Tuning::default()
    }
}

/// #524: a lookup that waits for a page read of the backend does not stop a
/// lookup of a kept page in another thread of the same reader.
#[test]
fn a_slow_page_read_does_not_block_other_reads() {
    let scratch = tempfile::tempdir().unwrap();
    let packs = Watched::new();
    let s = mem_store(&packs, scratch.path(), ranged_tuning());
    let (_, nodes, _) = tag_tree(&s, 1600, 100, |i| 50 + (i % 50) as usize);
    let (a, b) = (nodes[0], nodes[1]);
    let want_b = Reader::open_tag(&s, "t", false).unwrap().get(&b).unwrap();
    // A new reader: the first lookup opens the object and keeps the page of
    // `a`. Each node fills a page of its own, so the page of `b` is not kept.
    let r = Reader::open_tag(&s, "t", false).unwrap();
    let want_a = r.get(&a).unwrap();

    let (entered_tx, entered) = mpsc::channel();
    let (open, open_rx) = mpsc::channel();
    *packs.gate.lock().unwrap() = Some((entered_tx, open_rx));
    let (done_tx, done) = mpsc::channel();
    let (slow, other) = std::thread::scope(|sc| {
        let slow = sc.spawn(|| r.get(&b));
        // The read of the page of `b` waits at the gate now.
        entered.recv_timeout(WAIT).expect("the page read of b reached the backend");
        let r = &r;
        sc.spawn(move || done_tx.send(r.get(&a)).unwrap());
        let other = done.recv_timeout(WAIT);
        open.send(()).unwrap();
        (slow.join().unwrap(), other)
    });
    let other = other.expect("a lookup of a kept page returns while a page read waits");
    assert_eq!(other.unwrap(), want_a, "the kept page gives the right bytes");
    assert_eq!(slow.unwrap(), want_b, "the slow read gives the right bytes");
}

/// D-7, #524: an object above `Tuning::snapshot_whole_max` opens with one
/// ranged read (tail and roots) and then reads only the pages that a lookup
/// needs; a kept page is not read again, and the cache holds at most its
/// byte limit. At or below the limit, the open and all lookups are one read.
#[test]
fn a_big_object_reads_pages_on_demand() {
    let scratch = tempfile::tempdir().unwrap();
    let packs = Watched::new();
    let s = mem_store(&packs, scratch.path(), ranged_tuning());
    let (objects, nodes, root) = tag_tree(&s, 1600, 100, |i| 50 + (i % 50) as usize);
    let len = s.tag("t").unwrap().snap.unwrap().len;
    assert!(len > 64 << 10, "the object is longer than the first read: {len}");
    packs.reads();

    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(packs.reads(), (0, 0), "the open of a reader reads nothing of the object");
    r.get(&nodes[0]).unwrap();
    assert_eq!(packs.reads(), (2, 0), "the first lookup: one read at the open, one page");
    r.get(&nodes[0]).unwrap();
    assert_eq!(packs.reads(), (0, 0), "a kept page is not read again");
    r.get(&nodes[1]).unwrap();
    assert_eq!(packs.reads(), (1, 0), "another node: its page only");
    let (id, want) = &objects[7];
    assert_eq!(r.len_of(id).unwrap(), Some(want.len() as u32));
    assert_eq!(packs.reads(), (2, 0), "a place: its location page and its dictionary page, no pack table");
    assert!(r.get(id).unwrap() == *want, "an object reads back");
    let (snap, tables) = packs.reads();
    assert!(snap <= 1 && tables == 0, "a read of the object: at most the node page that can hold its id ({snap}), no table ({tables})");
    r.get(id).unwrap();
    assert_eq!(packs.reads(), (0, 0), "the pages are kept");

    // At or below the limit: one read of the whole object, then none.
    let mut t = ranged_tuning();
    t.snapshot_whole_max = len;
    let s = mem_store(&packs, scratch.path(), t);
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(r.get(&root).unwrap().len() % 33, 0);
    for (id, want) in &objects {
        assert!(r.get(id).unwrap() == *want, "an object reads back from the local copy");
    }
    for id in &nodes {
        r.get(id).unwrap();
    }
    assert_eq!(packs.reads().0, 1, "one read of the whole object for the open and all lookups");

    // The cache never holds more than its limit.
    let cfg = SnapshotCfg { page_bytes: 4096, ..SnapshotCfg::default() };
    let all: Vec<Node> = (0..3000).map(node).collect();
    let mut rng = Rng(0x5eed_0005);
    let dir = tempfile::tempdir().unwrap();
    let spool = build(dir.path(), &Blake3_256, cfg, &all, &[], &mut rng);
    let bytes = std::fs::read(spool.path()).unwrap();
    let (reads, bad) = (Cell::new(0), Cell::new(false));
    let limit = 5 * 4096;
    let r = ranged(&bytes, &reads, &bad, 4096).unwrap().with_cache(limit);
    for (id, kind, data) in &all {
        assert_eq!(r.node(id).unwrap(), Some((*kind, data.clone())));
        assert!(r.cache_bytes() <= limit, "the cache holds {} bytes, limit {limit}", r.cache_bytes());
    }
    assert!(r.cache_bytes() > 0);
    let before = reads.get();
    let (id, kind, data) = all.last().unwrap();
    assert_eq!(r.node(id).unwrap(), Some((*kind, data.clone())));
    assert_eq!(reads.get(), before, "the last page is kept");
    assert!(!bad.get());
}

/// D-7: roots of more than the 64 KiB of the first read of `open` (here
/// 1,300 pages of 4 KiB) are in the first read of a reader of a commit, so
/// the open is still one read.
#[test]
fn long_roots_are_in_the_first_read() {
    let scratch = tempfile::tempdir().unwrap();
    let packs = Watched::new();
    let s = mem_store(&packs, scratch.path(), ranged_tuning());
    let (_, nodes, _) = tag_tree(&s, 60_000, 100, |i| 20 + (i % 20) as usize);
    let name = s.tag("t").unwrap().snap.unwrap();
    let mut bytes = vec![0; name.len as usize];
    assert_eq!(packs.m.snap_read(name, 0, &mut bytes).unwrap(), bytes.len());
    let reads = Cell::new(0);
    let roots = reader(&bytes, &reads, &Blake3_256).unwrap().root_bytes();
    assert!(roots > 64 << 10, "the roots are longer than 64 KiB: {roots} bytes of {}", bytes.len());
    packs.reads();

    let r = Reader::open_tag(&s, "t", false).unwrap();
    r.get(&nodes[0]).unwrap();
    assert_eq!(packs.reads(), (2, 0), "the first lookup: one read at the open, one page");
}

/// D-8, 49-06: the pack of a place comes from the dictionary page of its
/// index, also when the dictionary has many more pages than the cache holds.
#[test]
fn place_finds_the_pack_from_the_dictionary() {
    let scratch = tempfile::tempdir().unwrap();
    let packs = Watched::new();
    // Each object of 64 bytes or more is a pack of its own; pages of 512
    // bytes hold 12 dictionary entries (125 pages); the cache holds 4 pages.
    let t = Tuning {
        small_object_max: 32,
        large_object_min: 64,
        snapshot: SnapshotCfg { page_bytes: 512, ..SnapshotCfg::default() },
        snapshot_whole_max: 0,
        snapshot_cache: 2048,
        ..Tuning::default()
    };
    let s = mem_store(&packs, scratch.path(), t);
    let (objects, _, _) = tag_tree(&s, 1500, 12, |i| 100 + (i % 200) as usize);
    let commit = s.tag("t").unwrap();
    let listed = storage_engine::pack_list::commit_pack_vec(&s, &commit).unwrap();
    assert!(listed.len() >= 1500, "{} packs", listed.len());
    // Above the first read of an open, so pages are read on demand.
    let len = commit.snap.unwrap().len;
    assert!(len > 64 << 10, "{len} bytes");
    packs.reads();

    let r = Reader::open_tag(&s, "t", false).unwrap();
    for (id, want) in objects.iter().rev() {
        assert_eq!(r.len_of(id).unwrap(), Some(want.len() as u32), "the raw length from the table");
        assert!(r.get(id).unwrap() == *want, "the object reads back from its pack");
    }
    let ids: Vec<ObjectId> = objects.iter().map(|(id, _)| *id).collect();
    let want: Vec<Vec<u8>> = objects.iter().map(|(_, b)| b.clone()).collect();
    assert!(r.get_many(&ids).unwrap() == want, "a batch reads back");
    let (snap, tables) = packs.reads();
    assert_eq!(tables, 0, "no pack table is read");
    assert!(snap > 125, "the 125 dictionary pages are read again when the cache is full: {snap} reads");
}

/// A page that zstd does not make shorter is stored as it is (stored length
/// = raw length); a page that zstd makes shorter is one zstd frame. Both kinds
/// are in one object, and each node reads back.
#[test]
fn raw_and_zstd_pages_are_in_one_object_and_read_back() {
    use storage_engine::snapshot::INDEX_ENTRY;
    let hasher: &'static dyn ObjectHasher = &Blake3_256;
    let mut rng = Rng(0x5eed_0007);
    // 1000 bytes each: random bytes (zstd cannot make them shorter) or one
    // byte value (a short frame). A page of 1100 bytes holds one node.
    let nodes: Vec<Node> = (0..40u8)
        .map(|i| {
            let bytes = if i % 2 == 0 { rng.bytes(1000) } else { vec![i; 1000] };
            (hasher.id(&bytes), 2, bytes)
        })
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let cfg = SnapshotCfg { page_bytes: 1100, ..SnapshotCfg::default() };
    let spool = build(dir.path(), hasher, cfg, &nodes, &[], &mut rng);
    let bytes = std::fs::read(spool.path()).unwrap();

    // The node part is the first section of the tail: entries u64, pages
    // u64, root offset u64, root length u64, levels u8. Its root has one
    // index entry per page (one level).
    let tail = &bytes[bytes.len() - TAIL..];
    let at = |b: &[u8], i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let (pages, root_off, root_len, levels) = (at(tail, 8), at(tail, 16) as usize, at(tail, 24) as usize, tail[32]);
    assert_eq!((pages, levels, root_len), (40, 1, 40 * INDEX_ENTRY));
    let (mut raw, mut zstd) = (0, 0);
    for e in bytes[root_off..root_off + root_len].chunks(INDEX_ENTRY) {
        let n = |i: usize| u32::from_le_bytes(e[i..i + 4].try_into().unwrap());
        let (stored, len) = (n(33 + 8), n(33 + 12));
        if stored == len { raw += 1 } else { assert!(stored < len); zstd += 1 }
    }
    assert_eq!((raw, zstd), (20, 20), "20 raw pages and 20 zstd pages");

    let reads = Cell::new(0);
    let r = reader(&bytes, &reads, hasher).unwrap();
    for (id, kind, data) in &nodes {
        assert_eq!(r.node(id).unwrap(), Some((*kind, data.clone())), "node {}", id.to_hex());
    }
}

/// `Compression::None` in the config of a build: every page is raw, also a
/// page that zstd makes much shorter, and every node reads back.
#[test]
fn no_compression_gives_only_raw_pages() {
    use storage_engine::snapshot::INDEX_ENTRY;
    use storage_engine::Compression;
    let hasher: &'static dyn ObjectHasher = &Blake3_256;
    let mut rng = Rng(0x5eed_0008);
    let nodes: Vec<Node> = (0..40u8)
        .map(|i| {
            let bytes = vec![i; 1000];
            (hasher.id(&bytes), 2, bytes)
        })
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let cfg = SnapshotCfg { page_bytes: 1100, compression: Compression::None, ..SnapshotCfg::default() };
    let spool = build(dir.path(), hasher, cfg, &nodes, &[], &mut rng);
    let bytes = std::fs::read(spool.path()).unwrap();
    let tail = &bytes[bytes.len() - TAIL..];
    let at = |b: &[u8], i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let (pages, root_off, root_len, levels) = (at(tail, 8), at(tail, 16) as usize, at(tail, 24) as usize, tail[32]);
    assert_eq!((pages, levels, root_len), (40, 1, 40 * INDEX_ENTRY));
    for e in bytes[root_off..root_off + root_len].chunks(INDEX_ENTRY) {
        let n = |i: usize| u32::from_le_bytes(e[i..i + 4].try_into().unwrap());
        assert_eq!(n(33 + 8), n(33 + 12), "a page is raw");
    }
    let reads = Cell::new(0);
    let r = reader(&bytes, &reads, hasher).unwrap();
    for (id, kind, data) in &nodes {
        assert_eq!(r.node(id).unwrap(), Some((*kind, data.clone())), "node {}", id.to_hex());
    }
}

/// The pages of a writer follow its compression only for `None`: a zstd
/// level of the objects does not change the level of the pages.
#[test]
fn the_snapshot_config_of_a_writer_follows_no_compression() {
    use storage_engine::{Compression, Tuning};
    let t = Tuning { compression: Compression::None, ..Tuning::default() };
    assert_eq!(t.snapshot_cfg().compression, Compression::None);
    let t = Tuning { compression: Compression::Zstd(19), ..Tuning::default() };
    assert_eq!(t.snapshot_cfg().compression, SnapshotCfg::default().compression);
    let bad = SnapshotCfg { compression: Compression::Zstd(100_000), ..SnapshotCfg::default() };
    let dir = tempfile::tempdir().unwrap();
    assert!(storage_engine::snapshot::SnapshotBuilder::new(dir.path(), &Blake3_256, bad, storage_engine::snapshot::Origin { writer: storage_engine::WriterId(1), num: 1 }).is_err());
}
