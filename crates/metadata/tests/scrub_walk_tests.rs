//! The bounded walk of one commit (`metadata::scrub_walk`, plan 41-22).
//!
//! The commits here are made of toy objects (`TestRefs`: kind 0 is a chunk,
//! kind `n` is a node of ids of kind `n - 1`), so a test controls the shape of
//! the graph and the pack layout.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use metadata::scrub_walk::{Finding, Limits, Problem, ScrubCounts, scrub_commit, scrub_with};
use storage::mem_shared::{MemShared, Switch};
use storage::{PackName, SharedPacks, Space, Values};
use storage_engine::conformance::{Rng, TestRefs, node};
use storage_engine::{ObjectId, Reader, Store, Writer};

/// Backend that counts the bytes that are read from the packs.
struct Counting {
    inner: Arc<MemShared>,
    read: AtomicU64,
}

impl SharedPacks for Counting {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.inner.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        let n = self.inner.read(name, off, buf)?;
        self.read.fetch_add(n as u64, Ordering::SeqCst);
        Ok(n)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        SharedPacks::remove(&*self.inner, names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.each(f)
    }
    fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
        storage::SharedPacks::snap_write(&*self.inner, name, from)
    }
    fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        storage::SharedPacks::snap_read(&*self.inner, name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
        storage::SharedPacks::snap_each(&*self.inner, f)
    }
    fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
        storage::SharedPacks::snap_remove(&*self.inner, names)
    }
}

struct Fixture {
    mem: Arc<MemShared>,
    counting: Arc<Counting>,
    store: Store,
    scratch: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let mem = Arc::new(MemShared::new());
        let counting = Arc::new(Counting { inner: mem.clone(), read: AtomicU64::new(0) });
        let scratch = tempfile::tempdir().unwrap();
        let store = Store::new(counting.clone(), mem.clone(), scratch.path().join("engine"));
        Fixture { mem, counting, store, scratch }
    }

    fn writer(&self) -> Writer {
        Writer::open_branch(&self.store, "b", &mut |_, _| Ok(())).unwrap()
    }

    fn reader(&self, hold: bool) -> Reader {
        Reader::open_branch(&self.store, "b", hold).unwrap()
    }

    fn dir(&self) -> std::path::PathBuf {
        self.scratch.path().join("scrub")
    }

    fn scrub(&self, r: &Reader) -> (ScrubCounts, Vec<Finding>) {
        let mut found = Vec::new();
        let counts = scrub_commit(r, &TestRefs, &self.dir(), &mut |f| found.push(f)).unwrap();
        (counts, found)
    }

    /// The temp files that the sorters left.
    fn left(&self) -> usize {
        std::fs::read_dir(self.dir()).map(|d| d.count()).unwrap_or(0)
    }
}

/// Bytes that do not compress.
fn noise(n: u64, len: usize) -> Vec<u8> {
    Rng::new(n).bytes(len)
}

/// A node of kind `kind` over the objects `ids` of kind `kind - 1`.
fn put_node(w: &Writer, kind: u8, ids: &[ObjectId]) -> ObjectId {
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, kind - 1)).collect();
    w.put_node(&node(ids), &refs).unwrap()
}

/// A commit with three leaf nodes of chunks. Two of them share chunks.
/// Returns the chunks (the first chunk is the first object of the pack).
/// The pack whose first object is `id`. The chunks of `tree` are in a small
/// pack, and its nodes in an ordinary pack; the list order of the two packs
/// follows their keys, which change from run to run.
fn pack_that_starts_with(f: &Fixture, id: ObjectId) -> PackName {
    let mut names = Vec::new();
    f.mem
        .each(&mut |l| {
            names.push(l.name);
            Ok(())
        })
        .unwrap();
    let first = |n: &PackName| storage_engine::read_table(&*f.mem, *n).unwrap().entries[0].0;
    names.into_iter().find(|n| first(n) == id).expect("a pack that starts with the object")
}

fn tree(f: &Fixture) -> Vec<ObjectId> {
    let w = f.writer();
    let chunks: Vec<ObjectId> = (0..7).map(|n| w.put(&noise(n, 3000)).unwrap()).collect();
    let a = put_node(&w, 1, &chunks[0..4]);
    let b = put_node(&w, 1, &chunks[2..6]);
    let c = put_node(&w, 1, &chunks[5..7]);
    let root = put_node(&w, 2, &[a, b, c]);
    w.commit(root, 2, b"").unwrap();
    w.close().unwrap();
    chunks
}

#[test]
fn a_clean_commit_has_no_finding_and_every_object_is_counted_once() {
    let f = Fixture::new();
    let chunks = tree(&f);
    let r = f.reader(true);
    let (counts, found) = f.scrub(&r);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(counts, ScrubCounts { nodes: 4, chunks: chunks.len() as u64 }, "the root, 3 nodes and 7 chunks that three nodes list 10 times");
    assert_eq!(counts.objects(), 11);
    assert_eq!(f.left(), 0, "the temp files are removed");
    r.close().unwrap();
}

/// 200 nodes that list the same 64 chunks of 64 KiB (a 4 MiB file) and one
/// chunk of their own: the shared chunks are read once, not 200 times.
#[test]
fn scrub_reads_each_shared_chunk_once() {
    let f = Fixture::new();
    let w = f.writer();
    let shared: Vec<ObjectId> = (0..64).map(|n| w.put(&noise(n, 64 << 10)).unwrap()).collect();
    let mut nodes = Vec::new();
    for n in 0..200 {
        let own = w.put(&noise(1000 + n, 4000)).unwrap();
        let mut ids = shared.clone();
        ids.push(own);
        nodes.push(put_node(&w, 1, &ids));
    }
    let root = put_node(&w, 2, &nodes);
    w.commit(root, 2, b"").unwrap();
    w.close().unwrap();
    let packs = f.mem.pack_bytes();
    let r = f.reader(false);
    f.counting.read.store(0, Ordering::SeqCst);
    let (counts, found) = f.scrub(&r);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(counts.chunks, 64 + 200, "the unique chunks");
    assert_eq!(counts.nodes, 201);
    let read = f.counting.read.load(Ordering::SeqCst);
    assert!(read < 2 * packs, "{read} bytes read from {packs} bytes of packs: a shared chunk was read again");
}

#[test]
fn a_missing_object_is_missing_not_damaged() {
    let f = Fixture::new();
    let w = f.writer();
    let have = w.put(&noise(1, 500)).unwrap();
    // A node that lists a chunk that no pack has (a plain put checks no link).
    let lost = storage_engine::object_id(b"no pack has this chunk");
    let leaf = w.put(&node(&[have, lost])).unwrap();
    w.commit(leaf, 1, b"").unwrap();
    w.close().unwrap();
    let r = f.reader(false);
    let (counts, found) = f.scrub(&r);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].id, found[0].kind, found[0].problem), (lost, 0, Problem::Missing), "{found:?}");
    assert_eq!(found[0].via, r.commit().root.to_hex());
    assert_eq!(counts, ScrubCounts { nodes: 1, chunks: 1 });
}

/// A flipped byte in the first object of the pack of the chunks: that object
/// is `Damaged`, and the objects that are near it in the same read are still
/// read.
#[test]
fn a_damaged_chunk_is_damaged_and_the_others_are_read() {
    let f = Fixture::new();
    let chunks = tree(&f);
    let pack = pack_that_starts_with(&f, chunks[0]);
    f.mem.damage(pack, 0);
    let r = f.reader(true);
    let (counts, found) = f.scrub(&r);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].id, found[0].problem), (chunks[0], Problem::Damaged), "{found:?}");
    assert_eq!(counts, ScrubCounts { nodes: 4, chunks: chunks.len() as u64 - 1 });
    assert_eq!(f.left(), 0);
    r.close().unwrap();
}

/// A read that the backend fails is `Io`, never `Damaged` or `Missing`, at each
/// read of the scrub in turn.
#[test]
fn an_io_error_is_io() {
    let f = Fixture::new();
    tree(&f);
    let r = f.reader(false);
    f.mem.fail_reads(true);
    let (_, found) = f.scrub(&r);
    f.mem.fail_reads(false);
    assert!(f.mem.fired(Switch::FailReads) > 0);
    assert_eq!(found.len(), 1, "the root cannot be read, so nothing else is reached: {found:?}");
    assert_eq!((found[0].problem, found[0].id), (Problem::Io, r.commit().root), "{found:?}");

    let mut failed = 0;
    for skip in 0..200 {
        f.mem.fail_read_once_after(skip);
        let (_, found) = f.scrub(&r);
        if f.mem.take_fail_read_once_after().is_some() {
            // The scrub made fewer reads than `skip`: every point is done.
            assert!(found.is_empty(), "{found:?}");
            break;
        }
        failed += 1;
        assert!(found.iter().all(|x| x.problem == Problem::Io), "read {skip}: {found:?}");
    }
    assert!(failed > 0, "some read failed");
    assert!(f.mem.fired(Switch::FailReadOnce) > 0);
}

/// A hold that is gone is no damage: the collector can have freed the commit.
/// The scrub stops with an error and reports no finding.
#[test]
fn a_lost_hold_stops_the_scrub_and_is_no_finding() {
    let f = Fixture::new();
    let chunks = tree(&f);
    let r = f.reader(true);
    r.release().unwrap();
    assert!(r.len_of(&chunks[0]).unwrap().is_some());
    let mut found = Vec::new();
    let limits = Limits { renew_every: Duration::ZERO, ..Limits::default() };
    let err = scrub_with(&r, &TestRefs, &f.dir(), &mut |x| found.push(x), limits).unwrap_err();
    assert!(err.to_string().contains("hold"), "{err}");
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(f.left(), 0, "the temp files are removed also on an error");
}

/// A hold that lives is renewed during the walk (the lease record changes).
#[test]
fn the_walk_renews_the_hold() {
    let f = Fixture::new();
    tree(&f);
    let r = f.reader(true);
    let seen = |m: &MemShared| {
        let keys = m.list(Space::Lease, "", None, 10).unwrap();
        keys.into_iter().map(|(k, _)| m.get(Space::Lease, &k).unwrap().unwrap()).collect::<Vec<_>>()
    };
    let before = seen(&f.mem);
    assert_eq!(before.len(), 1);
    let mut found = Vec::new();
    let limits = Limits { renew_every: Duration::ZERO, ..Limits::default() };
    scrub_with(&r, &TestRefs, &f.dir(), &mut |x| found.push(x), limits).unwrap();
    assert!(found.is_empty());
    let after = seen(&f.mem);
    assert_eq!(after.len(), 1);
    assert_ne!(before, after, "the lease was renewed");
    r.close().unwrap();
}

/// A set of two ids: a node that is seen again after the set was emptied is
/// walked again, and nothing is missed.
#[test]
fn a_small_visited_set_walks_a_node_again_and_misses_nothing() {
    let f = Fixture::new();
    let chunks = tree(&f);
    let pack = pack_that_starts_with(&f, chunks[0]);
    f.mem.damage(pack, 0);
    let r = f.reader(false);
    let mut found = Vec::new();
    let counts = scrub_with(&r, &TestRefs, &f.dir(), &mut |x| found.push(x), Limits { visited: 2, ..Limits::default() }).unwrap();
    let ids: Vec<ObjectId> = found.iter().map(|x| x.id).collect();
    assert_eq!(ids, vec![chunks[0]], "{found:?}");
    assert_eq!(counts.chunks, chunks.len() as u64 - 1, "the chunks are still unique");
    assert!(counts.nodes >= 4, "{counts:?}");
}
