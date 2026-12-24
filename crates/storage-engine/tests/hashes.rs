//! A store has one hash, SHA-256 or BLAKE3. Its ids carry the hash, and each
//! object that is read is checked with it.

use object_core::hash::{Blake3_256, ObjectHasher, Sha256};
use std::sync::Arc;
use std::time::Duration;
use storage::SharedPacks;
use storage::mem_shared::{MemShared, Switch};
use storage_engine::conformance::model::{check_end, options, random_run_with, rates_of, store};
use storage_engine::conformance::sim::{Fate, Sim};
use storage_engine::conformance::{
    Rng, TestRefs, blob, node, put_tree, read_all, root_of_with, shape,
};
use storage_engine::{Commit, Error, ObjectId, Reader, Store, Take, Writer, collect, object_id};

fn mem_store(m: &Arc<MemShared>, hasher: &'static dyn ObjectHasher) -> Store {
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    s.hasher = hasher;
    s
}

fn is_unreadable(r: &storage_engine::Result<Vec<u8>>) -> bool {
    match r {
        Err(Error::Missing(_) | Error::Corrupt(_)) => true,
        Err(Error::Store(e)) => e.kind == storage::ErrorKind::Corrupt,
        _ => false,
    }
}

#[test]
fn a_sha256_store_round_trip() {
    let m = Arc::new(MemShared::new());
    let s = mem_store(&m, &Sha256);
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let mut ids = Vec::new();
    for n in 0..100 {
        let bytes = blob(n);
        let id = w.put(&bytes).unwrap();
        assert_eq!(id.tag(), 0x12);
        assert_eq!(id, Sha256.id(&bytes));
        assert_ne!(id, object_id(&bytes));
        assert_eq!(id, s.object_id(&bytes));
        ids.push(id);
    }
    let refs: Vec<_> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    assert_eq!(root.tag(), 0x12);
    w.commit(root, 1, b"").unwrap();
    w.close().unwrap();
    // A reader that opens later gets every object.
    let r = Reader::open_branch(&s, "b", false).unwrap();
    for (n, id) in ids.iter().enumerate() {
        assert_eq!(r.get(id).unwrap(), blob(n as u64));
    }
    assert_eq!(read_all(&r).unwrap(), 101);
}

#[test]
fn a_blake3_store_is_the_default() {
    let m = Arc::new(MemShared::new());
    let s = Store::new(m.clone(), m, std::env::temp_dir());
    assert_eq!(s.hasher.tag(), Blake3_256.tag());
    assert_eq!(s.object_id(b"x"), object_id(b"x"));
}

#[test]
fn an_id_of_another_hash_is_refused() {
    for (own, other) in [
        (
            &Sha256 as &'static dyn ObjectHasher,
            &Blake3_256 as &dyn ObjectHasher,
        ),
        (&Blake3_256, &Sha256),
    ] {
        let m = Arc::new(MemShared::new());
        let s = mem_store(&m, own);
        let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
        let foreign = other.id(&blob(1));
        let e = w.put_node(b"node", &[(foreign, 0)]);
        assert!(
            matches!(e, Err(Error::BadInput(_))),
            "{} store: {e:?}",
            own.name()
        );
        // A put of the same bytes makes an id of the store.
        let id = w.put(&blob(1)).unwrap();
        assert_eq!(id.tag(), own.tag());
        assert!(is_unreadable(&w.get(&foreign)));
        let root = w.put_node(&node(&[id]), &[(id, 0)]).unwrap();
        w.commit(root, 1, b"").unwrap();
        w.close().unwrap();
        let r = Reader::open_branch(&s, "b", false).unwrap();
        assert!(is_unreadable(&r.get(&foreign)));
        assert_eq!(r.get(&id).unwrap(), blob(1));
    }
}

/// The packs of a BLAKE3 store, read as a SHA-256 store: every id has the tag
/// of another hash, so every object is damage.
#[test]
fn an_object_of_another_hash_in_a_pack_is_corrupt() {
    let m = Arc::new(MemShared::new());
    let first = mem_store(&m, &Blake3_256);
    let w = Writer::open_branch(&first, "b", &mut |_, _| Ok(())).unwrap();
    let id = w.put(&blob(5)).unwrap();
    w.commit(id, 0, b"").unwrap();
    w.close().unwrap();
    assert_eq!(
        Reader::open_branch(&first, "b", false)
            .unwrap()
            .get(&id)
            .unwrap(),
        blob(5)
    );
    let second = mem_store(&m, &Sha256);
    // The pack-list object of the commit (D-10) is of the other hash too:
    // the open is damage, or each read is.
    let r = match Reader::open_branch(&second, "b", false) {
        Err(Error::Corrupt(_)) => return,
        r => r.unwrap(),
    };
    let got = r.get(&id);
    assert!(
        matches!(&got, Err(Error::Corrupt(_))) || is_unreadable(&got),
        "{got:?}"
    );
    assert!(got.is_err());
}

#[test]
fn a_wrong_hash_in_a_pack_is_corrupt() {
    let m = Arc::new(MemShared::new());
    let s = mem_store(&m, &Sha256);
    let tree = shape(&mut Rng::new(11), 20);
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = put_tree(&w, &tree, &mut || Ok(())).unwrap();
    assert_eq!(root, root_of_with(&Sha256, &tree));
    w.commit(root, 2, b"").unwrap();
    w.close().unwrap();
    let mut names = Vec::new();
    m.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    // The first bytes of a pack are the bytes of an object, not its table.
    for name in &names {
        m.damage(*name, 0);
    }
    assert_eq!(m.fired(Switch::Damage), names.len() as u64);
    let r = Reader::open_branch(&s, "b", false).unwrap();
    let mut corrupt = 0;
    for n in tree.iter().flatten() {
        let bytes = blob(*n);
        match r.get(&Sha256.id(&bytes)) {
            Ok(got) => assert_eq!(got, bytes),
            Err(Error::Corrupt(_)) => corrupt += 1,
            Err(Error::Store(e)) if e.kind == storage::ErrorKind::Corrupt => corrupt += 1,
            Err(e) => panic!("blob {n}: {e}"),
        }
    }
    assert!(corrupt > 0);
}

const S: Duration = Duration::from_secs(1);

fn collect_for(s: &Store, secs: u64) {
    for _ in 0..secs / 5 {
        match collect(s, &TestRefs, &options()) {
            Ok(_) | Err(Error::CollectorBusy) => {}
            Err(e) => panic!("{e}"),
        }
        s.clock.sleep(5 * S);
    }
}

#[test]
fn tree_put_commit_read_collect_on_both_hashes() {
    for hasher in [&Blake3_256 as &'static dyn ObjectHasher, &Sha256] {
        let sim = Sim::new(1, |_, _| Fate::Go);
        sim.set_hasher(hasher);
        let s = store(&sim.outside());
        assert_eq!(s.hasher.tag(), hasher.tag());
        let live_shape = shape(&mut Rng::new(3), 30);
        let dead_shape: Vec<Vec<u64>> = vec![vec![500, 501, 502], vec![503, 504]];
        let mut roots = Vec::new();
        for (name, tree) in [("live", &live_shape), ("dead", &dead_shape)] {
            let w = Writer::open_branch(&s, name, &mut |_, _| Ok(())).unwrap();
            let root = put_tree(&w, tree, &mut || Ok(())).unwrap();
            assert_eq!(root, root_of_with(hasher, tree));
            assert_eq!(root.tag(), hasher.tag());
            w.commit(root, 2, b"").unwrap();
            w.close().unwrap();
            let r = Reader::open_branch(&s, name, false).unwrap();
            assert!(read_all(&r).unwrap() > 0);
            roots.push(root);
        }
        // An object that only the dead branch has reads now.
        let dead_blob = hasher.id(&blob(501));
        let r = Reader::open_branch(&s, "dead", false).unwrap();
        assert_eq!(r.get(&dead_blob).unwrap(), blob(501));
        drop(r);
        s.delete_branch("dead").unwrap();
        sim.run(vec![Box::new(move |h| {
            collect_for(&store(&h), 200);
        })]);
        let wrong = check_end(&sim, &Default::default());
        assert!(wrong.is_empty(), "{}: {wrong:?}", hasher.name());
        // The live tree reads back whole, and the dead object is gone.
        let s = store(&sim.outside());
        let r = Reader::open_branch(&s, "live", false).unwrap();
        assert!(read_all(&r).unwrap() > 0);
        assert_eq!(r.commit().root, roots[0]);
        assert!(is_unreadable(&r.get(&dead_blob)));
        assert!(matches!(s.branch("dead"), Err(Error::NotFound)));
    }
}

fn no_wait() -> Take<'static> {
    Take::plain()
}

fn source(s: &Store, name: &str, seed: u64) -> Commit {
    let w = Writer::open_branch(s, name, &mut |_, _| Ok(())).unwrap();
    let root = put_tree(&w, &shape(&mut Rng::new(seed), 40), &mut || Ok(())).unwrap();
    let c = w.commit(root, 2, b"source").unwrap();
    w.close().unwrap();
    c
}

#[test]
fn fork_and_adopt_on_a_sha256_store() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    sim.set_hasher(&Sha256);
    let s = store(&sim.outside());
    let a = source(&s, "a", 7);
    assert_eq!(a.root.tag(), 0x12);
    let reader = Reader::open_branch(&s, "a", true).unwrap();
    let c = reader.commit();
    let w = Writer::open_branch_from(
        &s,
        "b",
        &reader,
        (c.root,
        c.kind),
        b"fork",
        &mut |_, _| Ok(()),
        &no_wait(),
    )
    .unwrap();
    assert_eq!(w.head().unwrap().root, a.root);
    w.close().unwrap();
    let p = Writer::open(&s).unwrap();
    let adopted = p
        .publish_from("pin/x", &reader, c.root, c.kind, b"adopt")
        .unwrap();
    assert_eq!(adopted.root, a.root);
    p.close().unwrap();
    // The source goes away: the fork and the tag read back whole.
    reader.close().unwrap();
    s.delete_branch("a").unwrap();
    sim.run(vec![Box::new(|h| collect_for(&store(&h), 200))]);
    for r in [
        Reader::open_branch(&s, "b", false).unwrap(),
        Reader::open_tag(&s, "pin/x", false).unwrap(),
    ] {
        assert!(read_all(&r).unwrap() > 0);
    }
    // A fork whose root has the tag of another hash is not found.
    let reader = Reader::open_branch(&s, "b", true).unwrap();
    let foreign: ObjectId = object_id(b"a root of another hash");
    let forked = Writer::open_branch_from(
        &s,
        "c",
        &reader,
        (foreign,
        2),
        b"",
        &mut |_, _| Ok(()),
        &no_wait(),
    );
    assert!(matches!(forked, Err(Error::Missing(id)) if id == foreign));
}

/// How many seeds run. `HASH_MODEL_RUNS=n` sets it.
fn runs() -> u64 {
    std::env::var("HASH_MODEL_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5)
}

#[test]
fn the_model_holds_on_a_sha256_store() {
    let mut bad = Vec::new();
    for seed in 0..runs() {
        let (wrong, _, _) = random_run_with(&Sha256, seed, rates_of(seed));
        if !wrong.is_empty() {
            println!("seed {seed}: {wrong:#?}");
            bad.push(seed);
        }
    }
    assert!(bad.is_empty(), "seeds {bad:?}");
}
