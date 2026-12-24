//! BOPEN-01, the characterization half: what a branch open costs in requests on
//! today's code, at about 100 and at about 5,000 packs.
//!
//! Each test runs on the memory backend (through `CountingStore`) and on a
//! `ManualClock`, so no test waits for real time, and has a real-time
//! watchdog. These tests say what is true for a store that has no store index:
//! the open reads the table of each pack. They stay true after the phase for
//! such a store.

use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage_engine::conformance::TestRefs;
use storage_engine::conformance::counting::{Counts, Packed, blob_bytes, store_with_packs};
use storage_engine::{Clock, CollectOptions, ManualClock, Reader, Take, Writer, collect};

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

/// A store of `n` one-entry packs on a manual clock.
fn packed(n: u64) -> Packed {
    let clock = ManualClock::new();
    let c: Arc<dyn Clock> = clock;
    store_with_packs(n, c)
}

/// The open of `root create`: a new branch with no commit (`make_branch` of
/// the metadata crate opens it so, then makes an empty commit). Gives the
/// counts of the open.
fn open_for_root_create(p: &Packed, branch: &str) -> Counts {
    let (w, counts) = p.counting.count(|| Writer::open_branch_new(&p.store, branch, &mut |_, _| Ok(())).unwrap());
    w.close().unwrap();
    counts
}

/// The open of `mount --branch`: a branch that was made from the tag, taken by
/// `open_branch_with`. Gives the counts of the open.
fn open_for_mount(p: &Packed, branch: &str) -> Counts {
    let r = Reader::open_tag(&p.store, &p.tag, true).unwrap();
    let c = r.commit().clone();
    let w = Writer::open_branch_from(&p.store, branch, &r, (c.root, c.kind), b"", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    w.close().unwrap();
    r.close().unwrap();
    let (w, counts) = p.counting.count(|| Writer::open_branch_with(&p.store, branch, &mut |_, _| Ok(()), &Take::plain()).unwrap());
    w.close().unwrap();
    counts
}

/// What `eprintln!` shows: one line for a size and a path.
fn show(path: &str, packs: u64, c: &Counts) {
    eprintln!("open-count {path} packs={packs} {c:?} requests={}", c.requests());
}

/// Today a branch open reads the table of each pack (`refresh` lists all packs
/// and reads each table), on both open paths, so each count grows with the
/// packs. A store with no store index keeps this read path after the phase
/// (BOPEN-02).
#[test]
fn full_read_open_reads_one_table_for_each_pack() {
    let _dog = watchdog("full_read_open_reads_one_table_for_each_pack", LIMIT);
    let mut seen: Vec<(u64, Counts, Counts)> = Vec::new();
    for n in [100u64, 5_000] {
        let p = packed(n);
        let packs = p.counting.pack_count().unwrap();
        assert!(packs > n, "{packs} packs for {n} blobs and a node");
        let create = open_for_root_create(&p, "from-root-create");
        let mount = open_for_mount(&p, "from-mount");
        show("root-create", packs, &create);
        show("mount-branch", packs, &mount);
        for (path, c) in [("root create", &create), ("mount --branch", &mount)] {
            assert!(c.table_reads >= packs, "{path} at {n}: {} table reads, {packs} packs", c.table_reads);
            assert!(c.pack_gets >= c.table_reads, "{path}: a table read is a pack GET");
            assert!(c.pack_lists >= 1, "{path} lists the packs");
            assert!(c.packs_listed >= packs, "{path} at {n}: {} packs listed, {packs} packs", c.packs_listed);
            assert!(c.value_gets >= 1, "{path} reads values");
        }
        seen.push((packs, create, mount));
    }
    let [(_, small_create, small_mount), (_, big_create, big_mount)] = [&seen[0], &seen[1]].map(|s| *s);
    for (path, small, big) in [("root create", small_create, big_create), ("mount --branch", small_mount, big_mount)] {
        assert!(big.pack_gets > small.pack_gets, "{path}: pack GETs {} then {}", small.pack_gets, big.pack_gets);
        assert!(big.table_reads > small.table_reads, "{path}: table reads {} then {}", small.table_reads, big.table_reads);
        assert!(big.packs_listed > small.packs_listed, "{path}: packs listed {} then {}", small.packs_listed, big.packs_listed);
        assert!(big.requests() > small.requests(), "{path}: requests {} then {}", small.requests(), big.requests());
    }
}

const STEP: Duration = Duration::from_secs(1);
const ROUND: Duration = Duration::from_secs(3600);

/// A store of `n` one-entry packs, and one collector round that builds the
/// store index (the round deletes no pack). The index build is a switch of
/// the round, so a store with no round has none.
fn indexed(n: u64) -> Packed {
    let clock = ManualClock::new();
    let c: Arc<dyn Clock> = clock.clone();
    let p = store_with_packs(n, c);
    let o = CollectOptions { index_build: true, ..CollectOptions::default() };
    clock.drive(STEP, ROUND, || collect(&p.store, &TestRefs, &o).unwrap());
    p
}

/// BOPEN-01 at engine level: after a round that built the store index, both
/// open paths make the same requests at about 100 and about 5,000 packs, and
/// none of them reads a pack table or lists the packs.
#[test]
fn indexed_open_is_flat() {
    let _dog = watchdog("indexed_open_is_flat", LIMIT);
    let mut seen: Vec<(u64, Counts, Counts)> = Vec::new();
    for n in [100u64, 5_000] {
        let p = indexed(n);
        let packs = p.counting.pack_count().unwrap();
        let create = open_for_root_create(&p, "from-root-create");
        let mount = open_for_mount(&p, "from-mount");
        show("indexed root-create", packs, &create);
        show("indexed mount-branch", packs, &mount);
        for (path, c) in [("root create", &create), ("mount --branch", &mount)] {
            assert_eq!(c.table_reads, 0, "{path} at {n}: {c:?}");
            assert_eq!(c.pack_gets, 0, "{path} at {n}: {c:?}");
            assert_eq!(c.pack_lists, 0, "{path} at {n}: {c:?}");
            assert_eq!(c.packs_listed, 0, "{path} at {n}: {c:?}");
            assert_eq!(
                (c.value_lists - c.badcopy_lists, c.badcopy_lists),
                (2, 1),
                "{path} at {n}: one LIST of the manifest key and one of the delta keys, and one of the records of bad copies (#719)"
            );
        }
        seen.push((packs, create, mount));
    }
    let [(small, small_create, small_mount), (big, big_create, big_mount)] = [&seen[0], &seen[1]].map(|s| *s);
    assert!(big > 40 * small / 2, "{big} packs against {small}");
    assert_eq!(small_create, big_create, "root create: the counts do not grow with the packs");
    assert_eq!(small_mount, big_mount, "mount --branch: the counts do not grow with the packs");
    assert!(big_create.requests() <= 10 && big_mount.requests() <= 10, "{big_create:?} {big_mount:?}");
}

/// BOPEN-03 at engine level: on an indexed store of about 5,000 packs, a
/// branch open reads no table; a put of a chunk that is in an old pack adds no
/// pack and reads one table; a put of a new chunk adds one pack.
#[test]
fn a_duplicate_after_a_lazy_open_adds_no_pack() {
    let _dog = watchdog("a_duplicate_after_a_lazy_open_adds_no_pack", LIMIT);
    let p = indexed(5_000);
    let r = Reader::open_tag(&p.store, &p.tag, true).unwrap();
    let c = r.commit().clone();
    let w = Writer::open_branch_from(&p.store, "dup", &r, (c.root, c.kind), b"", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    w.close().unwrap();
    r.close().unwrap();
    let packs = p.counting.pack_count().unwrap();
    let (w, open) = p.counting.count(|| Writer::open_branch_with(&p.store, "dup", &mut |_, _| Ok(()), &Take::plain()).unwrap());
    assert_eq!(open.table_reads, 0, "the open reads no table: {open:?}");
    let (id, dup) = p.counting.count(|| w.put(&blob_bytes(4_321, 2 << 10)).unwrap());
    assert_eq!(id, p.ids[4_321]);
    assert_eq!(dup.table_reads, 1, "one table read of the pack that the index names: {dup:?}");
    w.flush().unwrap();
    assert_eq!(p.counting.pack_count().unwrap(), packs, "a duplicate adds no pack");
    w.put(&blob_bytes(999_999, 2 << 10)).unwrap();
    w.flush().unwrap();
    assert_eq!(p.counting.pack_count().unwrap(), packs + 1, "a new chunk adds one pack");
    w.close().unwrap();
}
