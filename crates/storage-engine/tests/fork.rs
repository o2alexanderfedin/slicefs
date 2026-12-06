//! A branch that starts at a commit of another writer (fork), and a tag that
//! names such a commit (adopt).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage_engine::conformance::model::{options, store};
use storage_engine::conformance::sim::{Fate, Sim};
use storage_engine::conformance::{Rng, TestRefs, blob, put_tree, read_all, shape};
use storage_engine::{Collected, Commit, Error, Reader, Store, Take, Writer, collect, object_id};

const S: Duration = Duration::from_secs(1);

fn world() -> Store {
    store(&Sim::new(1, |_, _| Fate::Go).outside())
}

fn no_wait() -> Take<'static> {
    Take::plain()
}

/// A branch `name` with one commit of a tree.
fn source(s: &Store, name: &str, seed: u64) -> Commit {
    source_with(s, name, seed, 0)
}

/// The same, with `dead` objects in the packs that no tree has: a collector
/// copies the live objects of these packs and deletes the packs.
fn source_with(s: &Store, name: &str, seed: u64, dead: u64) -> Commit {
    let w = Writer::open_branch(s, name, &mut |_, _| Ok(())).unwrap();
    for n in 0..dead {
        w.put(&blob(1000 + n)).unwrap();
    }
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

#[test]
fn collect_keeps_a_fork_and_an_adopted_tag_after_the_source_is_deleted() {
    let s = world();
    source_with(&s, "a", 14, 30);
    let reader = Reader::open_branch(&s, "a", true).unwrap();
    fork(&s, &reader, "b").unwrap().close().unwrap();
    let w = Writer::open(&s).unwrap();
    adopt(&w, &reader, "pin/x").unwrap();
    w.close().unwrap();
    reader.close().unwrap();
    s.delete_branch("a").unwrap();
    let done = collect(&s, &TestRefs, &options()).unwrap();
    // The packs of the source had dead objects: they were copied and deleted.
    assert!(done.packs > 0, "{done:?}");
    for r in [
        Reader::open_branch(&s, "b", false).unwrap(),
        Reader::open_tag(&s, "pin/x", false).unwrap(),
    ] {
        assert!(read_all(&r).unwrap() > 0);
    }
}

/// The collector stops before it dooms the packs, and the fork lands then.
/// The reader holds the commit through the round, and the source is gone.
#[test]
fn a_collect_between_hold_and_fork_keeps_the_packs() {
    let swaps = Arc::new(AtomicBool::new(false));
    let mut seen = 0;
    let flag = swaps.clone();
    // Swap 1 of the state takes the collector, 2 condemns, 3 dooms.
    let sim = Sim::new(1, move |c, _| {
        if c.actor == 1 && c.op == "swap" && c.key == "gc/state" {
            seen += 1;
            if seen == 3 {
                flag.store(true, Ordering::SeqCst);
                return Fate::Stall(30 * S);
            }
        }
        Fate::Go
    });
    let s = store(&sim.outside());
    source_with(&s, "a", 15, 30);
    let done = Arc::new(Mutex::new(Collected::default()));
    let got = done.clone();
    sim.run(vec![
        Box::new(move |h| {
            let s = store(&h);
            let reader = Reader::open_branch(&s, "a", true).unwrap();
            s.delete_branch("a").unwrap();
            // The reader lives through the round: it renews until the stall.
            while !swaps.load(Ordering::SeqCst) {
                reader.renew().unwrap();
                s.clock.sleep(S);
            }
            fork(&s, &reader, "b").unwrap().close().unwrap();
            reader.close().unwrap();
        }),
        Box::new(move |h| {
            *got.lock().unwrap() = collect(&store(&h), &TestRefs, &options()).unwrap();
        }),
    ]);
    assert!(done.lock().unwrap().packs > 0, "{:?}", done.lock().unwrap());
    let r = Reader::open_branch(&s, "b", false).unwrap();
    assert!(read_all(&r).unwrap() > 0);
}

#[test]
fn a_new_branch_is_made_once_and_a_taken_name_is_refused() {
    let s = world();
    let w = Writer::open_branch_new(&s, "n", &mut |_, _| Ok(())).unwrap();
    assert!(matches!(s.branch("n"), Err(Error::NotFound)), "no commit yet");
    assert!(s.branch_leased("n").unwrap(), "the writer holds the lease");
    assert_eq!(s.branch_writer("n").unwrap(), Some(w.id()), "the lease names the writer");
    // A second maker of the same name is refused while the first holds it.
    assert!(matches!(Writer::open_branch_new(&s, "n", &mut |_, _| Ok(())), Err(Error::NameTaken)));
    let root = put_tree(&w, &shape(&mut Rng::new(3), 10), &mut || Ok(())).unwrap();
    w.commit(root, 2, b"first").unwrap();
    w.close().unwrap();
    // The branch is free and has a commit: it is still no name to make again.
    assert!(!s.branch_leased("n").unwrap());
    assert_eq!(s.branch_writer("n").unwrap(), None, "a closed branch has no writer, also though the record keeps the last one");
    assert!(matches!(Writer::open_branch_new(&s, "n", &mut |_, _| Ok(())), Err(Error::NameTaken)));
    // A deleted name is taken too, and a name that was never there is not.
    s.delete_branch("n").unwrap();
    assert!(matches!(Writer::open_branch_new(&s, "n", &mut |_, _| Ok(())), Err(Error::NameTaken)));
    assert!(matches!(s.branch_leased("n"), Err(Error::NotFound)));
    assert!(matches!(s.branch_writer("n"), Err(Error::NotFound)));
    Writer::open_branch_new(&s, "m", &mut |_, _| Ok(())).unwrap().close().unwrap();
}
