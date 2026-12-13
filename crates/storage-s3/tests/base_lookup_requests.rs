//! D-9 (49-OWNER-DECISIONS): the S3 cost of the base lookup of a lean
//! writer. The writer opens each base snapshot object one time: a base of at
//! most `Tuning::snapshot_whole_max` bytes is one GET into a local file, a
//! bigger base is read page by page, and each page is read at most one time
//! while the page cache holds it.
//!
//! The S3 side is the stub of `common/stub.rs`: its waits run on paused tokio
//! time. The engine runs on a `ManualClock`. Each test has a real-time
//! watchdog.

mod common;
#[path = "common/stub.rs"]
#[allow(dead_code, reason = "these tests use a part of the stub")]
mod stub_server;

use common::{config, paused_shared};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use storage::SnapName;
use storage_engine::conformance::{node, TestRefs};
use storage_engine::snapshot::{SnapshotCfg, SnapshotReader, DICT_ENTRY, LOC_ENTRY};
use storage_engine::{Clock, ManualClock, ObjectId, Store, Tuning, Writer};
use stub_server::Stub;

const LIMIT: Duration = Duration::from_secs(300);

/// The objects of the base, and the new objects of the lean writer.
const OBJECTS: u64 = 1_000;

/// The ids of one node of a tree: a node fits a snapshot page of 4 KiB.
const FAN: usize = 100;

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

/// An object of the middle size (5,000 bytes, above `small_object_max`): the
/// dedup map does not have it, so the base lookup finds it.
fn object(n: u64) -> Vec<u8> {
    noise(n, 5_000)
}

/// An engine store on the stub, on `clock`, with the sizes of `t`.
fn engine(stub: &Stub, scratch: &Path, clock: &Arc<ManualClock>, t: Tuning) -> Store {
    let cfg = config(&stub.url, "ACCESSKEYTEXT", "SECRETKEYTEXT");
    let (packs, values) = paused_shared(&cfg);
    let mut s = Store::new(packs, values, scratch.to_path_buf());
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s.t = t;
    s
}

/// Puts `objects` and a tree of nodes of at most `FAN` ids over them (leaf
/// nodes of kind 1, a root of kind 2). Gives the root.
fn put_tree(w: &Writer, objects: impl Iterator<Item = Vec<u8>>) -> ObjectId {
    let ids: Vec<ObjectId> = objects.map(|o| w.put(&o).unwrap()).collect();
    let leaves: Vec<ObjectId> = ids
        .chunks(FAN)
        .map(|c| {
            let refs: Vec<(ObjectId, u8)> = c.iter().map(|id| (*id, 0)).collect();
            w.put_node(&node(c), &refs).unwrap()
        })
        .collect();
    assert!(leaves.len() <= FAN, "two levels are enough");
    let refs: Vec<(ObjectId, u8)> = leaves.iter().map(|id| (*id, 1)).collect();
    w.put_node(&node(&leaves), &refs).unwrap()
}

/// The pages of the location table and of the dictionary of the base.
fn pages(s: &Store, name: SnapName) -> (u64, u64) {
    let read = |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
        let n = s.packs.snap_read(name, off, buf)?;
        assert_eq!(n, buf.len(), "a short read of a snapshot object");
        Ok(())
    };
    let r = SnapshotReader::open(read, name.len, s.hasher).unwrap();
    let page = s.t.snapshot.page_bytes;
    (r.location_count().div_ceil((page / LOC_ENTRY) as u64), r.pack_count().div_ceil((page / DICT_ENTRY) as u64))
}

/// The base: the tag `base` with a snapshot object over `OBJECTS` objects,
/// in pages of 4 KiB. Gives its snapshot object.
fn publish_base(s: &Store) -> SnapName {
    let w = Writer::open(s).unwrap();
    let root = put_tree(&w, (0..OBJECTS).map(object));
    let c = w.publish_with_snapshot("base", root, 2, b"", &TestRefs).unwrap();
    w.close().unwrap();
    c.snap.expect("the tag has a snapshot object")
}

/// A lean writer with the base `name` puts `OBJECTS` new objects and the
/// `OBJECTS` objects of the base. Gives the requests of its open and its
/// puts by class, and the lookups that found a pack.
fn lean_puts(stub: &Stub, s: &Store, name: SnapName) -> (BTreeMap<&'static str, usize>, u64) {
    stub.seen_by_class();
    let lean = Writer::open_lean(s, &[name]).unwrap();
    for n in 0..OBJECTS {
        lean.put(&object(1_000_000 + n)).unwrap();
        lean.put(&object(n)).unwrap();
    }
    let counts = stub.seen_by_class();
    let b = lean.base_lookup().unwrap();
    assert_eq!(b.unread(), 0);
    let found = b.found();
    lean.close().unwrap();
    (counts, found)
}

fn line(counts: &BTreeMap<&'static str, usize>) -> String {
    counts.iter().map(|(c, n)| format!("{c}={n}")).collect::<Vec<_>>().join(" ")
}

/// The sizes of these tests: snapshot pages of 4 KiB, so the base has many
/// location pages.
fn tuning() -> Tuning {
    Tuning { snapshot: SnapshotCfg { page_bytes: 4096, ..SnapshotCfg::default() }, ..Tuning::default() }
}

/// D-9: a base below `snapshot_whole_max` costs one GET of its snapshot
/// object, for the build of the map and for all lookups.
#[test]
fn a_small_base_costs_one_get() {
    let _dog = watchdog("a_small_base_costs_one_get", LIMIT);
    let clock = ManualClock::new();
    let stub = Stub::start();
    let scratch = tempfile::tempdir().unwrap();
    let s = engine(&stub, scratch.path(), &clock, tuning());
    let name = publish_base(&s);
    assert!(name.len <= s.t.snapshot_whole_max, "the base is read whole: {} bytes", name.len);

    let (counts, found) = lean_puts(&stub, &s, name);
    eprintln!("BASE-LOOKUP small base of {} bytes: {} (found {found})", name.len, line(&counts));
    assert_eq!(counts["snap_get"], 1, "one GET of the base: {counts:?}");
    assert!(found >= 1, "the base lookup found the objects of the base");
}

/// D-9: a base above `snapshot_whole_max` is read by ranges. Each page of its
/// location table and of its dictionary is read at most one time while the
/// page cache holds it, so the GETs of the base are at most one (the open)
/// plus those pages, with the map and with no map.
#[test]
fn a_large_base_costs_page_gets() {
    let _dog = watchdog("a_large_base_costs_page_gets", LIMIT);
    let clock = ManualClock::new();
    let stub = Stub::start();
    let scratch = tempfile::tempdir().unwrap();
    let mut s = engine(&stub, scratch.path(), &clock, tuning());
    let name = publish_base(&s);
    let (locs, dict) = pages(&s, name);
    assert!(name.len > 64 << 10, "the base is longer than the first read of an open: {} bytes", name.len);
    s.t.snapshot_whole_max = 0;

    for (what, map) in [("map", Tuning::default().dedup_map_bytes), ("no map", 0)] {
        s.t.dedup_map_bytes = map;
        let (counts, found) = lean_puts(&stub, &s, name);
        let gets = counts["snap_get"];
        eprintln!(
            "BASE-LOOKUP large base of {} bytes ({locs} location pages, {dict} dictionary pages), {what}: {} (found {found}); {:.4} snapshot GETs per new object",
            name.len,
            line(&counts),
            gets as f64 / OBJECTS as f64
        );
        assert!(gets > 1, "{what}: the pages are read by ranges: {counts:?}");
        assert!(gets as u64 <= 1 + locs + dict, "{what}: at most the open and each page one time: {counts:?}");
    }
}
