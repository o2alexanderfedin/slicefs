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
use storage_engine::conformance::counting::{Counts, Packed, blob_bytes, store_with_packs};
use storage_engine::conformance::{TestRefs, node};
use storage_engine::store_index::{DELTA_PREFIX, IndexCfg, Probe, StoreIndex, parse_delta_key};
use storage_engine::{Clock, CollectOptions, Collected, ManualClock, ObjectId, Reader, Store, Take, Writer, collect};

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
/// writer fails with `LeaseLost`, and its later commits write no delta.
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
