//! The sibling lookup (MULTI-01, D4(c) of Phase 60): the writers of one store
//! in one process share one [`Siblings`] set. A put of writer B that its own
//! index of places does not find asks the other writers for a durable pack of
//! the object. A pack whose write ended gives a hit; an object that is only in
//! the open pack of a sibling (in RAM) gives none, so B stores its own copy.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{Listed, PackName, SharedPacks};
use storage_engine::conformance::{TestRefs, node};
use storage_engine::conformance::model::options;
use storage_engine::{Clock, ManualClock, ObjectId, Reader, Siblings, Store, Writer, collect, read_table};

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
