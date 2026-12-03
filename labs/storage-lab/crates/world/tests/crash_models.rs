//! What a crash keeps under each crash model, with and with no fault.

use lab_facade::*;
use lab_world::FaultWorld;
use std::sync::Arc;

const BOTH: [CrashModel; 2] = [CrashModel::DirtyWindow, CrashModel::AckDurable];

fn world(model: CrashModel, seed: u64) -> Arc<dyn World> {
    let spec = WorldSpec {
        model,
        payload_on_disk: false,
        seed,
    };
    FaultWorld::new(spec, None, None)
}

fn inject(w: &dyn World, space: Space, op: &'static str, fault: Fault) -> RuleId {
    let rule = FaultRule {
        space,
        op,
        fault,
        skip: 0,
        times: 1,
    };
    w.faults().unwrap().inject(rule).unwrap()
}

fn blob(w: &dyn World, key: &str) -> Option<Vec<u8>> {
    let b = w.blobs().unwrap();
    let (len, _) = b.head(key).unwrap()?;
    let mut buf = vec![0; len as usize + 1];
    let n = b.get_range(key, 0, &mut buf).unwrap();
    buf.truncate(n);
    Some(buf)
}

fn log(w: &dyn World) -> Vec<(u64, Vec<u8>)> {
    let mut out = Vec::new();
    let mut f = |l: Lsn, r: &[u8]| {
        out.push((l.0, r.to_vec()));
        Ok(true)
    };
    w.log().unwrap().read(Lsn(0), &mut f).unwrap();
    out
}

#[test]
fn a_change_with_no_sync_is_gone_or_there_by_the_model() {
    for model in BOTH {
        let w = world(model, 1);
        let there = model == CrashModel::AckDurable;
        assert_eq!(w.crash_model(Space::Blob), model);
        assert_eq!(w.crash_model(Space::Ref), model);
        assert_eq!(w.crash_model(Space::Log), CrashModel::DirtyWindow);
        let b = w.blobs().unwrap();
        b.put("a", b"1", PutCond::Always).unwrap();
        w.refs().unwrap().cas("r", None, b"1").unwrap();
        w.log().unwrap().append(b"1").unwrap();
        w.crash();
        assert_eq!(blob(&*w, "a").is_some(), there, "{model:?}");
        assert_eq!(w.refs().unwrap().get("r").unwrap().is_some(), there);
        assert!(log(&*w).is_empty(), "{model:?}: the log needs a sync");
    }
}

#[test]
fn a_torn_put_shows_a_prefix_or_nothing() {
    let data: Vec<u8> = (0..200).collect();
    let mut lens = std::collections::BTreeSet::new();
    for seed in 0..20 {
        let w = world(CrashModel::DirtyWindow, seed);
        let r = inject(&*w, Space::Blob, "put", Fault::TornWrite);
        let b = w.blobs().unwrap();
        b.put("a", &data, PutCond::Always).unwrap();
        assert_eq!(blob(&*w, "a").unwrap(), data, "whole before the crash");
        assert_eq!(w.faults().unwrap().fired(r), 1);
        w.crash();
        let got = blob(&*w, "a").unwrap();
        assert!(got.len() < data.len() && data.starts_with(&got));
        lens.insert(got.len());
    }
    assert!(lens.len() > 5, "the cut is random: {lens:?}");

    let w = world(CrashModel::AckDurable, 1);
    let r = inject(&*w, Space::Blob, "put", Fault::TornWrite);
    let e = w.blobs().unwrap().put("a", &data, PutCond::Always);
    assert_eq!(e.unwrap_err().kind, ErrorKind::Transient);
    assert_eq!(w.faults().unwrap().fired(r), 1);
    assert_eq!(blob(&*w, "a"), None);
    w.crash();
    assert_eq!(blob(&*w, "a"), None);
}

#[test]
fn a_sync_after_a_torn_write_saves_the_whole_value() {
    let w = world(CrashModel::DirtyWindow, 1);
    inject(&*w, Space::Blob, "put", Fault::TornWrite);
    inject(&*w, Space::Log, "append", Fault::TornWrite);
    let (b, l) = (w.blobs().unwrap(), w.log().unwrap());
    b.put("a", b"12345", PutCond::Always).unwrap();
    l.append(b"12345").unwrap();
    b.sync().unwrap();
    l.sync().unwrap();
    w.crash();
    assert_eq!(blob(&*w, "a").unwrap(), b"12345");
    assert_eq!(log(&*w), [(0, b"12345".to_vec())]);
}

#[test]
fn a_torn_append_leaves_no_gap() {
    for model in BOTH {
        let w = world(model, 1);
        let l = w.log().unwrap();
        l.append(b"synced").unwrap();
        l.sync().unwrap();
        l.append(b"not synced").unwrap();
        let r = inject(&*w, Space::Log, "append", Fault::TornWrite);
        l.append(b"this one is torn").unwrap();
        l.append(b"later").unwrap();
        assert_eq!(w.faults().unwrap().fired(r), 1);
        w.crash();
        let got = log(&*w);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], (0, b"synced".to_vec()));
        assert_eq!(got[1], (1, b"not synced".to_vec()));
        assert_eq!(got[2].0, 2);
        assert!(got[2].1.len() < 16 && b"this one is torn".starts_with(&got[2].1[..]));
        // What a crash showed stays, and the next record comes after it.
        assert_eq!(l.append(b"new").unwrap(), Lsn(3));
        w.crash();
        assert_eq!(log(&*w), got);
    }
}

#[test]
fn bytes_of_a_failed_sync_are_clean_until_written_again() {
    let w = world(CrashModel::DirtyWindow, 1);
    let (blobs, refs, l) = (w.blobs().unwrap(), w.refs().unwrap(), w.log().unwrap());
    for s in [Space::Blob, Space::Ref, Space::Log] {
        inject(&*w, s, "sync", Fault::SyncFails);
    }
    let io = |r: Result<()>| assert_eq!(r.unwrap_err().kind, ErrorKind::Io);
    for k in ["lost", "again"] {
        blobs.put(k, b"1", PutCond::Always).unwrap();
        refs.cas(k, None, b"1").unwrap();
    }
    l.append(b"lost").unwrap();
    io(blobs.sync());
    io(refs.sync());
    io(l.sync());
    assert_eq!(blob(&*w, "lost").unwrap(), b"1", "reads still show it");
    assert_eq!(log(&*w).len(), 1);
    blobs.put("again", b"1", PutCond::Always).unwrap();
    let v = refs.get("again").unwrap().unwrap().1;
    refs.cas("again", Some(&v), b"1").unwrap();
    l.append(b"again").unwrap();
    blobs.sync().unwrap();
    refs.sync().unwrap();
    l.sync().unwrap();
    w.crash();
    assert_eq!(blob(&*w, "lost"), None);
    assert!(refs.get("lost").unwrap().is_none());
    assert_eq!(blob(&*w, "again").unwrap(), b"1");
    assert_eq!(refs.get("again").unwrap().unwrap().0, b"1");
    assert_eq!(log(&*w), [(1, b"again".to_vec())]);
}

#[test]
fn an_upload_follows_the_crash_model() {
    for model in BOTH {
        for synced in [false, true] {
            let w = world(model, 1);
            let b = w.blobs().unwrap();
            let u = b.upload_begin("k").unwrap();
            b.upload_part(&u, 1, b"part").unwrap();
            if synced {
                b.sync().unwrap();
            }
            w.crash();
            let there = synced || model == CrashModel::AckDurable;
            let page = b.uploads(None, 10).unwrap();
            assert_eq!(!page.items.is_empty(), there, "{model:?} {synced}");
        }
    }
}

#[test]
fn a_complete_with_no_sync_goes_back_whole() {
    let w = world(CrashModel::DirtyWindow, 1);
    let b = w.blobs().unwrap();
    let u = b.upload_begin("k").unwrap();
    let v = b.upload_part(&u, 1, b"part").unwrap();
    b.sync().unwrap();
    let parts = [(1, v)];
    b.upload_complete(&u, &parts, PutCond::Always).unwrap();
    w.crash();
    assert_eq!(blob(&*w, "k"), None);
    assert_eq!(b.uploads(None, 9).unwrap().items.len(), 1);
    b.upload_complete(&u, &parts, PutCond::Always).unwrap();
    b.sync().unwrap();
    w.crash();
    assert_eq!(blob(&*w, "k").unwrap(), b"part");
    assert!(b.uploads(None, 9).unwrap().items.is_empty());
}
