//! Snapshot objects in the backends (D-09, D-17): an object that the builder
//! spools is stored at `snap/<h2>/<hex>`, listed, read back by ranges and
//! removed.

use object_core::hash::{Blake3_256, ObjectHasher};
use std::cell::Cell;
use std::sync::Arc;
use storage::mem_shared::MemShared;
use storage::{PackKey, SharedDir, SharedPacks, SnapName};
use storage_engine::snapshot::{Origin, SnapshotBuilder, SnapshotCfg, SnapshotReader, Spool};
use storage_engine::{Error, Loc, ObjectId, WriterId};

const NODES: u64 = 5_000;
const LOOKS: u64 = 20;
/// Small pages, so a lookup reads a small part of the object.
const PAGE: usize = 4096;

/// A small random generator (xorshift), so a run is the same each time.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Node `i`: random bytes (they do not compress), the id is their hash.
fn node(i: u64) -> (ObjectId, u8, Vec<u8>) {
    let mut rng = Rng(0x9e37_79b9 ^ (i + 1).wrapping_mul(0x1000_0001));
    let bytes: Vec<u8> = (0..40 + i % 40).map(|_| rng.next() as u8).collect();
    (Blake3_256.id(&bytes), 2 + (i % 8) as u8, bytes)
}

/// Location `i`, in one of 8 packs of 8 MiB.
fn place(i: u64) -> (ObjectId, ObjectId, u64, Loc) {
    let loc = Loc { pack: 0, off: (i % 4000) as u32 * 2000, stored: 1500, raw: 2000, kind: 1 };
    let pack = Blake3_256.id(format!("pack {}", i % 8).as_bytes());
    (Blake3_256.id(format!("object {i}").as_bytes()), pack, 8 << 20, loc)
}

fn build(dir: &std::path::Path) -> Spool {
    let cfg = SnapshotCfg { page_bytes: PAGE, ..SnapshotCfg::default() };
    let origin = Origin { writer: WriterId(0x5a17), num: 7 };
    let mut b = SnapshotBuilder::new(dir, &Blake3_256, cfg, origin).unwrap();
    for i in 0..NODES {
        let (id, kind, bytes) = node(i);
        b.add_node(id, kind, &bytes).unwrap();
        let (id, pack, len, loc) = place(i);
        b.add_location(id, pack, len, loc).unwrap();
    }
    b.finish().unwrap()
}

fn listed(p: &dyn SharedPacks) -> Vec<SnapName> {
    let mut out = Vec::new();
    p.snap_each(&mut |n| {
        out.push(n);
        Ok(())
    })
    .unwrap();
    out
}

/// Stores a built object, lists it, reads 20 nodes and 20 locations through
/// ranged reads, and removes it. Gives the bytes that the reads got.
fn store_and_read(p: &dyn SharedPacks, spool: &Spool) -> u64 {
    let name = SnapName { key: PackKey(spool.key.0), len: spool.len };
    p.snap_write(name, &std::fs::File::open(spool.path()).unwrap()).unwrap();
    assert_eq!(listed(p), [name]);

    let got = Cell::new(0u64);
    let read = |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
        let n = p.snap_read(name, off, buf)?;
        got.set(got.get() + n as u64);
        match n == buf.len() {
            true => Ok(()),
            false => Err(Error::Corrupt("a short read".into())),
        }
    };
    let r = SnapshotReader::open(read, name.len, &Blake3_256).unwrap();
    let mut rng = Rng(0x7ace_0001);
    for _ in 0..LOOKS {
        let i = rng.next() % NODES;
        let (id, kind, bytes) = node(i);
        assert_eq!(r.node(&id).unwrap(), Some((kind, bytes)), "node {i}");
        let i = rng.next() % NODES;
        let (id, pack, len, loc) = place(i);
        let (k, l, at) = r.location(&id).unwrap().expect("a location");
        assert_eq!((k, l, at.off, at.stored, at.raw), (pack, len, loc.off, loc.stored, loc.raw), "location {i}");
    }
    assert_eq!(r.origin(), Origin { writer: WriterId(0x5a17), num: 7 });

    p.snap_remove(&[name]).unwrap();
    p.snap_remove(&[name]).unwrap();
    assert!(listed(p).is_empty());
    got.get()
}

/// Tracer (D-09, D-17): a snapshot object that the builder spools is stored
/// at `snap/<h2>/<hex>` on a directory and in memory, listed with its length,
/// and read back by ranges: the reads get fewer bytes than the object has.
#[test]
fn a_snapshot_object_is_stored_and_read_by_ranges() {
    let scratch = tempfile::tempdir().unwrap();
    let spool = build(scratch.path());
    assert_eq!(std::fs::metadata(spool.path()).unwrap().len(), spool.len);

    let dir = tempfile::tempdir().unwrap();
    let d = SharedDir::open(dir.path()).unwrap();
    let key = PackKey(spool.key.0);
    let name = SnapName { key, len: spool.len };
    d.snap_write(name, &std::fs::File::open(spool.path()).unwrap()).unwrap();
    let at = dir.path().join("snap").join(key.path());
    assert_eq!(std::fs::read(&at).unwrap(), std::fs::read(spool.path()).unwrap(), "{}", at.display());
    let h2 = at.parent().unwrap().file_name().unwrap().to_str().unwrap().to_string();
    assert_eq!(h2, key.to_string()[2..4], "the <h2> folder");
    d.snap_remove(&[name]).unwrap();

    let mem: Arc<dyn SharedPacks> = Arc::new(MemShared::new());
    for (what, p) in [("directory", &d as &dyn SharedPacks), ("memory", &*mem)] {
        let got = store_and_read(p, &spool);
        println!("{what}: the reads got {got} of {} bytes", spool.len);
        assert!(got < spool.len / 2, "{what}: the reads got {got} of {} bytes", spool.len);
    }
    // The copy left no part in `temp/`.
    assert_eq!(std::fs::read_dir(dir.path().join("temp")).unwrap().count(), 0);
}
