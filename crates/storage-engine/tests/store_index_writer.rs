//! The writer side of the store index (#709, plan 57-09): each commit and
//! tag of a writer that found a manifest writes one delta of the packs that
//! it stored (D6, D11, D12), a later writer dedups through it, the switch
//! and the limits come from `Tuning`, and the costs that move from the open
//! to the first commit are counted.
//!
//! Each test runs on the memory backend (through `CountingStore`) and on a
//! `ManualClock`: no test waits for real time. Each has a real-time watchdog.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use storage::{SnapName, Space, Values, Version};
use storage_engine::conformance::counting::{Counts, Packed, blob_bytes, store_with_packs, synthetic_index};
use storage_engine::conformance::{TestRefs, node};
use storage_engine::pack_list::{PackListCfg, commit_objects, commit_pack_vec};
use storage_engine::store_index::{DELTA_PREFIX, IndexCfg, Probe, RUN_PAGE_BYTES, StoreIndex, parse_delta_key, write_delta};
use storage_engine::{Clock, Commit, CollectOptions, Collected, Error, IndexBuild, Loc, ManualClock, ObjectId, Reader, Store, Take, Tuning, WriterId, Writer, collect};
use storage::mem_shared::MemShared;

const LIMIT: Duration = Duration::from_secs(300);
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

fn round_with(s: &Store, clock: &ManualClock, o: &CollectOptions) -> Collected {
    clock.drive(STEP, ROUND, || collect(s, &TestRefs, o).unwrap())
}

/// One round of the collector with the defaults (the index build is on).
fn gc(p: &Packed, clock: &ManualClock) -> Collected {
    round_with(&p.store, clock, &CollectOptions::default())
}

/// A branch that has the commit of the tag, closed: the next open takes it.
fn make_branch(s: &Store, tag: &str, name: &str) {
    let r = Reader::open_tag(s, tag, true).unwrap();
    let c = r.commit().clone();
    let w = Writer::open_branch_from(s, name, &r, c.root, c.kind, b"", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    w.close().unwrap();
    r.close().unwrap();
}

fn open_branch(s: &Store, name: &str) -> Writer {
    Writer::open_branch_with(s, name, &mut |_, _| Ok(()), &Take::plain()).unwrap()
}

/// The delta keys of the store.
fn delta_keys(s: &Store) -> BTreeSet<String> {
    s.values.list(Space::Index, DELTA_PREFIX, None, 10_000).unwrap().into_iter().map(|(k, _)| k).collect()
}

fn has_snap(s: &Store, n: SnapName) -> bool {
    let mut b = [0u8; 4];
    s.packs.snap_read(n, 0, &mut b).is_ok()
}

/// Puts the blobs `seeds` and a node over them, and commits.
fn put_and_commit(w: &Writer, seeds: impl IntoIterator<Item = u64>) -> Vec<ObjectId> {
    let ids: Vec<ObjectId> = seeds.into_iter().map(|k| w.put(&blob_bytes(k, BLOB)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.commit(root, 1, b"").unwrap();
    ids
}

fn show(what: &str, c: &Counts) {
    eprintln!("store-index-writer {what} {c:?} requests={}", c.requests());
}

/// A hook of [`Faulty`]: it runs before a swap of a delta key.
type Hook = Box<dyn FnMut() + Send>;

/// Values that fail the next `fail` swaps of a delta key, and run `hook`
/// before each swap of a delta key.
struct Faulty {
    inner: Arc<dyn Values>,
    fail: Mutex<u32>,
    hook: Mutex<Option<Hook>>,
}

impl Values for Faulty {
    fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
        self.inner.get(space, key)
    }
    fn swap(&self, space: Space, key: &str, expected: Option<&Version>, new: &[u8]) -> storage::Result<Version> {
        if space == Space::Index && key.starts_with(DELTA_PREFIX) {
            if let Some(h) = self.hook.lock().unwrap().as_mut() {
                h();
            }
            let mut fail = self.fail.lock().unwrap();
            if *fail > 0 {
                *fail -= 1;
                return Err(storage::StoreError::new(storage::ErrorKind::Io, "a fault of the test"));
            }
        }
        self.inner.swap(space, key, expected, new)
    }
    fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
        self.inner.remove(space, key)
    }
    fn remove_if(&self, space: Space, key: &str, version: &Version) -> storage::Result<()> {
        self.inner.remove_if(space, key, version)
    }
    fn list(&self, space: Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
        self.inner.list(space, prefix, after, limit)
    }
}

/// `s` with values that fail the next `fail` swaps of a delta key and run
/// `hook` before each.
fn faulty(s: &Store, fail: u32, hook: Option<Hook>) -> Store {
    let mut f = s.clone();
    f.values = Arc::new(Faulty { inner: s.values.clone(), fail: Mutex::new(fail), hook: Mutex::new(hook) });
    f
}

/// D6, D11, research 3.2: on an indexed store, a commit of a branch writer
/// writes one delta (object, then key, before the branch swap). A second
/// writer that opens later finds the chunks of that commit through the delta:
/// no new pack, no pack LIST (no full refresh), one table read for each pack
/// of the chunks. A delta key that the backend refuses once is counted, and
/// the commit goes on.
#[test]
fn a_commit_writes_a_delta_and_the_next_writer_uses_it() {
    let _dog = watchdog("a_commit_writes_a_delta_and_the_next_writer_uses_it", LIMIT);
    let (p, clock) = packed(200);
    gc(&p, &clock);
    assert!(StoreIndex::open(&p.store, IndexCfg::default()).unwrap().is_some(), "the round built the index");
    assert!(delta_keys(&p.store).is_empty());

    // Writer A: 50 new blobs on a new branch, one commit, one delta.
    let a = Writer::open_branch_new(&p.store, "a", &mut |_, _| Ok(())).unwrap();
    assert!(a.is_lazy() && a.writes_deltas());
    let seeds = 10_000..10_050u64;
    let ids = put_and_commit(&a, seeds.clone());
    assert_eq!((a.delta_writes(), a.delta_errors()), (1, 0));
    let keys = delta_keys(&p.store);
    assert_eq!(keys.len(), 1, "one delta key for the commit: {keys:?}");
    let delta = parse_delta_key(keys.iter().next().unwrap()).unwrap();
    assert!(has_snap(&p.store, delta), "the key names the delta object");
    // A commit with no new pack writes no delta.
    let root = a.head().unwrap().root;
    a.commit(root, 1, b"again").unwrap();
    assert_eq!(a.delta_writes(), 1, "no new pack, no delta");
    assert_eq!(delta_keys(&p.store).len(), 1);
    a.close().unwrap();

    // Writer B: a branch of the tag, the same 50 blobs.
    make_branch(&p.store, &p.tag, "b");
    let b = open_branch(&p.store, "b");
    assert!(b.is_lazy());
    assert_eq!(b.store_index().unwrap().deltas(), 1);
    let packs = p.counting.pack_count().unwrap();
    let (got, dup) = p.counting.count(|| {
        let got: Vec<ObjectId> = seeds.clone().map(|k| b.put(&blob_bytes(k, BLOB)).unwrap()).collect();
        b.flush().unwrap();
        got
    });
    show("dedup-through-delta", &dup);
    assert_eq!(got, ids);
    assert_eq!(p.counting.pack_count().unwrap(), packs, "no new pack");
    assert_eq!(dup.pack_lists, 0, "no full refresh");
    assert_eq!(dup.puts, 0);
    assert_eq!(dup.table_reads, 50, "one table read for each one-entry pack of the 50 blobs");
    assert_eq!(b.store_index().unwrap().delta_fetches(), 1, "the delta is read one time");
    assert!(b.is_lazy());
    b.close().unwrap();

    // Writer C: the backend refuses the delta key once; the commit works.
    let fs = faulty(&p.store, 1, None);
    let c = Writer::open_branch_new(&fs, "c", &mut |_, _| Ok(())).unwrap();
    let ids_c = put_and_commit(&c, 20_000..20_010u64);
    assert_eq!((c.delta_writes(), c.delta_errors()), (0, 1), "the failed delta is counted");
    assert_eq!(c.head().unwrap().root, {
        let refs: Vec<(ObjectId, u8)> = ids_c.iter().map(|id| (*id, 0)).collect();
        c.put_node(&node(&ids_c), &refs).unwrap()
    });
    // The next commit writes the delta of its own packs.
    put_and_commit(&c, 20_010..20_012u64);
    assert_eq!((c.delta_writes(), c.delta_errors()), (1, 1));
    c.close().unwrap();
}

/// Research 3.5, 57-08 floor rule: the object of a delta has an origin of its
/// writer that stays in the in-flight set until its key is written, so the
/// lease floor keeps it. Two rounds of the collector with a short grace run
/// between the write of the object and the swap of its key (the writer
/// renews beside them): the object stays, and a later open finds the delta.
#[test]
fn a_delta_object_stays_until_its_key_is_written() {
    let _dog = watchdog("a_delta_object_stays_until_its_key_is_written", LIMIT);
    let (p, clock) = packed(20);
    gc(&p, &clock);
    // The hook needs the writer; the writer has the hook in its store, so
    // the test takes it out of the cell at the end.
    let writer: Arc<Mutex<Option<Arc<Writer>>>> = Arc::new(Mutex::new(None));
    let (s, cl, wr) = (p.store.clone(), clock.clone(), writer.clone());
    let rounds = Arc::new(Mutex::new(Vec::new()));
    let seen = rounds.clone();
    let hook: Hook = Box::new(move || {
        let w = wr.lock().unwrap().clone().expect("the writer");
        let o = CollectOptions { grace: Duration::from_secs(30), ..CollectOptions::default() };
        for _ in 0..2 {
            seen.lock().unwrap().push(round_beside(&s, &cl, &o, &w));
        }
    });
    let fs = faulty(&p.store, 0, Some(hook));
    let w = Arc::new(Writer::open_branch_new(&fs, "a", &mut |_, _| Ok(())).unwrap());
    *writer.lock().unwrap() = Some(w.clone());
    let ids = put_and_commit(&w, 30_000..30_005u64);
    assert_eq!((w.delta_writes(), w.delta_errors()), (1, 0));
    let rounds = rounds.lock().unwrap().clone();
    assert_eq!(rounds.len(), 2, "two rounds ran between the object and its key");
    let keys = delta_keys(&p.store);
    assert_eq!(keys.len(), 1, "{keys:?}");
    let delta = parse_delta_key(keys.iter().next().unwrap()).unwrap();
    assert!(has_snap(&p.store, delta), "the floor kept the object: {rounds:?}");
    let ix = StoreIndex::open(&p.store, IndexCfg::default()).unwrap().unwrap();
    for id in &ids {
        assert!(matches!(ix.lookup(id).unwrap(), Probe::Found(..)), "the delta answers");
    }
    writer.lock().unwrap().take();
    Arc::try_unwrap(w).ok().unwrap().close().unwrap();
}

/// One round of the collector while a thread renews `w` (so its lease and
/// floor stay new).
fn round_beside(s: &Store, clock: &ManualClock, o: &CollectOptions, w: &Writer) -> Collected {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = AtomicBool::new(false);
    let ended = AtomicBool::new(false);
    let (ready, started) = mpsc::channel();
    std::thread::scope(|sc| {
        sc.spawn(|| {
            let _track = s.clock.track("renewer");
            ready.send(()).unwrap();
            while !stop.load(Ordering::SeqCst) {
                s.clock.sleep(Duration::from_secs(5));
                w.renew().unwrap();
            }
            ended.store(true, Ordering::SeqCst);
        });
        started.recv().unwrap();
        let done = round_with(s, clock, o);
        stop.store(true, Ordering::SeqCst);
        clock.advance_until(STEP, ROUND, || ended.load(Ordering::SeqCst));
        done
    })
}

/// Research 3.5: a writer that knows that its lease is lost writes no delta.
/// Another writer takes the branch with force; the first commit of the old
/// writer fails with `LeaseLost`, and its later commits write no delta. A
/// tag writer whose lease is lost writes no delta at a tag of a held commit.
#[test]
fn a_writer_with_a_lost_lease_writes_no_delta() {
    let _dog = watchdog("a_writer_with_a_lost_lease_writes_no_delta", LIMIT);
    let (p, clock) = packed(20);
    gc(&p, &clock);
    let old = Writer::open_branch_new(&p.store, "a", &mut |_, _| Ok(())).unwrap();
    put_and_commit(&old, 40_000..40_002u64);
    assert_eq!(old.delta_writes(), 1);
    let take = Take { force: true, ..Take::plain() };
    let new = Writer::open_branch_with(&p.store, "a", &mut |_, _| Ok(()), &take).unwrap();
    let ids: Vec<ObjectId> = (40_010..40_012u64).map(|k| old.put(&blob_bytes(k, BLOB)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = old.put_node(&node(&ids), &refs).unwrap();
    assert!(old.commit(root, 1, b"").is_err(), "the lease is gone");
    let before = delta_keys(&p.store).len();
    let _ = old.commit(root, 1, b"");
    let _ = old.put(&blob_bytes(40_020, BLOB));
    let _ = old.commit(root, 1, b"");
    assert_eq!(delta_keys(&p.store).len(), before, "a writer that knows its lease is lost writes no delta");
    new.close().unwrap();
    drop(old);

    // A tag writer whose lease record went: its renew finds the lease lost.
    // A tag of a held commit (`publish_from`) comes to the delta step with
    // the entries of its earlier puts and no read of the lease before it:
    // the lost lease alone stops the delta there.
    let t = Writer::open(&p.store).unwrap();
    assert!(t.writes_deltas());
    t.put(&blob_bytes(40_100, BLOB)).unwrap();
    t.flush().unwrap();
    p.store.values.remove(Space::Lease, &t.id().to_string()).unwrap();
    assert!(t.renew().is_err(), "the lease is lost");
    let r = Reader::open_tag(&p.store, &p.tag, true).unwrap();
    let c = r.commit().clone();
    let before = delta_keys(&p.store).len();
    assert!(t.publish_from("lost", &r, c.root, c.kind, b"").is_err());
    assert_eq!(delta_keys(&p.store).len(), before, "no delta after a lost lease");
    assert_eq!(t.delta_writes(), 0);
    r.close().unwrap();
    drop(t);
}

/// D12 seam: the tag writer of `Writer::open` on an indexed store writes the
/// delta of its tag too, so a branch writer that opens later finds the
/// objects of that tag through the index (no full refresh at its first
/// commit). On a store with no manifest a tag writer writes none.
#[test]
fn a_tag_writer_on_an_indexed_store_writes_a_delta() {
    let _dog = watchdog("a_tag_writer_on_an_indexed_store_writes_a_delta", LIMIT);
    let (p, clock) = packed(20);
    let plain = Writer::open(&p.store).unwrap();
    assert!(!plain.writes_deltas(), "no manifest: no delta");
    plain.close().unwrap();
    gc(&p, &clock);
    let t = Writer::open(&p.store).unwrap();
    assert!(t.writes_deltas());
    let ids: Vec<ObjectId> = (50_000..50_020u64).map(|k| t.put(&blob_bytes(k, BLOB)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = t.put_node(&node(&ids), &refs).unwrap();
    t.publish_with_snapshot("late", root, 1, b"", &TestRefs).unwrap();
    assert_eq!(t.delta_writes(), 1);
    t.close().unwrap();

    // A branch of the late tag: its first commit re-puts the node of the tag
    // (a pin of each link) and makes no full refresh.
    make_branch(&p.store, "late", "b");
    let b = open_branch(&p.store, "b");
    assert!(b.is_lazy());
    let (_, first) = p.counting.count(|| {
        let root = b.put_node(&node(&ids), &refs).unwrap();
        b.commit(root, 1, b"first").unwrap();
    });
    show("first-commit-after-late-tag", &first);
    assert_eq!(first.pack_lists, 0, "no full refresh: the delta of the tag answers");
    assert!(first.table_reads <= ids.len() as u64 + 1, "{first:?}");
    assert!(b.is_lazy());
    b.close().unwrap();
}

/// `s` with the tuning that `f` changes.
fn tuned(s: &Store, f: impl FnOnce(&mut Tuning)) -> Store {
    let mut t = s.clone();
    f(&mut t.t);
    t
}

/// D12, the seam of an older writer: with `store_index` off, a branch open on
/// an indexed store lists all packs and reads their tables (and lists no
/// index key), its commit writes no delta, and each read is right.
#[test]
fn with_the_switch_off_the_writer_neither_reads_nor_writes_the_index() {
    let _dog = watchdog("with_the_switch_off_the_writer_neither_reads_nor_writes_the_index", LIMIT);
    let (p, clock) = packed(200);
    gc(&p, &clock);
    make_branch(&p.store, &p.tag, "b");
    let off = tuned(&p.store, |t| t.store_index = false);
    let (w, open) = p.counting.count(|| open_branch(&off, "b"));
    show("switch-off-open", &open);
    assert!(!w.is_lazy() && w.store_index().is_none() && !w.writes_deltas());
    assert_eq!(open.pack_lists, 1, "the full refresh");
    assert!(open.table_reads >= 201, "{open:?}");
    assert_eq!(open.value_lists - open.badcopy_lists, 0, "no LIST of the keys of the store index");
    assert_eq!(open.badcopy_lists, 1, "the full refresh lists the records of bad copies (#719)");
    put_and_commit(&w, 60_000..60_010u64);
    assert_eq!((w.delta_writes(), w.delta_errors()), (0, 0));
    assert!(delta_keys(&p.store).is_empty(), "no delta");
    for (k, id) in p.ids[..200].iter().enumerate() {
        assert_eq!(w.get(id).unwrap(), blob_bytes(k as u64, BLOB));
    }
    w.close().unwrap();
    // A tag writer with the switch off lists no manifest key and writes no
    // delta.
    let (t, open) = p.counting.count(|| Writer::open(&off).unwrap());
    assert_eq!(open.value_lists - open.badcopy_lists, 0);
    assert!(!t.writes_deltas());
    t.close().unwrap();
}

/// Research R14: a branch open reads at most `index_keys_max` delta keys.
/// With more keys it lists all packs and reads their tables, and counts it
/// (the store has an index all the same, so the writer writes its deltas);
/// with as many keys as the cap it is lazy. A cap of 0 is refused.
#[test]
fn above_the_key_cap_the_open_reads_all_tables() {
    let _dog = watchdog("above_the_key_cap_the_open_reads_all_tables", LIMIT);
    let (p, clock) = packed(50);
    gc(&p, &clock);
    let a = Writer::open_branch_new(&p.store, "a", &mut |_, _| Ok(())).unwrap();
    for c in 0..5u64 {
        put_and_commit(&a, 70_000 + 10 * c..70_000 + 10 * c + 3);
    }
    a.close().unwrap();
    assert_eq!(delta_keys(&p.store).len(), 5);
    make_branch(&p.store, &p.tag, "b");
    for (cap, lazy) in [(4usize, false), (5, true)] {
        let s = tuned(&p.store, |t| t.index_keys_max = cap);
        let (w, open) = p.counting.count(|| open_branch(&s, "b"));
        show(&format!("key-cap-{cap}"), &open);
        assert_eq!(w.is_lazy(), lazy, "cap {cap}");
        assert_eq!(w.index_full_opens(), u64::from(!lazy));
        assert!(w.writes_deltas(), "an indexed store gets deltas also from a full open");
        assert_eq!(open.pack_lists, u64::from(!lazy), "cap {cap}: {open:?}");
        w.close().unwrap();
    }
    let zero = tuned(&p.store, |t| t.index_keys_max = 0);
    let w = Writer::open(&zero).unwrap();
    assert!(matches!(w.put(&blob_bytes(1, 10)), Err(Error::BadInput(_))), "a cap of 0 is refused");
    w.close().unwrap();
}

/// A store on a memory backend with a scratch folder of the system.
fn mem_store(t: Tuning) -> Store {
    let m = Arc::new(MemShared::new());
    let mut s = Store::new(m.clone(), m, std::env::temp_dir());
    s.t = t;
    s
}

/// `n` ids that no index of the test has.
fn absent(s: &Store, n: u64) -> Vec<ObjectId> {
    (0..n).map(|k| s.hasher.id(format!("absent {k}").as_bytes())).collect()
}

/// With `index_filter_disk` 0 no filter is read, every lookup answers right,
/// and a miss costs at most one ranged GET of a page of the run (after the
/// one read of its tail and roots at the open).
#[test]
fn with_no_filter_disk_no_filter_is_read() {
    let _dog = watchdog("with_no_filter_disk_no_filter_is_read", LIMIT);
    let s = mem_store(Tuning { index_filter_disk: 0, ..Tuning::default() });
    // One shard of 3,000 entries: a run of about 270 KB, longer than the
    // first read of an open (64 KiB).
    let entries = synthetic_index(&s, 0, 3000, 3000, 1).unwrap();
    let ix = StoreIndex::open(&s, IndexCfg::of(&s.t)).unwrap().unwrap();
    for (id, pack) in &entries {
        assert!(matches!(ix.lookup(id).unwrap(), Probe::Found(got, _) if got == *pack));
    }
    assert_eq!((ix.filter_fetches(), ix.filter_no(), ix.filter_cache_bytes()), (0, 0, 0), "no filter");
    let ix = StoreIndex::open(&s, IndexCfg::of(&s.t)).unwrap().unwrap();
    let misses = absent(&s, 50);
    assert_eq!(ix.lookup(&misses[0]).unwrap(), Probe::Miss);
    assert!(ix.run_reads() <= 2, "the open and at most one page: {}", ix.run_reads());
    for id in &misses[1..] {
        let before = ix.run_reads();
        assert_eq!(ix.lookup(id).unwrap(), Probe::Miss);
        assert!(ix.run_reads() - before <= 1, "a miss reads at most one run page");
    }
    eprintln!("store-index-writer no-filter misses=50 run_gets={} run_bytes={}", ix.run_reads(), ix.run_bytes());
    assert_eq!(ix.filter_fetches(), 0);
}

/// With a small `index_page_cache`, the pages that the caches of the runs and
/// of the deltas hold never pass the budget.
#[test]
fn the_page_caches_stay_in_their_budget() {
    let _dog = watchdog("the_page_caches_stay_in_their_budget", LIMIT);
    let budget = 256 << 10;
    let s = mem_store(Tuning { index_page_cache: budget, ..Tuning::default() });
    let entries = synthetic_index(&s, 3, 3000, 3000, 1).unwrap();
    // Four deltas of 600 ids each that the base does not have.
    let extra = absent(&s, 2400);
    let pack = entries[0].1;
    for (k, part) in extra.chunks(600).enumerate() {
        let mut e: Vec<(ObjectId, storage::PackName, Loc)> =
            part.iter().map(|id| (*id, pack, Loc { pack: 0, off: 0, stored: 10, raw: 10, kind: 0 })).collect();
        e.sort_by_key(|x| x.0);
        write_delta(&s, storage_engine::snapshot::Origin { writer: WriterId(3), num: k as u64 }, e).unwrap().unwrap();
    }
    let cfg = IndexCfg::of(&s.t);
    assert!(cfg.page_cache >= RUN_PAGE_BYTES && cfg.page_cache < 2 * RUN_PAGE_BYTES, "{cfg:?}");
    let ix = StoreIndex::open(&s, cfg).unwrap().unwrap();
    assert_eq!(ix.deltas(), 4);
    let mut most = 0;
    for id in entries.iter().map(|e| e.0).chain(extra.iter().copied()) {
        assert!(matches!(ix.lookup(&id).unwrap(), Probe::Found(..)));
        most = most.max(ix.cache_bytes());
        assert!(ix.cache_bytes() <= budget, "{} bytes", ix.cache_bytes());
    }
    eprintln!("store-index-writer page-cache budget={budget} most={most} open_runs={}", ix.open_runs());
    assert!(most > 0);
}

/// The two stores of Task 3: K = 1,000 one-entry objects (the blobs 0..K)
/// and about 100 or about 5,000 other one-entry packs, each indexed by one
/// round of the collector.
const K: u64 = 1000;

fn indexed(others: u64) -> (Packed, Arc<ManualClock>) {
    let (p, clock) = packed(K + others);
    gc(&p, &clock);
    (p, clock)
}

/// The counts that must not grow with the store: all but those of the
/// snapshot space (the pages of the run depend on how many pages the K ids
/// span).
fn flat(c: &Counts) -> Counts {
    Counts { snap_gets: 0, snap_bytes: 0, ..*c }
}

/// The most run GETs of a lookup of ids that span a run of `n` entries: the
/// open, each page of locations and each page of the dictionary.
fn run_gets_bound(n: u64) -> u64 {
    let loc = n.div_ceil((RUN_PAGE_BYTES / 50) as u64);
    let dict = n.div_ceil((RUN_PAGE_BYTES / 41) as u64);
    1 + loc + dict
}

/// Research R2 (a write of old data scattered over many packs): a lazy writer
/// puts again K objects that are in K distinct one-entry packs. At about 100
/// and about 5,000 other packs: no new pack, no pack LIST, K table reads, and
/// the run GETs are at most the open and the pages of the run.
#[test]
fn scattered_duplicates_cost_one_table_read_for_each_pack() {
    let _dog = watchdog("scattered_duplicates_cost_one_table_read_for_each_pack", LIMIT);
    let mut seen = Vec::new();
    for others in [100u64, 5000] {
        let (p, _clock) = indexed(others);
        make_branch(&p.store, &p.tag, "b");
        let w = open_branch(&p.store, "b");
        assert!(w.is_lazy());
        let packs = p.counting.pack_count().unwrap();
        let (_, c) = p.counting.count(|| {
            for k in 0..K {
                w.put(&blob_bytes(k, BLOB)).unwrap();
            }
            w.flush().unwrap();
        });
        let ix = w.store_index().unwrap();
        let n = K + others + 1;
        eprintln!(
            "store-index-writer scattered others={others} {c:?} run_gets={} run_bytes={} filter_gets={} filter_bytes={} bound={}",
            ix.run_reads(),
            ix.run_bytes(),
            ix.filter_fetches(),
            ix.filter_bytes(),
            run_gets_bound(n)
        );
        assert_eq!(p.counting.pack_count().unwrap(), packs, "no new pack");
        assert_eq!((c.table_reads, c.pack_lists, c.puts), (K, 0, 0), "{c:?}");
        assert!(ix.run_reads() <= run_gets_bound(n), "{} run GETs", ix.run_reads());
        assert_eq!(c.snap_gets, ix.run_reads() + ix.filter_fetches(), "no other snapshot GET");
        seen.push(flat(&c));
        w.close().unwrap();
    }
    assert_eq!(seen[0], seen[1], "the same counts at both sizes but the run pages");
}

/// The bounded batch path may overlap advisory lookups but it still reads
/// the real pack table for each old pack, coalesces repeated hits, and puts
/// misses in stream order. Run with SLICEFS_IO_MIB as well as without it.
#[test]
fn chunk_batch_preserves_pack_membership_and_order() {
    let _dog = watchdog("chunk_batch_preserves_pack_membership_and_order", LIMIT);
    let (p, clock) = packed(24);
    gc(&p, &clock);
    make_branch(&p.store, &p.tag, "batch");
    let w = open_branch(&p.store, "batch");
    assert!(w.is_lazy());
    let seeds = [9, 1, 7, 9, 1, 5, 7, 5];
    let block: Vec<_> = seeds.iter().flat_map(|&k| blob_bytes(k, BLOB)).collect();
    let ranges: Vec<_> = (0..seeds.len()).map(|i| i * BLOB..(i + 1) * BLOB).collect();
    let before = p.counting.pack_count().unwrap();
    let (ids, counts) = p.counting.count(|| {
        let ids = w.put_chunks(Arc::new(block), &ranges).unwrap();
        w.flush().unwrap();
        ids
    });
    assert_eq!(ids, seeds.iter().map(|&k| p.ids[k as usize]).collect::<Vec<_>>());
    assert_eq!(p.counting.pack_count().unwrap(), before);
    assert_eq!((counts.table_reads, counts.pack_lists, counts.puts), (4, 0, 0), "{counts:?}");

    // A forged advisory entry has the right structure and names an existing
    // pack but the actual table cannot prove membership. A real copy must
    // be stored, not a hit against the unrelated pack.
    w.close().unwrap();
    let fake = blob_bytes(10_000, BLOB);
    let id = p.store.object_id(&fake);
    let ix = StoreIndex::open(&p.store, IndexCfg::of(&p.store.t)).unwrap().unwrap();
    let Probe::Found(pack, loc) = ix.lookup(&p.ids[0]).unwrap() else {
        panic!("expected indexed pack");
    };
    write_delta(&p.store, storage_engine::snapshot::Origin { writer: WriterId(77), num: 1 }, [(id, pack, loc)]).unwrap();
    let w = open_branch(&p.store, "batch");
    let mut block = fake.clone();
    block.extend(blob_bytes(0, BLOB));
    let ids = w.put_chunks(Arc::new(block), &[0..BLOB, BLOB..2 * BLOB]).unwrap();
    assert_eq!(ids, vec![id, p.ids[0]]);
    assert_eq!(w.get(&id).unwrap(), fake);
    let refs: Vec<_> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.commit(root, 1, b"batch").unwrap();
    w.close().unwrap();
    gc(&p, &clock);
    let w = open_branch(&p.store, "batch");
    assert_eq!(w.get(&id).unwrap(), fake);
    w.close().unwrap();
}

/// The objects of the pack list of the commit `c` (D-10): one page, or an
/// index and its pages. Read after the count.
fn list_objects(s: &Store, c: &Commit) -> u64 {
    let mut n = 0;
    commit_objects(s, c, &mut |_| n += 1).unwrap();
    n
}

/// The first commit of a lazy writer of a branch of the tag `p.tag`: the
/// writer re-puts one node that links `ids` and commits. Gives the writer,
/// the commit and the counts from the `put_node` to the end of the commit.
fn first_commit(p: &Packed, s: &Store, ids: &[ObjectId]) -> (Writer, Commit, Counts) {
    make_branch(s, &p.tag, "c");
    let w = open_branch(s, "c");
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let (made, c) = p.counting.count(|| {
        let root = w.put_node(&node(ids), &refs).unwrap();
        w.commit(root, 1, b"first").unwrap()
    });
    (w, made, c)
}

/// Research F19, D13, Pitfall 7: a lazy writer re-puts one node that links
/// K objects of K distinct old one-entry packs and commits. From the
/// `put_node` to the end of the commit: at most K table reads, no pack LIST
/// (the root pin of the commit is a local hit; the links are found through
/// the index), and the same counts at about 100 and about 5,000 other packs
/// (but the pages of the run, and the objects of the pack list of the
/// commit).
#[test]
fn first_commit_after_a_lazy_open_is_bounded_by_the_node() {
    let _dog = watchdog("first_commit_after_a_lazy_open_is_bounded_by_the_node", LIMIT);
    let mut seen = Vec::new();
    for others in [100u64, 5000] {
        let (p, _clock) = indexed(others);
        let (w, made, c) = first_commit(&p, &p.store, &p.ids[..K as usize]);
        let list = list_objects(&p.store, &made);
        let ix = w.store_index().unwrap();
        eprintln!(
            "store-index-writer first-commit others={others} {c:?} requests={} run_gets={} filter_gets={} list_objects={list}",
            c.requests(),
            ix.run_reads(),
            ix.filter_fetches()
        );
        assert!(c.table_reads <= K, "{c:?}");
        assert_eq!(c.pack_lists, 0, "no full refresh");
        assert!(w.is_lazy());
        assert!(ix.run_reads() <= run_gets_bound(K + others + 1));
        // The puts: the node pack, the delta, and the objects of the pack
        // list of the commit (D-10). The head is the snapshot commit of the
        // tag, whose pages have no name, so the commit writes each page of
        // its list (all packs of the store) and, for more than one page, an
        // index. A page ends after a pack key whose last bits are 0 (one key
        // in 4,096), and a pack key holds the random id of its writer: the
        // count of pages changes from run to run (1 to 9 seen at 6,001
        // packs in 600 runs, #764). So the test reads it from the list.
        assert_eq!(c.puts, 2 + list, "the node pack, the delta and {list} objects of the pack list: {c:?}");
        seen.push(Counts { puts: 0, ..flat(&c) });
        w.close().unwrap();
    }
    assert_eq!(seen[0], seen[1], "the same counts at both sizes but the run pages and the list objects");
}

/// #764: the count of pack-list objects of a commit is not fixed. With a cut
/// after each pack key (`cut_one_in` 1) each page has one pack, so the first
/// commit after a lazy open writes one page for each pack of the branch and
/// an index, on each run: its puts are the node pack, the delta and these
/// objects, far above the 8 that a fixed bound gave.
#[test]
fn first_commit_puts_are_the_node_the_delta_and_the_list() {
    let _dog = watchdog("first_commit_puts_are_the_node_the_delta_and_the_list", LIMIT);
    let (p, clock) = packed(20);
    gc(&p, &clock);
    let s = tuned(&p.store, |t| t.pack_list = PackListCfg { cut_one_in: 1, max_entries: 65_536 });
    let (w, made, c) = first_commit(&p, &s, &p.ids[..10]);
    let packs = commit_pack_vec(&s, &made).unwrap().len() as u64;
    let list = list_objects(&s, &made);
    show("first-commit-one-pack-pages", &c);
    assert!(w.is_lazy());
    assert!(packs > 20, "the packs of the tag and the new node pack: {packs}");
    assert_eq!(list, packs + 1, "one page for each pack, and the index");
    assert_eq!(c.puts, 2 + list, "the node pack, the delta and {list} objects of the pack list: {c:?}");
    w.close().unwrap();
}

/// Research R15: the loop of `adopt_older` (a new branch writer pins each
/// object of a closure, then commits) makes the same requests at about 100
/// and about 5,000 other packs (but the pages of the run, and the pages of
/// the pack list of the commit): it keeps the indexed path, and its cost is
/// bounded by its closure.
#[test]
fn the_pin_loop_of_adopt_older_does_not_grow_with_the_store() {
    let _dog = watchdog("the_pin_loop_of_adopt_older_does_not_grow_with_the_store", LIMIT);
    let mut seen = Vec::new();
    for others in [100u64, 5000] {
        let (p, _clock) = indexed(others);
        let ids = &p.ids[..K as usize];
        let (w, c) = p.counting.count(|| {
            let w = Writer::open_branch_new(&p.store, "adopted", &mut |_, _| Ok(())).unwrap();
            for id in ids {
                w.pin(id).unwrap();
            }
            w.commit(ids[0], 0, b"adopt").unwrap();
            w
        });
        let ix = w.store_index().unwrap();
        eprintln!(
            "store-index-writer adopt-older others={others} {c:?} requests={} run_gets={} filter_gets={}",
            c.requests(),
            ix.run_reads(),
            ix.filter_fetches()
        );
        assert_eq!((c.table_reads, c.pack_lists), (K, 0), "{c:?}");
        assert!(w.is_lazy());
        // The puts are the pages of the new pack list of the commit (D-10)
        // over the 1,000 hit packs: where a page ends depends on the pack
        // keys, which hold the random id of the writer, so their number
        // changes from run to run (1 or 3 seen), at each store size.
        assert!(c.puts <= 8, "{c:?}");
        seen.push(Counts { puts: 0, ..flat(&c) });
        w.close().unwrap();
    }
    assert_eq!(seen[0], seen[1], "the same counts at both sizes but the run pages and the list pages");
}

/// T-57-28: with an `index_filter_disk` of 4 pages, the filter pages on the
/// local disk never pass the budget, each id still answers right, and a page
/// that went (the oldest goes first) is fetched again.
#[test]
fn the_filter_pages_stay_in_their_disk_budget() {
    let _dog = watchdog("the_filter_pages_stay_in_their_disk_budget", LIMIT);
    let budget = 4 * 4096u64;
    let s = mem_store(Tuning { index_filter_disk: budget, ..Tuning::default() });
    // One shard of 100 ids with a filter of 64 pages.
    let entries = synthetic_index(&s, 0, 100, 64 * 3264, 1).unwrap();
    let ix = StoreIndex::open(&s, IndexCfg::of(&s.t)).unwrap().unwrap();
    let page = |id: &ObjectId| storage_engine::store_index::filter_page_of(id, 0, 64);
    // Ids on 8 distinct pages that the index does not have.
    let mut pages = BTreeSet::new();
    let spread: Vec<ObjectId> = absent(&s, 5000).into_iter().filter(|id| pages.insert(page(id))).take(8).collect();
    assert_eq!(spread.len(), 8);
    for id in &spread {
        assert_eq!(ix.lookup(id).unwrap(), Probe::Miss);
        assert!(ix.filter_cache_bytes() <= budget, "{} bytes on the disk", ix.filter_cache_bytes());
    }
    assert_eq!(ix.filter_cache_bytes(), budget, "the slots are all taken");
    // The tail one time, then each of the 8 pages one time.
    assert_eq!(ix.filter_fetches(), 1 + 8);
    // The page of the first id went (the oldest goes first): fetched again.
    assert_eq!(ix.lookup(&spread[0]).unwrap(), Probe::Miss);
    assert_eq!(ix.filter_fetches(), 1 + 9);
    // The page of the last id is kept: no GET.
    assert_eq!(ix.lookup(&spread[7]).unwrap(), Probe::Miss);
    assert_eq!(ix.filter_fetches(), 1 + 9);
    for (id, pack) in &entries {
        assert!(matches!(ix.lookup(id).unwrap(), Probe::Found(got, _) if got == *pack));
        assert!(ix.filter_cache_bytes() <= budget);
    }
}

/// The open files of this process (Linux and macOS have `/dev/fd`).
fn open_files() -> usize {
    std::fs::read_dir("/dev/fd").map(|d| d.count()).unwrap_or(0)
}

/// 57-06 finding: the deltas that an open reads must not each hold an open
/// file (the launchd limit of a macOS process is 256). With 300 deltas, the
/// first lookup reads them all, and the open files of the process grow by a
/// few (the one scratch file of the deltas), not by 300. Other tests of this
/// binary can open files at the same time, so the bound is 64.
#[test]
fn deltas_share_one_open_file() {
    let _dog = watchdog("deltas_share_one_open_file", LIMIT);
    let s = mem_store(Tuning::default());
    let entries = synthetic_index(&s, 0, 10, 10, 1).unwrap();
    let ids = absent(&s, 300);
    for (k, id) in ids.iter().enumerate() {
        let e = vec![(*id, entries[0].1, Loc { pack: 0, off: 0, stored: 10, raw: 10, kind: 0 })];
        write_delta(&s, storage_engine::snapshot::Origin { writer: WriterId(4), num: k as u64 }, e).unwrap().unwrap();
    }
    let ix = StoreIndex::open(&s, IndexCfg::of(&s.t)).unwrap().unwrap();
    assert_eq!(ix.deltas(), 300);
    let before = open_files();
    assert!(matches!(ix.lookup(&ids[150]).unwrap(), Probe::Found(..)));
    assert_eq!(ix.delta_fetches(), 300, "each delta was read");
    let after = open_files();
    eprintln!("store-index-writer open-files deltas=300 before={before} after={after}");
    assert!(before > 0, "the test can count the open files");
    assert!(after < before + 64, "{before} -> {after} open files");
    for id in &ids {
        assert!(matches!(ix.lookup(id).unwrap(), Probe::Found(..)));
    }
}

/// #729: a bounded maintenance step reduces the delta fan-out without
/// a pack scan. A reader that listed the old keys still reads their objects,
/// and a concurrent writer's new delta is not removed.
#[test]
fn compact_index_reduces_fanout_and_keeps_concurrent_delta() {
    let _dog = watchdog("compact_index_reduces_fanout_and_keeps_concurrent_delta", LIMIT);
    let s = mem_store(Tuning::default());
    let entries = synthetic_index(&s, 0, 10, 10, 1).unwrap();
    let ids = absent(&s, 17);
    let pack = entries[0].1;
    let loc = Loc { pack: 0, off: 0, stored: 10, raw: 10, kind: 0 };
    for (k, id) in ids[..16].iter().enumerate() {
        write_delta(&s, storage_engine::snapshot::Origin { writer: WriterId(4), num: k as u64 }, [(*id, pack, loc)]).unwrap();
    }
    let before = StoreIndex::open(&s, IndexCfg::of(&s.t)).unwrap().unwrap();
    assert_eq!(before.deltas(), 16);
    let old = delta_keys(&s);
    let concurrent = s.clone();
    let new_id = ids[16];
    let mut once = true;
    let with_hook = faulty(&s, 0, Some(Box::new(move || {
        if once {
            once = false;
            write_delta(&concurrent, storage_engine::snapshot::Origin { writer: WriterId(9), num: 1 }, [(new_id, pack, loc)]).unwrap();
        }
    })));
    let report = storage_engine::compact_index(&with_hook).unwrap();
    assert_eq!(report.merged, 16);
    assert!(report.input_bytes > 0 && report.output_bytes > 0);
    let after = StoreIndex::open(&s, IndexCfg::of(&s.t)).unwrap().unwrap();
    assert_eq!(after.deltas(), 2);
    assert!(old.is_disjoint(&delta_keys(&s)));
    for id in &ids[..16] {
        assert!(matches!(before.lookup(id).unwrap(), Probe::Found(p, _) if p == pack));
    }
    for id in &ids {
        assert!(matches!(after.lookup(id).unwrap(), Probe::Found(p, _) if p == pack));
    }
    assert_eq!(after.delta_fetches(), 2);
    assert_eq!(storage_engine::compact_index(&s).unwrap().merged, 0);
}

/// A failed replacement key publication must not remove any source key.
#[test]
fn compact_index_publication_failure_leaves_all_inputs() {
    let _dog = watchdog("compact_index_publication_failure_leaves_all_inputs", LIMIT);
    let s = mem_store(Tuning::default());
    let entries = synthetic_index(&s, 0, 10, 10, 1).unwrap();
    let ids = absent(&s, 16);
    let pack = entries[0].1;
    let loc = Loc { pack: 0, off: 0, stored: 10, raw: 10, kind: 0 };
    for (k, id) in ids.iter().enumerate() {
        write_delta(&s, storage_engine::snapshot::Origin { writer: WriterId(4), num: k as u64 }, [(*id, pack, loc)]).unwrap();
    }
    let before = delta_keys(&s);
    assert!(storage_engine::compact_index(&faulty(&s, 1, None)).is_err());
    assert_eq!(delta_keys(&s), before);
    let ix = StoreIndex::open(&s, IndexCfg::of(&s.t)).unwrap().unwrap();
    for id in &ids {
        assert!(matches!(ix.lookup(id).unwrap(), Probe::Found(p, _) if p == pack));
    }
    assert_eq!(storage_engine::compact_index(&s).unwrap().merged, 16);
}

/// #729: small delta objects copied to scratch need not keep their entire
/// contents in RAM. Lookups of every ID stay local after the first GET.
#[test]
fn copied_deltas_keep_only_roots_and_cached_pages() {
    let _dog = watchdog("copied_deltas_keep_only_roots_and_cached_pages", LIMIT);
    let s = mem_store(Tuning::default());
    let base = synthetic_index(&s, 0, 10, 10, 1).unwrap();
    let mut ids = absent(&s, 600);
    ids.sort_unstable();
    let loc = Loc { pack: 0, off: 0, stored: 10, raw: 10, kind: 0 };
    let name = write_delta(&s, storage_engine::snapshot::Origin { writer: WriterId(4), num: 1 }, ids.iter().map(|id| (*id, base[0].1, loc))).unwrap().unwrap();
    assert!(name.len > 4096 && name.len <= 64 << 10, "delta bytes {}", name.len);
    let ix = StoreIndex::open(&s, IndexCfg::of(&s.t)).unwrap().unwrap();
    for id in &ids {
        assert!(matches!(ix.lookup(id).unwrap(), Probe::Found(p, _) if p == base[0].1));
    }
    assert_eq!(ix.delta_fetches(), 1);
    assert!(ix.delta_resident_bytes() < 4096, "retained metadata bytes {}", ix.delta_resident_bytes());
    assert_eq!(ix.delta_filter_bytes(), 1024);
    let before = ix.delta_filter_skips();
    for k in 0..100 {
        let id = s.object_id(format!("filter-negative {k}").as_bytes());
        assert_eq!(ix.lookup(&id).unwrap(), Probe::Miss);
    }
    assert!(ix.delta_filter_skips() - before >= 80);
    assert_eq!(ix.delta_fetches(), 1, "negative filters never add backend GETs");
}

/// Gets each of `ids` through `w` and gives the counts of the gets.
fn get_all(p: &Packed, w: &Writer, ids: &[ObjectId]) -> Counts {
    p.counting.count(|| {
        for id in ids {
            w.get(id).unwrap();
        }
    })
    .1
}

/// WR-06 of the phase 57 review: the filter pages on the local disk and the
/// local copies of the deltas are caches. When the scratch folder refuses
/// each file (here its path is a regular file), a lazy writer still dedups
/// through the base and through a delta, pins and reads the objects of
/// both; the cache errors are counted, and no lookup fails. (A commit writes
/// its pack-list object through the scratch folder, so it is not part of
/// this test: that file is no cache of the index.)
#[test]
fn local_cache_errors_of_the_index_do_not_fail_puts_and_reads() {
    let _dog = watchdog("local_cache_errors_of_the_index_do_not_fail_puts_and_reads", LIMIT);
    let (p, clock) = packed(50);
    assert_eq!(gc(&p, &clock).index, IndexBuild::Built);
    let a = Writer::open_branch_new(&p.store, "a", &mut |_, _| Ok(())).unwrap();
    let fresh = put_and_commit(&a, 95_000..95_003u64);
    a.close().unwrap();
    assert_eq!(delta_keys(&p.store).len(), 1);
    make_branch(&p.store, &p.tag, "b");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("not-a-folder");
    std::fs::write(&file, b"x").unwrap();
    let mut bad = p.store.clone();
    bad.scratch = file;
    let w = open_branch(&bad, "b");
    assert!(w.is_lazy());
    assert_eq!(w.put(&blob_bytes(3, BLOB)).unwrap(), p.ids[3], "a dedup hit through the base");
    assert_eq!(w.put(&blob_bytes(95_000, BLOB)).unwrap(), fresh[0], "a dedup hit through the delta");
    assert_eq!(w.get(&p.ids[5]).unwrap(), blob_bytes(5, BLOB));
    assert_eq!(w.get(&fresh[1]).unwrap(), blob_bytes(95_001, BLOB));
    let ix = w.store_index().expect("a lazy writer has the index");
    assert!(ix.cache_errors() > 0, "the cache errors are counted");
    w.pin(&p.ids[7]).unwrap();
    w.pin(&fresh[2]).unwrap();
    w.close().unwrap();
}

/// WR-02 of the phase 57 review: the lean tag writer of `slicefs seed`
/// (`Writer::open_lean`) on an indexed store writes the delta of its tag
/// (D11, D12). A lazy writer of a branch of that tag then reads each seeded
/// object with no pack LIST (no full refresh), before any GC round.
#[test]
fn a_lean_tag_writer_writes_its_delta() {
    let _dog = watchdog("a_lean_tag_writer_writes_its_delta", LIMIT);
    let (p, clock) = packed(50);
    assert_eq!(gc(&p, &clock).index, IndexBuild::Built);
    let w = Writer::open_lean(&p.store, &[]).unwrap();
    assert!(w.writes_deltas(), "a store with a manifest gets the deltas of a lean writer");
    let seeds = 90_000..90_010u64;
    let ids: Vec<ObjectId> = seeds.clone().map(|k| w.put(&blob_bytes(k, BLOB)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.publish_with_snapshot("seeded", root, 1, b"", &TestRefs).unwrap();
    assert_eq!((w.delta_writes(), w.delta_errors()), (1, 0));
    w.close().unwrap();
    assert_eq!(delta_keys(&p.store).len(), 1);
    make_branch(&p.store, "seeded", "s");
    let r = open_branch(&p.store, "s");
    assert!(r.is_lazy());
    let got = get_all(&p, &r, &ids);
    show("lean-writer-objects", &got);
    assert_eq!(got.pack_lists, 0, "no full refresh: {got:?}");
    assert!(r.is_lazy());
    for (k, id) in seeds.zip(&ids) {
        assert_eq!(r.get(id).unwrap(), blob_bytes(k, BLOB));
    }
    r.close().unwrap();
    // A store with no manifest gets no delta from a lean writer.
    let (q, _) = packed(5);
    let w = Writer::open_lean(&q.store, &[]).unwrap();
    assert!(!w.writes_deltas());
    w.close().unwrap();
}

/// D7, owner answer of 2026-12-20 (F1 of plan 57-10): a writer that writes
/// no delta (the switch off: the seam of a v2.6.0 or v2.7.0 writer) commits
/// after a build. Before the next round, a lazy writer of the branch needs
/// the full refresh for those objects. The next round finds packs that the
/// base and the deltas do not name and builds a new base. Then the open of
/// the branch reads no pack table, the gets of the new objects make no pack
/// LIST, and the round after that builds nothing.
#[test]
fn a_commit_of_an_old_writer_makes_the_next_round_rebuild() {
    let _dog = watchdog("a_commit_of_an_old_writer_makes_the_next_round_rebuild", LIMIT);
    let (p, clock) = packed(200);
    assert_eq!(gc(&p, &clock).index, IndexBuild::Built);
    make_branch(&p.store, &p.tag, "b");
    let off = tuned(&p.store, |t| t.store_index = false);
    let old = open_branch(&off, "b");
    let ids = put_and_commit(&old, 70_000..70_010u64);
    old.close().unwrap();
    assert!(delta_keys(&p.store).is_empty(), "the old writer writes no delta");

    // Control: the base does not name the new packs.
    let r = open_branch(&p.store, "b");
    assert!(r.is_lazy());
    let before = get_all(&p, &r, &ids);
    show("old-writer-objects-before-gc", &before);
    assert_eq!(before.pack_lists, 1, "the full refresh: {before:?}");
    r.close().unwrap();

    let c = gc(&p, &clock);
    assert_eq!(c.index, IndexBuild::Built, "{c:?}");
    assert!(c.index_uncovered >= ids.len() as u64, "{c:?}");

    let (r, open) = p.counting.count(|| open_branch(&p.store, "b"));
    show("old-writer-branch-open-after-gc", &open);
    assert!(r.is_lazy());
    assert_eq!((open.pack_lists, open.table_reads, open.pack_gets), (0, 0, 0), "{open:?}");
    let after = get_all(&p, &r, &ids);
    show("old-writer-objects-after-gc", &after);
    assert_eq!(after.pack_lists, 0, "no full refresh: {after:?}");
    assert!(r.is_lazy());
    for (k, id) in (70_000..70_010u64).zip(&ids) {
        assert_eq!(r.get(id).unwrap(), blob_bytes(k, BLOB));
    }
    r.close().unwrap();

    // The new base names every pack: no rebuild loop.
    for _ in 0..2 {
        let c = gc(&p, &clock);
        assert_eq!((c.index, c.index_uncovered), (IndexBuild::Current, 0), "{c:?}");
    }
}

/// D7, owner answer of 2026-12-20: a round builds nothing for the packs
/// that the base or a delta names, for the packs of a live writer (its
/// next commit writes their delta), and for a pack whose objects all have a
/// named place in another pack.
#[test]
fn a_round_builds_nothing_when_each_pack_is_named() {
    let _dog = watchdog("a_round_builds_nothing_when_each_pack_is_named", LIMIT);
    let (p, clock) = packed(100);
    assert_eq!(gc(&p, &clock).index, IndexBuild::Built);
    // The coverage check of a round with no other reason to build reads the
    // dictionary of each base run (here one run of 101 packs).
    let (c, idle) = p.counting.count(|| gc(&p, &clock));
    show("idle-round", &idle);
    assert_eq!((c.index, c.index_uncovered), (IndexBuild::Current, 0), "{c:?}");
    assert!(idle.snap_gets <= 4, "the run open and its dictionary pages: {idle:?}");

    // A writer with deltas: its packs are named by its delta.
    let a = Writer::open_branch_new(&p.store, "a", &mut |_, _| Ok(())).unwrap();
    assert!(a.writes_deltas());
    put_and_commit(&a, 80_000..80_005u64);
    a.close().unwrap();
    let c = gc(&p, &clock);
    assert_eq!((c.index, c.index_deltas, c.index_uncovered), (IndexBuild::BelowLimit, 1, 0), "{c:?}");

    // A live writer with no delta and packs that no commit names yet.
    make_branch(&p.store, &p.tag, "b");
    let off = tuned(&p.store, |t| t.store_index = false);
    let live = open_branch(&off, "b");
    for k in 81_000..81_005u64 {
        live.put(&blob_bytes(k, BLOB)).unwrap();
    }
    live.flush().unwrap();
    let c = round_beside(&p.store, &clock, &CollectOptions::default(), &live);
    assert_eq!((c.index, c.index_uncovered), (IndexBuild::BelowLimit, 0), "the packs of a live writer: {c:?}");
    // At its commit and end its packs are no longer of a live writer.
    put_and_commit(&live, 81_000..81_005u64);
    live.close().unwrap();
    let c = gc(&p, &clock);
    assert_eq!(c.index, IndexBuild::Built, "{c:?}");
    assert!(c.index_uncovered >= 5, "{c:?}");

    // Two writers with no delta store the same new blob, each in its own
    // pack, and each keeps it with a snapshot tag, so both packs stay whole
    // (a snapshot commit names them). A build names one place of each
    // object; then the other packs hold only objects with a named place.
    let w1 = Writer::open(&off).unwrap();
    let w2 = Writer::open(&off).unwrap();
    let id = w1.put(&blob_bytes(82_000, BLOB)).unwrap();
    assert_eq!(w2.put(&blob_bytes(82_000, BLOB)).unwrap(), id);
    for (w, tag) in [(&w1, "dup1"), (&w2, "dup2")] {
        let root = w.put_node(&node(&[id]), &[(id, 0)]).unwrap();
        w.publish_with_snapshot(tag, root, 1, b"", &TestRefs).unwrap();
    }
    w1.close().unwrap();
    w2.close().unwrap();
    let c = gc(&p, &clock);
    assert_eq!((c.index, c.packs), (IndexBuild::Built, 0), "{c:?}");
    assert!(c.index_uncovered >= 2, "{c:?}");
    for _ in 0..2 {
        let c = gc(&p, &clock);
        assert_eq!((c.index, c.index_uncovered, c.packs), (IndexBuild::Current, 0, 0), "{c:?}");
    }
}
