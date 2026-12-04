//! A branch that starts at a commit of another writer (fork), and a tag that
//! names such a commit (adopt).

use storage_engine::conformance::model::store;
use storage_engine::conformance::sim::{Fate, Sim};
use storage_engine::conformance::{Rng, put_tree, read_all, shape};
use storage_engine::{Commit, Reader, Store, Take, Writer};

fn world() -> Store {
    store(&Sim::new(1, |_, _| Fate::Go).outside())
}

fn no_wait() -> Take<'static> {
    Take {
        own: &|_| false,
        force: false,
        on_wait: &|_, _, _| {},
    }
}

/// A branch `name` with one commit of a tree.
fn source(s: &Store, name: &str, seed: u64) -> Commit {
    let w = Writer::open_branch(s, name, &mut |_, _| Ok(())).unwrap();
    let root = put_tree(&w, &shape(&mut Rng::new(seed), 40), &mut || Ok(())).unwrap();
    let c = w.commit(root, 2, b"source").unwrap();
    w.close().unwrap();
    c
}

fn fork(s: &Store, from: &Reader, name: &str) -> storage_engine::Result<Writer> {
    let c = from.commit();
    Writer::open_branch_from(
        s,
        name,
        from,
        c.root,
        c.kind,
        b"fork",
        &mut |_, _| Ok(()),
        &no_wait(),
    )
}

#[test]
fn a_branch_forked_from_another_writers_commit_reads_back_whole() {
    let s = world();
    let a = source(&s, "a", 7);
    let reader = Reader::open_branch(&s, "a", true).unwrap();
    let w = fork(&s, &reader, "b").unwrap();
    drop(reader);
    let head = w.head().unwrap();
    assert_eq!((head.number, head.root, head.kind), (1, a.root, 2));
    assert_eq!(head.note, b"fork");
    assert_eq!(head.packs, a.packs);
    w.close().unwrap();
    let r = Reader::open_branch(&s, "b", false).unwrap();
    assert!(read_all(&r).unwrap() > 0);
}
