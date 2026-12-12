//! The key of a pack is the hash of its bytes (#281, #419): a pack is at
//! `pack/<h2>/<hex>` in the store, and two writers that store equal objects
//! never share a key.
//!
//! Each test runs on virtual time (a `ManualClock`, or the clock of the
//! simulator) and has a real-time watchdog.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::{PackKey, SharedDir};
use storage_engine::conformance::model::{options, store};
use storage_engine::conformance::sim::{Fate, Sim};
use storage_engine::conformance::{Shape, TestRefs, blob, put_tree, read_all, root_of};
use storage_engine::{Clock, ManualClock, ObjectId, Reader, Store, Writer, WriterId, collect, key_of, read_table};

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

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A store on the directory `dir`, on the clock `clock`.
fn dir_store(dir: &Path, clock: &Arc<ManualClock>) -> Store {
    let d = Arc::new(SharedDir::open(&dir.join("store")).unwrap());
    let scratch = dir.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut s = Store::new(d.clone(), d, scratch);
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s
}

/// Each file under `pack/`: its `<h2>`, its `<hex>` and its bytes.
fn pack_files(store: &Path) -> Vec<(String, String, Vec<u8>)> {
    let mut out = Vec::new();
    for sub in std::fs::read_dir(store.join("pack")).unwrap() {
        let sub = sub.unwrap();
        let h2 = sub.file_name().into_string().unwrap();
        assert!(sub.file_type().unwrap().is_dir(), "pack/{h2} is no folder");
        for f in std::fs::read_dir(sub.path()).unwrap() {
            let f = f.unwrap();
            let name = f.file_name().into_string().unwrap();
            out.push((h2.clone(), name, std::fs::read(f.path()).unwrap()));
        }
    }
    out
}

#[test]
fn a_pack_is_stored_under_the_hash_of_its_bytes() {
    let _dog = watchdog("a_pack_is_stored_under_the_hash_of_its_bytes", Duration::from_secs(120));
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualClock::new();
    let s = dir_store(dir.path(), &clock);
    let objects: Vec<Vec<u8>> = (0..20).map(blob).collect();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let ids: Vec<ObjectId> = objects.iter().map(|o| w.put(o).unwrap()).collect();
    w.flush().unwrap();
    w.commit(ids[0], 0, b"").unwrap();
    w.close().unwrap();

    let files = pack_files(&dir.path().join("store"));
    assert!(!files.is_empty(), "no pack");
    for (h2, name, bytes) in &files {
        assert_eq!(h2.len(), 2, "pack/{h2}/{name}: <h2> has 2 characters");
        assert_eq!(name.len(), 66, "pack/{h2}/{name}: <hex> has 66 characters");
        assert!(name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "pack/{h2}/{name}");
        assert_eq!(*h2, name[2..4], "pack/{h2}/{name}: <h2> is characters 3 and 4 of <hex>");
        assert_eq!(hex(&key_of(s.hasher, bytes).0), *name, "pack/{h2}/{name}: the key is the hash of the bytes");
    }

    // Another store handle on the same folder reads all objects back.
    let again = dir_store(dir.path(), &clock);
    let r = Reader::open_branch(&again, "b", false).unwrap();
    for (o, id) in objects.iter().zip(&ids) {
        assert_eq!(r.get(id).unwrap(), *o);
    }
    r.close().unwrap();
}

/// The keys of the packs of one writer (the writer is in the tail), and the
/// keys of all packs.
fn keys(s: &Store, w: Option<WriterId>) -> BTreeSet<PackKey> {
    let mut out = BTreeSet::new();
    s.packs
        .each(&mut |l| {
            let mine = read_table(&*s.packs, l.name).is_ok_and(|t| Some(t.origin.writer) == w);
            if w.is_none() || mine {
                out.insert(l.name.key);
            }
            Ok(())
        })
        .unwrap();
    out
}

/// K1 (D-16, RESEARCH pitfall 1): two writers store equal objects. W1's pack
/// is condemned (no name needs it any more), and then W2 stores the same
/// objects: it gets no hit on a condemned pack, so it writes a pack of its
/// own. The tail holds the writer and the number, so W2's key differs from
/// W1's, and the delete of W1's pack takes nothing of W2.
///
/// The simulator runs W2 while the collector sleeps right after its condemn
/// swap of `gc/state` (step 6); then the round goes on to doom, and later
/// rounds delete.
#[test]
fn equal_objects_of_two_writers_survive_a_round() {
    let _dog = watchdog("equal_objects_of_two_writers_survive_a_round", Duration::from_secs(120));
    let sim = Sim::new(1, |_, _| Fate::Go);
    let s = store(&sim.outside());
    // F1..F9 in a tree of three nodes, so all of them are live.
    let tree: Shape = vec![vec![501, 502, 503], vec![504, 505, 506], vec![507, 508, 509]];
    let files: Vec<Vec<u8>> = tree.iter().flatten().map(|n| blob(*n)).collect();
    let ids: Vec<ObjectId> = files.iter().map(|f| storage_engine::object_id(f)).collect();

    let w1 = Writer::open_branch(&s, "a", &mut |_, _| Ok(())).unwrap();
    let root = put_tree(&w1, &tree, &mut || Ok(())).unwrap();
    assert_eq!(root, root_of(&tree));
    w1.commit(root, 2, b"").unwrap();
    let id1 = w1.id();
    w1.close().unwrap();
    let first = keys(&s, Some(id1));
    assert!(!first.is_empty());
    s.delete_branch("a").unwrap();

    // The collector is actor 1. After the second list of the names (step 4)
    // its next swap of `gc/state` condemns; it sleeps before its next call.
    let stage = Arc::new(AtomicU8::new(0));
    let flag = stage.clone();
    let (mut names, mut swapped) = (0, false);
    sim.plan(move |c, _| {
        if c.actor != 1 {
            return Fate::Go;
        }
        if (c.op, c.key) == ("list", "name") {
            names += 1;
        }
        if swapped && flag.load(Ordering::SeqCst) == 0 {
            flag.store(1, Ordering::SeqCst);
            return Fate::Stall(Duration::from_secs(60));
        }
        if names >= 2 && (c.op, c.key) == ("swap", "gc/state") {
            swapped = true;
        }
        Fate::Go
    });
    let ended = Arc::new(AtomicBool::new(false));
    let (end, at) = (ended.clone(), stage.clone());
    let second: Arc<std::sync::Mutex<(Option<WriterId>, Option<ObjectId>)>> = Arc::default();
    let got = second.clone();
    let tree2 = tree.clone();
    sim.run(vec![
        Box::new(move |h| {
            let s = store(&h);
            for _ in 0..500 {
                if at.load(Ordering::SeqCst) >= 1 || end.load(Ordering::SeqCst) {
                    break;
                }
                s.clock.sleep(Duration::from_secs(1));
            }
            assert_eq!(at.load(Ordering::SeqCst), 1, "the collector sleeps after its condemn");
            let w2 = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
            let again = put_tree(&w2, &tree2, &mut || Ok(())).unwrap();
            w2.commit(again, 2, b"").unwrap();
            *got.lock().unwrap() = (Some(w2.id()), Some(again));
            w2.close().unwrap();
        }),
        Box::new(move |h| {
            let _end = Ends(ended);
            let one = collect(&store(&h), &TestRefs, &options()).unwrap();
            assert_eq!((one.missing, one.damaged), (0, 0), "{one:?}");
        }),
    ]);
    let (id2, again) = *second.lock().unwrap();
    assert_eq!(again, Some(root));
    let second = keys(&s, id2);
    assert!(!second.is_empty(), "W2 wrote a pack of its own");
    assert!(first.is_disjoint(&second), "W2's pack key differs from W1's");

    // More rounds: W1's pack is doomed and deleted.
    for _ in 0..3 {
        let c = collect(&s, &TestRefs, &options()).unwrap();
        assert_eq!((c.missing, c.damaged), (0, 0), "{c:?}");
    }
    let now = keys(&s, None);
    assert!(now.is_disjoint(&first), "W1's pack is gone");
    assert!(second.is_subset(&now), "W2's pack stays");
    let r = Reader::open_branch(&s, "b", false).unwrap();
    for (f, id) in files.iter().zip(&ids) {
        assert_eq!(r.get(id).unwrap(), *f);
    }
    assert_eq!(read_all(&r).unwrap(), 9 + 3 + 1, "the files, the nodes and the root");
    r.close().unwrap();
}

/// Sets a flag when its thread ends, also after a panic.
struct Ends(Arc<AtomicBool>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}
