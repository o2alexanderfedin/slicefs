//! A `gc_finish` that fails keeps its ticket, and the next try ends the GC.
//! Each storage call of the GC fails once, for a long time.

pub mod common;

use lab_facade::{
    Candidate, CrashModel, Exec, Fault, FaultRule, HeadRecord, ObjId, OpenMode, Rng, Session,
    Space, WorldSpec, exists_all, get_all, put_all,
};
use lab_proto_a::{Place, ProtoA};
use std::sync::Arc;

fn objects(seed: u64, n: u64, len: usize) -> Vec<Vec<u8>> {
    let one = |i| {
        let mut d = vec![0; len];
        Rng::new(seed * 1000 + i).fill(&mut d);
        d
    };
    (0..n).map(one).collect()
}

fn put(s: &dyn Session, objects: &[Vec<u8>]) {
    let items: Vec<&[u8]> = objects.iter().map(Vec::as_slice).collect();
    put_all(s, &items, &mut Vec::new()).unwrap();
}

fn all_there(s: &dyn Session, objects: &[Vec<u8>], what: &str) {
    let ids: Vec<ObjId> = objects.iter().map(|d| ObjId::of(d)).collect();
    get_all(s, &ids, Exec::Auto, &mut |i, d| {
        assert_eq!(d, Some(objects[i].as_slice()), "{what}: object {i}");
        Ok(())
    })
    .unwrap();
}

/// Gives the number of changed calls, and if the GC failed.
fn one(model: CrashModel, half_dead: bool, at: (Space, &'static str, u32)) -> (u64, bool) {
    let w = (common::lab(Place::Auto).world)(&WorldSpec {
        model,
        payload_on_disk: false,
        seed: 3,
    });
    let s = ProtoA::default().open(&w, OpenMode::Writer).unwrap();
    let live = objects(1, 10, 6000);
    let dead = objects(2, if half_dead { 15 } else { 4 }, 6000);
    let pinned = objects(3, 3, 100);
    put(&*s, &live);
    put(&*s, &dead);
    put(&*s, &pinned);
    // Without a commit a put is pinned (S3-04).
    let head = HeadRecord {
        number: 1,
        root: None,
        payload: Vec::new(),
    };
    s.commit(None, &head).unwrap();
    let mut ids: Vec<ObjId> = live.iter().map(|d| ObjId::of(d)).collect();
    ids.sort();
    let t = s.gc_begin().unwrap();
    s.gc_feed(t, &ids).unwrap();
    put(&*s, &pinned);
    let f = w.faults().unwrap();
    let (space, op, skip) = at;
    let rule = f
        .inject(FaultRule {
            space,
            op,
            fault: Fault::Transient,
            skip,
            times: u32::MAX,
        })
        .unwrap();
    let what = format!("{model:?} {at:?}");
    let first = s.gc_finish(t, Exec::Auto);
    let fired = f.fired(rule);
    f.clear();
    let failed = first.is_err();
    if failed {
        all_there(&*s, &live, &what);
        all_there(&*s, &pinned, &what);
        s.gc_finish(t, Exec::Auto)
            .unwrap_or_else(|e| panic!("{what}: the second try: {e}"));
    }
    all_there(&*s, &live, &what);
    all_there(&*s, &pinned, &what);
    let gone: Vec<ObjId> = dead.iter().map(|d| ObjId::of(d)).collect();
    let mut there = Vec::new();
    exists_all(&*s, &gone, Exec::Auto, &mut there).unwrap();
    assert!(there.iter().all(|t| !t), "{what}");
    s.barrier().unwrap();
    drop(s);
    w.crash();
    let s: Arc<dyn Session> = ProtoA::default().open(&w, OpenMode::Writer).unwrap();
    all_there(&*s, &live, &what);
    all_there(&*s, &pinned, &what);
    (fired, failed)
}

#[test]
fn a_failed_gc_finish_ends_at_the_next_try() {
    let mut failed = 0;
    for model in [CrashModel::DirtyWindow, CrashModel::AckDurable] {
        for half_dead in [true, false] {
            let local = ["create", "write_at", "read_at", "len", "sync"];
            let local = local
                .iter()
                .chain(&["rename", "sync_dir", "remove", "punch"]);
            let blob = ["put", "head", "get_range", "delete", "list"];
            let blob = blob.iter().chain(&["upload_begin", "upload_complete"]);
            let calls = local.map(|op| (Space::Local, *op));
            let calls = calls.chain(blob.map(|op| (Space::Blob, *op)));
            let refs = ["get", "cas", "sync"].iter();
            let calls = calls.chain(refs.map(|op| (Space::Ref, *op)));
            for (space, op) in calls {
                for skip in 0..60 {
                    let (fired, bad) = one(model, half_dead, (space, op, skip));
                    failed += u32::from(bad);
                    if fired == 0 {
                        break;
                    }
                }
            }
        }
    }
    assert!(failed > 40, "only {failed} tries failed");
}
