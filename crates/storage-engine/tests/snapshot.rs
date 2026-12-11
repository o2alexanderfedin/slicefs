//! The snapshot metadata object (D-09, OBJ-02): a builder that writes it as a
//! stream to a spool file with bounded RAM, and a reader that reads it by
//! ranges.

use object_core::hash::{Blake3_256, ObjectHasher, Sha256};
use std::cell::Cell;
use storage_engine::snapshot::{Origin, SnapshotBuilder, SnapshotCfg, SnapshotReader, Spool};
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

/// A reader over the bytes of a spool file; `reads` counts the ranged reads.
fn reader<'a>(
    bytes: &'a [u8],
    reads: &'a Cell<u32>,
    hasher: &'static dyn ObjectHasher,
) -> Result<SnapshotReader<impl Fn(u64, &mut [u8]) -> Result<()> + 'a>> {
    let read = move |off: u64, buf: &mut [u8]| -> Result<()> {
        reads.set(reads.get() + 1);
        let at = off as usize;
        buf.copy_from_slice(&bytes[at..at + buf.len()]);
        Ok(())
    };
    SnapshotReader::open(read, bytes.len() as u64, hasher)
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
