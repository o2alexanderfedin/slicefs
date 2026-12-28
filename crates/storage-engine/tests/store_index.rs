//! The store index (#709), engine level: a GC round builds it, a branch open
//! reads the manifest and no pack table, an old chunk dedups through it, and a
//! read, a pin or a relocate that the index cannot answer falls back to the
//! full refresh.
//!
//! Each test runs on the memory backend (through `CountingStore`) and on a
//! `ManualClock`: no test waits for real time. Each has a real-time watchdog.

use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::{PackName, SharedPacks, SnapName, Space};
use storage_engine::conformance::counting::{Counts, Packed, blob_bytes, store_with_packs, synthetic_index};
use storage_engine::conformance::{TestRefs, condemn, move_pack};
use storage_engine::store_index::{FILTER_TAIL, IndexCfg, Probe, StoreIndex, filter_page_of, manifest_key, shard_of};
use storage_engine::{Clock, CollectOptions, Error, ManualClock, ObjectId, Origin, Reader, Take, WriterId, Writer, collect, read_table};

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

/// One round of the collector with the index build on, that rebuilds the
/// base also with no delta (a rebuild limit of 0 keys).
fn gc_rebuild(p: &Packed, clock: &ManualClock) {
    let o = CollectOptions { index_build: true, index_rebuild_keys: 0, ..CollectOptions::default() };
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
    assert_eq!(
        (open.value_lists - open.badcopy_lists, open.badcopy_lists),
        (2, 1),
        "one LIST of the manifest key and one of the delta keys, and one of the records of bad copies (#719)"
    );
    assert_eq!(open.value_gets, 3, "the branch record, gc/state and the manifest");

    // A put of a chunk of an old pack: the index names the pack, its table is
    // read once, and the hit stores no pack.
    let old = blob_bytes(7, BLOB);
    let (id, dup) = p.counting.count(|| w.put(&old).unwrap());
    show("duplicate-put", &dup);
    assert_eq!(id, p.ids[7]);
    assert_eq!(dup.table_reads, 1, "one table read of the pack that the index names");
    // The filter of the shard said "maybe": a ranged GET of its tail and
    // one of its page (plan 57-09 Task 4). The run opens one time (one
    // ranged GET of its tail and roots, which holds the whole short run).
    assert_eq!(dup.snap_gets, 3, "the tail and the page of the filter, and the run open");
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

/// The pack that has `id`, from the tables of all packs.
fn pack_of(p: &Packed, id: &ObjectId) -> PackName {
    let mut found = None;
    p.counting
        .each(&mut |l| {
            let t = read_table(&*p.counting, l.name).unwrap();
            if t.entries.iter().any(|(i, _)| i == id) {
                found = Some(l.name);
            }
            Ok(())
        })
        .unwrap();
    found.expect("a pack has the object")
}

/// A chunk that the store has not: stored by a writer in full mode, durable.
fn add_late(p: &Packed, seed: u64) -> (ObjectId, Vec<u8>) {
    let w = Writer::open(&p.store).unwrap();
    let bytes = blob_bytes(seed, BLOB);
    let id = w.put(&bytes).unwrap();
    w.flush().unwrap();
    w.close().unwrap();
    (id, bytes)
}

/// A store of `n` blobs with a branch `main` and the index of one GC round.
fn indexed(n: u64) -> (Packed, Arc<ManualClock>) {
    let (p, clock) = packed(n);
    make_branch(&p, "main");
    gc(&p, &clock, true);
    (p, clock)
}

/// A pin of an id in an old pack reads one table and no pack list; a pin of an
/// id that the index lacks runs the full refresh once; a pin of an id that no
/// pack has is Missing after one refresh.
#[test]
fn pin_resolves_through_the_index_then_the_full_refresh() {
    let _dog = watchdog("pin_resolves_through_the_index_then_the_full_refresh", LIMIT);
    let (p, _clock) = indexed(60);
    let w = open_branch(&p, "main");
    let ((), c) = p.counting.count(|| w.pin(&p.ids[3]).unwrap());
    assert_eq!((c.table_reads, c.pack_lists), (1, 0), "{c:?}");
    assert!(w.is_lazy());
    let (late, _) = add_late(&p, 30_000);
    let ((), c) = p.counting.count(|| w.pin(&late).unwrap());
    // The full refresh lists the records of bad copies too (#719).
    assert_eq!(
        (c.pack_lists, c.value_lists - c.badcopy_lists, c.badcopy_lists),
        (1, 1, 1),
        "the index lacks it: one LIST of the keys, then one full refresh: {c:?}"
    );
    assert!(!w.is_lazy());
    // No pack has it: Missing, and one refresh more (as for a full writer).
    let none = storage_engine::object_id(b"no pack has these bytes");
    let (r, c) = p.counting.count(|| w.pin(&none));
    assert!(matches!(r, Err(Error::Missing(id)) if id == none));
    assert_eq!(c.pack_lists, 1);
    w.close().unwrap();
    // The same on a lazy writer: Missing after exactly one refresh.
    let w = open_branch(&p, "main");
    let (r, c) = p.counting.count(|| w.pin(&none));
    assert!(matches!(r, Err(Error::Missing(_))));
    assert_eq!(c.pack_lists, 1, "{c:?}");
    w.close().unwrap();
}

/// After a pack moved (its objects are in a copy, with a moved/ record), a
/// lazy writer follows the record and reads the table of the copy: no pack
/// list.
#[test]
fn relocate_follows_the_moved_record_with_no_pack_list() {
    let _dog = watchdog("relocate_follows_the_moved_record_with_no_pack_list", LIMIT);
    let (p, _clock) = indexed(40);
    let w = open_branch(&p, "main");
    // The writer learns the pack of blob 5, then the pack moves.
    w.pin(&p.ids[5]).unwrap();
    let from = pack_of(&p, &p.ids[5]);
    move_pack(&p.store, from, Origin { writer: WriterId(0x5eed), num: 1 }).unwrap();
    let (got, c) = p.counting.count(|| w.get(&p.ids[5]).unwrap());
    assert_eq!(got, blob_bytes(5, BLOB));
    assert_eq!(c.pack_lists, 0, "the moved/ record answers: {c:?}");
    assert!(w.is_lazy());
    w.close().unwrap();
}

/// When no moved/ record answers (the pack is gone, and the same bytes are in
/// another pack), the full refresh finds them.
#[test]
fn relocate_with_no_record_falls_back_to_the_full_refresh() {
    let _dog = watchdog("relocate_with_no_record_falls_back_to_the_full_refresh", LIMIT);
    let (p, _clock) = indexed(40);
    let w = open_branch(&p, "main");
    w.pin(&p.ids[5]).unwrap();
    let from = pack_of(&p, &p.ids[5]);
    // The pack goes with its record gone: a copy of it is in another pack
    // (the collector's route writes the record, so the record is removed).
    let copy = move_pack(&p.store, from, Origin { writer: WriterId(0x5eed), num: 2 }).unwrap();
    p.store.values.remove(Space::Moved, &from.key.to_string()).unwrap();
    assert_ne!(copy, from);
    let (got, c) = p.counting.count(|| w.get(&p.ids[5]).unwrap());
    assert_eq!(got, blob_bytes(5, BLOB));
    assert_eq!(c.value_lists - c.badcopy_lists, 1, "no record: the index keys are listed once more: {c:?}");
    assert_eq!(c.badcopy_lists, 1, "the full refresh lists the records of bad copies (#719): {c:?}");
    assert_eq!(c.pack_lists, 1, "no record: the full refresh lists the packs: {c:?}");
    assert!(!w.is_lazy());
    w.close().unwrap();
}

/// A normal full GC acknowledges a durable scrub repair request only after
/// rebuilding the index, even when no pack is uncovered and no delta is due.
#[test]
fn scrub_repair_request_rebuilds_missing_filter() {
    let _dog = watchdog("scrub_repair_request_rebuilds_missing_filter", LIMIT);
    let (p, clock) = indexed(40);
    let before = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    let filter = before.manifest().shards[0].filter.unwrap();
    let mut messages = Vec::new();
    assert!(!storage_engine::index_scrub::scrub_index_with_repair(&p.store, true, &mut |line| messages.push(line)).unwrap());
    assert!(messages.is_empty());
    p.store.packs.snap_remove(&[filter]).unwrap();
    assert!(!storage_engine::index_scrub::scrub_index_with_repair(&p.store, false, &mut |line| messages.push(line)).unwrap());
    assert_eq!(messages.len(), 1);
    assert!(p.store.values.list(Space::Index, "r-", None, 10).unwrap().is_empty());
    assert!(storage_engine::index_scrub::scrub_index_with_repair(&p.store, true, &mut |line| messages.push(line)).unwrap());
    assert_eq!(p.store.values.list(Space::Index, "r-", None, 10).unwrap().len(), 1);
    let packs = p.counting.pack_count().unwrap();
    gc(&p, &clock, true);
    let after = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert!(after.number() > before.number());
    messages.clear();
    assert!(!storage_engine::index_scrub::scrub_index_with_repair(&p.store, false, &mut |line| messages.push(line)).unwrap());
    assert!(messages.is_empty());
    assert!(p.store.values.list(Space::Index, "r-", None, 10).unwrap().is_empty());
    assert_eq!(p.counting.pack_count().unwrap(), packs);
    let w = open_branch(&p, "main");
    assert_eq!(w.get(&p.ids[7]).unwrap(), blob_bytes(7, BLOB));
    w.close().unwrap();
}

/// A run object that is gone: the lookup is lost, counted, and the read still
/// gives the right bytes through the fallback; a put stores a copy.
#[test]
fn a_run_that_is_gone_is_dropped_counted_and_the_read_falls_back() {
    let _dog = watchdog("a_run_that_is_gone_is_dropped_counted_and_the_read_falls_back", LIMIT);
    let (p, clock) = indexed(40);
    let run = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap().manifest().shards[0].run.unwrap();
    let w = open_branch(&p, "main");
    p.store.packs.snap_remove(&[run]).unwrap();
    // The put finds no hit (the run is gone), so it stores a copy.
    let packs = p.counting.pack_count().unwrap();
    w.put(&blob_bytes(3, BLOB)).unwrap();
    w.flush().unwrap();
    assert_eq!(w.index_losses(), 1, "the lost run is counted once");
    assert_eq!(p.counting.pack_count().unwrap(), packs + 1, "a lost run is a miss: a copy is stored");
    // The shard is dead for this handle: the next put of a chunk that is not
    // in the writer makes no request to the index, and counts no new loss.
    let (_, c) = p.counting.count(|| w.put(&blob_bytes(12, BLOB)).unwrap());
    assert_eq!((c.snap_gets, c.value_lists, c.value_gets, c.table_reads), (0, 0, 0, 0), "{c:?}");
    assert_eq!(w.index_losses(), 1);
    // A read of an id that the writer does not have: the index is lost, the
    // full refresh answers.
    let (got, c) = p.counting.count(|| w.get(&p.ids[9]).unwrap());
    assert_eq!(got, blob_bytes(9, BLOB));
    assert_eq!((c.value_lists - c.badcopy_lists, c.badcopy_lists, c.pack_lists), (1, 1, 1), "{c:?}");
    assert_eq!(w.index_losses(), 1);
    w.close().unwrap();
    // Blob 3 is in two packs now. A round with the build on makes a base that
    // has it once, and the new run answers.
    gc(&p, &clock, true);
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert!(matches!(ix.lookup(&p.ids[3]).unwrap(), storage_engine::store_index::Probe::Found(..)));
    assert_eq!(ix.damaged(), 0);
    let w = open_branch(&p, "main");
    let (_, c) = p.counting.count(|| w.put(&blob_bytes(3, BLOB)).unwrap());
    assert_eq!(c.table_reads, 1, "{c:?}");
    w.close().unwrap();
}

/// A pack that was moved twice: the record of the first copy names a pack
/// that is gone, and its record names the pack that has the objects now.
#[test]
fn relocate_follows_a_chain_of_moved_records() {
    let _dog = watchdog("relocate_follows_a_chain_of_moved_records", LIMIT);
    let (p, _clock) = indexed(40);
    let w = open_branch(&p, "main");
    w.pin(&p.ids[6]).unwrap();
    let first = move_pack(&p.store, pack_of(&p, &p.ids[6]), Origin { writer: WriterId(0x5eed), num: 3 }).unwrap();
    move_pack(&p.store, first, Origin { writer: WriterId(0x5eed), num: 4 }).unwrap();
    let (got, c) = p.counting.count(|| w.get(&p.ids[6]).unwrap());
    assert_eq!(got, blob_bytes(6, BLOB));
    assert_eq!(c.pack_lists, 0, "{c:?}");
    w.close().unwrap();
}

/// A new manifest after a round: the old run is gone, the writer lists the
/// manifest keys again one time, finds the new run, and needs no full refresh.
#[test]
fn a_lost_run_is_found_again_through_a_newer_manifest() {
    let _dog = watchdog("a_lost_run_is_found_again_through_a_newer_manifest", LIMIT);
    let (p, clock) = indexed(40);
    let w = open_branch(&p, "main");
    let first = w.store_index().unwrap();
    assert_eq!(first.number(), 0);
    // Another round makes a new manifest and new runs, and removes the old
    // ones.
    gc_rebuild(&p, &clock);
    let old = first.manifest().shards[0].run.unwrap();
    let mut b = [0u8; 4];
    assert!(p.store.packs.snap_read(old, 0, &mut b).is_err(), "the round removed the old run");
    let (id, c) = p.counting.count(|| w.put(&blob_bytes(11, BLOB)).unwrap());
    assert_eq!(id, p.ids[11]);
    assert_eq!(w.index_losses(), 1);
    // The LIST of the manifest keys, and the LIST of the delta keys of the
    // new handle.
    assert_eq!((c.table_reads, c.pack_lists, c.value_lists), (1, 0, 2), "the new run answers: {c:?}");
    assert!(w.is_lazy());
    assert_eq!(w.store_index().unwrap().number(), 1, "the writer has the new manifest");
    w.close().unwrap();
}

/// A pack that the collector condemned gives no hit through the index unless
/// this writer noted it: the put stores a copy and reads no table.
#[test]
fn a_condemned_pack_named_by_the_index_gives_no_hit() {
    let _dog = watchdog("a_condemned_pack_named_by_the_index_gives_no_hit", LIMIT);
    let (p, _clock) = indexed(40);
    let pack = pack_of(&p, &p.ids[4]);
    condemn(&p.store, &[pack]).unwrap();
    let w = open_branch(&p, "main");
    let packs = p.counting.pack_count().unwrap();
    let (_, c) = p.counting.count(|| w.put(&blob_bytes(4, BLOB)).unwrap());
    assert_eq!(c.table_reads, 0, "no read of a condemned pack: {c:?}");
    w.flush().unwrap();
    assert_eq!(p.counting.pack_count().unwrap(), packs + 1, "a copy is stored");
    w.close().unwrap();
}

/// A complete index: a lazy writer reads every blob with no full refresh. A
/// partial index (half of the ids were stored after the round): it reads them
/// all, with one full refresh.
#[test]
fn a_complete_index_needs_no_refresh_and_a_partial_one_reads_every_id() {
    let _dog = watchdog("a_complete_index_needs_no_refresh_and_a_partial_one_reads_every_id", LIMIT);
    let (p, _clock) = indexed(60);
    let w = open_branch(&p, "main");
    let ids: Vec<ObjectId> = p.ids[..60].to_vec();
    let (got, c) = p.counting.count(|| w.get_many(&ids).unwrap());
    for (k, bytes) in got.iter().enumerate() {
        assert_eq!(bytes, &blob_bytes(k as u64, BLOB));
    }
    assert_eq!(c.pack_lists, 0, "{c:?}");
    assert!(w.is_lazy(), "a complete index never calls the full refresh");
    w.close().unwrap();
    // Half of the ids come after the round.
    let late: Vec<(ObjectId, Vec<u8>)> = (0..30).map(|k| add_late(&p, 40_000 + k)).collect();
    let w = open_branch(&p, "main");
    let mut all: Vec<ObjectId> = ids.clone();
    all.extend(late.iter().map(|l| l.0));
    let (got, c) = p.counting.count(|| w.get_many(&all).unwrap());
    for (k, bytes) in got.iter().enumerate() {
        let want = if k < 60 { blob_bytes(k as u64, BLOB) } else { late[k - 60].1.clone() };
        assert_eq!(bytes, &want, "id {k}");
    }
    assert_eq!(c.pack_lists, 1, "exactly one full refresh: {c:?}");
    w.close().unwrap();
}

/// `contains` of a lazy writer: an old id is found through the index, a late
/// id after one refresh, and an absent id gives false.
#[test]
fn contains_asks_the_index_and_then_the_full_refresh() {
    let _dog = watchdog("contains_asks_the_index_and_then_the_full_refresh", LIMIT);
    let (p, _clock) = indexed(30);
    let w = open_branch(&p, "main");
    let (yes, c) = p.counting.count(|| w.contains(&p.ids[2]).unwrap());
    assert!(yes);
    assert_eq!(c.pack_lists, 0, "{c:?}");
    assert!(w.is_lazy());
    let (late, _) = add_late(&p, 50_000);
    assert!(w.contains(&late).unwrap());
    assert!(!w.is_lazy());
    let none = storage_engine::object_id(b"absent");
    assert!(!w.contains(&none).unwrap());
    w.close().unwrap();
    // A writer in full mode does not read the backend for an absent id.
    let w = Writer::open(&p.store).unwrap();
    let (no, c) = p.counting.count(|| w.contains(&none).unwrap());
    assert!(!no);
    assert_eq!(c.requests(), 0);
    w.close().unwrap();
}

/// A manifest that does not read is no manifest: the open reads all tables.
#[test]
fn a_damaged_manifest_falls_back_to_the_full_read_open() {
    let _dog = watchdog("a_damaged_manifest_falls_back_to_the_full_read_open", LIMIT);
    let (p, _clock) = indexed(30);
    let packs = p.counting.pack_count().unwrap();
    // A newer key with junk in it hides the good manifest.
    p.store.values.swap(Space::Index, &manifest_key(9), None, b"junk").unwrap();
    let (w, c) = p.counting.count(|| open_branch(&p, "main"));
    assert!(!w.is_lazy() && w.store_index().is_none());
    assert!(c.table_reads >= packs, "{c:?}");
    w.close().unwrap();
}

/// A round with a base and no delta builds nothing and keeps the runs of the
/// base. A round that rebuilds writes a second manifest (a new number, no
/// clash), and then removes the key of the first manifest and its objects;
/// the objects of the new manifest stay, with no pack pinned by a run.
#[test]
fn a_round_keeps_the_runs_of_the_newest_manifest_and_removes_older_ones() {
    let _dog = watchdog("a_round_keeps_the_runs_of_the_newest_manifest_and_removes_older_ones", LIMIT);
    let (p, clock) = indexed(20);
    let has = |n: SnapName| {
        let mut b = [0u8; 4];
        p.store.packs.snap_read(n, 0, &mut b).is_ok()
    };
    let m1 = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert_eq!(m1.number(), 0);
    let r1 = m1.manifest().shards[0].run.unwrap();
    gc(&p, &clock, true);
    let same = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert_eq!(same.number(), 0, "a base and no delta: no build");
    assert!(has(r1));
    gc_rebuild(&p, &clock);
    let m2 = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert_eq!(m2.number(), 1);
    let r2 = m2.manifest().shards[0].run.unwrap();
    assert_ne!(r1, r2);
    assert!(!has(r1), "the rebuild removed the run of manifest 1");
    assert!(p.store.values.get(Space::Index, &manifest_key(0)).unwrap().is_none(), "and its key");
    gc_rebuild(&p, &clock);
    let m3 = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert_eq!(m3.number(), 2);
    assert!(!has(r2) && has(m3.manifest().shards[0].run.unwrap()), "the newest base stays, the older goes");
}

/// The index pins no pack: a pack that only the index names is condemned and
/// deleted when no commit has it.
#[test]
fn a_pack_that_only_the_index_names_is_still_collected() {
    let _dog = watchdog("a_pack_that_only_the_index_names_is_still_collected", LIMIT);
    let (p, clock) = indexed(20);
    let packs = p.counting.pack_count().unwrap();
    // The tag and the branch go: no commit has the packs.
    p.store.delete_tag(&p.tag).unwrap();
    p.store.delete_branch("main").unwrap();
    for _ in 0..3 {
        gc(&p, &clock, true);
    }
    let left = p.counting.pack_count().unwrap();
    assert!(left < packs, "{left} packs left of {packs}: the index pinned some");
    // The index of the last round names only packs that are there.
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    let mut listed = Vec::new();
    p.counting.each(&mut |l| { listed.push(l.name); Ok(()) }).unwrap();
    for id in &p.ids {
        if let storage_engine::store_index::Probe::Found(pack, _) = ix.lookup(id).unwrap() {
            assert!(listed.contains(&pack), "the index names a deleted pack");
        }
    }
}

/// A directory store: a branch open on a store with no index makes no folder
/// and no lock file for it; the first build makes `sindex/` and its lock
/// file; the indexed open then works on the directory backend.
#[test]
fn a_directory_store_gets_its_index_folder_with_the_first_build_only() {
    let _dog = watchdog("a_directory_store_gets_its_index_folder_with_the_first_build_only", LIMIT);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let d = Arc::new(storage::SharedDir::open(&root).unwrap());
    let clock = ManualClock::new();
    let mut store = storage_engine::Store::new(d.clone(), d, dir.path().join("scratch"));
    std::fs::create_dir(dir.path().join("scratch")).unwrap();
    let c: Arc<dyn Clock> = clock.clone();
    store.clock = c;
    // Some data, a tag and a branch.
    let w = Writer::open(&store).unwrap();
    let id = w.put(&blob_bytes(1, BLOB)).unwrap();
    w.publish("t", id, 0, b"").unwrap();
    w.close().unwrap();
    let names = |root: &std::path::Path| {
        let mut v: Vec<String> =
            std::fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    };
    let before = names(&root);
    assert!(!before.iter().any(|n| n.contains("sindex")), "{before:?}");
    let w = Writer::open_branch_new(&store, "b", &mut |_, _| Ok(())).unwrap();
    assert!(!w.is_lazy(), "no manifest: the full read");
    w.close().unwrap();
    assert!(!names(&root).iter().any(|n| n.contains("sindex")), "a branch open made a file of the index");
    // The first build.
    let o = CollectOptions { index_build: true, ..CollectOptions::default() };
    clock.drive(STEP, ROUND, || collect(&store, &TestRefs, &o).unwrap());
    let after = names(&root);
    assert!(after.contains(&"sindex".to_string()) && after.contains(&"lock-sindex".to_string()), "{after:?}");
    let w = Writer::open_branch_with(&store, "b", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    assert!(w.is_lazy());
    assert_eq!(w.put(&blob_bytes(1, BLOB)).unwrap(), id);
    w.close().unwrap();
}

/// A lazy writer commits: a node links an old chunk (found through the index)
/// and a new one; a reader of the branch then reads both, and the commit made
/// no full read of all tables at its start.
#[test]
fn a_lazy_writer_commits_a_node_that_links_old_and_new_chunks() {
    let _dog = watchdog("a_lazy_writer_commits_a_node_that_links_old_and_new_chunks", LIMIT);
    let (p, _clock) = indexed(40);
    let w = open_branch(&p, "main");
    let fresh = w.put(&blob_bytes(70_000, BLOB)).unwrap();
    let old = w.put(&blob_bytes(8, BLOB)).unwrap();
    assert_eq!(old, p.ids[8]);
    let node = storage_engine::conformance::node(&[fresh, old]);
    let root = w.put_node(&node, &[(fresh, 0), (old, 0)]).unwrap();
    w.commit(root, 1, b"lazy").unwrap();
    w.close().unwrap();
    let r = Reader::open_branch(&p.store, "main", false).unwrap();
    assert_eq!(r.commit().root, root);
    assert_eq!(r.get(&fresh).unwrap(), blob_bytes(70_000, BLOB));
    assert_eq!(r.get(&old).unwrap(), blob_bytes(8, BLOB));
}

/// An entry names a pack that is gone and has no moved/ record: the put finds no
/// hit and stores a copy, and a read gives the right bytes after the refresh
/// (the same bytes are in another pack).
#[test]
fn an_entry_that_names_a_deleted_pack_stores_a_copy_and_reads_after_the_refresh() {
    let _dog = watchdog("an_entry_that_names_a_deleted_pack_stores_a_copy_and_reads_after_the_refresh", LIMIT);
    let (p, _clock) = indexed(30);
    let gone = pack_of(&p, &p.ids[12]);
    move_pack(&p.store, gone, Origin { writer: WriterId(0x5eed), num: 5 }).unwrap();
    p.store.values.remove(Space::Moved, &gone.key.to_string()).unwrap();
    let packs = p.counting.pack_count().unwrap();
    let w = open_branch(&p, "main");
    let ix = w.store_index().unwrap();
    assert!(matches!(ix.lookup(&p.ids[12]).unwrap(), storage_engine::store_index::Probe::Found(pack, _) if pack == gone));
    assert_eq!(w.put(&blob_bytes(12, BLOB)).unwrap(), p.ids[12]);
    w.flush().unwrap();
    assert_eq!(p.counting.pack_count().unwrap(), packs + 1, "a hit in a deleted pack stores a copy");
    w.close().unwrap();
    let w = open_branch(&p, "main");
    let (got, c) = p.counting.count(|| w.get(&p.ids[12]).unwrap());
    assert_eq!(got, blob_bytes(12, BLOB));
    assert_eq!(c.pack_lists, 1, "{c:?}");
    w.close().unwrap();
}

/// The manifest and its run go after the open, and no newer manifest is there:
/// the lookups miss, the puts store copies, the reads fall back.
#[test]
fn a_reopen_that_finds_no_manifest_keeps_the_writer_working() {
    let _dog = watchdog("a_reopen_that_finds_no_manifest_keeps_the_writer_working", LIMIT);
    let (p, _clock) = indexed(30);
    let w = open_branch(&p, "main");
    let ix = w.store_index().unwrap();
    p.store.values.remove(Space::Index, &manifest_key(ix.number())).unwrap();
    p.store.packs.snap_remove(&[ix.manifest().shards[0].run.unwrap()]).unwrap();
    let packs = p.counting.pack_count().unwrap();
    w.put(&blob_bytes(2, BLOB)).unwrap();
    w.flush().unwrap();
    assert_eq!(p.counting.pack_count().unwrap(), packs + 1, "the run is lost and no manifest is newer: a copy");
    assert_eq!(w.index_losses(), 1);
    assert_eq!(w.get(&p.ids[20]).unwrap(), blob_bytes(20, BLOB), "a read falls back to the full refresh");
    assert!(!w.is_lazy());
    w.close().unwrap();
    // No manifest at all now: the next open reads all tables.
    let w = open_branch(&p, "main");
    assert!(!w.is_lazy());
    w.close().unwrap();
}

/// A manifest key of the last number leaves no number for a new one: the round
/// builds nothing and does not fail, and the manifest that is there stays the
/// newest.
#[test]
fn a_manifest_key_of_the_last_number_stops_the_build_without_an_error() {
    let _dog = watchdog("a_manifest_key_of_the_last_number_stops_the_build_without_an_error", LIMIT);
    let (p, clock) = packed(10);
    let m = storage_engine::store_index::Manifest { bits: 0, shards: vec![Default::default()] };
    p.store.values.swap(Space::Index, &manifest_key(u64::MAX), None, &m.to_bytes()).unwrap();
    gc(&p, &clock, true);
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    assert_eq!(ix.number(), u64::MAX);
    let keys = p.store.values.list(Space::Index, "", None, 10).unwrap();
    assert_eq!(keys.len(), 1, "{keys:?}");
}

/// A newest manifest that this build cannot trust (another version, or a wrong
/// length) is no manifest for a reader: the open falls back to the full read,
/// and the data is right.
#[test]
fn a_manifest_of_an_unknown_version_or_length_gives_the_full_read_open() {
    let _dog = watchdog("a_manifest_of_an_unknown_version_or_length_gives_the_full_read_open", LIMIT);
    let (p, _clock) = indexed(30);
    let packs = p.counting.pack_count().unwrap();
    let good = p.store.values.get(Space::Index, &manifest_key(0)).unwrap().unwrap().0;
    assert_eq!(good[0], storage_engine::store_index::VERSION);
    let mut newer = good.clone();
    newer[0] = storage_engine::store_index::VERSION + 1;
    let mut short = good.clone();
    short.pop();
    let mut long = good.clone();
    long.push(0);
    for (n, bad) in [newer, short, long].into_iter().enumerate() {
        let key = manifest_key(10 + n as u64);
        p.store.values.swap(Space::Index, &key, None, &bad).unwrap();
        let (w, c) = p.counting.count(|| open_branch(&p, "main"));
        assert!(!w.is_lazy() && w.store_index().is_none(), "case {n}");
        assert!(c.table_reads >= packs, "case {n}: {c:?}");
        assert_eq!(w.get(&p.ids[5]).unwrap(), blob_bytes(5, BLOB), "case {n}");
        // No delta under a manifest that this build does not read (plan
        // 57-09): neither a branch writer nor a tag writer writes one.
        assert!(!w.writes_deltas(), "case {n}");
        w.close().unwrap();
        let t = Writer::open(&p.store).unwrap();
        assert!(!t.writes_deltas(), "case {n}: a tag writer");
        let id = t.put(&blob_bytes(90_000 + n as u64, BLOB)).unwrap();
        t.publish(&format!("t{n}"), id, 0, b"").unwrap();
        assert_eq!(t.delta_writes(), 0, "case {n}");
        t.close().unwrap();
        p.store.values.remove(Space::Index, &key).unwrap();
    }
    // The version 1 value is used.
    let w = open_branch(&p, "main");
    assert!(w.is_lazy() && w.writes_deltas());
    w.close().unwrap();
    assert!(Writer::open(&p.store).unwrap().writes_deltas());
}

/// The collector does not delete, overwrite or shadow a newest manifest of an
/// unknown version, and it keeps the run objects: it builds no index over it.
#[test]
fn a_round_leaves_a_manifest_of_an_unknown_version_and_every_run_alone() {
    let _dog = watchdog("a_round_leaves_a_manifest_of_an_unknown_version_and_every_run_alone", LIMIT);
    let (p, clock) = indexed(20);
    let run = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap().manifest().shards[0].run.unwrap();
    let mut foreign = p.store.values.get(Space::Index, &manifest_key(0)).unwrap().unwrap().0;
    foreign[0] = storage_engine::store_index::VERSION + 1;
    let key = manifest_key(7);
    p.store.values.swap(Space::Index, &key, None, &foreign).unwrap();
    for _ in 0..3 {
        gc(&p, &clock, true);
    }
    let keys = p.store.values.list(Space::Index, "", None, 10).unwrap();
    assert_eq!(keys.iter().map(|k| k.0.clone()).collect::<Vec<_>>(), [key.clone(), manifest_key(0)], "no new manifest");
    assert_eq!(p.store.values.get(Space::Index, &key).unwrap().unwrap().0, foreign, "the value is as it was");
    let mut head = [0u8; 4];
    assert!(p.store.packs.snap_read(run, 0, &mut head).is_ok(), "no run object was collected");
}

/// Packs whose `snap_read` calls can be held (Task 4 of plan 57-09): while
/// `hold` is on, each call waits until the test releases it; the next
/// released call fails when `fail` is set. Each call is counted by its
/// object, offset and length.
struct Gate {
    inner: Arc<dyn SharedPacks>,
    st: std::sync::Mutex<GateSt>,
    cv: std::sync::Condvar,
}

#[derive(Default)]
struct GateSt {
    hold: bool,
    held: usize,
    released: u64,
    fail: bool,
    gets: std::collections::HashMap<(storage::PackKey, u64, usize), u32>,
}

impl Gate {
    fn st(&self) -> std::sync::MutexGuard<'_, GateSt> {
        self.st.lock().unwrap()
    }

    /// Lets the held calls go; with `fail` they fail.
    fn release(&self, fail: bool) {
        let mut st = self.st();
        st.fail = fail;
        st.released += 1;
        self.cv.notify_all();
    }
}

impl SharedPacks for Gate {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.inner.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.inner.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.inner.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.each(f)
    }
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.inner.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        let mut st = self.st();
        *st.gets.entry((name.key, off, buf.len())).or_default() += 1;
        if st.hold {
            st.held += 1;
            let ticket = st.released;
            while st.released == ticket {
                st = self.cv.wait(st).unwrap();
            }
            st.held -= 1;
            if std::mem::take(&mut st.fail) {
                return Err(storage::StoreError::new(storage::ErrorKind::Io, "a fault of the test"));
            }
        }
        drop(st);
        self.inner.snap_read(name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.inner.snap_remove(names)
    }
}

/// A store over a counting memory backend with a scratch folder of the
/// system.
fn counted_store() -> (storage_engine::Store, Arc<storage_engine::conformance::counting::CountingStore>) {
    let c = storage_engine::conformance::counting::CountingStore::memory();
    (storage_engine::Store::new(c.clone(), c.clone(), std::env::temp_dir()), c)
}

/// The same store with its packs behind a [`Gate`].
fn gated(s: &storage_engine::Store) -> (storage_engine::Store, Arc<Gate>) {
    let gate = Arc::new(Gate { inner: s.packs.clone(), st: Default::default(), cv: Default::default() });
    let mut g = s.clone();
    g.packs = gate.clone();
    (g, gate)
}

/// Plan 57-09 Task 4: a lookup of an id that the index does not have makes
/// one ranged GET of the tail of the filter of its shard (68 bytes) and one
/// of the one page of 4 KiB that holds its bits; the filter says "no", and
/// no run is read. Before this plan the lookup read the whole filter.
#[test]
fn a_lookup_reads_one_filter_page() {
    let _dog = watchdog("a_lookup_reads_one_filter_page", LIMIT);
    let (s, c) = counted_store();
    // One shard with a filter of 64 pages (sized for 208,896 ids).
    synthetic_index(&s, 0, 100, 64 * 3264, 1).unwrap();
    let ix = StoreIndex::open(&s, IndexCfg::default()).unwrap().unwrap();
    let filter = ix.manifest().shards[0].filter.unwrap();
    assert_eq!(filter.len, (64 * 4096 + FILTER_TAIL) as u64);
    let id = s.hasher.id(b"not in the index");
    let (probe, got) = c.count(|| ix.lookup(&id).unwrap());
    eprintln!("store-index one-filter-page {got:?} whole_filter_bytes={}", filter.len);
    assert_eq!(probe, Probe::Miss);
    assert_eq!(ix.filter_no(), 1, "the filter said no");
    assert_eq!((got.snap_gets, got.snap_bytes), (2, (FILTER_TAIL + 4096) as u64), "the tail and one page");
    assert_eq!((ix.filter_fetches(), ix.filter_bytes()), (2, (FILTER_TAIL + 4096) as u64));
    assert_eq!(ix.run_reads(), 0, "no run read");
    // A second id of the same page reads nothing; one of another page reads
    // that page only.
    let same = (0..).map(|k| s.hasher.id(format!("same {k}").as_bytes())).find(|i| filter_page_of(i, 0, 64) == filter_page_of(&id, 0, 64)).unwrap();
    let (_, again) = c.count(|| ix.lookup(&same).unwrap());
    let other = (0..).map(|k| s.hasher.id(format!("other {k}").as_bytes())).find(|i| filter_page_of(i, 0, 64) != filter_page_of(&id, 0, 64)).unwrap();
    let (_, next) = c.count(|| ix.lookup(&other).unwrap());
    assert_eq!((again.snap_gets, next.snap_gets, next.snap_bytes), (0, 1, 4096));
}

/// Plan 57-09 Task 4: the bytes that 1,000 absent lookups read do not grow
/// with the filter: with 8 and with 64 shards (100 ids each, filters of 128
/// pages), each lookup reads its one page (the ids are picked so that no two
/// of them share a page in either store, so no page is read from the local
/// disk), and each filter its tail one time: 1,000 x 4 KiB + tails, against
/// 4 MiB (8 shards) and 32 MiB (64 shards) of whole filters.
#[test]
fn bytes_read_do_not_grow_with_the_filter() {
    let _dog = watchdog("bytes_read_do_not_grow_with_the_filter", LIMIT);
    let pages = 128u64;
    let stores: Vec<_> = [3u8, 6]
        .into_iter()
        .map(|bits| {
            let (s, c) = counted_store();
            synthetic_index(&s, bits, 100, pages * 3264, 1).unwrap();
            (bits, s, c)
        })
        .collect();
    let mut seen = [std::collections::HashSet::new(), std::collections::HashSet::new()];
    let mut ids = Vec::new();
    let mut k = 0u64;
    while ids.len() < 1000 {
        let id = stores[0].1.hasher.id(format!("absent {k}").as_bytes());
        k += 1;
        let at: Vec<(usize, u64)> = [3u8, 6].iter().map(|b| (shard_of(&id, *b), filter_page_of(&id, *b, pages))).collect();
        if !seen[0].contains(&at[0]) && !seen[1].contains(&at[1]) {
            seen[0].insert(at[0]);
            seen[1].insert(at[1]);
            ids.push(id);
        }
    }
    let mut page_bytes = Vec::new();
    for (bits, s, c) in &stores {
        let ix = StoreIndex::open(s, IndexCfg::default()).unwrap().unwrap();
        let whole: u64 = ix.manifest().shards.iter().map(|sh| sh.filter.unwrap().len).sum();
        let (_, got) = c.count(|| {
            for id in &ids {
                assert_eq!(ix.lookup(id).unwrap(), Probe::Miss);
            }
        });
        let shards = 1u64 << bits;
        eprintln!(
            "store-index filter-bytes shards={shards} lookups=1000 snap_gets={} snap_bytes={} filter_no={} whole_filters={whole}",
            got.snap_gets,
            got.snap_bytes,
            ix.filter_no()
        );
        let tails = shards * FILTER_TAIL as u64;
        assert_eq!(ix.filter_no(), 1000, "no false positive at 100 ids in 128 pages");
        assert_eq!(got.snap_bytes, 1000 * 4096 + tails, "one page for each lookup and each tail one time");
        assert_eq!(got.snap_gets, 1000 + shards);
        page_bytes.push(got.snap_bytes - tails);
    }
    assert_eq!(page_bytes[0], page_bytes[1], "the same page bytes with 8 and with 64 shards");
}

/// Runs `n` threads that each look up `id` on `ix`, while the gate holds
/// each GET until the other `n - 1` lookups wait for it (single flight).
/// `fail_first` fails the first held GET. Gives the result of each thread.
fn look_up_together(ix: &StoreIndex, gate: &Gate, id: ObjectId, n: usize, fail_first: bool) -> Vec<storage_engine::Result<Probe>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    gate.st().hold = true;
    let done = AtomicUsize::new(0);
    let out = std::sync::Mutex::new(Vec::new());
    let base = ix.flight_waits();
    std::thread::scope(|sc| {
        for _ in 0..n {
            sc.spawn(|| {
                let r = ix.lookup(&id);
                out.lock().unwrap().push(r);
                done.fetch_add(1, Ordering::SeqCst);
            });
        }
        let mut step = 0u64;
        let mut fail = fail_first;
        while done.load(Ordering::SeqCst) < n {
            let held = gate.st().held;
            if held == 1 && ix.flight_waits() == base + (step + 1) * (n as u64 - 1) {
                // The waiters of the next step come only after this call
                // has left the gate, so the next target of the waits is met
                // only by the next held call.
                gate.release(std::mem::take(&mut fail));
                step += 1;
            }
            assert!(held <= 1, "one GET at a time: the others wait for it");
            std::thread::yield_now();
        }
    });
    gate.st().hold = false;
    out.into_inner().unwrap()
}

/// Plan 57-09 Task 4 (#716, read side): 8 threads look up the same id while
/// the store holds each GET open. The filter tail, the filter page, the
/// open of the run, its page of locations and its page of the dictionary
/// are each one GET; the other 7 lookups wait for each, and all 8 get the
/// right pack.
#[test]
fn same_page_is_fetched_once_in_flight() {
    let _dog = watchdog("same_page_is_fetched_once_in_flight", LIMIT);
    let (s, _c) = counted_store();
    // One shard of 3,000 entries: a run longer than the first read of an
    // open, so its pages are reads of their own.
    let entries = synthetic_index(&s, 0, 3000, 3000, 1).unwrap();
    let (g, gate) = gated(&s);
    let ix = StoreIndex::open(&g, IndexCfg::default()).unwrap().unwrap();
    let (id, pack) = entries[1500];
    let got = look_up_together(&ix, &gate, id, 8, false);
    assert_eq!(got.len(), 8);
    for r in got {
        assert!(matches!(r, Ok(Probe::Found(p, _)) if p == pack), "{r:?}");
    }
    let gets = gate.st().gets.clone();
    eprintln!("store-index single-flight gets={} waits={}", gets.len(), ix.flight_waits());
    assert!(gets.values().all(|n| *n == 1), "one GET for each range: {gets:?}");
    assert_eq!(gets.len(), 5, "filter tail, filter page, run open, location page, dictionary page");
    assert_eq!(ix.flight_waits(), 5 * 7);
    assert_eq!((ix.filter_fetches(), ix.run_reads()), (2, 3));
}

/// Plan 57-09 Task 4: the held GET (the tail of the filter) fails; each of
/// the 8 lookups that shared it gets the error (no retry is added), and a
/// later lookup fetches it again and answers.
#[test]
fn a_failed_shared_fetch_fails_every_waiter() {
    let _dog = watchdog("a_failed_shared_fetch_fails_every_waiter", LIMIT);
    let (s, _c) = counted_store();
    let entries = synthetic_index(&s, 0, 3000, 3000, 1).unwrap();
    let (g, gate) = gated(&s);
    let ix = StoreIndex::open(&g, IndexCfg::default()).unwrap().unwrap();
    let (id, pack) = entries[10];
    let got = look_up_together(&ix, &gate, id, 8, true);
    assert_eq!(got.len(), 8);
    for r in &got {
        assert!(matches!(r, Err(Error::Store(e)) if e.kind == storage::ErrorKind::Io), "{r:?}");
    }
    assert_eq!(ix.flight_waits(), 7);
    assert_eq!(ix.damaged(), 0, "an error of the backend is no damage");
    let tail = ix.manifest().shards[0].filter.unwrap();
    let key = (tail.key, tail.len - FILTER_TAIL as u64, FILTER_TAIL);
    assert_eq!(gate.st().gets[&key], 1);
    assert!(matches!(ix.lookup(&id).unwrap(), Probe::Found(p, _) if p == pack));
    assert_eq!(gate.st().gets[&key], 2, "a later lookup fetches the tail again");
}
