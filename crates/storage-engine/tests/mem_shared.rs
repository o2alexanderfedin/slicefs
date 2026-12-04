//! The engine on the in-memory shared backend.

use std::sync::Arc;
use storage::SharedPacks;
use storage::mem_shared::{MemShared, Switch};
use storage_engine::conformance::model::options;
use storage_engine::conformance::{Rng, TestRefs, blob, put_tree, read_all, root_of, shape};
use storage_engine::{Error, Reader, Store, Writer, collect};

fn store(m: &Arc<MemShared>) -> Store {
    let dir = std::env::temp_dir();
    Store::new(m.clone(), m.clone(), dir)
}

/// What a run gives: the root, the count of objects, and what the collector
/// found. The reader of before the collect still reads every blob after it.
fn run_a_tree(s: &Store) -> (storage_engine::ObjectId, usize, u64, u64) {
    let tree = shape(&mut Rng::new(7), 20);
    let w = Writer::open_branch(s, "b", &mut |_, _| Ok(())).unwrap();
    let root = put_tree(&w, &tree, &mut || Ok(())).unwrap();
    assert_eq!(root, root_of(&tree));
    w.commit(root, 2, b"").unwrap();
    w.close().unwrap();

    let before = Reader::open_branch(s, "b", false).unwrap();
    let n = read_all(&before).unwrap();
    assert!(n > 0);
    let blobs_read = |r: &Reader| {
        for id in tree.iter().flatten() {
            let bytes = blob(*id);
            assert_eq!(r.get(&storage_engine::object_id(&bytes)).unwrap(), bytes);
        }
    };
    blobs_read(&before);

    let done = collect(s, &TestRefs, &options()).unwrap();
    blobs_read(&before);
    before.close().unwrap();
    let after = Reader::open_branch(s, "b", false).unwrap();
    assert_eq!(read_all(&after).unwrap(), n);
    blobs_read(&after);
    (root, n, done.missing, done.damaged)
}

#[test]
fn engine_runs_a_tree_on_mem_shared() {
    let m = Arc::new(MemShared::new());
    let mem = run_a_tree(&store(&m));
    assert_eq!((mem.2, mem.3), (0, 0), "the collector found no damage");
    // The same run on a directory gives the same result.
    let dir = tempfile::tempdir().unwrap();
    let d = Arc::new(storage::SharedDir::open(&dir.path().join("store")).unwrap());
    let s = Store::new(d.clone(), d, dir.path().join("scratch"));
    std::fs::create_dir_all(&s.scratch).unwrap();
    assert_eq!(run_a_tree(&s), mem);
}

/// Reads every blob of a tree. An object is right or it is Corrupt.
fn blobs_are_right_or_corrupt(s: &Store, tree: &[Vec<u64>]) -> usize {
    let r = Reader::open_branch(s, "b", false).unwrap();
    let mut corrupt = 0;
    for n in tree.iter().flatten() {
        let bytes = blob(*n);
        match r.get(&storage_engine::object_id(&bytes)) {
            Ok(got) => assert_eq!(got, bytes, "wrong data for blob {n}"),
            Err(Error::Corrupt(_)) => corrupt += 1,
            Err(Error::Store(e)) if e.kind == storage::ErrorKind::Corrupt => corrupt += 1,
            Err(e) => panic!("blob {n}: {e}"),
        }
    }
    corrupt
}

#[test]
fn damaged_pack_reads_as_corrupt_never_wrong_data() {
    let m = Arc::new(MemShared::new());
    let s = store(&m);
    let tree = shape(&mut Rng::new(11), 20);
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = put_tree(&w, &tree, &mut || Ok(())).unwrap();
    w.commit(root, 2, b"").unwrap();
    w.close().unwrap();
    // Before the damage every blob reads.
    assert_eq!(blobs_are_right_or_corrupt(&s, &tree), 0);
    // The first bytes of a pack are the bytes of an object, not its table.
    let mut names = Vec::new();
    m.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    for name in &names {
        m.damage(*name, 0);
    }
    assert_eq!(m.fired(Switch::Damage), names.len() as u64);
    assert!(blobs_are_right_or_corrupt(&s, &tree) > 0);
}
