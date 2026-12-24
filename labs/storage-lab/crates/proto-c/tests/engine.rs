//! Rules of this design that the suite does not look at.

pub mod common;

use common::{small, world, writer};
use lab_conformance::BOTH;
use lab_facade::{
    Candidate, CrashModel, ErrorKind, Exec, Fault, FaultRule, HeadRecord, ObjId, OpenMode, Rng,
    Session, Space, World, get_all, names, put_all,
};
use lab_proto_c::{ProtoC, Tuning};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn objects(seed: u64, n: usize, len: usize) -> Vec<Vec<u8>> {
    let mut rng = Rng::new(seed);
    (0..n)
        .map(|i| {
            let mut d = vec![0; len + i];
            rng.fill(&mut d);
            d
        })
        .collect()
}

fn put(s: &dyn Session, all: &[Vec<u8>]) -> Vec<ObjId> {
    let items: Vec<&[u8]> = all.iter().map(Vec::as_slice).collect();
    let mut ids = Vec::new();
    put_all(s, &items, &mut ids).expect("put");
    ids
}

/// How many of the objects are there with the right bytes.
fn count(s: &dyn Session, all: &[Vec<u8>]) -> usize {
    let ids: Vec<ObjId> = all.iter().map(|d| ObjId::of(d)).collect();
    let mut n = 0;
    get_all(s, &ids, Exec::Host, &mut |i, d| {
        if let Some(d) = d {
            assert_eq!(d, all[i], "wrong bytes");
            n += 1;
        }
        Ok(())
    })
    .expect("get");
    n
}

fn gc(s: &dyn Session, live: &[Vec<u8>]) -> lab_facade::GcReport {
    let mut ids: Vec<ObjId> = live.iter().map(|d| ObjId::of(d)).collect();
    ids.sort();
    let t = s.gc_begin().expect("gc_begin");
    for part in ids.chunks(100) {
        s.gc_feed(t, part).expect("gc_feed");
    }
    s.gc_finish(t, Exec::Host).expect("gc_finish")
}

fn head(number: u64) -> HeadRecord {
    HeadRecord {
        number,
        root: None,
        payload: Vec::new(),
    }
}

fn packs(w: &Arc<dyn World>) -> Vec<String> {
    w.faults().unwrap().names(Space::Blob)
}

fn counter(w: &Arc<dyn World>, name: &str) -> u64 {
    w.meter().snapshot().get(name).copied().unwrap_or(0)
}

/// An older session is inside its GC, after the last check of its epoch. A
/// new Writer opens and uses an object that the old one calls dead. The old
/// GC must remove no pack.
#[test]
fn a_gc_that_a_new_writer_passes_removes_nothing() {
    for model in BOTH {
        // The old GC parks at each of these calls.
        for (space, op) in [(Space::Blob, "list"), (Space::Ref, "cas")] {
            let w = world(*model);
            let f = w.faults().unwrap();
            let old = writer(&w, small());
            let (live, dead) = (objects(1, 9, 500), objects(2, 9, 500));
            put(&*old, &live);
            put(&*old, &dead);
            old.commit(None, &head(1)).expect("commit");
            f.hold(space, op, true).unwrap();
            std::thread::scope(|sc| {
                let g = sc.spawn(|| {
                    let t = old.gc_begin()?;
                    old.gc_finish(t, Exec::Host)
                });
                while f.parked(space, op) == 0 {
                    std::thread::yield_now();
                }
                f.hold(space, op, false).unwrap();
                let new = writer(&w, small());
                assert_eq!(put(&*new, &dead).len(), dead.len());
                new.barrier().expect("barrier");
                // The old one ended first or came too late. Either way every
                // object of the new session is there.
                let _ = g.join().unwrap();
                assert_eq!(count(&*new, &dead), dead.len(), "{model:?} {op}");
                drop(new);
                w.crash();
                let new = writer(&w, small());
                assert_eq!(count(&*new, &dead), dead.len(), "{model:?} {op}");
            });
        }
    }
}

/// The same, with no race: a new Writer is open, and then the old GC comes to
/// its removal.
#[test]
fn a_removal_after_a_new_writer_gives_cas_conflict() {
    for model in BOTH {
        let w = world(*model);
        let f = w.faults().unwrap();
        let tuning = Tuning {
            index_in_ram: 1000,
            ..small()
        };
        let old = writer(&w, tuning);
        let (live, dead) = (objects(1, 9, 500), objects(2, 9, 500));
        for (a, b) in live.iter().zip(&dead) {
            put(&*old, std::slice::from_ref(a));
            put(&*old, std::slice::from_ref(b));
        }
        old.commit(None, &head(1)).expect("commit");
        let mut ids: Vec<ObjId> = live.iter().map(|d| ObjId::of(d)).collect();
        ids.sort();
        let t = old.gc_begin().expect("gc_begin");
        old.gc_feed(t, &ids).expect("gc_feed");
        // The old GC parks at its first copy. An open does not make this call.
        f.hold(Space::Blob, "upload_begin", true).unwrap();
        let new = std::thread::scope(|sc| {
            let g = sc.spawn(|| old.gc_finish(t, Exec::Host));
            while f.parked(Space::Blob, "upload_begin") == 0 {
                assert!(!g.is_finished(), "the GC copied nothing");
                std::thread::yield_now();
            }
            let new = writer(&w, tuning);
            put(&*new, &dead);
            new.barrier().expect("barrier");
            f.hold(Space::Blob, "upload_begin", false).unwrap();
            let e = g.join().unwrap().unwrap_err();
            assert_eq!(e.kind, ErrorKind::CasConflict);
            new
        });
        assert_eq!(count(&*new, &dead), dead.len());
        assert_eq!(count(&*new, &live), live.len());
        // A commit ends the pins of the put.
        let v = new.head().unwrap().map(|(_, v)| v);
        new.commit(v.as_ref(), &head(2)).expect("commit");
        // The copies of the old GC go with the next GC.
        gc(&*new, &live);
        assert_eq!(count(&*new, &live), live.len());
        assert_eq!(count(&*new, &dead), 0);
    }
}

/// The old GC published its removal first. The new Writer sees that and does
/// not use these packs.
#[test]
fn a_new_writer_does_not_use_doomed_packs() {
    for model in BOTH {
        let w = world(*model);
        let f = w.faults().unwrap();
        let old = writer(&w, small());
        let dead = objects(2, 9, 500);
        put(&*old, &dead);
        old.commit(None, &head(1)).expect("commit");
        let t = old.gc_begin().expect("gc_begin");
        // The old GC removes packs here.
        f.hold(Space::Blob, "delete", true).unwrap();
        std::thread::scope(|sc| {
            let g = sc.spawn(|| old.gc_finish(t, Exec::Host));
            while f.parked(Space::Blob, "delete") == 0 {
                assert!(!g.is_finished(), "the GC made no delete");
                std::thread::yield_now();
            }
            // Here the packs are published as doomed. The new Writer sees
            // that and does not use them.
            let new = std::thread::scope(|s2| {
                let o = s2.spawn(|| writer(&w, small()));
                while f.parked(Space::Blob, "delete") < 2 && !o.is_finished() {
                    std::thread::yield_now();
                }
                f.hold(Space::Blob, "delete", false).unwrap();
                o.join().unwrap()
            });
            assert_eq!(count(&*new, &dead), 0);
            put(&*new, &dead);
            new.barrier().expect("barrier");
            let _ = g.join().unwrap();
            assert_eq!(count(&*new, &dead), dead.len());
        });
    }
}

/// A list that leaves packs out at the open hides objects until the next GC,
/// which takes the packs in. It does not remove them.
#[test]
fn a_pack_that_the_list_of_an_open_left_out_comes_back() {
    for model in BOTH {
        let w = world(*model);
        let f = w.faults().unwrap();
        let s = writer(&w, small());
        let live = objects(1, 40, 300);
        put(&*s, &live);
        s.commit(None, &head(1)).expect("commit");
        drop(s);
        let rule = f
            .inject(FaultRule {
                space: Space::Blob,
                op: "list",
                fault: Fault::ListSkips,
                skip: 0,
                times: 1,
            })
            .unwrap();
        let s = writer(&w, small());
        assert_eq!(f.fired(rule), 1);
        assert!(count(&*s, &live) < live.len(), "nothing was left out");
        gc(&*s, &live);
        assert_eq!(count(&*s, &live), live.len());
        drop(s);
        w.crash();
        assert_eq!(count(&*writer(&w, small()), &live), live.len());
    }
}

fn fault(space: Space, op: &'static str, fault: Fault) -> FaultRule {
    FaultRule {
        space,
        op,
        fault,
        skip: 0,
        times: 1,
    }
}

/// A Reader has no `gc_begin`. It lists again when it misses an object.
#[test]
fn a_reader_finds_what_its_first_list_left_out() {
    for model in BOTH {
        let w = world(*model);
        let f = w.faults().unwrap();
        let s = writer(&w, small());
        let live = objects(1, 40, 300);
        put(&*s, &live);
        s.commit(None, &head(1)).expect("commit");
        // The first miss reads all tables again, and that list is short too.
        let rule = FaultRule {
            times: 2,
            ..fault(Space::Blob, "list", Fault::ListSkips)
        };
        let rule = f.inject(rule).unwrap();
        let c = ProtoC { tuning: small() };
        let r = c.open(&w, OpenMode::Reader).expect("open as Reader");
        assert_eq!(f.fired(rule), 1);
        assert_eq!(count(&*r, &live), live.len());
        assert_eq!(f.fired(rule), 2);
    }
}

/// A failed sync can have lost a pack. When an object of it does not read, an
/// open cannot copy it. A put of the object stores it again.
#[test]
fn a_put_does_not_count_on_a_pack_that_was_not_copied() {
    let w = world(CrashModel::DirtyWindow);
    let f = w.faults().unwrap();
    let all = objects(1, 5, 300);
    let s = writer(&w, small());
    put(&*s, &all);
    f.inject(fault(Space::Blob, "sync", Fault::SyncFails))
        .unwrap();
    s.barrier().expect_err("the sync fails");
    drop(s);
    let names = f.names(Space::Blob);
    f.damage(Space::Blob, &names[0], 0).unwrap();
    let s = writer(&w, small());
    put(&*s, &all);
    s.commit(None, &head(1)).expect("commit");
    drop(s);
    w.crash();
    assert_eq!(count(&*writer(&w, small()), &all), all.len());
}

/// An open copies a pack that nobody knows to be durable one time only.
#[test]
fn opens_with_no_commit_make_no_more_copies() {
    let w = world(CrashModel::DirtyWindow);
    let all = objects(1, 40, 300);
    let s = writer(&w, small());
    for part in all.chunks(5) {
        put(&*s, part);
    }
    drop(s);
    let packs = |_| {
        let s = writer(&w, small());
        assert!(count(&*s, &all) > 0);
        let names = w.faults().unwrap().names(Space::Blob);
        names.len()
    };
    let counts: Vec<usize> = (0..5).map(packs).collect();
    assert!(counts[1..].iter().all(|n| *n == counts[0]), "{counts:?}");
}

/// A crash can take an epoch back. A pack with its number can be there.
#[test]
fn an_epoch_of_a_pack_is_not_used_again() {
    for model in BOTH {
        let w = world(*model);
        let name = "pack/0000000500000000-64";
        let always = lab_facade::PutCond::Always;
        w.blobs().unwrap().put(name, &[7; 100], always).unwrap();
        assert!(writer(&w, small()).epoch().0 > 5);
    }
}

/// After a lost answer a head that does not read says nothing.
#[test]
fn a_commit_with_a_lost_answer_is_never_corrupt() {
    for model in BOTH {
        let w = world(*model);
        let f = w.faults().unwrap();
        let s = writer(&w, small());
        let v = s.commit(None, &head(1)).expect("commit");
        f.inject(fault(Space::Ref, "cas", Fault::LostResponse))
            .unwrap();
        f.inject(fault(Space::Ref, "get", Fault::CorruptRead))
            .unwrap();
        let e = s.commit(Some(&v), &head(2)).expect_err("a lost answer");
        assert_eq!(e.kind, ErrorKind::Ambiguous);
    }
}

/// The objects of a put that runs at `gc_begin` survive, also when they are
/// not in the live set. `gc_begin` does not wait for the put.
#[test]
fn a_put_that_runs_at_gc_begin_is_pinned() {
    for model in BOTH {
        let w = world(*model);
        let f = w.faults().unwrap();
        let s = writer(&w, small());
        let hit = objects(1, 9, 400);
        put(&*s, &hit);
        s.commit(None, &head(1)).expect("commit");
        // A put reads the index here. A GC does not before its sweep.
        f.hold(Space::Local, "read_at", true).unwrap();
        std::thread::scope(|sc| {
            let p = sc.spawn(|| put(&*s, &hit));
            while f.parked(Space::Local, "read_at") == 0 {
                assert!(!p.is_finished(), "the put did not park");
                std::thread::yield_now();
            }
            let t = s.gc_begin().expect("gc_begin");
            f.hold(Space::Local, "read_at", false).unwrap();
            p.join().unwrap();
            let r = s.gc_finish(t, Exec::Host).expect("gc_finish");
            assert_eq!(r.removed_objects, 0);
        });
        assert_eq!(count(&*s, &hit), hit.len());
    }
}

/// Stops the threads of a test, also when the test fails.
struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A put waits for a pack. Then another put stores the same object, and its
/// index entry moves to a file. The first put must find it there.
#[test]
fn an_object_that_two_puts_bring_is_stored_once() {
    let w = world(CrashModel::AckDurable);
    let f = w.faults().unwrap();
    let tuning = Tuning {
        index_in_ram: 1,
        pack_objects: 100,
        ..small()
    };
    let s = writer(&w, tuning);
    let (filler, x) = (objects(1, 1, 2000), objects(2, 1, 2000));
    put(&*s, &filler);
    f.hold(Space::Blob, "put", true).unwrap();
    std::thread::scope(|sc| {
        // No room in the open pack, so this put writes it.
        let a = sc.spawn(|| put(&*s, &x));
        while f.parked(Space::Blob, "put") == 0 {
            assert!(!a.is_finished(), "the put did not park");
            std::thread::yield_now();
        }
        put(&*s, &x);
        put(&*s, &objects(3, 1, 100));
        f.hold(Space::Blob, "put", false).unwrap();
        a.join().unwrap();
    });
    s.barrier().expect("barrier");
    let page = w.blobs().unwrap().list("", None, 100).unwrap();
    let bytes: u64 = page.items.iter().map(|(_, len)| len).sum();
    assert!(bytes < 5000, "{bytes} bytes are stored");
}

/// Puts, gets and GCs run beside each other.
#[test]
fn puts_and_gets_beside_gcs_lose_nothing() {
    for (model, tuning) in [
        (CrashModel::DirtyWindow, small()),
        (CrashModel::AckDurable, small()),
        (CrashModel::AckDurable, Tuning::default()),
    ] {
        let w = world(model);
        let s = writer(&w, tuning);
        let live = objects(1, 30, 400);
        put(&*s, &live);
        let stop = AtomicBool::new(false);
        std::thread::scope(|sc| {
            for k in 0..3 {
                let (s, live, stop) = (&s, &live, &stop);
                sc.spawn(move || {
                    let mut round = 0;
                    while !stop.load(Ordering::SeqCst) {
                        // Half of the objects are the same in each thread and
                        // each round, so they are dead and put again often.
                        let mut set = objects(50, 8, 300);
                        set.extend(objects(1000 * (k + 1) + round % 5, 4, 300));
                        put(&**s, &set);
                        assert_eq!(count(&**s, live), live.len());
                        round += 1;
                    }
                });
            }
            let _stop = Stop(&stop);
            for n in 0..30 {
                let t = s.gc_begin().expect("gc_begin");
                let mine = objects(9000 + n, 6, 350);
                put(&*s, &mine);
                let again = objects(50, 8, 300);
                put(&*s, &again);
                let mut ids: Vec<ObjId> = live.iter().map(|d| ObjId::of(d)).collect();
                ids.sort();
                s.gc_feed(t, &ids).expect("gc_feed");
                s.gc_finish(t, Exec::Host).expect("gc_finish");
                assert_eq!(count(&*s, &live), live.len());
                assert_eq!(count(&*s, &mine), mine.len());
                assert_eq!(count(&*s, &again), again.len());
            }
        });
        s.barrier().expect("barrier");
        drop(s);
        w.crash();
        let s = writer(&w, tuning);
        assert_eq!(count(&*s, &live), live.len());
    }
}

/// A GC gives space back: dead packs go, and a pack with many dead bytes is
/// copied. A GC with nothing to do copies nothing.
#[test]
fn a_gc_gives_space_back() {
    let w = world(CrashModel::DirtyWindow);
    let s = writer(&w, small());
    let (live, dead) = (objects(1, 20, 400), objects(2, 20, 400));
    for (a, b) in live.iter().zip(&dead) {
        put(&*s, std::slice::from_ref(a));
        put(&*s, std::slice::from_ref(b));
    }
    s.commit(None, &head(1)).expect("commit");
    let before = packs(&w).len();
    let r = gc(&*s, &live);
    assert_eq!(r.removed_objects, 20);
    assert_eq!(r.copied_bytes, live.iter().map(|d| d.len() as u64).sum());
    assert_eq!(counter(&w, names::GC_COPY_BYTES), r.copied_bytes);
    assert!(packs(&w).len() <= before / 2 + 1);
    let r = gc(&*s, &live);
    assert_eq!((r.removed_objects, r.copied_bytes), (0, 0));
    let r = gc(&*s, &[]);
    assert_eq!(r.removed_objects, 20);
    assert_eq!(packs(&w), Vec::<String>::new());
}

/// Two wrong reads in a GC leave the pack where it is, and the next GC does
/// the work.
#[test]
fn a_wrong_read_never_becomes_the_only_copy() {
    let w = world(CrashModel::AckDurable);
    let f = w.faults().unwrap();
    let s = writer(&w, small());
    let (live, dead) = (objects(1, 20, 400), objects(2, 20, 400));
    for (a, b) in live.iter().zip(&dead) {
        put(&*s, std::slice::from_ref(a));
        put(&*s, std::slice::from_ref(b));
    }
    s.commit(None, &head(1)).expect("commit");
    let rule = FaultRule {
        space: Space::Blob,
        op: "get_range",
        fault: Fault::CorruptRead,
        skip: 0,
        times: u32::MAX,
    };
    let rule = f.inject(rule).unwrap();
    gc(&*s, &live);
    assert!(f.fired(rule) > 0);
    f.clear();
    assert_eq!(count(&*s, &live), live.len());
    gc(&*s, &live);
    assert_eq!(count(&*s, &live), live.len());
}

/// Many small puts are one write, and one put of many objects is one call of
/// each kind.
#[test]
fn calls_do_not_grow_with_the_objects() {
    let w = world(CrashModel::AckDurable);
    let s = writer(&w, Tuning::default());
    let all = objects(1, 1000, 100);
    let puts = counter(&w, names::REQ_PUT);
    for part in all.chunks(10) {
        put(&*s, part);
    }
    s.barrier().expect("barrier");
    assert_eq!(counter(&w, names::REQ_PUT) - puts, 1);
    drop(s);
    let s = writer(&w, Tuning::default());
    let gets = counter(&w, names::REQ_GET);
    assert_eq!(count(&*s, &all), all.len());
    assert!(counter(&w, names::REQ_GET) - gets <= 2);
}

/// A commit with the version of the commit before is one swap and no read.
#[test]
fn a_commit_is_one_request() {
    let w = world(CrashModel::AckDurable);
    let s = writer(&w, Tuning::default());
    let mut version = s.commit(None, &head(1)).expect("commit");
    let reqs = || {
        let m = w.meter().snapshot();
        let of = m.iter().filter(|(k, _)| k.starts_with("req_"));
        of.map(|(_, n)| n).sum::<u64>()
    };
    let before = reqs();
    for n in 2..12 {
        version = s.commit(Some(&version), &head(n)).expect("commit");
    }
    assert_eq!(reqs() - before, 10);
    // An old version still gives CasConflict.
    let e = s.commit(None, &head(99)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::CasConflict);
    assert_eq!(s.head().unwrap().unwrap().0, head(11));
}

/// A Reader changes nothing, and it finds its objects after a GC of a Writer
/// moved them.
#[test]
fn a_reader_changes_nothing_and_follows_a_gc() {
    let w = world(CrashModel::AckDurable);
    let s = writer(&w, small());
    let (live, dead) = (objects(1, 20, 400), objects(2, 20, 400));
    for (a, b) in live.iter().zip(&dead) {
        put(&*s, std::slice::from_ref(a));
        put(&*s, std::slice::from_ref(b));
    }
    s.commit(None, &head(1)).expect("commit");
    let steps = w.faults().unwrap().steps();
    let r = ProtoC { tuning: small() }
        .open(&w, OpenMode::Reader)
        .expect("open as Reader");
    assert_eq!(count(&*r, &live), live.len());
    assert_eq!(w.faults().unwrap().steps(), steps);
    gc(&*s, &live);
    let steps = w.faults().unwrap().steps();
    assert_eq!(count(&*r, &live), live.len());
    assert_eq!(count(&*r, &dead), 0);
    assert_eq!(w.faults().unwrap().steps(), steps);
    let e = r.put(&[b"new"], &mut Vec::new()).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
}

/// A reload of a Reader that fails loses nothing of what it knew.
#[test]
fn a_reader_whose_reload_fails_still_finds_its_objects() {
    let w = world(CrashModel::AckDurable);
    let f = w.faults().unwrap();
    let s = writer(&w, small());
    let (live, dead, new) = (objects(1, 9, 400), objects(2, 9, 400), objects(3, 9, 400));
    put(&*s, &live);
    put(&*s, &dead);
    let v = s.commit(None, &head(1)).expect("commit");
    let r = ProtoC { tuning: small() }
        .open(&w, OpenMode::Reader)
        .expect("open as Reader");
    put(&*s, &new);
    s.commit(Some(&v), &head(2)).expect("commit");
    let rule = FaultRule {
        space: Space::Blob,
        op: "get_range",
        fault: Fault::Transient,
        skip: 1,
        times: 1000,
    };
    f.inject(rule).unwrap();
    let ids: Vec<ObjId> = new.iter().map(|d| ObjId::of(d)).collect();
    let e = r.get(&ids, Exec::Host, &mut |_, _| Ok(())).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Transient);
    f.clear();
    assert_eq!(count(&*r, &live), live.len());
    // Many threads, and each of them can reload.
    std::thread::scope(|sc| {
        for _ in 0..4 {
            sc.spawn(|| {
                for set in [&live, &new, &live] {
                    assert_eq!(count(&*r, set), set.len());
                }
            });
        }
    });
}

/// An older Writer does not know the objects of a newer one. "Does not exist"
/// would be wrong, so it gives CasConflict.
#[test]
fn a_miss_of_an_older_writer_is_a_conflict() {
    let w = world(CrashModel::AckDurable);
    let old = writer(&w, small());
    let new = writer(&w, small());
    let ids = put(&*new, &objects(1, 3, 100));
    let v = new.head().unwrap().map(|(_, v)| v);
    new.commit(v.as_ref(), &head(1)).expect("commit");
    let kinds = [
        old.get(&ids, Exec::Host, &mut |_, _| Ok(())).err(),
        old.exists(&ids, Exec::Host, &mut Vec::new()).err(),
        old.verify(&ids, Exec::Host, &mut Vec::new()).err(),
        old.open_reader(&ids[0]).err(),
    ];
    for e in kinds {
        assert_eq!(e.expect("an error").kind, ErrorKind::CasConflict);
    }
}

/// A pack that is lost does not stop a GC, and a wrong table does not stop
/// an open. A GC with a whole live set removes the wrong pack.
#[test]
fn a_lost_or_damaged_pack_does_not_stop_the_rest() {
    for model in BOTH {
        let w = world(*model);
        let f = w.faults().unwrap();
        let tuning = Tuning {
            gc_pack_bytes: 1,
            ..small()
        };
        let s = writer(&w, tuning);
        let (live, dead, bad) = (objects(1, 14, 400), objects(2, 14, 400), objects(3, 7, 400));
        for (a, b) in live.iter().zip(&dead) {
            put(&*s, std::slice::from_ref(a));
            put(&*s, std::slice::from_ref(b));
        }
        s.barrier().expect("barrier");
        let before = packs(&w);
        put(&*s, &bad);
        let v = s.commit(None, &head(1)).expect("commit");
        let last = packs(&w)
            .into_iter()
            .rfind(|p| !before.contains(p))
            .unwrap();
        drop(s);
        let len = w.blobs().unwrap().head(&last).unwrap().unwrap().0;
        f.damage(Space::Blob, &last, len - 1).unwrap();
        // The first pack goes away for good.
        let s = writer(&w, tuning);
        assert_eq!(count(&*s, &live), live.len());
        // What is gone is Corrupt, and a wrong pack stays.
        let id = [ObjId::of(bad.last().unwrap())];
        let e = s.get(&id, Exec::Host, &mut |_, _| Ok(())).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Corrupt);
        let mut all = live.clone();
        all.extend(bad.clone());
        gc(&*s, &all);
        assert!(packs(&w).contains(&last));
        // With no live object in it, it goes.
        let v2 = s.head().unwrap().map(|(_, v)| v);
        assert_ne!(v2, Some(v));
        s.commit(v2.as_ref(), &head(2)).expect("commit");
        gc(&*s, &live);
        assert!(!packs(&w).contains(&last));
        assert_eq!(count(&*s, &live), live.len());
        assert_eq!(count(&*s, &bad[6..]), 0);
        // A lost pack: the GC goes on.
        let first = packs(&w).remove(0);
        w.blobs().unwrap().delete(&[&first]).unwrap();
        gc(&*s, &live);
        drop(s);
    }
}

/// The sizes of one backend do not matter: a store that one session wrote
/// with small sizes opens with others.
#[test]
fn sizes_are_not_in_the_store() {
    let w = world(CrashModel::AckDurable);
    let s = writer(&w, small());
    let all = objects(1, 50, 400);
    put(&*s, &all);
    s.barrier().expect("barrier");
    drop(s);
    let s = writer(&w, Tuning::default());
    assert_eq!(count(&*s, &all), all.len());
    gc(&*s, &all);
    drop(s);
    assert_eq!(count(&*writer(&w, small()), &all), all.len());
}

/// Scratch files end with their session, and a new Writer removes old ones.
#[test]
fn scratch_files_do_not_stay() {
    let w = world(CrashModel::AckDurable);
    let s = writer(&w, small());
    put(&*s, &objects(1, 50, 100));
    // The next put moves a full map of entries to a file.
    put(&*s, &objects(2, 1, 100));
    s.barrier().expect("barrier");
    let names = || w.faults().unwrap().names(Space::Local);
    assert!(!names().is_empty());
    drop(s);
    assert!(names().is_empty());
    // A file of an older epoch, and one of a newer epoch.
    let local = w.local().unwrap();
    local.create("s0000000000000001-run-left").unwrap();
    local.create("s00000000000000ff-run-left").unwrap();
    let s = writer(&w, Tuning::default());
    assert_eq!(names(), ["s00000000000000ff-run-left"]);
    drop(s);
}

/// A get of one object gives Corrupt.
fn corrupt(s: &dyn Session, d: &[u8]) {
    let e = s.get(&[ObjId::of(d)], Exec::Host, &mut |_, _| Ok(()));
    assert_eq!(e.expect_err("a damaged object").kind, ErrorKind::Corrupt);
}

/// The packs that a step wrote.
fn new_packs(w: &Arc<dyn World>, before: &[String]) -> Vec<String> {
    let mut now = packs(w);
    now.retain(|p| !before.contains(p));
    now
}

/// A pack that a failed sync can have lost, and that does not read, keeps
/// only itself. A GC frees the dead packs beside it.
#[test]
fn a_gc_frees_space_beside_a_pack_that_does_not_read() {
    let w = world(CrashModel::DirtyWindow);
    let f = w.faults().unwrap();
    let s = writer(&w, small());
    let (live, dead, bad) = (objects(1, 7, 400), objects(2, 7, 400), objects(3, 5, 300));
    put(&*s, &dead);
    s.barrier().expect("barrier");
    let dead_packs = packs(&w);
    put(&*s, &live);
    s.commit(None, &head(1)).expect("commit");
    let before = packs(&w);
    put(&*s, &bad);
    f.inject(fault(Space::Blob, "sync", Fault::SyncFails))
        .unwrap();
    s.barrier().expect_err("the sync fails");
    drop(s);
    let bad_pack = new_packs(&w, &before).remove(0);
    f.damage(Space::Blob, &bad_pack, 0).unwrap();
    let s = writer(&w, small());
    let mut all = live.clone();
    all.extend(bad.clone());
    let r = gc(&*s, &all);
    assert_eq!(r.removed_objects, 7);
    assert!(packs(&w).iter().all(|p| !dead_packs.contains(p)));
    assert!(packs(&w).contains(&bad_pack));
    corrupt(&*s, &bad[0]);
    assert_eq!(count(&*s, &bad[1..]), 4);
    assert_eq!(count(&*s, &live), 7);
    let v = s.head().unwrap().map(|(_, v)| v);
    s.commit(v.as_ref(), &head(2)).expect("commit");
    // When its objects are dead, it goes too.
    gc(&*s, &live);
    assert!(!packs(&w).contains(&bad_pack));
    drop(s);
    w.crash();
    let s = writer(&w, small());
    assert_eq!(count(&*s, &live), 7);
    assert_eq!(s.head().unwrap().unwrap().0, head(2));
}

/// A store where a GC copied live objects, and the sync of the copies failed.
/// Gives the live objects, the old packs and the copies.
fn failed_copies(w: &Arc<dyn World>) -> (Vec<Vec<u8>>, Vec<String>, Vec<String>) {
    let s = writer(w, small());
    let (live, dead) = (objects(1, 6, 400), objects(2, 6, 400));
    for (a, b) in live.iter().zip(&dead) {
        put(&*s, std::slice::from_ref(a));
        put(&*s, std::slice::from_ref(b));
    }
    s.commit(None, &head(1)).expect("commit");
    let before = packs(w);
    let mut ids: Vec<ObjId> = live.iter().map(|d| ObjId::of(d)).collect();
    ids.sort();
    let t = s.gc_begin().expect("gc_begin");
    s.gc_feed(t, &ids).expect("gc_feed");
    let f = w.faults().unwrap();
    f.inject(fault(Space::Blob, "sync", Fault::SyncFails))
        .unwrap();
    s.gc_finish(t, Exec::Host).expect_err("the sync fails");
    let copies = new_packs(w, &before);
    assert!(!copies.is_empty());
    (live, before, copies)
}

fn damage(w: &Arc<dyn World>, names: &[String]) {
    for n in names {
        w.faults().unwrap().damage(Space::Blob, n, 0).unwrap();
    }
}

/// An older copy in a proven pack wins over a newer copy that can be lost.
#[test]
fn the_proven_copy_wins_at_an_open() {
    let w = world(CrashModel::DirtyWindow);
    let (live, _, copies) = failed_copies(&w);
    damage(&w, &copies);
    let s = writer(&w, small());
    assert_eq!(count(&*s, &live), live.len());
    gc(&*s, &live);
    assert_eq!(count(&*s, &live), live.len());
    drop(s);
    w.crash();
    assert_eq!(count(&*writer(&w, small()), &live), live.len());
}

/// The same for proven packs that the list of the open left out.
#[test]
fn the_proven_copy_wins_when_it_comes_late() {
    let w = world(CrashModel::DirtyWindow);
    let (live, old, copies) = failed_copies(&w);
    damage(&w, &copies);
    let blobs = w.blobs().unwrap();
    let names: Vec<&str> = old.iter().map(String::as_str).collect();
    let bytes: Vec<Vec<u8>> = old
        .iter()
        .map(|n| {
            let mut b = vec![0; blobs.head(n).unwrap().unwrap().0 as usize];
            blobs.get_range(n, 0, &mut b).unwrap();
            b
        })
        .collect();
    blobs.delete(&names).unwrap();
    let s = writer(&w, small());
    corrupt(&*s, &live[0]);
    for (n, b) in old.iter().zip(&bytes) {
        blobs.put(n, b, lab_facade::PutCond::Always).unwrap();
    }
    blobs.sync().unwrap();
    gc(&*s, &live);
    assert_eq!(count(&*s, &live), live.len());
    drop(s);
    w.crash();
    assert_eq!(count(&*writer(&w, small()), &live), live.len());
}

/// No pack is known to be durable, and the newest copy does not read. A GC
/// must keep the pack with the older copy.
#[test]
fn a_gc_keeps_an_older_copy_of_what_does_not_read() {
    let w = world(CrashModel::DirtyWindow);
    let f = w.faults().unwrap();
    let (all, dead) = (objects(1, 3, 400), objects(2, 7, 300));
    let s = writer(&w, small());
    put(&*s, &all);
    f.inject(fault(Space::Blob, "sync", Fault::SyncFails))
        .unwrap();
    s.barrier().expect_err("the sync fails");
    drop(s);
    let older = packs(&w);
    f.inject(fault(Space::Blob, "sync", Fault::SyncFails))
        .unwrap();
    let c = ProtoC { tuning: small() };
    assert!(c.open(&w, OpenMode::Writer).is_err(), "the copy fails");
    let newer = new_packs(&w, &older);
    damage(&w, &newer);
    let s = writer(&w, small());
    corrupt(&*s, &all[0]);
    put(&*s, &dead);
    let v = s.commit(None, &head(1)).expect("commit");
    let before = packs(&w);
    gc(&*s, &all);
    // The dead pack went, and the older copy did not.
    assert!(packs(&w).len() < before.len());
    assert!(older.iter().all(|p| packs(&w).contains(p)));
    s.commit(Some(&v), &head(2)).expect("commit");
    drop(s);
    let newer: Vec<&str> = newer.iter().map(String::as_str).collect();
    w.blobs().unwrap().delete(&newer).unwrap();
    assert_eq!(count(&*writer(&w, small()), &all), all.len());
}

/// The table of the older pack does not read now, so nobody knows what is in
/// it. A GC must keep it while a newer copy does not read.
#[test]
fn a_gc_keeps_a_damaged_pack_that_can_have_an_older_copy() {
    let w = world(CrashModel::DirtyWindow);
    let f = w.faults().unwrap();
    let (live, old, copies) = failed_copies(&w);
    damage(&w, &copies);
    let flip = || {
        for n in &old {
            let len = w.blobs().unwrap().head(n).unwrap().unwrap().0;
            f.damage(Space::Blob, n, len - 1).unwrap();
        }
    };
    flip();
    let s = writer(&w, small());
    corrupt(&*s, &live[0]);
    gc(&*s, &live);
    assert!(old.iter().all(|n| packs(&w).contains(n)));
    // It reads again.
    flip();
    gc(&*s, &live);
    assert_eq!(count(&*s, &live), live.len());
    drop(s);
    w.crash();
    assert_eq!(count(&*writer(&w, small()), &live), live.len());
}

/// One wrong read of an open changes nothing: the objects are copied, and a
/// put of them is a hit.
#[test]
fn the_copy_of_an_open_reads_again() {
    let w = world(CrashModel::DirtyWindow);
    let f = w.faults().unwrap();
    let all = objects(1, 5, 300);
    let s = writer(&w, small());
    put(&*s, &all);
    f.inject(fault(Space::Blob, "sync", Fault::SyncFails))
        .unwrap();
    s.barrier().expect_err("the sync fails");
    drop(s);
    // The open reads the table two times, and then the objects.
    let rule = FaultRule {
        skip: 2,
        ..fault(Space::Blob, "get_range", Fault::CorruptRead)
    };
    let rule = f.inject(rule).unwrap();
    let s = writer(&w, small());
    assert_eq!(f.fired(rule), 1);
    let before = packs(&w);
    put(&*s, &all);
    s.barrier().expect("barrier");
    assert_eq!(packs(&w), before);
}
