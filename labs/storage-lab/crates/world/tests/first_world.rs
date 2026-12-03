//! The rules of the first world: steps, crash, conditions, log positions.

use lab_facade::*;
use lab_world::FaultWorld;

fn world(model: CrashModel) -> std::sync::Arc<dyn World> {
    let spec = WorldSpec {
        model,
        payload_on_disk: false,
        seed: 1,
    };
    FaultWorld::new(spec, None, None)
}

fn log(w: &dyn World) -> Vec<(u64, Vec<u8>)> {
    let mut out = Vec::new();
    w.log()
        .unwrap()
        .read(Lsn(0), &mut |l, r| {
            out.push((l.0, r.to_vec()));
            Ok(true)
        })
        .unwrap();
    out
}

#[test]
fn the_two_crash_models_differ() {
    for (model, stays) in [
        (CrashModel::DirtyWindow, false),
        (CrashModel::AckDurable, true),
    ] {
        let w = world(model);
        let (blobs, refs) = (w.blobs().unwrap(), w.refs().unwrap());
        blobs.put("a", b"1", PutCond::IfAbsent).unwrap();
        refs.cas("r", None, b"1").unwrap();
        w.log().unwrap().append(b"1").unwrap();
        w.crash();
        assert_eq!(blobs.head("a").unwrap().is_some(), stays);
        assert_eq!(refs.get("r").unwrap().is_some(), stays);
        assert!(log(&*w).is_empty(), "the log needs a sync in both models");
    }
}

#[test]
fn a_sync_keeps_and_a_new_write_after_it_goes_back() {
    let w = world(CrashModel::DirtyWindow);
    let (blobs, refs, l) = (w.blobs().unwrap(), w.refs().unwrap(), w.log().unwrap());
    blobs.put("a", b"1", PutCond::Always).unwrap();
    let v = refs.cas("r", None, b"1").unwrap();
    l.append(b"1").unwrap();
    blobs.sync().unwrap();
    refs.sync().unwrap();
    l.sync().unwrap();
    blobs.put("a", b"22", PutCond::Always).unwrap();
    refs.cas("r", Some(&v), b"2").unwrap();
    l.append(b"2").unwrap();
    w.crash();
    assert_eq!(blobs.head("a").unwrap().unwrap().0, 1);
    assert_eq!(refs.get("r").unwrap().unwrap(), (b"1".to_vec(), v));
    assert_eq!(log(&*w), [(0, b"1".to_vec())]);
}

#[test]
fn the_armed_step_does_not_happen_and_all_calls_fail_until_the_crash() {
    let w = world(CrashModel::AckDurable);
    let (blobs, f) = (w.blobs().unwrap(), w.faults().unwrap());
    f.crash_at_step(Some(1));
    blobs.put("a", b"1", PutCond::Always).unwrap();
    let crashed = |e: StoreError| assert_eq!(e.kind, ErrorKind::Crashed);
    crashed(blobs.put("b", b"1", PutCond::Always).unwrap_err());
    crashed(blobs.head("a").unwrap_err());
    crashed(w.log().unwrap().append(b"").unwrap_err());
    assert_eq!(f.steps(), 1);
    w.crash();
    assert!(blobs.head("b").unwrap().is_none());
    blobs.put("b", b"1", PutCond::Always).unwrap();
    assert_eq!(f.steps(), 2);
    assert_eq!(
        f.ops_seen(),
        [(Space::Blob, "put", 3), (Space::Blob, "head", 1)]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    );
}

#[test]
fn conditions_hold_and_versions_never_come_again() {
    let w = world(CrashModel::DirtyWindow);
    let (blobs, refs) = (w.blobs().unwrap(), w.refs().unwrap());
    let kind = |r: Result<Version>| r.unwrap_err().kind;
    let v1 = blobs.put("a", b"1", PutCond::IfAbsent).unwrap();
    assert_eq!(
        kind(blobs.put("a", b"2", PutCond::IfAbsent)),
        ErrorKind::AlreadyExists
    );
    let v2 = blobs.put("a", b"2", PutCond::IfMatch(&v1)).unwrap();
    assert_eq!(
        kind(blobs.put("a", b"3", PutCond::IfMatch(&v1))),
        ErrorKind::CasConflict
    );
    assert_eq!(
        kind(blobs.put("z", b"3", PutCond::IfMatch(&v1))),
        ErrorKind::CasConflict
    );
    let r1 = refs.cas("r", None, b"1").unwrap();
    assert_eq!(kind(refs.cas("r", None, b"2")), ErrorKind::CasConflict);
    w.crash();
    let v3 = blobs.put("a", b"4", PutCond::IfAbsent).unwrap();
    let r2 = refs.cas("r", None, b"3").unwrap();
    assert!(v3 != v1 && v3 != v2 && r2 != r1);
}

#[test]
fn a_list_pages_and_a_token_outlives_its_name() {
    let w = world(CrashModel::AckDurable);
    let blobs = w.blobs().unwrap();
    for k in ["a/1", "a/2", "a/3", "a/4", "b/1"] {
        blobs.put(k, b"x", PutCond::Always).unwrap();
    }
    let p1 = blobs.list("a/", None, 2).unwrap();
    blobs.delete(&["a/2", "no such name"]).unwrap();
    let p2 = blobs.list("a/", p1.next.as_deref(), 2).unwrap();
    let all: Vec<_> = p1.items.iter().chain(&p2.items).map(|(k, _)| k).collect();
    assert_eq!(all, ["a/1", "a/2", "a/3", "a/4"]);
    assert_eq!(p2.next, None);
}

#[test]
fn a_dropped_log_position_never_comes_again() {
    let w = world(CrashModel::DirtyWindow);
    let l = w.log().unwrap();
    for _ in 0..3 {
        l.append(b"x").unwrap();
    }
    w.crash();
    // The records were never durable, but their positions are covered.
    l.drop_before(Lsn(3)).unwrap();
    assert_eq!(l.append(b"y").unwrap(), Lsn(3));
    l.sync().unwrap();
    w.crash();
    assert_eq!(log(&*w), [(3, b"y".to_vec())]);
}

#[test]
fn the_meter_counts_the_calls() {
    let w = world(CrashModel::AckDurable);
    let blobs = w.blobs().unwrap();
    blobs.put("a", b"12345", PutCond::Always).unwrap();
    blobs.put("b", b"123", PutCond::IfAbsent).unwrap();
    blobs.get_range("a", 1, &mut [0; 2]).unwrap();
    blobs.head("a").unwrap();
    blobs.list("", None, 9).unwrap();
    blobs.delete(&["a"]).unwrap();
    blobs.sync().unwrap();
    let m = w.meter().snapshot();
    for (name, n) in [
        (names::REQ_PUT, 1),
        (names::REQ_CAS, 1),
        (names::REQ_GET, 1),
        (names::REQ_HEAD, 1),
        (names::REQ_LIST, 1),
        (names::REQ_DELETE, 1),
        (names::SYNCS, 1),
        (names::WRITE_BYTES, 8),
        (names::READ_BYTES, 2),
        (names::MAX_CALL_BYTES, 5),
    ] {
        assert_eq!(m.get(name), Some(&n), "{name}");
    }
}

#[test]
#[should_panic(expected = "payload_on_disk")]
fn payload_on_disk_is_refused() {
    let spec = WorldSpec {
        model: CrashModel::AckDurable,
        payload_on_disk: true,
        seed: 1,
    };
    FaultWorld::new(spec, None, None);
}
