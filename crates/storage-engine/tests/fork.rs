//! A branch that starts at a commit of another writer (fork), and a tag that
//! names such a commit (adopt).

use storage_engine::conformance::model::store;
use storage_engine::conformance::sim::{Fate, Sim};
use storage_engine::conformance::{Rng, put_tree, read_all, shape};
use storage_engine::{Commit, Error, Reader, Store, Take, Writer, object_id};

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

fn adopt(w: &Writer, from: &Reader, tag: &str) -> storage_engine::Result<Commit> {
    let c = from.commit();
    w.publish_from(tag, from, c.root, c.kind, b"adopt")
}

#[test]
fn a_tag_adopted_from_a_held_reader_reads_back_whole() {
    let s = world();
    let a = source(&s, "a", 8);
    let reader = Reader::open_branch(&s, "a", true).unwrap();
    let w = Writer::open(&s).unwrap();
    let c = adopt(&w, &reader, "pin/x").unwrap();
    assert_eq!((c.number, c.root, c.packs.clone()), (1, a.root, a.packs));
    w.close().unwrap();
    drop(reader);
    let r = Reader::open_tag(&s, "pin/x", false).unwrap();
    assert!(read_all(&r).unwrap() > 0);
    assert_eq!(r.commit().note, b"adopt");
}

#[test]
fn a_fork_or_adopt_needs_a_live_hold() {
    let s = world();
    source(&s, "a", 9);
    let reader = Reader::open_branch(&s, "a", false).unwrap();
    assert!(matches!(fork(&s, &reader, "b"), Err(Error::BadInput(_))));
    let w = Writer::open(&s).unwrap();
    assert!(matches!(
        adopt(&w, &reader, "pin/x"),
        Err(Error::BadInput(_))
    ));
    // Nothing was made.
    assert!(matches!(s.branch("b"), Err(Error::NotFound)));
    assert!(matches!(s.tag("pin/x"), Err(Error::NotFound)));
}

#[test]
fn a_root_outside_the_source_packs_is_missing() {
    let s = world();
    source(&s, "a", 10);
    let reader = Reader::open_branch(&s, "a", true).unwrap();
    let root = object_id(b"no pack has this");
    let c = reader.commit();
    let no_wait = no_wait();
    let forked = Writer::open_branch_from(
        &s,
        "b",
        &reader,
        root,
        c.kind,
        b"",
        &mut |_, _| Ok(()),
        &no_wait,
    );
    assert!(matches!(forked, Err(Error::Missing(id)) if id == root));
    let w = Writer::open(&s).unwrap();
    let adopted = w.publish_from("pin/x", &reader, root, c.kind, b"");
    assert!(matches!(adopted, Err(Error::Missing(id)) if id == root));
    assert!(matches!(s.branch("b"), Err(Error::NotFound)));
}

#[test]
fn a_fork_onto_an_existing_name_is_name_taken() {
    let s = world();
    source(&s, "a", 11);
    let other = source(&s, "b", 12);
    let reader = Reader::open_branch(&s, "a", true).unwrap();
    assert!(matches!(fork(&s, &reader, "b"), Err(Error::NameTaken)));
    // The branch is as it was, and its writer can open it.
    assert_eq!(s.branch("b").unwrap(), other);
    Writer::open_branch(&s, "b", &mut |_, _| Ok(()))
        .unwrap()
        .close()
        .unwrap();
}

#[test]
fn an_adopted_tag_is_create_once() {
    let s = world();
    source(&s, "a", 13);
    let reader = Reader::open_branch(&s, "a", true).unwrap();
    let w = Writer::open(&s).unwrap();
    let first = adopt(&w, &reader, "pin/x").unwrap();
    assert!(matches!(adopt(&w, &reader, "pin/x"), Err(Error::NameTaken)));
    assert_eq!(s.tag("pin/x").unwrap(), first);
}
