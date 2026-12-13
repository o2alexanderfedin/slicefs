//! D-10 (#515, part 3): the collector reads the pack list of each live commit
//! page by page and keeps the packs that the lists name in sorted runs on
//! disk, not in a set in RAM. Pack-list objects follow the lifecycle of the
//! other objects of the snapshot space: named, in flight, condemned, doomed,
//! deleted.
//!
//! Each test runs on the memory backend, on a `ManualClock` or in the
//! simulator, and has a real-time watchdog.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{PackName, SharedPacks, SnapName};
use storage_engine::conformance::model;
use storage_engine::conformance::sim::{Fate, Host, Sim};
use storage_engine::conformance::{TestRefs, collect_peak, node};
use storage_engine::pack_list::{PackListCfg, commit_objects, commit_pack_vec};
use storage_engine::{Clock, CollectOptions, Collected, Commit, ManualClock, ObjectId, Reader, Store, Tuning, Writer};

const LIMIT: Duration = Duration::from_secs(300);
const STEP: Duration = Duration::from_secs(1);
/// The most virtual time of one collector round.
const ROUND: Duration = Duration::from_secs(3600);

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

const SMALL: PackListCfg = PackListCfg { cut_one_in: 64, max_entries: 256 };

/// A memory store on a manual clock that the caller drives, with small list
/// pages. An object of 64 bytes or more has a pack of its own.
fn driven() -> (Store, Arc<MemShared>, Arc<ManualClock>) {
    let m = Arc::new(MemShared::new());
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    let clock = ManualClock::new();
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s.t.pack_list = SMALL;
    s.t.small_object_max = 32;
    s.t.large_object_min = 64;
    (s, m, clock)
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

/// A node over `n` new objects of `w`, from `seed`. Each object has a pack
/// of its own.
fn tree(w: &Writer, seed: u64, n: u64) -> (ObjectId, Vec<ObjectId>) {
    let ids: Vec<ObjectId> = (0..n).map(|k| w.put(&noise(seed * 100_000 + k, 200)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|i| (*i, 0)).collect();
    (w.put_node(&node(&ids), &refs).unwrap(), ids)
}

/// All packs in the store.
fn stored(m: &MemShared) -> BTreeSet<PackName> {
    let mut out = BTreeSet::new();
    m.each(&mut |l| {
        out.insert(l.name);
        Ok(())
    })
    .unwrap();
    out
}

/// What one round over long lists did.
struct Scene {
    done: Collected,
    peak: usize,
    /// Packs that the lists of the live commits name.
    named: usize,
    /// Packs of the snapshot tag.
    tag_packs: usize,
    /// The list objects of the dead tag.
    dead_lists: u64,
}

/// Two branches and a snapshot tag whose lists name 20,000 real packs and
/// their nodes, and 501 dead packs (a deleted tag of 500 objects). One round
/// with this sort budget. It checks that no named pack is gone and that each
/// live object reads.
fn scene(sort_bytes: usize) -> Scene {
    let (s, m, clock) = driven();
    let mut live: Vec<(String, Vec<ObjectId>)> = Vec::new();
    for (k, branch) in ["b0", "b1"].iter().enumerate() {
        let w = Writer::open_branch(&s, branch, &mut |_, _| Ok(())).unwrap();
        let (root, ids) = tree(&w, k as u64 + 1, 8_000);
        w.commit(root, 1, b"").unwrap();
        w.close().unwrap();
        live.push((branch.to_string(), ids.into_iter().chain([root]).collect()));
    }
    let w = Writer::open(&s).unwrap();
    let (root, ids) = tree(&w, 3, 4_000);
    let tag = w.publish_with_snapshot("v1", root, 1, b"", &TestRefs).unwrap();
    live.push(("v1".to_string(), ids.into_iter().chain([root]).collect()));
    let (dead, _) = tree(&w, 4, 500);
    let gone = w.publish("dead", dead, 1, b"").unwrap();
    w.close().unwrap();
    let mut dead_lists = 0;
    commit_objects(&s, &gone, &mut |_| dead_lists += 1).unwrap();
    s.delete_tag("dead").unwrap();

    let tag_packs = commit_pack_vec(&s, &tag).unwrap().len();
    let mut named = BTreeSet::new();
    for b in ["b0", "b1"] {
        named.extend(commit_pack_vec(&s, &s.branch(b).unwrap()).unwrap());
    }
    named.extend(commit_pack_vec(&s, &tag).unwrap());
    assert!(named.len() >= 20_000, "{} named packs", named.len());

    let o = CollectOptions { grace: Duration::from_secs(30), sort_bytes, ..CollectOptions::default() };
    let (done, peak) = clock.drive(STEP, ROUND, || collect_peak(&s, &TestRefs, &o).unwrap());

    let after = stored(&m);
    let gone: Vec<&PackName> = named.iter().filter(|p| !after.contains(p)).collect();
    assert!(gone.is_empty(), "{} named packs are gone, first {:?}", gone.len(), gone.first());
    for (name, ids) in &live {
        let r = match name.starts_with('b') {
            true => Reader::open_branch(&s, name, false).unwrap(),
            false => Reader::open_tag(&s, name, false).unwrap(),
        };
        for id in ids {
            r.get(id).unwrap();
        }
    }
    Scene { done, peak, named: named.len(), tag_packs, dead_lists }
}

/// D-10 tracer: a round over lists that name 20,000 packs holds at most one
/// sort buffer of pack names in RAM, deletes no named pack and only the dead
/// ones, and counts the same as a round with the default budget.
#[test]
fn a_round_over_long_lists_keeps_its_named_set_on_disk() {
    let _dog = watchdog("a_round_over_long_lists_keeps_its_named_set_on_disk", LIMIT);
    // 100 records of a pack name and a flag (42 bytes) in a sort buffer.
    let budget = 100;
    let small = scene(budget * 42);
    assert!(small.peak > 0, "the round held no pack name");
    assert!(
        small.peak <= budget,
        "the round held {} pack names in RAM, the budget is {budget} ({} named)",
        small.peak,
        small.named
    );
    // The dead tag: 500 objects and their node, each in a pack of its own.
    assert_eq!(small.done.packs, 501, "{:?}", small.done);
    assert_eq!(small.done.frozen, small.tag_packs as u64, "the packs of the snapshot tag stay whole");
    assert_eq!(small.done.missing, 0);
    assert!(small.dead_lists > 1, "an index and its pages");
    assert_eq!(small.done.snaps, small.dead_lists, "the list objects of the dead tag go");
    let big = scene(CollectOptions::default().sort_bytes);
    assert_eq!(big.done.snaps, big.dead_lists);
    // The pack keys hold the writer, so the pages of the lists are not the
    // same in two stores: all other counts are.
    let other = |c: Collected| Collected { snaps: 0, snap_bytes: 0, ..c };
    assert_eq!(other(small.done), other(big.done), "the same round with the default budget");
    eprintln!(
        "tracer: {} named packs, peak {} names in RAM with a budget of {budget}, {} with the default; {:?}",
        small.named, small.peak, big.peak, small.done
    );
}

/// One collector round, with the clock moved while it waits.
fn round(s: &Store, clock: &ManualClock) -> Collected {
    let o = CollectOptions { grace: Duration::from_secs(30), ..CollectOptions::default() };
    clock.drive(STEP, ROUND, || storage_engine::collect(s, &TestRefs, &o).unwrap())
}

/// True when the object is in the store.
fn there(s: &Store, name: SnapName) -> bool {
    let mut b = [0u8; 1];
    s.packs.snap_read(name, 0, &mut b).is_ok()
}

/// The names of the objects of the list of a commit.
fn objects(s: &Store, c: &Commit) -> BTreeSet<SnapName> {
    let mut out = BTreeSet::new();
    commit_objects(s, c, &mut |n| {
        out.insert(n);
    })
    .unwrap();
    out
}

/// D-10: commit A and commit B of a branch share list pages. The branch
/// moves past both, and a hold keeps A. Rounds keep the shared pages (A
/// names them) and free the pages that only B names. After the hold ends,
/// the shared pages go through condemn, doom and delete too.
#[test]
fn a_shared_page_lives_while_one_commit_names_it() {
    let _dog = watchdog("a_shared_page_lives_while_one_commit_names_it", LIMIT);
    let (s, _, clock) = driven();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let (root_a, ids_a) = tree(&w, 10, 2_000);
    let a = w.commit(root_a, 1, b"").unwrap();
    let held = Reader::open_branch(&s, "b", true).unwrap();
    assert_eq!(held.commit().mark, a.mark);
    let (root_b, _) = tree(&w, 11, 1);
    let b = w.commit(root_b, 1, b"").unwrap();
    // So many new packs that each page of the head changes.
    let (root_c, _) = tree(&w, 12, 3_000);
    let c = w.commit(root_c, 1, b"").unwrap();
    w.close().unwrap();
    let (oa, ob, oc) = (objects(&s, &a), objects(&s, &b), objects(&s, &c));
    let shared: Vec<SnapName> = oa.intersection(&ob).filter(|o| !oc.contains(o)).copied().collect();
    let only_b: Vec<SnapName> = ob.iter().filter(|o| !oa.contains(o) && !oc.contains(o)).copied().collect();
    assert!(shared.len() > 2, "{} pages of A and B that the head does not have", shared.len());
    assert!(!only_b.is_empty(), "B has an index of its own");

    let mut snaps = 0;
    for _ in 0..2 {
        snaps += round(&s, &clock).snaps;
        held.renew().unwrap();
    }
    for o in &shared {
        assert!(there(&s, *o), "the page {o} that the held commit shares with B is there");
    }
    for o in &only_b {
        assert!(!there(&s, *o), "the object {o} that only B names is gone");
    }
    assert!(oa.iter().chain(&oc).all(|o| there(&s, *o)), "the lists of A and of the head are there");
    for id in ids_a.iter().chain([&root_a]) {
        held.get(id).unwrap();
    }
    held.close().unwrap();

    for _ in 0..2 {
        snaps += round(&s, &clock).snaps;
    }
    for o in oa.iter().filter(|o| !oc.contains(o)) {
        assert!(!there(&s, *o), "the object {o} of A is gone after its hold");
    }
    assert!(oc.iter().all(|o| there(&s, *o)), "the list of the head is there");
    let freed = oa.union(&ob).filter(|o| !oc.contains(o)).count() as u64;
    assert!(snaps >= freed, "{snaps} objects deleted, {freed} expected");
    let r = Reader::open_branch(&s, "b", false).unwrap();
    r.get(&c.root).unwrap();
}

/// The simulator: a store as a host of the simulator sees it, with small
/// list pages, and an object of 64 bytes or more in a pack of its own.
fn sim_store(h: &Arc<Host>) -> Store {
    let mut s = model::store(h);
    s.t = Tuning {
        expire: Duration::from_secs(60),
        renew: Duration::from_secs(5),
        poll: Duration::from_secs(1),
        pack_list: SMALL,
        small_object_max: 32,
        large_object_min: 64,
        // The most of a pack of the simulator.
        pack_bytes: 1 << 20,
        max_object: 1 << 16,
        ..Tuning::default()
    };
    s
}

/// The list objects (pages and indexes) in the store.
fn list_objects(s: &Store) -> BTreeSet<SnapName> {
    let mut out = BTreeSet::new();
    s.packs
        .snap_each(&mut |n| {
            out.insert(n);
            Ok(())
        })
        .unwrap();
    out
}

/// D-10, a crash point of the simulator: a branch writer writes list pages
/// and stalls in its build, while another thread of its process renews its
/// lease. Then its process ends before the swap that names the list. A round
/// in the stall keeps the pages: their origin is at the floor of the live
/// writer or above (in flight). After the lease ends, rounds delete all list
/// objects of the crash.
#[test]
fn a_crash_before_the_swap_leaves_list_objects_that_rounds_free() {
    let _dog = watchdog("a_crash_before_the_swap_leaves_list_objects_that_rounds_free", LIMIT);
    const S: Duration = Duration::from_secs(1);
    // The actor of the writer. Its renewer calls through its host too.
    let writer = 0;
    let mut writes = 0u64;
    let mut stalled = false;
    let renewing = Arc::new(AtomicBool::new(true));
    let renews = renewing.clone();
    let sim = Sim::new(1, move |c, _| {
        if c.actor != writer {
            return Fate::Go;
        }
        if c.op == "snap_write" {
            writes += 1;
            // The third list object of the commit.
            if writes == 3 {
                stalled = true;
                return Fate::Stall(40 * S);
            }
        }
        // The swap of the commit, after the last renewal.
        match stalled && !renews.load(Ordering::SeqCst) && c.op == "swap" && c.key == "branch/b" {
            true => Fate::Kill,
            false => Fate::Go,
        }
    });
    let shared: Arc<Mutex<Option<Arc<Writer>>>> = Arc::default();
    let (mine, other) = (shared.clone(), shared.clone());
    let seen: Arc<Mutex<(BTreeSet<SnapName>, Collected)>> = Arc::default();
    let out = seen.clone();
    sim.run(vec![
        Box::new(move |h: Arc<Host>| {
            let s = sim_store(&h);
            let w = Arc::new(Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap());
            *mine.lock().unwrap() = Some(w.clone());
            let (root, _) = tree(&w, 1, 300);
            assert!(w.commit(root, 1, b"").is_err(), "the process ends before the swap");
            assert!(h.is_killed());
        }),
        Box::new(move |h| {
            // Another thread of the process of the writer: it renews in the
            // stall (until 36 s), and then ends.
            let s = sim_store(&h);
            let w = loop {
                if let Some(w) = other.lock().unwrap().clone() {
                    break w;
                }
                s.clock.sleep(S);
            };
            for _ in 0..7 {
                s.clock.sleep(5 * S);
                w.renew().unwrap();
            }
            renewing.store(false, Ordering::SeqCst);
        }),
        Box::new(move |h| {
            let s = sim_store(&h);
            // In the stall: some list objects are written, none is named.
            s.clock.sleep(20 * S);
            let left = list_objects(&s);
            let during = storage_engine::collect(&s, &TestRefs, &model::options()).unwrap();
            for o in &left {
                assert!(there(&s, *o), "the object {o} of the live writer is there");
            }
            *out.lock().unwrap() = (left, during);
        }),
    ]);
    let (left, during) = std::mem::take(&mut *seen.lock().unwrap());
    assert!(left.len() >= 2, "{} list objects in the stall", left.len());
    assert_eq!(during.snaps, 0, "a round in the stall deletes no list object");
    // All actors have ended: the writer died at its swap, and its lease ends
    // in the next round.
    let s = sim_store(&sim.outside());
    let mut after = Collected::default();
    for _ in 0..2 {
        after.snaps += storage_engine::collect(&s, &TestRefs, &model::options()).unwrap().snaps;
        s.clock.sleep(s.t.expire + s.t.poll);
    }
    let now = list_objects(&s);
    assert!(now.is_empty(), "{} list objects of the crash are left", now.len());
    assert!(after.snaps >= 3, "{} list objects deleted", after.snaps);
    assert!(s.branch("b").is_err(), "no commit landed");
    let wrong = model::check_end(&sim, &model::Shared::default());
    assert!(wrong.is_empty(), "{wrong:#?}");
}
