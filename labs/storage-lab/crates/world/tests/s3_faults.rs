//! Each fault of the blob, ref and log space, and the same switches on a
//! key-value store that the world was given.

use lab_facade::*;
use lab_world::FaultWorld;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

fn spec(model: CrashModel) -> WorldSpec {
    WorldSpec {
        model,
        payload_on_disk: false,
        seed: 7,
    }
}

fn world() -> Arc<dyn World> {
    FaultWorld::new(spec(CrashModel::AckDurable), None, None)
}

fn inject(w: &dyn World, space: Space, op: &'static str, fault: Fault, n: (u32, u32)) -> RuleId {
    let rule = FaultRule {
        space,
        op,
        fault,
        skip: n.0,
        times: n.1,
    };
    w.faults().unwrap().inject(rule).unwrap()
}

/// Injects a fault for the next call.
fn next(w: &dyn World, space: Space, op: &'static str, fault: Fault) -> RuleId {
    inject(w, space, op, fault, (0, 1))
}

fn fired(w: &dyn World, r: RuleId) -> u64 {
    w.faults().unwrap().fired(r)
}

#[track_caller]
fn fails<T: std::fmt::Debug>(r: Result<T>, kind: ErrorKind) {
    assert_eq!(r.unwrap_err().kind, kind);
}

fn blob(w: &dyn World, key: &str) -> Vec<u8> {
    let b = w.blobs().unwrap();
    let len = b.head(key).unwrap().unwrap().0;
    let mut buf = vec![0; len as usize];
    assert_eq!(b.get_range(key, 0, &mut buf).unwrap(), buf.len());
    buf
}

/// All keys, and the number of the pages.
fn keys(w: &dyn World, limit: usize) -> (Vec<String>, usize) {
    let b = w.blobs().unwrap();
    let (mut all, mut pages, mut after) = (Vec::new(), 0, None);
    loop {
        let p = b.list("", after.as_deref(), limit).unwrap();
        pages += 1;
        all.extend(p.items.into_iter().map(|(k, _)| k));
        after = p.next;
        if after.is_none() {
            return (all, pages);
        }
    }
}

fn put_ten(w: &dyn World) -> Vec<String> {
    let want: Vec<String> = (0..10).map(|i| format!("k{i}")).collect();
    for k in &want {
        let b = w.blobs().unwrap();
        b.put(k, b"x", PutCond::Always).unwrap();
    }
    want
}

#[test]
fn a_412_changes_nothing() {
    let w = world();
    let (b, r) = (w.blobs().unwrap(), w.refs().unwrap());
    let rv = r.cas("r", None, b"1").unwrap();
    let f = next(&*w, Space::Blob, "put", Fault::Precondition412);
    // A put with no condition gets no 412 and does not use the rule up.
    let v = b.put("a", b"1", PutCond::Always).unwrap();
    assert_eq!(fired(&*w, f), 0);
    fails(
        b.put("a", b"2", PutCond::IfMatch(&v)),
        ErrorKind::CasConflict,
    );
    assert_eq!(fired(&*w, f), 1);
    next(&*w, Space::Blob, "put", Fault::Precondition412);
    fails(
        b.put("z", b"2", PutCond::IfAbsent),
        ErrorKind::AlreadyExists,
    );
    let g = next(&*w, Space::Ref, "cas", Fault::Precondition412);
    fails(r.cas("r", Some(&rv), b"2"), ErrorKind::CasConflict);
    assert_eq!(fired(&*w, g), 1);
    assert_eq!(blob(&*w, "a"), b"1");
    assert!(b.head("z").unwrap().is_none());
    assert_eq!(r.get("r").unwrap().unwrap(), (b"1".to_vec(), rv));
}

#[test]
fn a_409_gives_a_conflict_and_changes_nothing() {
    let w = world();
    let (b, r) = (w.blobs().unwrap(), w.refs().unwrap());
    let f = next(&*w, Space::Blob, "put", Fault::Conflict409);
    fails(b.put("a", b"1", PutCond::IfAbsent), ErrorKind::CasConflict);
    assert_eq!(fired(&*w, f), 1);
    assert!(b.head("a").unwrap().is_none());
    next(&*w, Space::Ref, "cas", Fault::Conflict409);
    fails(r.cas("r", None, b"1"), ErrorKind::CasConflict);
    assert!(r.get("r").unwrap().is_none());
}

#[test]
fn a_404_is_for_a_match_only() {
    let w = world();
    let b = w.blobs().unwrap();
    let f = next(&*w, Space::Blob, "put", Fault::Missing404);
    let v = b.put("a", b"1", PutCond::IfAbsent).unwrap();
    assert_eq!(fired(&*w, f), 0);
    fails(
        b.put("a", b"2", PutCond::IfMatch(&v)),
        ErrorKind::CasConflict,
    );
    assert_eq!(fired(&*w, f), 1);
    assert_eq!(blob(&*w, "a"), b"1");
    // With no fault: the key is not there.
    fails(
        b.put("z", b"2", PutCond::IfMatch(&v)),
        ErrorKind::CasConflict,
    );
}

#[test]
fn a_lost_response_did_the_change() {
    for model in [CrashModel::DirtyWindow, CrashModel::AckDurable] {
        let w: Arc<dyn World> = FaultWorld::new(spec(model), None, None);
        let (b, r) = (w.blobs().unwrap(), w.refs().unwrap());
        let f = next(&*w, Space::Blob, "put", Fault::LostResponse);
        fails(b.put("a", b"1", PutCond::IfAbsent), ErrorKind::Ambiguous);
        assert_eq!(fired(&*w, f), 1);
        assert_eq!(blob(&*w, "a"), b"1");
        fails(
            b.put("a", b"1", PutCond::IfAbsent),
            ErrorKind::AlreadyExists,
        );
        next(&*w, Space::Ref, "cas", Fault::LostResponse);
        fails(r.cas("r", None, b"1"), ErrorKind::Ambiguous);
        assert_eq!(r.get("r").unwrap().unwrap().0, b"1");
        next(&*w, Space::Blob, "delete", Fault::LostResponse);
        fails(b.delete(&["a"]), ErrorKind::Ambiguous);
        assert!(b.head("a").unwrap().is_none());
    }
}

#[test]
fn a_lost_response_waits_for_a_call_that_works() {
    let w = world();
    let b = w.blobs().unwrap();
    b.put("a", b"1", PutCond::Always).unwrap();
    let f = next(&*w, Space::Blob, "put", Fault::LostResponse);
    fails(
        b.put("a", b"2", PutCond::IfAbsent),
        ErrorKind::AlreadyExists,
    );
    assert_eq!(fired(&*w, f), 0);
    fails(b.put("b", b"2", PutCond::IfAbsent), ErrorKind::Ambiguous);
    assert_eq!(fired(&*w, f), 1);
}

#[test]
fn an_abandoned_upload_is_invisible_until_it_is_aborted() {
    let w = world();
    let b = w.blobs().unwrap();
    let u = b.upload_begin("k").unwrap();
    b.upload_part(&u, 1, b"1").unwrap();
    let hidden = || {
        assert!(b.head("k").unwrap().is_none());
        fails(b.get_range("k", 0, &mut [0]), ErrorKind::NotFound);
        assert!(b.list("", None, 9).unwrap().items.is_empty());
    };
    hidden();
    w.crash();
    hidden();
    let p = b.uploads(None, 9).unwrap();
    assert_eq!(p.items, [("k".to_string(), u.clone())]);
    assert_eq!(p.next, None);
    b.upload_abort(&u).unwrap();
    assert!(b.uploads(None, 9).unwrap().items.is_empty());
    w.crash();
    assert!(b.uploads(None, 9).unwrap().items.is_empty());
    fails(b.upload_part(&u, 2, b"2"), ErrorKind::NotFound);
    fails(b.upload_abort(&u), ErrorKind::NotFound);
    let no = UploadId("nonsense".into());
    fails(b.upload_abort(&no), ErrorKind::NotFound);
}

#[test]
fn an_upload_joins_its_parts_in_order() {
    let w = world();
    let b = w.blobs().unwrap();
    let min = b.limits().min_part_bytes as usize;
    b.put("src", b"0123456789", PutCond::Always).unwrap();
    let u = b.upload_begin("k").unwrap();
    let big = vec![7; min];
    b.upload_part(&u, 1, b"replaced").unwrap();
    let v1 = b.upload_part(&u, 1, &big).unwrap();
    let before = w.meter().snapshot()[names::WRITE_BYTES];
    let v2 = b.upload_copy_part(&u, 2, "src", 2, 3).unwrap();
    let after = w.meter().snapshot()[names::WRITE_BYTES];
    assert_eq!(after, before, "a copy has no host traffic");
    fails(b.upload_copy_part(&u, 2, "none", 0, 1), ErrorKind::NotFound);
    fails(b.upload_copy_part(&u, 2, "src", 8, 3), ErrorKind::Io);
    fails(b.upload_part(&u, 0, b""), ErrorKind::Unsupported);
    let wrong = [(1, v2.clone())];
    fails(
        b.upload_complete(&u, &wrong, PutCond::Always),
        ErrorKind::NotFound,
    );
    for bad in [
        vec![],
        vec![(2, v2.clone()), (1, v1.clone())],
        vec![(1, v1.clone()), (1, v1.clone())],
    ] {
        fails(
            b.upload_complete(&u, &bad, PutCond::Always),
            ErrorKind::Unsupported,
        );
    }
    let parts = [(1, v1), (2, v2)];
    let v = b.upload_complete(&u, &parts, PutCond::IfAbsent).unwrap();
    assert_eq!(b.head("k").unwrap(), Some((min as u64 + 3, v)));
    let mut buf = [0; 5];
    assert_eq!(b.get_range("k", min as u64 - 2, &mut buf).unwrap(), 5);
    assert_eq!(&buf, b"\x07\x07234");
    assert!(b.uploads(None, 9).unwrap().items.is_empty());
    fails(
        b.upload_complete(&u, &parts, PutCond::Always),
        ErrorKind::NotFound,
    );
    // The copy does not need its source.
    b.delete(&["src"]).unwrap();
    assert_eq!(b.get_range("k", min as u64, &mut buf).unwrap(), 3);
}

#[test]
fn a_small_part_that_is_not_the_last_fails_the_complete() {
    let w = world();
    let b = w.blobs().unwrap();
    let u = b.upload_begin("k").unwrap();
    let v1 = b.upload_part(&u, 1, b"small").unwrap();
    let v2 = b.upload_part(&u, 2, b"small").unwrap();
    let parts = [(1, v1.clone()), (2, v2)];
    fails(
        b.upload_complete(&u, &parts, PutCond::Always),
        ErrorKind::Unsupported,
    );
    assert!(b.head("k").unwrap().is_none());
    b.upload_complete(&u, &[(1, v1)], PutCond::Always).unwrap();
    assert_eq!(blob(&*w, "k"), b"small");
}

#[test]
fn a_complete_that_loses_the_race_leaves_the_winner() {
    let w = world();
    let b = w.blobs().unwrap();
    let old = b.put("k", b"old", PutCond::Always).unwrap();
    let u = b.upload_begin("k").unwrap();
    let parts = [(1, b.upload_part(&u, 1, b"loser").unwrap())];
    b.put("k", b"winner", PutCond::IfMatch(&old)).unwrap();
    fails(
        b.upload_complete(&u, &parts, PutCond::IfMatch(&old)),
        ErrorKind::CasConflict,
    );
    fails(
        b.upload_complete(&u, &parts, PutCond::IfAbsent),
        ErrorKind::AlreadyExists,
    );
    assert_eq!(blob(&*w, "k"), b"winner");
    assert_eq!(b.uploads(None, 9).unwrap().items.len(), 1);
    b.upload_abort(&u).unwrap();

    // The same with faults.
    let u = b.upload_begin("n").unwrap();
    let parts = [(1, b.upload_part(&u, 1, b"loser").unwrap())];
    for (fault, kind) in [
        (Fault::Precondition412, ErrorKind::AlreadyExists),
        (Fault::Conflict409, ErrorKind::CasConflict),
    ] {
        next(&*w, Space::Blob, "upload_complete", fault);
        fails(b.upload_complete(&u, &parts, PutCond::IfAbsent), kind);
        assert!(b.head("n").unwrap().is_none());
    }
    next(&*w, Space::Blob, "upload_complete", Fault::LostResponse);
    fails(
        b.upload_complete(&u, &parts, PutCond::IfAbsent),
        ErrorKind::Ambiguous,
    );
    assert_eq!(blob(&*w, "n"), b"loser");
}

#[test]
fn a_list_of_ten_has_four_pages_of_three() {
    let w = world();
    let b = w.blobs().unwrap();
    let want = put_ten(&*w);
    w.faults().unwrap().set_list_page(3).unwrap();
    assert_eq!(b.limits().list_page, 3);
    assert_eq!(keys(&*w, 100), (want, 4));
    // A token whose key is gone still works.
    let p = b.list("", None, 100).unwrap();
    assert_eq!(p.items[2].0, "k2");
    b.delete(&["k2", "k3"]).unwrap();
    let q = b.list("", p.next.as_deref(), 100).unwrap();
    assert_eq!(q.items[0].0, "k4");
    w.faults().unwrap().clear();
    assert_eq!(keys(&*w, 100).1, 1);
}

#[test]
fn the_uploads_have_pages_too() {
    let w = world();
    let b = w.blobs().unwrap();
    w.faults().unwrap().set_list_page(2).unwrap();
    for k in ["b", "a", "a", "c/d", "c"] {
        b.upload_begin(k).unwrap();
    }
    let (mut got, mut after) = (Vec::new(), None);
    loop {
        let p = b.uploads(after.as_deref(), 100).unwrap();
        assert!(p.items.len() <= 2);
        for (k, u) in p.items {
            got.push(k);
            // The token of an upload that is gone still works.
            b.upload_abort(&u).unwrap();
        }
        after = p.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(got, ["a", "a", "b", "c", "c/d"]);
}

#[test]
fn a_rule_counts_down_and_clear_ends_all() {
    let w = world();
    let (b, f) = (w.blobs().unwrap(), w.faults().unwrap());
    b.put("a", b"1", PutCond::Always).unwrap();
    let r = inject(&*w, Space::Blob, "head", Fault::Transient, (2, 2));
    let got: Vec<bool> = (0..6).map(|_| b.head("a").is_ok()).collect();
    assert_eq!(got, [true, true, false, false, true, true]);
    assert_eq!(f.fired(r), 2);
    let r2 = inject(&*w, Space::Blob, "head", Fault::TimedOut, (0, 9));
    assert_ne!(r, r2);
    fails(b.head("a"), ErrorKind::TimedOut);
    let (steps, seen) = (f.steps(), f.ops_seen());
    f.clear();
    b.head("a").unwrap();
    assert_eq!((f.fired(r), f.fired(r2)), (2, 1), "the counts stay");
    assert_eq!(f.steps(), steps);
    assert_eq!(f.ops_seen().len(), seen.len());
}

#[test]
fn a_call_that_a_fault_stops_is_one_step() {
    let w = world();
    let (b, f) = (w.blobs().unwrap(), w.faults().unwrap());
    let r = inject(&*w, Space::Blob, "put", Fault::Transient, (0, 5));
    fails(b.put("a", b"1", PutCond::Always), ErrorKind::Transient);
    assert_eq!(f.steps(), 1);
    assert_eq!(f.ops_seen(), [(Space::Blob, "put", 1)]);
    // The armed crash comes before a rule.
    f.crash_at_step(Some(1));
    fails(b.put("a", b"1", PutCond::Always), ErrorKind::Crashed);
    assert_eq!(f.fired(r), 1);
    w.crash();
    fails(b.put("a", b"1", PutCond::Always), ErrorKind::Transient);
}

#[test]
fn no_space_transient_and_timed_out_change_nothing() {
    for (fault, kind) in [
        (Fault::NoSpace, ErrorKind::NoSpace),
        (Fault::Transient, ErrorKind::Transient),
        (Fault::TimedOut, ErrorKind::TimedOut),
    ] {
        let w = world();
        let rules = [
            next(&*w, Space::Blob, "put", fault),
            next(&*w, Space::Ref, "cas", fault),
            next(&*w, Space::Log, "append", fault),
        ];
        let b = w.blobs().unwrap();
        fails(b.put("a", b"1", PutCond::Always), kind);
        fails(w.refs().unwrap().cas("r", None, b"1"), kind);
        fails(w.log().unwrap().append(b"1"), kind);
        assert_eq!(rules.map(|r| fired(&*w, r)), [1; 3]);
        assert!(b.head("a").unwrap().is_none());
        assert!(w.refs().unwrap().get("r").unwrap().is_none());
        assert_eq!(w.log().unwrap().append(b"1").unwrap(), Lsn(0));
    }
}

#[test]
fn a_corrupt_read_flips_one_byte_of_the_result_only() {
    let w = world();
    let (b, r, l) = (w.blobs().unwrap(), w.refs().unwrap(), w.log().unwrap());
    let data = [5u8; 64];
    b.put("a", &data, PutCond::Always).unwrap();
    r.cas("r", None, &data).unwrap();
    l.append(&data).unwrap();
    let wrong = |got: &[u8]| got.iter().zip(&data).filter(|(a, b)| a != b).count();
    let read_log = || {
        let mut out = Vec::new();
        let mut f = |_, rec: &[u8]| {
            out = rec.to_vec();
            Ok(true)
        };
        l.read(Lsn(0), &mut f).unwrap();
        out
    };
    let rules = [
        next(&*w, Space::Blob, "get_range", Fault::CorruptRead),
        next(&*w, Space::Ref, "get", Fault::CorruptRead),
        next(&*w, Space::Log, "read", Fault::CorruptRead),
    ];
    // A read of no byte cannot be wrong and does not use the rule up.
    assert_eq!(b.get_range("a", 64, &mut [0; 4]).unwrap(), 0);
    let mut buf = [0; 64];
    b.get_range("a", 0, &mut buf).unwrap();
    assert_eq!(wrong(&buf), 1);
    assert_eq!(wrong(&r.get("r").unwrap().unwrap().0), 1);
    assert_eq!(wrong(&read_log()), 1);
    assert_eq!(rules.map(|r| fired(&*w, r)), [1; 3]);
    assert_eq!(blob(&*w, "a"), data);
    assert_eq!(r.get("r").unwrap().unwrap().0, data);
    assert_eq!(read_log(), data);
}

#[test]
fn a_list_skips_and_repeats() {
    let w = world();
    let b = w.blobs().unwrap();
    let want = put_ten(&*w);
    for limit in [1, 2, 4, 100] {
        let r = next(&*w, Space::Blob, "list", Fault::ListSkips);
        let got = keys(&*w, limit).0;
        assert_eq!(fired(&*w, r), 1);
        assert!(got.len() < 10 && got.iter().all(|k| want.contains(k)));
        assert!(got.is_sorted());
    }
    for limit in [2, 4, 100] {
        let r = next(&*w, Space::Blob, "list", Fault::ListRepeats);
        let mut got = keys(&*w, limit).0;
        assert_eq!(fired(&*w, r), 1);
        assert!(got.len() > 10);
        got.dedup();
        assert_eq!(got, want);
    }
    for limit in 2..5 {
        next(&*w, Space::Blob, "list", Fault::ListRepeats);
        assert!(b.list("", None, limit).unwrap().items.len() <= limit);
    }
}

#[test]
fn inject_takes_only_a_fault_with_a_meaning() {
    let w = world();
    let f = w.faults().unwrap();
    for (space, op, fault) in [
        (Space::Blob, "head", Fault::TornWrite),
        (Space::Blob, "get_range", Fault::NoSpace),
        (Space::Blob, "no_such_op", Fault::Transient),
        (Space::Log, "append", Fault::LostResponse),
        (Space::Ref, "cas", Fault::TornWrite),
        (Space::Kv, "list", Fault::ListSkips),
        (Space::Device, "submit", Fault::Transient),
    ] {
        let rule = FaultRule {
            space,
            op,
            fault,
            skip: 0,
            times: 1,
        };
        fails(f.inject(rule), ErrorKind::Unsupported);
    }
    assert!(f.supports(Space::Blob, Fault::TornWrite));
    assert!(f.supports(Space::Log, Fault::SyncFails));
    assert!(!f.supports(Space::Ref, Fault::TornWrite));
    assert!(!f.supports(Space::Log, Fault::LostResponse));
    assert!(!f.supports(Space::Kv, Fault::ListSkips), "there is none");
}

#[test]
fn the_meter_counts_uploads_and_conditional_puts() {
    let w = world();
    let b = w.blobs().unwrap();
    let u = b.upload_begin("k").unwrap();
    let v = b.upload_part(&u, 1, b"12345").unwrap();
    b.uploads(None, 1).unwrap();
    b.upload_complete(&u, &[(1, v)], PutCond::IfAbsent).unwrap();
    next(&*w, Space::Blob, "put", Fault::Transient);
    fails(b.put("a", b"123", PutCond::IfAbsent), ErrorKind::Transient);
    let m = w.meter().snapshot();
    assert_eq!(m[names::REQ_UPLOAD], 4);
    assert_eq!(m[names::REQ_CAS], 1, "a request that fails is a request");
    assert_eq!(m[names::WRITE_BYTES], 5);
    assert_eq!(m[names::MAX_CALL_BYTES], 5);
}

/// A store that keeps what was flushed: the state now and the durable one.
#[derive(Default)]
struct Kv(Mutex<[BTreeMap<Vec<u8>, Vec<u8>>; 2]>);

impl KvSpace for Kv {
    fn info(&self) -> KvInfo {
        KvInfo {
            max_key_bytes: 16,
            max_value_bytes: 99,
            max_keys: 99,
        }
    }
    fn store(&self, key: &[u8], value: &[u8], _cond: KvCond) -> Result<()> {
        self.0.lock().unwrap()[0].insert(key.to_vec(), value.to_vec());
        Ok(())
    }
    fn retrieve(&self, key: &[u8], buf: &mut [u8]) -> Result<u64> {
        let s = self.0.lock().unwrap();
        let v = &s[0][key];
        let n = v.len().min(buf.len());
        buf[..n].copy_from_slice(&v[..n]);
        Ok(v.len() as u64)
    }
    fn exist(&self, key: &[u8]) -> Result<bool> {
        Ok(self.0.lock().unwrap()[0].contains_key(key))
    }
    fn delete(&self, key: &[u8]) -> Result<()> {
        self.0.lock().unwrap()[0].remove(key);
        Ok(())
    }
    fn list(&self, _start: Option<&[u8]>, max: usize) -> Result<Vec<Vec<u8>>> {
        let s = self.0.lock().unwrap();
        Ok(s[0].keys().take(max).cloned().collect())
    }
    fn flush(&self) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        s[1] = s[0].clone();
        Ok(())
    }
    fn power_loss(&self) {
        let mut s = self.0.lock().unwrap();
        s[0] = s[1].clone();
    }
}

#[test]
fn the_switches_reach_the_key_value_store() {
    let store: Arc<dyn KvSpace> = Arc::new(Kv::default());
    let w: Arc<dyn World> = FaultWorld::new(spec(CrashModel::AckDurable), None, Some(store));
    let (kv, f) = (w.kv().unwrap(), w.faults().unwrap());
    let data = [5u8; 8];
    kv.store(b"a", &data, KvCond::Always).unwrap();
    kv.flush().unwrap();
    kv.store(b"b", &data, KvCond::Always).unwrap();
    assert_eq!(f.steps(), 3);

    let r = next(&*w, Space::Kv, "list", Fault::ListSkips);
    assert!(kv.list(None, 9).unwrap().len() < 2);
    assert_eq!(fired(&*w, r), 1);
    let r = next(&*w, Space::Kv, "list", Fault::ListRepeats);
    let got = kv.list(None, 2).unwrap();
    assert_eq!(got, [b"a", b"a"], "at most `max` keys, and one twice");
    assert_eq!(fired(&*w, r), 1);

    // Only the bytes of the value can be wrong.
    kv.store(b"s", b"\x05\x05", KvCond::Always).unwrap();
    next(&*w, Space::Kv, "retrieve", Fault::CorruptRead);
    let mut buf = [5; 8];
    assert_eq!(kv.retrieve(b"s", &mut buf).unwrap(), 2);
    assert_eq!(buf[2..], data[2..]);
    assert_ne!(buf[..2], data[..2]);

    next(&*w, Space::Kv, "store", Fault::LostResponse);
    fails(kv.store(b"c", &data, KvCond::Always), ErrorKind::Ambiguous);
    assert!(kv.exist(b"c").unwrap());
    next(&*w, Space::Kv, "store", Fault::NoSpace);
    fails(kv.store(b"d", &data, KvCond::Always), ErrorKind::NoSpace);
    assert!(!kv.exist(b"d").unwrap());

    f.crash_at_step(Some(f.steps()));
    fails(kv.delete(b"a"), ErrorKind::Crashed);
    fails(kv.exist(b"a"), ErrorKind::Crashed);
    w.crash();
    assert!(kv.exist(b"a").unwrap() && !kv.exist(b"b").unwrap());
}
