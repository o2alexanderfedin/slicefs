//! The findings of the review of the engine, each in the order that hurts.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage_engine::conformance::model::{Shared, check_end, options, store};
use storage_engine::conformance::sim::{Fate, Host, Sim};
use storage_engine::conformance::{TestRefs, blob};
use storage_engine::{CollectOptions, Reader, Writer, collect};

const S: Duration = Duration::from_secs(1);

/// Objects that nobody published, in packs of a dead writer.
fn dead_objects(sim: &Arc<Sim>, n: u64) {
    let s = store(&sim.outside());
    let w = Writer::open(&s).unwrap();
    for i in 0..n {
        w.put(&blob(i)).unwrap();
    }
    w.flush().unwrap();
    w.close().unwrap();
}

/// Finding 1. A commit is on its way and no longer saves pack P, because its
/// hit was in an older generation. Another thread puts an object whose only
/// copy is in P. It must not count as a hit: the collector dooms P after it
/// read the lease of the commit.
#[test]
fn a_hit_while_a_commit_is_on_its_way() {
    let stall = Arc::new(AtomicBool::new(false));
    let on = stall.clone();
    let sim = Sim::new(1, move |c, _| {
        let ours = c.actor == 0 && c.op == "swap" && c.key == "branch/b";
        match ours && on.swap(false, Ordering::SeqCst) {
            true => Fate::Stall(30 * S),
            false => Fate::Go,
        }
    });
    dead_objects(&sim, 8);
    let shared: Arc<Mutex<Option<Arc<Writer>>>> = Arc::default();
    let (a, b) = (shared.clone(), shared.clone());
    sim.run(vec![
        Box::new(move |h: Arc<Host>| {
            let s = store(&h);
            let w = Arc::new(Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap());
            *a.lock().unwrap() = Some(w.clone());
            // A hit in the dead pack P, in generation 1.
            w.put(&blob(3)).unwrap();
            for _ in 0..30 {
                s.clock.sleep(S);
                w.renew().unwrap();
            }
            // The collector has condemned P, and this writer saves it. The
            // commit needs nothing of P, so its lease saves P no more.
            let other = w.put(&blob(900)).unwrap();
            stall.store(true, Ordering::SeqCst);
            w.commit(other, 0, b"").unwrap();
            // No renewal until the collector is done.
            s.clock.sleep(70 * S);
            let root = w.put(&blob(3)).unwrap();
            w.commit(root, 0, b"").unwrap();
            *a.lock().unwrap() = None;
            Arc::into_inner(w).unwrap().close().unwrap();
        }),
        Box::new(move |h| {
            let s = store(&h);
            // While the commit is on its way.
            s.clock.sleep(40 * S);
            let w = b.lock().unwrap().clone().unwrap();
            w.put(&blob(3)).unwrap();
        }),
        Box::new(|h| {
            let s = store(&h);
            s.clock.sleep(2 * S);
            let o = CollectOptions {
                grace: 80 * S,
                ..options()
            };
            collect(&s, &TestRefs, &o).unwrap();
        }),
    ]);
    let wrong = check_end(&sim, &Shared::default());
    assert!(wrong.is_empty(), "{wrong:#?}");
    let s = store(&sim.outside());
    let r = Reader::open_branch(&s, "b", false).unwrap();
    assert_eq!(r.get(&r.commit().root).unwrap(), blob(3));
}

/// Finding 6. A reader slept longer than its lease lives. The tag is deleted
/// and collected. Its read says that the lease is lost, not that data is
/// damaged.
#[test]
fn a_reader_whose_hold_ended() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    let s = store(&sim.outside());
    let w = Writer::open(&s).unwrap();
    let root = w.put(&blob(3)).unwrap();
    w.publish("t", root, 0, b"").unwrap();
    w.close().unwrap();
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let r = Reader::open_tag(&s, "t", true).unwrap();
            s.clock.sleep(300 * S);
            let e = r.get(&r.commit().root).unwrap_err();
            assert!(matches!(e, storage_engine::Error::LeaseLost), "{e}");
        }),
        Box::new(|h| {
            let s = store(&h);
            s.clock.sleep(5 * S);
            s.delete_tag("t").unwrap();
            // A round never waits for a hold: the hold of the sleeping reader
            // ends in the round that sees it unchanged for `expire`.
            for _ in 0..3 {
                collect(&s, &TestRefs, &options()).unwrap();
                s.clock.sleep(s.t.expire);
            }
        }),
    ]);
    assert!(check_end(&sim, &Shared::default()).is_empty());
}

/// Finding 4. A branch names no pack that the collector deleted, so its head
/// does not grow with each round.
#[test]
fn a_branch_names_no_deleted_pack() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
            for n in 0..40 {
                let root = w.put(&blob(1000 + n)).unwrap();
                w.commit(root, 0, b"").unwrap();
                for _ in 0..10 {
                    s.clock.sleep(S);
                    w.renew().unwrap();
                }
            }
            let head = w.head().unwrap();
            let packs = storage_engine::pack_list::commit_pack_vec(&s, &head).unwrap();
            assert!(packs.len() <= 3, "{} packs", packs.len());
            w.close().unwrap();
        }),
        Box::new(|h| {
            let s = store(&h);
            for _ in 0..60 {
                s.clock.sleep(5 * S);
                collect(&s, &TestRefs, &options()).unwrap();
            }
        }),
    ]);
    assert!(check_end(&sim, &Shared::default()).is_empty());
}

/// Finding 2. No list shows the lease of a live writer. It wrote a pack, and
/// it publishes much later. The same for the writer of a branch.
#[test]
fn a_lease_that_no_list_shows() {
    for branch in [false, true] {
        let sim = Sim::new(1, |_, _| Fate::Go);
        // A hit in a dead pack of another writer, and a pack of its own.
        dead_objects(&sim, 8);
        // Nobody lists a lease or a branch.
        sim.hide("lease/");
        sim.hide("branch/b");
        sim.run(vec![
            Box::new(move |h: Arc<Host>| {
                let s = store(&h);
                let w = match branch {
                    true => Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap(),
                    false => Writer::open(&s).unwrap(),
                };
                let hit = w.put(&blob(3)).unwrap();
                let own = w.put(&blob(500)).unwrap();
                w.flush().unwrap();
                let root = w
                    .put_node(
                        &storage_engine::conformance::node(&[hit, own]),
                        &[(hit, 0), (own, 0)],
                    )
                    .unwrap();
                for _ in 0..120 {
                    s.clock.sleep(S);
                    w.renew().unwrap();
                }
                match branch {
                    true => drop(w.commit(root, 1, b"").unwrap()),
                    false => drop(w.publish("t", root, 1, b"").unwrap()),
                }
                w.close().unwrap();
            }),
            Box::new(|h| {
                let s = store(&h);
                // Rounds while the writer lives, and longer than a lease lives.
                for _ in 0..4 {
                    s.clock.sleep(5 * S);
                    collect(&s, &TestRefs, &options()).unwrap();
                }
            }),
        ]);
        let s = store(&sim.outside());
        let r = match branch {
            true => Reader::open_branch(&s, "b", false),
            false => Reader::open_tag(&s, "t", false),
        };
        let r = r.unwrap();
        for b in [blob(3), blob(500)] {
            let id = storage_engine::object_id(&b);
            assert_eq!(r.get(&id).unwrap(), b, "branch {branch}");
        }
        assert!(check_end(&sim, &Shared::default()).is_empty());
    }
}

/// Finding 2. The list of one step leaves a tag out, the list of the other step
/// shows it. Its data stays. (A tag that no list ever shows is not defended:
/// see "Lists" in docs/design/storage-many-writers.md.)
#[test]
fn a_tag_that_one_list_leaves_out() {
    // Hidden in the first list of a round, in the second, and in none.
    for until in [3, 40] {
        let sim = Sim::new(1, |_, _| Fate::Go);
        dead_objects(&sim, 8);
        let s = store(&sim.outside());
        let w = Writer::open(&s).unwrap();
        let root = w.put(&blob(3)).unwrap();
        w.publish("t", root, 0, b"").unwrap();
        w.close().unwrap();
        sim.hide_until("name/t", until * S);
        sim.run(vec![Box::new(|h: Arc<Host>| {
            let s = store(&h);
            s.clock.sleep(2 * S);
            let o = CollectOptions {
                grace: 60 * S,
                ..options()
            };
            collect(&s, &TestRefs, &o).unwrap();
        })]);
        let r = Reader::open_tag(&s, "t", false).unwrap();
        let got = r
            .get(&root)
            .map_err(|e| format!("hidden until {until} s: {e}"));
        assert_eq!(got.unwrap(), blob(3));
    }
}

/// Finding 4. Many tags, read two at a time: each one stays, and the dead data
/// goes.
#[test]
fn many_tags_page_by_page() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    dead_objects(&sim, 8);
    let s = store(&sim.outside());
    let w = Writer::open(&s).unwrap();
    for n in 0..300 {
        let root = w.put(&blob(2000 + n)).unwrap();
        w.publish(&format!("t{n}"), root, 0, b"").unwrap();
    }
    w.close().unwrap();
    for _ in 0..2 {
        collect(&s, &TestRefs, &options()).unwrap();
    }
    assert!(check_end(&sim, &Shared::default()).is_empty());
    let r = Reader::open_tag(&s, "t299", false).unwrap();
    assert_eq!(r.get(&r.commit().root).unwrap(), blob(2299));
}
