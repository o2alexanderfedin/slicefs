//! Single attacks of `docs/design/storage-many-writers.md`, each in the exact
//! order that hurts.

use std::sync::Arc;
use std::time::Duration;
use storage_engine::conformance::model::{Shared, check_end, options, store};
use storage_engine::conformance::sim::{Fate, Host, Sim};
use storage_engine::conformance::{TestRefs, blob, put_tree};
use storage_engine::{Error, Reader, Result, Store, Writer, collect};

const S: Duration = Duration::from_secs(1);

/// The swap number `n` of the state of the collector sleeps so long. Number 1
/// takes the collector, 2 condemns, 3 dooms, 4 ends the deletes.
fn stall_swap(actor: usize, n: u32, time: Duration) -> Arc<Sim> {
    let mut seen = 0;
    Sim::new(1, move |c, _| {
        if c.actor == actor && c.op == "swap" && c.key == "gc/state" {
            seen += 1;
            if seen == n {
                return Fate::Stall(time);
            }
        }
        Fate::Go
    })
}

/// Objects that nobody published, in packs of dead writers.
fn dead_objects(sim: &Arc<Sim>, n: u64) {
    let s = store(&sim.outside());
    let w = Writer::open(&s).unwrap();
    for i in 0..n {
        w.put(&blob(i)).unwrap();
    }
    w.flush().unwrap();
    w.close().unwrap();
}

fn sleep_and_renew(s: &Store, w: &Writer, seconds: u32) -> Result<()> {
    for _ in 0..seconds {
        s.clock.sleep(S);
        w.renew()?;
    }
    Ok(())
}

/// The end: no error in the store, and the tag has its object.
fn good(sim: &Arc<Sim>, tag: &str, object: &[u8]) {
    let log = Shared::default();
    let wrong = check_end(sim, &log);
    assert!(wrong.is_empty(), "{wrong:#?}");
    let s = store(&sim.outside());
    let r = Reader::open_tag(&s, tag, false).unwrap();
    assert_eq!(r.get(&r.commit().root).unwrap(), object);
}

/// A hit after the writer answered the round, and before the packs are doomed.
#[test]
fn a_condemned_pack_gives_no_hit() {
    let sim = stall_swap(1, 3, 30 * S);
    dead_objects(&sim, 8);
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open(&s).unwrap();
            sleep_and_renew(&s, &w, 20).unwrap();
            // The packs are condemned, and this writer said that it saw that.
            let root = w.put(&blob(3)).unwrap();
            sleep_and_renew(&s, &w, 60).unwrap();
            w.publish("t", root, 0, b"").unwrap();
            w.close().unwrap();
        }),
        Box::new(|h| {
            collect(&store(&h), &TestRefs, &options()).unwrap();
        }),
    ]);
    good(&sim, "t", &blob(3));
}

/// A hit before the round is condemned: the writer saves the pack.
#[test]
fn a_hit_is_saved() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    dead_objects(&sim, 8);
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open(&s).unwrap();
            let root = w.put(&blob(3)).unwrap();
            sleep_and_renew(&s, &w, 100).unwrap();
            w.publish("t", root, 0, b"").unwrap();
            w.close().unwrap();
        }),
        Box::new(|h| {
            let s = store(&h);
            // The writer has its hit.
            s.clock.sleep(5 * S);
            for _ in 0..3 {
                collect(&s, &TestRefs, &options()).unwrap();
            }
        }),
    ]);
    good(&sim, "t", &blob(3));
}

/// The round is over and its packs are on no list any more. The writer still
/// knows them from its open (A23).
#[test]
fn a_deleted_pack_gives_no_hit() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    dead_objects(&sim, 8);
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open(&s).unwrap();
            sleep_and_renew(&s, &w, 60).unwrap();
            let root = w.put(&blob(3)).unwrap();
            w.publish("t", root, 0, b"").unwrap();
            w.close().unwrap();
        }),
        Box::new(|h| {
            collect(&store(&h), &TestRefs, &options()).unwrap();
        }),
    ]);
    good(&sim, "t", &blob(3));
}

/// A writer that opens while a round runs uses no condemned pack, also when
/// nobody waits for it (A7).
#[test]
fn a_new_writer_knows_the_round() {
    for stall in 0..40 {
        // Its call number `stall` sleeps until the packs are gone.
        let mut swaps = 0;
        let sim = Sim::new(1, move |c, _| {
            if c.actor == 1 && c.op == "swap" && c.key == "gc/state" {
                swaps += 1;
                if swaps == 3 {
                    return Fate::Stall(40 * S);
                }
            }
            if c.actor == 0 && c.number == stall {
                return Fate::Stall(30 * S);
            }
            Fate::Go
        });
        dead_objects(&sim, 8);
        sim.run(vec![
            Box::new(move |h: Arc<Host>| {
                let s = store(&h);
                s.clock.sleep(S / 10 * stall as u32);
                let w = Writer::open(&s).unwrap();
                let root = w.put(&blob(3)).unwrap();
                s.clock.sleep(30 * S);
                let renewed = w.renew();
                s.clock.sleep(30 * S);
                match renewed.and_then(|()| w.publish("t", root, 0, b"")) {
                    Ok(_) | Err(Error::LeaseLost) => {}
                    Err(e) => panic!("{e}"),
                }
            }),
            Box::new(|h| {
                collect(&store(&h), &TestRefs, &options()).unwrap();
            }),
        ]);
        let wrong = check_end(&sim, &Shared::default());
        assert!(wrong.is_empty(), "call {stall}: {wrong:#?}");
    }
}

/// The first collector sleeps before it deletes. A second one takes over, and
/// a writer stores the same object again. The first one wakes up (A2).
#[test]
fn an_old_collector_deletes_only_what_is_doomed() {
    for n in 2..5 {
        let sim = stall_swap(1, n, 300 * S);
        dead_objects(&sim, 8);
        sim.run(vec![
            Box::new(|h: Arc<Host>| {
                let s = store(&h);
                let w = Writer::open(&s).unwrap();
                sleep_and_renew(&s, &w, 150).unwrap();
                w.refresh().unwrap();
                let root = w.put(&blob(3)).unwrap();
                w.publish("t", root, 0, b"").unwrap();
                w.close().unwrap();
            }),
            Box::new(|h| {
                // It finds out that it was replaced.
                let _ = collect(&store(&h), &TestRefs, &options());
            }),
            Box::new(|h| {
                let s = store(&h);
                s.clock.sleep(30 * S);
                let _ = collect(&s, &TestRefs, &options());
            }),
        ]);
        good(&sim, "t", &blob(3));
    }
}

/// The create of a tag lands after the tag was made, deleted and collected
/// (A1, A14).
#[test]
fn a_late_create_does_not_bring_a_deleted_tag_back() {
    let sim = Sim::new(1, |c, _| match (c.actor, c.op, c.key) {
        (0, "swap", "name/t") => Fate::KillLate(Duration::from_secs(400)),
        _ => Fate::Go,
    });
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open(&s).unwrap();
            let root = w.put(&blob(3)).unwrap();
            w.publish("t", root, 0, b"").unwrap_err();
        }),
        Box::new(|h| {
            let s = store(&h);
            // The collector finishes the tag of the dead writer.
            for _ in 0..3 {
                collect(&s, &TestRefs, &options()).unwrap();
            }
            s.delete_tag("t").unwrap();
            for _ in 0..3 {
                collect(&s, &TestRefs, &options()).unwrap();
            }
            s.clock.sleep(500 * S);
            assert!(matches!(s.tag("t"), Err(Error::NotFound)));
        }),
    ]);
    let wrong = check_end(&sim, &Shared::default());
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The writer sleeps in its publish. The collector makes the tag for it, and
/// somebody deletes it. The writer learns that it did publish (A14).
#[test]
fn a_writer_that_wakes_up_late_learns_the_truth() {
    for delete in [false, true] {
        let sim = Sim::new(1, |c, _| match (c.actor, c.op, c.key) {
            (0, "swap", "name/t") => Fate::Stall(Duration::from_secs(400)),
            _ => Fate::Go,
        });
        sim.run(vec![
            Box::new(|h: Arc<Host>| {
                let s = store(&h);
                let w = Writer::open(&s).unwrap();
                let root = w.put(&blob(3)).unwrap();
                w.publish("t", root, 0, b"").unwrap();
                // But it can do nothing more.
                assert!(matches!(w.renew(), Err(Error::LeaseLost)));
            }),
            Box::new(move |h| {
                let s = store(&h);
                s.clock.sleep(5 * S);
                collect(&s, &TestRefs, &options()).unwrap();
                if delete {
                    s.delete_tag("t").unwrap();
                }
                collect(&s, &TestRefs, &options()).unwrap();
            }),
        ]);
        let wrong = check_end(&sim, &Shared::default());
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

/// A reader holds a tag at the same time as somebody deletes it: it reads all
/// of it, or it gets "not found" at the open (B7, B8).
#[test]
fn a_hold_beside_a_delete() {
    for stall in 0..60 {
        for long in [1, 20] {
            let sim = Sim::new(1, move |c, _| match c.actor {
                // The collector sleeps at each of its calls in turn.
                1 if c.number == stall => Fate::Stall(long * S),
                _ => Fate::Go,
            });
            let s = store(&sim.outside());
            let w = Writer::open(&s).unwrap();
            let root = w.put(&blob(3)).unwrap();
            w.publish("t", root, 0, b"").unwrap();
            w.close().unwrap();
            sim.run(vec![
                Box::new(move |h: Arc<Host>| {
                    let s = store(&h);
                    s.clock.sleep(S / 2);
                    let r = match Reader::open_tag(&s, "t", true) {
                        Ok(r) => r,
                        Err(Error::NotFound) => return,
                        Err(e) => panic!("{e}"),
                    };
                    s.delete_tag("t").unwrap();
                    for _ in 0..50 {
                        s.clock.sleep(S);
                        r.renew().unwrap();
                    }
                    assert_eq!(r.get(&root).unwrap(), blob(3), "call {stall}");
                    r.close().unwrap();
                }),
                Box::new(|h| {
                    let s = store(&h);
                    for _ in 0..3 {
                        collect(&s, &TestRefs, &options()).unwrap();
                        s.clock.sleep(S);
                    }
                }),
            ]);
            let wrong = check_end(&sim, &Shared::default());
            assert!(wrong.is_empty(), "call {stall}: {wrong:#?}");
        }
    }
}

/// A damaged pack stays, and does not stop the rest. Its table does not read,
/// so its writer is not known: it stays also when nothing is missing and
/// nothing names it, and each round counts it.
#[test]
fn a_collector_beside_a_damaged_pack() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    let s = store(&sim.outside());
    let w = Writer::open(&s).unwrap();
    let root = w.put(&blob(1)).unwrap();
    w.publish("t", root, 0, b"").unwrap();
    w.close().unwrap();
    let live = sim.pack_names();
    dead_objects(&sim, 8);
    sim.damage(live[0], live[0].len as usize - 1);
    let c = collect(&s, &TestRefs, &options()).unwrap();
    assert!(c.packs > 0 && c.damaged == 1 && c.missing == 1);
    assert_eq!(sim.pack_names(), live);
    let e = Reader::open_tag(&s, "t", false).and_then(|r| r.get(&root));
    assert!(matches!(e, Err(Error::Corrupt(_))));
    // Stored again, so nothing is missing any more.
    let w = Writer::open(&s).unwrap();
    w.put(&blob(1)).unwrap();
    w.flush().unwrap();
    collect(&s, &TestRefs, &options()).unwrap();
    drop(w);
    for _ in 0..2 {
        collect(&s, &TestRefs, &options()).unwrap();
    }
    // The tag names it, so nobody can say where its objects are.
    assert!(sim.pack_names().contains(&live[0]));
    let w = Writer::open(&s).unwrap();
    let root = w.put(&blob(1)).unwrap();
    w.publish("t2", root, 0, b"").unwrap();
    drop(w);
    s.delete_tag("t").unwrap();
    for _ in 0..2 {
        let c = collect(&s, &TestRefs, &options()).unwrap();
        assert_eq!((c.damaged, c.missing), (1, 0));
    }
    assert!(sim.pack_names().contains(&live[0]));
    let r = Reader::open_tag(&s, "t2", false).unwrap();
    assert_eq!(r.get(&root).unwrap(), blob(1));
}

/// Two dead packs with the only two copies of a live object (A10).
#[test]
fn two_copies_do_not_count_on_each_other() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    let s = store(&sim.outside());
    // Two writers that know nothing of each other store the same objects, and
    // some that are dead.
    let (a, b) = (Writer::open(&s).unwrap(), Writer::open(&s).unwrap());
    for (w, other) in [(&a, 100), (&b, 200)] {
        for i in 0..3 {
            w.put(&blob(i)).unwrap();
            w.put(&blob(other + i)).unwrap();
        }
    }
    let root = a.put(&blob(2)).unwrap();
    a.publish("t", root, 0, b"").unwrap();
    b.flush().unwrap();
    a.close().unwrap();
    b.close().unwrap();
    for _ in 0..3 {
        collect(&s, &TestRefs, &options()).unwrap();
        let r = Reader::open_tag(&s, "t", false).unwrap();
        assert_eq!(r.get(&root).unwrap(), blob(2));
    }
    good(&sim, "t", &blob(2));
}

/// A long writer lets go of old data, and its dead data is collected while it
/// lives.
#[test]
fn a_long_writer_does_not_keep_dead_data() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    let s = store(&sim.outside());
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    for n in 0..30 {
        let root = w.put(&blob(1000 + n)).unwrap();
        w.commit(root, 0, b"").unwrap();
    }
    let before = sim.pack_names().len();
    // Its answer to the round: a writer that does not answer would be ended.
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            for _ in 0..2 {
                collect(&s, &TestRefs, &options()).unwrap();
            }
        }),
        Box::new(|h| {
            let s = store(&h);
            for _ in 0..100 {
                s.clock.sleep(S);
                w.renew().unwrap();
            }
            assert_eq!(w.head().unwrap().number, 30);
            w.close().unwrap();
        }),
    ]);
    assert!(sim.pack_names().len() <= 2, "{before} packs before");
    assert!(check_end(&sim, &Shared::default()).is_empty());
}

/// A tag that comes while a collection runs is not a damaged one.
#[test]
fn a_new_tag_beside_a_collection_is_not_missing() {
    for stall in 0..40 {
        let sim = Sim::new(1, move |c, _| match c.actor {
            1 if c.number == stall => Fate::Stall(20 * S),
            _ => Fate::Go,
        });
        dead_objects(&sim, 8);
        sim.run(vec![
            Box::new(|h: Arc<Host>| {
                let s = store(&h);
                s.clock.sleep(S);
                let w = Writer::open(&s).unwrap();
                let root = w.put(&blob(77)).unwrap();
                w.publish("t", root, 0, b"").unwrap();
                w.close().unwrap();
            }),
            Box::new(move |h| {
                let c = collect(&store(&h), &TestRefs, &options()).unwrap();
                assert_eq!((c.missing, c.damaged), (0, 0), "call {stall}");
            }),
        ]);
        good(&sim, "t", &blob(77));
    }
}

/// The store gives no clear answer for a long time, and the requests land
/// later. A publish or a commit then is never called done, and the next call
/// finishes it (A13, A24, B3).
#[test]
fn no_answer_is_not_done() {
    for key in ["branch/b", "name/t", "lease/"] {
        for fate in [Fate::Late(100 * S), Fate::Late(S / 100), Fate::Lost] {
            for skip in 0..4 {
                let mut seen = 0;
                let sim = Sim::new(1, move |c, _| {
                    if c.actor == 0 && c.op == "swap" && c.key.starts_with(key) {
                        seen += 1;
                        // More than all tries of one call.
                        if seen > skip && seen <= skip + 9 {
                            return fate;
                        }
                    }
                    Fate::Go
                });
                let log = Shared::default();
                let l = log.clone();
                sim.run(vec![Box::new(move |h: Arc<Host>| {
                    let s = store(&h);
                    let Ok(w) = (match key {
                        "branch/b" => Writer::open_branch(&s, "b", &mut |_, _| Ok(())),
                        _ => Writer::open(&s),
                    }) else {
                        return;
                    };
                    for n in 0..6u8 {
                        let root = w.put(&[n]).unwrap();
                        let name = format!("t{n}");
                        for _ in 0..4 {
                            let done = match key {
                                "branch/b" => w.commit(root, 0, b""),
                                _ => w.publish(&name, root, 0, b""),
                            };
                            match done {
                                Ok(c) => {
                                    // Who got an Ok sees it at once.
                                    let now = match key {
                                        "branch/b" => s.branch("b").unwrap(),
                                        _ => s.tag(&name).unwrap(),
                                    };
                                    assert_eq!(now.mark, c.mark, "{key} {fate:?} {skip}");
                                    let mut l = l.lock().unwrap();
                                    match key {
                                        "branch/b" => {
                                            l.commits.insert(("b".into(), c.number), c.mark);
                                        }
                                        _ => {
                                            l.tags.insert(name, c.mark);
                                        }
                                    }
                                    break;
                                }
                                Err(Error::Unfinished(_)) => {}
                                Err(e) => panic!("{e}"),
                            }
                        }
                    }
                    s.clock.sleep(5 * S);
                })]);
                let wrong = check_end(&sim, &log);
                assert!(wrong.is_empty(), "{key} {fate:?} {skip}: {wrong:#?}");
            }
        }
    }
}

/// A writer of a branch dies while it publishes a tag. The next writer takes
/// the branch, and the tag is there (B11).
#[test]
fn a_takeover_finishes_the_tag() {
    let sim = Sim::new(1, |c, _| match (c.actor, c.op, c.key) {
        (0, "swap", "name/t") => Fate::Kill,
        _ => Fate::Go,
    });
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
            let root = w.put(&blob(3)).unwrap();
            w.publish("t", root, 0, b"").unwrap_err();
        }),
        Box::new(|h| {
            let s = store(&h);
            s.clock.sleep(S);
            let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
            assert!(s.tag("t").is_ok());
            w.close().unwrap();
        }),
    ]);
    good(&sim, "t", &blob(3));
}

/// The first collector sleeps in its delete. The second one takes over and
/// dies at once. A writer then finds a whole store, and stores an object that
/// the first one is about to delete (A2).
#[test]
fn a_delete_that_comes_late_hurts_nobody() {
    let mut swaps = 0;
    let sim = Sim::new(1, move |c, _| match (c.actor, c.op, c.key) {
        (1, "delete", _) => Fate::Stall(300 * S),
        (2, "swap", "gc/state") => {
            swaps += 1;
            match swaps {
                1 => Fate::KillAfter,
                _ => Fate::Go,
            }
        }
        _ => Fate::Go,
    });
    dead_objects(&sim, 8);
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            s.clock.sleep(150 * S);
            let w = Writer::open(&s).unwrap();
            let root = w.put(&blob(3)).unwrap();
            w.publish("t", root, 0, b"").unwrap();
            w.close().unwrap();
        }),
        Box::new(|h| {
            let _ = collect(&store(&h), &TestRefs, &options());
        }),
        Box::new(|h| {
            let s = store(&h);
            s.clock.sleep(5 * S);
            collect(&s, &TestRefs, &options()).unwrap_err();
        }),
    ]);
    good(&sim, "t", &blob(3));
}

/// A collector that works is not replaced.
#[test]
fn a_live_collector_is_not_replaced() {
    let sim = Sim::new(1, |_, _| Fate::Go);
    dead_objects(&sim, 8);
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            // It answers slowly, so the collection takes long.
            let s = store(&h);
            let w = Writer::open(&s).unwrap();
            for _ in 0..4 {
                s.clock.sleep(40 * S);
                w.renew().unwrap();
            }
            w.close().unwrap();
        }),
        Box::new(|h| {
            let s = store(&h);
            s.clock.sleep(S);
            collect(&s, &TestRefs, &options()).unwrap();
        }),
        Box::new(|h| {
            let s = store(&h);
            s.clock.sleep(10 * S);
            let e = collect(&s, &TestRefs, &options()).unwrap_err();
            assert!(matches!(e, Error::CollectorBusy), "{e}");
        }),
    ]);
    assert!(check_end(&sim, &Shared::default()).is_empty());
}

/// A hold of a tag that went just before it stops no collector.
#[test]
fn a_hold_that_comes_too_late() {
    for stall in 0..50 {
        let sim = Sim::new(1, move |c, _| match (c.actor, c.op, c.key) {
            // The reader has the tag, and its hold comes much later. Then it
            // sleeps before it looks at the tag again.
            (0, "swap", _) => Fate::Stall(100 * S),
            (0, "get", "name/t") if c.number > 0 => Fate::Stall(20 * S),
            // The hold comes at each call of a collection.
            (2, _, _) if c.number == stall => Fate::Stall(2 * S),
            _ => Fate::Go,
        });
        let s = store(&sim.outside());
        let w = Writer::open(&s).unwrap();
        let root = put_tree(&w, &vec![vec![1, 2], vec![3]], &mut || Ok(())).unwrap();
        w.publish("t", root, 2, b"").unwrap();
        w.close().unwrap();
        sim.run(vec![
            Box::new(|h: Arc<Host>| {
                let r = Reader::open_tag(&store(&h), "t", true).map(drop);
                assert!(matches!(r, Err(Error::NotFound)));
            }),
            Box::new(|h| {
                let s = store(&h);
                s.clock.sleep(S);
                s.delete_tag("t").unwrap();
                for _ in 0..3 {
                    collect(&s, &TestRefs, &options()).unwrap();
                }
            }),
            Box::new(|h| {
                let s = store(&h);
                s.clock.sleep(99 * S);
                let c = collect(&s, &TestRefs, &options());
                assert_eq!(c.unwrap().missing, 0, "call {stall}");
            }),
        ]);
        assert!(check_end(&sim, &Shared::default()).is_empty());
    }
}

/// A pack is written, and its data is published much later. Many rounds come in
/// between. The same with a branch, where an older commit raised the floor.
#[test]
fn unpublished_packs_of_a_live_writer_stay() {
    for branch in [false, true] {
        let sim = Sim::new(1, |_, _| Fate::Go);
        dead_objects(&sim, 8);
        sim.run(vec![
            Box::new(move |h: Arc<Host>| {
                let s = store(&h);
                let w = match branch {
                    true => Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap(),
                    false => Writer::open(&s).unwrap(),
                };
                for n in 0..3u64 {
                    let root = w.put(&blob(500 + n)).unwrap();
                    w.flush().unwrap();
                    sleep_and_renew(&s, &w, 60).unwrap();
                    match branch {
                        true => drop(w.commit(root, 0, b"").unwrap()),
                        false => drop(w.publish(&format!("t{n}"), root, 0, b"").unwrap()),
                    }
                    sleep_and_renew(&s, &w, 10).unwrap();
                    if branch {
                        let r = Reader::open_branch(&s, "b", false).unwrap();
                        assert_eq!(r.get(&root).unwrap(), blob(500 + n));
                    }
                }
                w.close().unwrap();
            }),
            Box::new(|h| {
                let s = store(&h);
                for _ in 0..30 {
                    s.clock.sleep(3 * S);
                    collect(&s, &TestRefs, &options()).unwrap();
                }
            }),
        ]);
        let wrong = check_end(&sim, &Shared::default());
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

/// The store does what a writer asks, but it does not answer for a while. The
/// writer then reads what happened, and goes on.
#[test]
fn a_silent_store() {
    for key in ["branch/b", "lease/"] {
        for skip in 0..12 {
            let mut seen = 0;
            let sim = Sim::new(1, move |c, _| {
                if c.actor == 0 && c.key.starts_with(key) {
                    seen += 1;
                    if seen > skip && seen <= skip + 60 {
                        return match c.change {
                            true => Fate::Lost,
                            false => Fate::Transient,
                        };
                    }
                }
                Fate::Go
            });
            let log = Shared::default();
            let l = log.clone();
            sim.run(vec![Box::new(move |h: Arc<Host>| {
                let s = store(&h);
                let opened = match key {
                    "branch/b" => Writer::open_branch(&s, "b", &mut |_, _| Ok(())),
                    _ => Writer::open(&s),
                };
                let Ok(w) = opened else { return };
                for n in 0..5u8 {
                    let root = w.put(&[n]).unwrap();
                    let name = format!("t{n}");
                    let mut done = false;
                    for _ in 0..20 {
                        let r = match key {
                            "branch/b" => w.commit(root, 0, b""),
                            _ => w.publish(&name, root, 0, b""),
                        };
                        match r {
                            Ok(c) => {
                                let mut l = l.lock().unwrap();
                                match key {
                                    "branch/b" => l.commits.insert(("b".into(), c.number), c.mark),
                                    _ => l.tags.insert(name.clone(), c.mark),
                                };
                                done = true;
                                break;
                            }
                            Err(Error::Unfinished(_) | Error::Store(_)) => {}
                            Err(e) => panic!("{key} {skip}: {e}"),
                        }
                    }
                    assert!(done, "{key} {skip}");
                }
                while let Err(e) = w.renew() {
                    assert!(matches!(e, Error::Store(_)), "{key} {skip}: {e}");
                }
                // Its answer can be lost too.
                let _ = w.close();
            })]);
            let wrong = check_end(&sim, &log);
            assert!(wrong.is_empty(), "{key} {skip}: {wrong:#?}");
        }
    }
}

/// A writer opens and writes a pack while a collection sleeps at each of its
/// calls in turn. It publishes much later (A6).
#[test]
fn a_writer_that_comes_inside_a_collection() {
    for stall in 0..60 {
        let sim = Sim::new(1, move |c, _| match c.actor {
            1 if c.number == stall => Fate::Stall(20 * S),
            _ => Fate::Go,
        });
        dead_objects(&sim, 8);
        sim.run(vec![
            Box::new(|h: Arc<Host>| {
                let s = store(&h);
                s.clock.sleep(5 * S);
                let w = Writer::open(&s).unwrap();
                let root = w.put(&blob(700)).unwrap();
                w.flush().unwrap();
                sleep_and_renew(&s, &w, 120).unwrap();
                w.publish("t", root, 0, b"").unwrap();
                w.close().unwrap();
            }),
            Box::new(|h| {
                collect(&store(&h), &TestRefs, &options()).unwrap();
            }),
        ]);
        good(&sim, "t", &blob(700));
    }
}

/// A writer sleeps between its lease and the create of its tag. All of a
/// collection comes there. It needs an object that nobody else does (A4).
#[test]
fn a_tag_that_is_being_published_is_alive() {
    let sim = Sim::new(1, |c, _| match (c.actor, c.op, c.key) {
        (0, "swap", "name/t") => Fate::Stall(40 * S),
        _ => Fate::Go,
    });
    dead_objects(&sim, 8);
    sim.run(vec![
        Box::new(|h: Arc<Host>| {
            let s = store(&h);
            let w = Writer::open(&s).unwrap();
            let root = w.put(&blob(3)).unwrap();
            w.publish("t", root, 0, b"").unwrap();
            let _ = w.close();
        }),
        Box::new(|h| {
            let s = store(&h);
            s.clock.sleep(5 * S);
            for _ in 0..2 {
                collect(&s, &TestRefs, &options()).unwrap();
            }
        }),
    ]);
    good(&sim, "t", &blob(3));
}
