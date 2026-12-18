//! The store index (#709), engine level: a GC round builds it, a branch open
//! reads the manifest and no pack table, an old chunk dedups through it, and a
//! read, a pin or a relocate that the index cannot answer falls back to the
//! full refresh.
//!
//! Each test runs on the memory backend (through `CountingStore`) and on a
//! `ManualClock`: no test waits for real time. Each has a real-time watchdog.

use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage_engine::conformance::TestRefs;
use storage_engine::conformance::counting::{Counts, Packed, blob_bytes, store_with_packs};
use storage_engine::store_index::{IndexCfg, StoreIndex};
use storage_engine::{Clock, CollectOptions, ManualClock, Reader, Take, Writer, collect};

const LIMIT: Duration = Duration::from_secs(120);
const STEP: Duration = Duration::from_secs(1);
const ROUND: Duration = Duration::from_secs(3600);
/// The size of a blob of `store_with_packs`.
const BLOB: usize = 2 << 10;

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

/// A store of `n` one-entry packs on a manual clock, and the clock.
fn packed(n: u64) -> (Packed, Arc<ManualClock>) {
    let clock = ManualClock::new();
    let c: Arc<dyn Clock> = clock.clone();
    (store_with_packs(n, c), clock)
}

/// One round of the collector, with the store index build on or off.
fn gc(p: &Packed, clock: &ManualClock, index_build: bool) {
    let o = CollectOptions { index_build, ..CollectOptions::default() };
    clock.drive(STEP, ROUND, || collect(&p.store, &TestRefs, &o).unwrap());
}

/// A branch that has the commit of the tag, closed: the next open takes it.
fn make_branch(p: &Packed, name: &str) {
    let r = Reader::open_tag(&p.store, &p.tag, true).unwrap();
    let c = r.commit().clone();
    let w = Writer::open_branch_from(&p.store, name, &r, c.root, c.kind, b"", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    w.close().unwrap();
    r.close().unwrap();
}

fn open_branch(p: &Packed, name: &str) -> Writer {
    Writer::open_branch_with(&p.store, name, &mut |_, _| Ok(()), &Take::plain()).unwrap()
}

fn show(what: &str, c: &Counts) {
    eprintln!("store-index {what} {c:?} requests={}", c.requests());
}

/// GC builds the base and the manifest; a branch open reads the manifest and
/// no pack table and lists no pack; a put of a chunk of an old pack dedups
/// through the index with one table read and stores no pack; a read of an id
/// that the index lacks runs one full refresh and gives the right bytes.
#[test]
fn gc_builds_the_index_and_a_branch_open_uses_it() {
    let _dog = watchdog("gc_builds_the_index_and_a_branch_open_uses_it", LIMIT);
    let (p, clock) = packed(200);
    let packs = p.counting.pack_count().unwrap();
    // No manifest before the round: the open reads all tables, as today.
    make_branch(&p, "main");
    let (w, before) = p.counting.count(|| open_branch(&p, "main"));
    show("before-gc", &before);
    assert!(before.table_reads >= packs, "no index: {} table reads for {packs} packs", before.table_reads);
    assert!(!w.is_lazy() && w.store_index().is_none());
    w.close().unwrap();

    gc(&p, &clock, true);
    assert_eq!(p.counting.pack_count().unwrap(), packs, "the round built an index and deleted no pack");
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().expect("a manifest");
    assert_eq!(ix.manifest().bits, 0);
    assert_eq!(ix.manifest().shards.len(), 1);

    // The open: the manifest key list, the value GETs, and nothing else.
    let (w, open) = p.counting.count(|| open_branch(&p, "main"));
    show("indexed-open", &open);
    assert!(w.is_lazy() && w.store_index().is_some());
    assert_eq!(open.table_reads, 0, "a branch open reads no pack table");
    assert_eq!(open.pack_gets, 0);
    assert_eq!(open.pack_lists, 0, "no pack LIST");
    assert_eq!(open.snap_gets, 0, "no run is read at the open");
    assert_eq!(open.value_lists, 1, "one LIST of the manifest key");
    assert_eq!(open.value_gets, 3, "the branch record, gc/state and the manifest");

    // A put of a chunk of an old pack: the index names the pack, its table is
    // read once, and the hit stores no pack.
    let old = blob_bytes(7, BLOB);
    let (id, dup) = p.counting.count(|| w.put(&old).unwrap());
    show("duplicate-put", &dup);
    assert_eq!(id, p.ids[7]);
    assert_eq!(dup.table_reads, 1, "one table read of the pack that the index names");
    assert_eq!(dup.snap_gets, 1, "the run opens one time");
    assert_eq!(dup.puts, 0);
    w.flush().unwrap();
    assert_eq!(p.counting.pack_count().unwrap(), packs, "a duplicate stores no pack");
    // The same chunk again is a local hit.
    let (_, again) = p.counting.count(|| w.put(&old).unwrap());
    assert_eq!((again.table_reads, again.snap_gets), (0, 0));
    // A new chunk: the index misses, the chunk is stored.
    w.put(&blob_bytes(10_000, BLOB)).unwrap();
    w.flush().unwrap();
    assert_eq!(p.counting.pack_count().unwrap(), packs + 1, "a new chunk adds one pack");
    assert!(w.is_lazy(), "puts and the index make no full refresh");

    // A tag writer in full mode puts a new chunk after the round.
    let tag = Writer::open(&p.store).unwrap();
    let late = blob_bytes(20_000, BLOB);
    let late_id = tag.put(&late).unwrap();
    tag.flush().unwrap();
    let (got, read) = p.counting.count(|| w.get(&late_id).unwrap());
    show("read-after-miss", &read);
    assert_eq!(got, late);
    assert_eq!(read.pack_lists, 1, "the index misses, so one full refresh lists the packs");
    assert!(read.table_reads > packs, "{} table reads", read.table_reads);
    assert!(!w.is_lazy(), "the full refresh ends the lazy mode");
    // Now the writer finds everything locally.
    let (got, again) = p.counting.count(|| w.get(&late_id).unwrap());
    assert_eq!((got, again.pack_lists, again.table_reads), (late, 0, 0));
    tag.close().unwrap();
    w.close().unwrap();
}
