//! A branch that starts at a commit of another writer (fork), and a tag that
//! names such a commit (adopt).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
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
        (c.root,
        c.kind),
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
    // The list object of the source, with no copy (D-10).
    assert_eq!(head.list, a.list);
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
    assert_eq!((c.number, c.root, c.list), (1, a.root, a.list));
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
        (root,
        c.kind),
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

/// What a fork or an adopt makes: a branch, or a tag.
#[derive(Clone, Copy)]
enum Op {
    Fork,
    Adopt,
}

/// Seeds of the two trees of the race: `D` is dead until a late commit names
/// it, `L` is what the first commit holds.
const TREE_D: u64 = 21;
const TREE_L: u64 = 22;

/// The branch `a` with a commit of tree `L`. The packs of that commit also hold
/// the objects of tree `D` and of some blobs that no tree has, so they are
/// dead bytes: the collector condemns these packs.
fn first_commit(s: &Store) {
    let w = Writer::open_branch(s, "a", &mut |_, _| Ok(())).unwrap();
    for n in 0..30 {
        w.put(&blob(1000 + n)).unwrap();
    }
    put_tree(&w, &shape(&mut Rng::new(TREE_D), 40), &mut || Ok(())).unwrap();
    let root = put_tree(&w, &shape(&mut Rng::new(TREE_L), 40), &mut || Ok(())).unwrap();
    w.commit(root, 2, b"l").unwrap();
    w.close().unwrap();
}

/// A new commit of the branch `src` with tree `D`. All its objects are hits on
/// the packs that the branch has, so no new pack holds them.
fn commit_d(s: &Store, src: &str) {
    let w = Writer::open_branch(s, src, &mut |_, _| Ok(())).unwrap();
    let root = put_tree(&w, &shape(&mut Rng::new(TREE_D), 40), &mut || Ok(())).unwrap();
    w.commit(root, 2, b"d").unwrap();
    w.close().unwrap();
}

/// A fork (the branch `new`) or an adopt (the tag `new`) of what `from` holds.
fn make(s: &Store, op: Op, from: &Reader, new: &str) {
    match op {
        Op::Fork => fork(s, from, new).unwrap().close().unwrap(),
        Op::Adopt => {
            let w = Writer::open(s).unwrap();
            adopt(&w, from, new).unwrap();
            w.close().unwrap();
        }
    }
}

/// Sets a flag when its thread ends, also after a panic.
struct Ends(Arc<AtomicBool>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Waits in virtual time until the collector is at `stage` or has ended. The
/// reader lives on: it renews each second.
fn wait_for(s: &Store, reader: &Option<Reader>, stage: &AtomicU8, ended: &AtomicBool, at: u8) {
    for _ in 0..500 {
        if stage.load(Ordering::SeqCst) >= at || ended.load(Ordering::SeqCst) {
            return;
        }
        if let Some(r) = reader {
            r.renew().unwrap();
        }
        s.clock.sleep(S);
    }
    panic!("the collector did not come to stage {at}");
}

/// The five conditions of #325, in one round of the collector on `sim`. The
/// source is the branch `src` (it needs a commit with dead bytes in its packs,
/// see `first_commit`), the new name is `new`. `base` is the number of the
/// first actor of this run (each run adds two). Each point is racy or safe
/// (`racy[n - 1]`):
///
/// 1. A new commit of the source after the first read of the live set (step
///    4). Safe: before the round. With `late` false there is no such commit.
/// 2. The delete of the source before the names of step 8 are listed. Safe:
///    after the round.
/// 3. The hold of a reader on the source after the first read of the leases of
///    step 8. Safe: before it.
/// 4. The new name (the fork, or the adopted tag) after the name list of step 8
///    has passed. Safe: before that list.
/// 5. The reader ends before the second read of the leases of step 8. Safe:
///    after the round.
///
/// The collector stops at three places, and the actions of each point are done
/// there: stage 1 is before the condemn swap of `gc/state` (step 6), stage 2 is
/// before the list of the names of step 8, stage 3 is before the second read of
/// the leases of step 8. Stage 4 is the end of the round.
fn round(
    sim: &Arc<Sim>,
    base: usize,
    op: Op,
    racy: [bool; 5],
    late: bool,
    src: &str,
    new: &str,
) -> Collected {
    let stage = Arc::new(AtomicU8::new(0));
    let ended = Arc::new(AtomicBool::new(false));
    let marks = stage.clone();
    let (mut names, mut at) = (0, 0);
    // Each round starts with a walk of the names to free dead names, then step
    // 4 walks them (the second list of `name`), and step 8 walks them (the
    // third). The first swap of `gc/state` after the second list condemns
    // (step 6). The first list of `lease` after the third list of `name` is the
    // second read of the leases of step 8. The test ends in an error when the
    // collector does not come to all three places.
    sim.plan(move |c, _| {
        if c.actor != base + 1 {
            return Fate::Go;
        }
        if (c.op, c.key) == ("list", "name") {
            names += 1;
        }
        let here = match (at, c.op, c.key) {
            (0, "swap", "gc/state") => names >= 2,
            (1, "list", "name") | (2, "list", "lease") => true,
            _ => false,
        };
        if !here {
            return Fate::Go;
        }
        at += 1;
        marks.store(at, Ordering::SeqCst);
        Fate::Stall(30 * S)
    });
    let s = store(&sim.outside());
    if late && !racy[0] {
        commit_d(&s, src);
    }
    let (end, flag) = (ended.clone(), stage.clone());
    let done = Arc::new(Mutex::new(Collected::default()));
    let got = done.clone();
    let (src, new) = (src.to_string(), new.to_string());
    sim.run(vec![
        Box::new(move |h| {
            let s = store(&h);
            let mut reader = None;
            let wait = |reader: &Option<Reader>, at| wait_for(&s, reader, &flag, &end, at);
            let hold = || Some(Reader::open_branch(&s, &src, true).unwrap());
            wait(&reader, 1);
            if late && racy[0] {
                commit_d(&s, &src);
            }
            if !racy[2] {
                reader = hold();
            }
            wait(&reader, 2);
            if racy[2] {
                reader = hold();
            }
            if racy[1] {
                s.delete_branch(&src).unwrap();
            }
            if !racy[3] {
                make(&s, op, reader.as_ref().unwrap(), &new);
            }
            wait(&reader, 3);
            if racy[3] {
                make(&s, op, reader.as_ref().unwrap(), &new);
            }
            if racy[4] {
                reader.take().unwrap().close().unwrap();
            }
            wait(&reader, 4);
            if !racy[1] {
                s.delete_branch(&src).unwrap();
            }
            if let Some(r) = reader {
                r.close().unwrap();
            }
        }),
        Box::new(move |h| {
            let _ends = Ends(ended);
            *got.lock().unwrap() = collect(&store(&h), &TestRefs, &options()).unwrap();
        }),
    ]);
    assert_eq!(stage.load(Ordering::SeqCst), 3, "the collector stopped at all places");
    *done.lock().unwrap()
}

/// Reads all of the branch or the tag `new`, with no hold.
fn read_new(s: &Store, op: Op, new: &str) -> storage_engine::Result<usize> {
    let r = match op {
        Op::Fork => Reader::open_branch(s, new, false),
        Op::Adopt => Reader::open_tag(s, new, false),
    };
    r.and_then(|r| read_all(&r))
}

/// One round of the race on a new store: the read of the new name after it,
/// and what the round did.
fn race(op: Op, racy: [bool; 5]) -> (storage_engine::Result<usize>, Collected) {
    let sim = Sim::new(1, |_, _| Fate::Go);
    let s = store(&sim.outside());
    first_commit(&s);
    let new = match op {
        Op::Fork => "b",
        Op::Adopt => "pin/x",
    };
    let did = round(&sim, 0, op, racy, true, "a", new);
    (read_new(&s, op, new), did)
}

#[test]
fn race_fork_all_five_points() {
    let (read, did) = race(Op::Fork, [true; 5]);
    assert!(read.unwrap() > 0);
    // The name came while the collector read the names: it doomed no pack.
    assert_eq!(did.skipped, 1, "{did:?}");
}

#[test]
fn race_adopt_all_five_points() {
    let (read, did) = race(Op::Adopt, [true; 5]);
    assert!(read.unwrap() > 0);
    // The name came while the collector read the names: it doomed no pack.
    assert_eq!(did.skipped, 1, "{did:?}");
}

#[test]
fn race_fork_point_1_only() {
    let (read, _) = race(Op::Fork, [true, false, false, false, false]);
    assert!(read.unwrap() > 0);
}

#[test]
fn race_fork_point_2_only() {
    let (read, _) = race(Op::Fork, [false, true, false, false, false]);
    assert!(read.unwrap() > 0);
}

#[test]
fn race_fork_point_3_only() {
    let (read, _) = race(Op::Fork, [false, false, true, false, false]);
    assert!(read.unwrap() > 0);
}

#[test]
fn race_fork_point_4_only() {
    let (read, _) = race(Op::Fork, [false, false, false, true, false]);
    assert!(read.unwrap() > 0);
}

#[test]
fn race_fork_point_5_only() {
    let (read, _) = race(Op::Fork, [false, false, false, false, true]);
    assert!(read.unwrap() > 0);
}

#[test]
fn race_adopt_point_1_only() {
    let (read, _) = race(Op::Adopt, [true, false, false, false, false]);
    assert!(read.unwrap() > 0);
}

#[test]
fn race_adopt_point_2_only() {
    let (read, _) = race(Op::Adopt, [false, true, false, false, false]);
    assert!(read.unwrap() > 0);
}

#[test]
fn race_adopt_point_3_only() {
    let (read, _) = race(Op::Adopt, [false, false, true, false, false]);
    assert!(read.unwrap() > 0);
}

#[test]
fn race_adopt_point_4_only() {
    let (read, _) = race(Op::Adopt, [false, false, false, true, false]);
    assert!(read.unwrap() > 0);
}

#[test]
fn race_adopt_point_5_only() {
    let (read, _) = race(Op::Adopt, [false, false, false, false, true]);
    assert!(read.unwrap() > 0);
}

/// How many packs the store has, and their bytes.
fn pack_sizes(sim: &Sim) -> (usize, u64) {
    let names = sim.pack_names();
    (names.len(), names.iter().map(|p| p.len).sum())
}

/// A round that skips (#325) leaves the state as any other round does: the
/// next round runs, and skipped rounds do not pile up copies.
#[test]
fn a_skipped_round_leaves_a_clean_state() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    let s = store(&sim.outside());
    first_commit(&s);
    // Round 1 forks `b1` from `a`, round 2 forks `b2` from `b1`: both see a new
    // name while the collector reads the names. The commit of `a` that names
    // the tree `D` is made before round 1, so that both rounds have the same
    // live objects. Round 2 has no late commit: a commit writes packs, and the
    // test counts only what the collector adds.
    let one = round(&sim, 0, Op::Fork, [false, true, true, true, true], true, "a", "b1");
    let after_one = pack_sizes(&sim);
    let two = round(&sim, 2, Op::Fork, [false, true, true, true, true], false, "b1", "b2");
    let after_two = pack_sizes(&sim);
    assert_eq!((one.skipped, one.packs, two.skipped, two.packs), (1, 0, 1, 0));
    // Round 1 copied the live objects of the condemned packs (so the count
    // below is not empty), and round 2 uses that copy and makes none.
    assert!(one.copied > 0, "{one:?}");
    assert_eq!(two.copied, 0, "{two:?}");
    assert!(after_two.0 <= after_one.0, "{after_one:?} then {after_two:?}");
    assert!(after_two.1 <= after_one.1, "{after_one:?} then {after_two:?}");
    // A round with no new name runs to its end and dooms the dead packs.
    sim.plan(|_, _| Fate::Go);
    let three = collect(&s, &TestRefs, &options()).unwrap();
    assert_eq!(three.skipped, 0, "{three:?}");
    assert!(three.packs > 0, "{three:?}");
    assert!(read_new(&s, Op::Fork, "b2").unwrap() > 0);
}
