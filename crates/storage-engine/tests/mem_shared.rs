//! The engine on the in-memory shared backend.

use std::sync::Arc;
use storage::mem_shared::MemShared;
use storage_engine::conformance::{Rng, TestRefs, blob, put_tree, read_all, root_of, shape};
use storage_engine::conformance::model::options;
use storage_engine::{Reader, Store, Writer, collect};

fn store(m: &Arc<MemShared>) -> Store {
    let dir = std::env::temp_dir();
    Store::new(m.clone(), m.clone(), dir)
}

#[test]
fn engine_runs_a_tree_on_mem_shared() {
    let m = Arc::new(MemShared::new());
    let s = store(&m);
    let mut rng = Rng::new(7);
    let tree = shape(&mut rng, 20);
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = put_tree(&w, &tree, &mut || Ok(())).unwrap();
    assert_eq!(root, root_of(&tree));
    w.commit(root, 2, b"").unwrap();
    w.close().unwrap();

    let r = Reader::open_branch(&s, "b", false).unwrap();
    let n = read_all(&r).unwrap();
    assert!(n > 0);
    for id in tree.iter().flatten() {
        let bytes = blob(*id);
        assert_eq!(r.get(&storage_engine::object_id(&bytes)).unwrap(), bytes);
    }

    collect(&s, &TestRefs, &options()).unwrap();
    let r = Reader::open_branch(&s, "b", false).unwrap();
    assert_eq!(read_all(&r).unwrap(), n);
    for id in tree.iter().flatten() {
        let bytes = blob(*id);
        assert_eq!(r.get(&storage_engine::object_id(&bytes)).unwrap(), bytes);
    }
}
