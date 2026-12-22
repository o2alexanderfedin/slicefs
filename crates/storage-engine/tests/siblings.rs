//! The sibling lookup (MULTI-01, D4(c) of Phase 60): the writers of one store
//! in one process share one [`Siblings`] set. A put of writer B that its own
//! index of places does not find asks the other writers for a durable pack of
//! the object. A pack whose write ended gives a hit; an object that is only in
//! the open pack of a sibling (in RAM) gives none, so B stores its own copy.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{Listed, PackName, SharedPacks};
use storage_engine::conformance::{TestRefs, condemned, node};
use storage_engine::conformance::model::options;
use storage_engine::{Clock, CollectOptions, Collected, Commit, ManualClock, ObjectId, Reader, Siblings, Store, Writer, collect, read_table};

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

/// A store on the memory backend `m`, on `clock`, with `siblings`.
fn store(m: &Arc<MemShared>, clock: &Arc<ManualClock>, siblings: Option<Arc<Siblings>>) -> Store {
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s.siblings = siblings;
    s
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

/// The packs of the store.
fn packs(p: &dyn SharedPacks) -> Vec<PackName> {
    let mut names = Vec::new();
    p.each(&mut |l: Listed| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    names
}

/// The number of packs that list each id.
fn census(p: &dyn SharedPacks) -> HashMap<ObjectId, usize> {
    let mut out = HashMap::new();
    for n in packs(p) {
        for (id, _) in read_table(p, n).unwrap().entries {
            *out.entry(id).or_insert(0) += 1;
        }
    }
    out
}

/// The packs that list `id`.
fn packs_with(p: &dyn SharedPacks, id: &ObjectId) -> Vec<PackName> {
    packs(p).into_iter().filter(|n| read_table(p, *n).unwrap().entries.iter().any(|(e, _)| e == id)).collect()
}

/// Two branch writers of one store, both open before either one puts.
fn two_writers(s: &Store) -> (Writer, Writer) {
    let a = Writer::open_branch(s, "a", &mut |_, _| Ok(())).unwrap();
    let b = Writer::open_branch(s, "b", &mut |_, _| Ok(())).unwrap();
    (a, b)
}

/// A puts X and writes its pack; then B puts X: a hit, and B writes no copy.
#[test]
fn durable_pack_of_a_sibling_gives_a_hit() {
    let _dog = watchdog("durable_pack_of_a_sibling_gives_a_hit", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let siblings = Arc::new(Siblings::default());
    let s = store(&m, &clock, Some(Arc::clone(&siblings)));
    let (a, b) = two_writers(&s);
    assert_eq!(siblings.len(), 2, "each writer joins the set at its open");
    let x = noise(1, 2 << 10);
    let id = a.put(&x).unwrap();
    a.flush().unwrap();
    let before = packs(&*m).len();
    assert_eq!(b.put(&x).unwrap(), id);
    b.flush().unwrap();
    assert_eq!(packs(&*m).len(), before, "B wrote no pack for X");
    assert_eq!(census(&*m)[&id], 1, "the store holds one copy of X");
    assert_eq!(b.get(&id).unwrap(), x, "B reads X from the pack of A");
    a.close().unwrap();
    b.close().unwrap();
}

/// X is only in the open pack of A (in RAM): B finds no hit and stores its
/// own copy (D4(c)).
#[test]
fn ram_pack_gives_no_hit() {
    let _dog = watchdog("ram_pack_gives_no_hit", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, Some(Arc::new(Siblings::default())));
    let (a, b) = two_writers(&s);
    let x = noise(2, 2 << 10);
    let id = a.put(&x).unwrap();
    assert_eq!(b.put(&x).unwrap(), id);
    b.flush().unwrap();
    assert_eq!(census(&*m)[&id], 1, "only the copy of B is written");
    a.flush().unwrap();
    assert_eq!(census(&*m)[&id], 2, "A wrote its own copy too");
    a.close().unwrap();
    b.close().unwrap();
}

/// With no sibling set, each writer has only its own index of places: B
/// stores a second copy (the behavior before Phase 60).
#[test]
fn no_siblings_no_hit() {
    let _dog = watchdog("no_siblings_no_hit", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, None);
    let (a, b) = two_writers(&s);
    let x = noise(3, 2 << 10);
    let id = a.put(&x).unwrap();
    a.flush().unwrap();
    assert_eq!(b.put(&x).unwrap(), id);
    b.flush().unwrap();
    assert_eq!(census(&*m)[&id], 2, "B stored its own copy");
    a.close().unwrap();
    b.close().unwrap();
}

/// A21: the commit of B names the pack of A that gave its hit. A ends with no
/// publish; the collector keeps the pack, and a reader of B reads X.
#[test]
fn b_commit_names_the_pack_of_a() {
    let _dog = watchdog("b_commit_names_the_pack_of_a", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, Some(Arc::new(Siblings::default())));
    let (a, b) = two_writers(&s);
    let x = noise(4, 2 << 10);
    let id = a.put(&x).unwrap();
    a.flush().unwrap();
    let of_a = packs_with(&*m, &id);
    assert_eq!(of_a.len(), 1, "X is in one pack of A");
    assert_eq!(b.put(&x).unwrap(), id);
    let root = b.put_node(&node(&[id]), &[(id, 0)]).unwrap();
    let c = b.commit(root, 1, b"").unwrap();
    assert!(storage_engine::pack_list::commit_pack_vec(&s, &c).unwrap().contains(&of_a[0]), "the commit of B names the pack of A");
    // A publishes nothing. B ends too, so the rounds wait for no live lease:
    // only the commit of B keeps the pack of A.
    a.close().unwrap();
    b.close().unwrap();
    for _ in 0..3 {
        collect(&s, &TestRefs, &options()).unwrap();
    }
    assert!(!packs_with(&*m, &id).is_empty(), "the store still has X");
    let r = Reader::open_branch(&s, "b", false).unwrap();
    assert_eq!(r.get(&id).unwrap(), x, "a reader of B reads X");
    r.close().unwrap();
}

/// A closed writer leaves the set: a later put of B does not find the pack of
/// A through it (B's index of places is from before A wrote).
#[test]
fn a_closed_writer_leaves_the_set() {
    let _dog = watchdog("a_closed_writer_leaves_the_set", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let siblings = Arc::new(Siblings::default());
    let s = store(&m, &clock, Some(Arc::clone(&siblings)));
    let (a, b) = two_writers(&s);
    let x = noise(5, 2 << 10);
    let id = a.put(&x).unwrap();
    let root = a.put_node(&node(&[id]), &[(id, 0)]).unwrap();
    a.commit(root, 1, b"").unwrap();
    a.close().unwrap();
    assert_eq!(siblings.len(), 1, "only B is in the set");
    assert_eq!(b.put(&x).unwrap(), id);
    b.flush().unwrap();
    assert_eq!(census(&*m)[&id], 2, "no lookup went to the closed writer: B stored its own copy");
    // A writer that is dropped with no close leaves the set too.
    let c = Writer::open_branch(&s, "c", &mut |_, _| Ok(())).unwrap();
    assert_eq!(siblings.len(), 2);
    drop(c);
    assert_eq!(siblings.len(), 1);
    b.close().unwrap();
    assert_eq!(siblings.len(), 0);
}

// ── Collector rounds beside sibling hits (Phase 61, E1) ─────────────────────

/// The step of the clock while a round runs, and the most virtual time of one
/// round (a round can wait `expire` for a lease that does not change).
const STEP: Duration = Duration::from_secs(1);
const ROUND: Duration = Duration::from_secs(3600);
/// The time between two renewals of the writers beside a round.
const RENEW: Duration = Duration::from_secs(5);

/// The options of these rounds: a grace of 30 s, so that a condemn and a
/// doom happen inside one round, and no merge of small packs, so that a pack
/// goes only because nothing uses it.
fn rounds() -> CollectOptions {
    CollectOptions { grace: Duration::from_secs(30), small_packs: usize::MAX, ..options() }
}

/// One round of the collector, driven on `clock`. Beside it, a thread that
/// the clock tracks calls `side` every [`RENEW`] until the round has ended
/// (the renewals of the live writers; a round waits for them).
fn round_beside(s: &Store, clock: &ManualClock, side: &(dyn Fn() + Sync)) -> Collected {
    let stop = AtomicBool::new(false);
    let ended = AtomicBool::new(false);
    let (ready, started) = mpsc::channel();
    std::thread::scope(|sc| {
        sc.spawn(|| {
            let _track = s.clock.track("beside the round");
            ready.send(()).unwrap();
            while !stop.load(Ordering::SeqCst) {
                s.clock.sleep(RENEW);
                side();
            }
            ended.store(true, Ordering::SeqCst);
        });
        started.recv().unwrap();
        let done = clock.drive(STEP, ROUND, || collect(s, &TestRefs, &rounds()).unwrap());
        stop.store(true, Ordering::SeqCst);
        clock.advance_until(STEP, ROUND, || ended.load(Ordering::SeqCst));
        done
    })
}

/// Rounds beside `side` until one frees and copies nothing (at most 6).
fn rounds_until_idle(s: &Store, clock: &ManualClock, side: &(dyn Fn() + Sync)) {
    for _ in 0..6 {
        let c = round_beside(s, clock, side);
        if c.packs == 0 && c.copied == 0 && c.skipped == 0 {
            return;
        }
    }
    panic!("the rounds did not become idle");
}

/// A root over `ids` that `w` puts.
fn root_of(w: &Writer, ids: &[ObjectId]) -> ObjectId {
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|i| (*i, 0)).collect();
    w.put_node(&node(ids), &refs).unwrap()
}

/// B commits a root over `id`; its commit names `pack`, and B reads every
/// object of the commit with its bytes.
fn b_commits(s: &Store, b: &Writer, id: ObjectId, x: &[u8], pack: PackName) -> Commit {
    let root = root_of(b, &[id]);
    let c = b.commit(root, 1, b"").unwrap();
    assert!(storage_engine::pack_list::commit_pack_vec(s, &c).unwrap().contains(&pack), "the commit of B names the pack of A");
    assert_eq!(b.get(&id).unwrap(), x, "B reads X");
    assert_eq!(b.get(&root).unwrap(), node(&[id]), "B reads its root");
    c
}

/// A reader of the branch `b` reads every object of its head.
fn b_reads(s: &Store, id: ObjectId, x: &[u8]) {
    let r = Reader::open_branch(s, "b", false).unwrap();
    assert_eq!(r.get(&r.commit().root).unwrap(), node(&[id]));
    assert_eq!(r.get(&id).unwrap(), x, "a reader of B reads X");
    r.close().unwrap();
}

/// (a) A puts X and writes pack P; B puts X (a hit in P, noted). A commits a
/// root with no X, so P is below its floor and no head names it. A round
/// condemns P before B renews; B renews (it saves P) and then commits. P
/// stays, the commit of B names it, and B reads X.
#[test]
fn a_condemn_after_a_sibling_hit_keeps_the_pack() {
    let _dog = watchdog("a_condemn_after_a_sibling_hit_keeps_the_pack", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, Some(Arc::new(Siblings::default())));
    let (a, b) = two_writers(&s);
    let x = noise(11, 2 << 10);
    let id = a.put(&x).unwrap();
    a.flush().unwrap();
    let p = packs_with(&*m, &id);
    assert_eq!(p.len(), 1, "X is in one pack of A");
    assert_eq!(b.put(&x).unwrap(), id);
    let y = a.put(&noise(12, 2 << 10)).unwrap();
    a.commit(root_of(&a, &[y]), 1, b"").unwrap();
    let saw = AtomicBool::new(false);
    let side = || {
        if condemned(&s).unwrap().contains(&p[0]) {
            saw.store(true, Ordering::SeqCst);
        }
        a.renew().unwrap();
        b.renew().unwrap();
    };
    round_beside(&s, &clock, &side);
    assert!(saw.load(Ordering::SeqCst), "the round condemned P while B had its hit");
    assert_eq!(packs_with(&*m, &id), p, "P stays: the lease of B saved it");
    b_commits(&s, &b, id, &x, p[0]);
    rounds_until_idle(&s, &clock, &side);
    assert_eq!(packs_with(&*m, &id), p, "P stays: the head of B names it");
    b_reads(&s, id, &x);
    a.close().unwrap();
    b.close().unwrap();
}

/// (b) As (a), but A ends after the hit of B: it closes (first run), or it
/// stops to renew until its lease ends (second run: the rounds wait
/// `expire` on the clock and end it). Rounds run until idle; then B commits.
/// P stays while the head of B names it, and B reads X.
#[test]
fn the_hit_pack_stays_when_a_closes_or_dies() {
    let _dog = watchdog("the_hit_pack_stays_when_a_closes_or_dies", LIMIT);
    for dies in [false, true] {
        let m = Arc::new(MemShared::new());
        let clock = ManualClock::new();
        let s = store(&m, &clock, Some(Arc::new(Siblings::default())));
        let (a, b) = two_writers(&s);
        let x = noise(21, 2 << 10);
        let id = a.put(&x).unwrap();
        a.flush().unwrap();
        let p = packs_with(&*m, &id);
        assert_eq!(b.put(&x).unwrap(), id);
        let a = if dies {
            Some(a)
        } else {
            a.close().unwrap();
            None
        };
        let side = || b.renew().unwrap();
        rounds_until_idle(&s, &clock, &side);
        if let Some(a) = a {
            assert!(a.renew().is_err(), "the rounds ended the lease of A");
            drop(a);
        }
        assert_eq!(packs_with(&*m, &id), p, "P stays while B has its hit (dies: {dies})");
        b_commits(&s, &b, id, &x, p[0]);
        rounds_until_idle(&s, &clock, &side);
        assert_eq!(packs_with(&*m, &id), p, "P stays: the head of B names it (dies: {dies})");
        b_reads(&s, id, &x);
        b.close().unwrap();
    }
}

/// (c) A puts X in a commit, then commits a root with no X: P is dead. A
/// round condemns P; B opens after the condemn and puts X: no hit in P (B
/// read the condemned list at its open), so B writes its own copy. After the
/// rounds P is gone, and B reads X from its own pack.
#[test]
fn a_writer_that_opens_after_the_condemn_gets_no_hit() {
    let _dog = watchdog("a_writer_that_opens_after_the_condemn_gets_no_hit", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, Some(Arc::new(Siblings::default())));
    let a = Writer::open_branch(&s, "a", &mut |_, _| Ok(())).unwrap();
    let x = noise(31, 2 << 10);
    let id = a.put(&x).unwrap();
    a.commit(root_of(&a, &[id]), 1, b"").unwrap();
    let p = packs_with(&*m, &id);
    assert_eq!(p.len(), 1, "X is in one pack of A");
    let y = a.put(&noise(32, 2 << 10)).unwrap();
    a.commit(root_of(&a, &[y]), 1, b"").unwrap();
    let b: Mutex<Option<Writer>> = Mutex::new(None);
    let side = || {
        a.renew().unwrap();
        let mut b = b.lock().unwrap();
        match b.as_ref() {
            Some(w) => w.renew().unwrap(),
            None if condemned(&s).unwrap().contains(&p[0]) => {
                let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
                assert_eq!(w.put(&x).unwrap(), id);
                w.flush().unwrap();
                *b = Some(w);
            }
            None => {}
        }
    };
    round_beside(&s, &clock, &side);
    let b = b.into_inner().unwrap().expect("B opened after the condemn of P");
    let side = || {
        a.renew().unwrap();
        b.renew().unwrap();
    };
    rounds_until_idle(&s, &clock, &side);
    let own = packs_with(&*m, &id);
    assert_eq!(own.len(), 1, "one copy of X: the copy of B");
    assert_ne!(own, p, "P is gone, and B wrote its own copy");
    b_commits(&s, &b, id, &x, own[0]);
    b_reads(&s, id, &x);
    a.close().unwrap();
    b.close().unwrap();
}

/// (d) A commits X (pack P); B puts X (a hit in P, noted); A deletes its
/// file of X and commits, so P is dead for A. Rounds run before B commits: P
/// stays (the lease of B saves it). B commits; after more rounds P still
/// stays (the head of B names it), and B reads X.
#[test]
fn a_dead_pack_of_a_stays_while_b_has_a_noted_hit() {
    let _dog = watchdog("a_dead_pack_of_a_stays_while_b_has_a_noted_hit", LIMIT);
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, Some(Arc::new(Siblings::default())));
    let (a, b) = two_writers(&s);
    let x = noise(41, 2 << 10);
    let id = a.put(&x).unwrap();
    a.commit(root_of(&a, &[id]), 1, b"").unwrap();
    let p = packs_with(&*m, &id);
    assert_eq!(p.len(), 1, "X is in one pack of A");
    assert_eq!(b.put(&x).unwrap(), id);
    let y = a.put(&noise(42, 2 << 10)).unwrap();
    a.commit(root_of(&a, &[y]), 1, b"").unwrap();
    let saw = AtomicBool::new(false);
    let side = || {
        if condemned(&s).unwrap().contains(&p[0]) {
            saw.store(true, Ordering::SeqCst);
        }
        a.renew().unwrap();
        b.renew().unwrap();
    };
    rounds_until_idle(&s, &clock, &side);
    assert!(saw.load(Ordering::SeqCst), "a round condemned P, which is dead for A");
    assert_eq!(packs_with(&*m, &id), p, "P stays: the lease of B saved it");
    b_commits(&s, &b, id, &x, p[0]);
    rounds_until_idle(&s, &clock, &side);
    assert_eq!(packs_with(&*m, &id), p, "P stays: the head of B names it");
    b_reads(&s, id, &x);
    a.close().unwrap();
    b.close().unwrap();
}
