//! Blobs, uploads and refs.

pub mod common;

use common::{TempWorld, blob, fails, list};
use lab_facade::*;
use std::fs;

const MIB: usize = 1 << 20;

#[test]
fn conditions_and_versions_hold_over_a_reopen() {
    let w = TempWorld::new();
    let b = w.blobs();
    let v1 = b.put("a", b"1", PutCond::IfAbsent).unwrap();
    fails(
        b.put("a", b"2", PutCond::IfAbsent),
        ErrorKind::AlreadyExists,
    );
    let v2 = b.put("a", b"2", PutCond::IfMatch(&v1)).unwrap();
    for key in ["a", "z"] {
        fails(
            b.put(key, b"3", PutCond::IfMatch(&v1)),
            ErrorKind::CasConflict,
        );
    }
    assert_eq!(blob(b, "a"), b"2");
    let w = w.reopen(|_| {}).unwrap();
    let b = w.blobs();
    assert_eq!(b.head("a").unwrap(), Some((1, v2.clone())));
    // The same bytes again are a new version.
    b.delete(&["a"]).unwrap();
    let v3 = b.put("a", b"2", PutCond::IfAbsent).unwrap();
    let v4 = b.put("a", b"2", PutCond::Always).unwrap();
    assert!(v3 != v2 && v3 != v1 && v4 != v3);
}

#[test]
fn ranges_and_missing_blobs() {
    let w = TempWorld::new();
    let b = w.blobs();
    b.put("a", b"0123456789", PutCond::Always).unwrap();
    b.put("empty", b"", PutCond::Always).unwrap();
    let mut buf = [0xaa; 4];
    assert_eq!(b.get_range("a", 8, &mut buf).unwrap(), 2);
    assert_eq!(buf, *b"89\xaa\xaa");
    for off in [10, 11, u64::MAX] {
        assert_eq!(b.get_range("a", off, &mut buf).unwrap(), 0);
    }
    assert_eq!(b.get_range("empty", 0, &mut buf).unwrap(), 0);
    fails(b.get_range("b", 0, &mut buf), ErrorKind::NotFound);
    assert_eq!(b.head("b").unwrap(), None);
    b.delete(&["b", "a", "a"]).unwrap();
    fails(b.get_range("a", 0, &mut buf), ErrorKind::NotFound);
}

#[test]
fn hostile_keys_are_apart_and_stay_in_the_directory() {
    let w = TempWorld::new();
    let long = "x".repeat(1000);
    let long2 = format!("{}y", "x".repeat(999));
    let mut keys = vec![
        "../x", "..", ".", "", "/abs", "a/b", "a", "A", "a\0b", "\u{ff}", "%2e%2e", "h", "k",
        &long, &long2,
    ];
    for k in &keys {
        w.blobs().put(k, k.as_bytes(), PutCond::IfAbsent).unwrap();
        w.refs().cas(k, None, k.as_bytes()).unwrap();
    }
    let w = w.reopen(|_| {}).unwrap();
    keys.sort_unstable();
    for k in &keys {
        assert_eq!(blob(w.blobs(), k), k.as_bytes());
        assert_eq!(w.refs().get(k).unwrap().unwrap().0, k.as_bytes());
    }
    assert_eq!(list(w.blobs(), "", 4), keys);
    assert_eq!(fs::read_dir(w.dir.path()).unwrap().count(), 1);
    assert_eq!(fs::read_dir(w.part("blobs")).unwrap().count(), keys.len());
    assert_eq!(fs::read_dir(w.part("refs")).unwrap().count(), keys.len());
    w.blobs().delete(&keys).unwrap();
    assert_eq!(list(w.blobs(), "", 4), [""; 0]);

    let too_long = "x".repeat(1025);
    let b = w.blobs();
    fails(
        b.put(&too_long, b"", PutCond::Always),
        ErrorKind::Unsupported,
    );
    fails(b.upload_begin(&too_long), ErrorKind::Unsupported);
    fails(w.refs().cas(&too_long, None, b""), ErrorKind::Unsupported);
    assert_eq!(b.head(&too_long).unwrap(), None);
    b.delete(&[&too_long]).unwrap();
}

#[test]
fn a_list_pages_and_a_token_outlives_its_name() {
    let w = TempWorld::unsynced();
    let b = w.blobs();
    let names: Vec<String> = (0..50).map(|i| format!("a/{i:03}")).collect();
    for k in names.iter().rev().map(String::as_str).chain(["b", "A"]) {
        b.put(k, b"12", PutCond::Always).unwrap();
    }
    for limit in [1, 7, 49, 50, 51] {
        assert_eq!(list(b, "a/", limit), names);
    }
    assert_eq!(list(b, "a/01", 3), names[10..20]);
    assert_eq!(list(b, "c", 3), [""; 0]);
    let page = b.list("a/", None, 2).unwrap();
    assert_eq!(page.items[1], ("a/001".to_string(), 2));
    // Changes between two pages count at once.
    b.delete(&["a/001", "a/003"]).unwrap();
    b.put("a/0025", b"", PutCond::Always).unwrap();
    b.put("a/0000", b"", PutCond::Always).unwrap();
    let page = b.list("a/", page.next.as_deref(), 3).unwrap();
    let got: Vec<&str> = page.items.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(got, ["a/002", "a/0025", "a/004"]);
    assert_eq!(b.list("a/", Some(b"zz"), 3).unwrap().items, []);
    // A file that is not ours is no name.
    fs::write(w.part("blobs").join(".DS_Store"), b"").unwrap();
    let w = w.reopen(|_| {}).unwrap();
    assert_eq!(list(w.blobs(), "", 10).len(), 52);
}

#[test]
fn refs_swap_and_their_versions_never_come_again() {
    let w = TempWorld::new();
    let r = w.refs();
    assert_eq!(r.get("h").unwrap(), None);
    let v1 = r.cas("h", None, b"1").unwrap();
    fails(r.cas("h", None, b"2"), ErrorKind::CasConflict);
    fails(r.cas("other", Some(&v1), b"2"), ErrorKind::CasConflict);
    let v2 = r.cas("h", Some(&v1), b"1").unwrap();
    assert_ne!(v1, v2);
    fails(r.cas("h", Some(&v1), b"2"), ErrorKind::CasConflict);
    r.sync().unwrap();
    let w = w.reopen(|_| {}).unwrap();
    let r = w.refs();
    assert_eq!(r.get("h").unwrap(), Some((b"1".to_vec(), v2.clone())));
    let v3 = r.cas("h", Some(&v2), b"").unwrap();
    assert!(v3 != v1 && v3 != v2);
    assert_eq!(r.get("h").unwrap(), Some((Vec::new(), v3)));
    let big = vec![0; (16 << 20) + 1];
    fails(r.cas("big", None, &big), ErrorKind::Unsupported);
}

#[test]
fn a_damaged_header_is_corrupt() {
    let w = TempWorld::new();
    w.blobs().put("a", b"12345", PutCond::Always).unwrap();
    w.refs().cas("a", None, b"12345").unwrap();
    for dir in ["blobs", "refs"] {
        let path = w.part(dir).join("ka");
        let mut data = fs::read(&path).unwrap();
        data[0] ^= 1;
        fs::write(&path, &data).unwrap();
    }
    fails(w.blobs().head("a"), ErrorKind::Corrupt);
    fails(w.refs().get("a"), ErrorKind::Corrupt);
    fs::write(w.part("blobs").join("ka"), b"LWV1").unwrap();
    fails(w.blobs().get_range("a", 0, &mut [0]), ErrorKind::Corrupt);
}

/// A part of a put that a crash stopped.
#[test]
fn an_open_drops_temporary_files() {
    let w = TempWorld::new();
    let w = w
        .reopen(|s| fs::write(s.join("tmp").join("7"), b"part").unwrap())
        .unwrap();
    assert_eq!(fs::read_dir(w.part("tmp")).unwrap().count(), 0);
    w.blobs().put("a", b"1", PutCond::Always).unwrap();
    fails(
        w.blobs().put("a", b"1", PutCond::IfAbsent),
        ErrorKind::AlreadyExists,
    );
    assert_eq!(fs::read_dir(w.part("tmp")).unwrap().count(), 0);
}

fn part(n: u8, len: usize) -> Vec<u8> {
    vec![n; len]
}

#[test]
fn an_upload_in_order() {
    let w = TempWorld::new();
    let b = w.blobs();
    let u = b.upload_begin("big").unwrap();
    let (p1, p2) = (part(1, 5 * MIB), part(2, 3));
    let v1 = b.upload_part(&u, 1, &p1).unwrap();
    let v2 = b.upload_part(&u, 2, &p2).unwrap();
    assert_eq!(b.head("big").unwrap(), None);
    assert_eq!(list(b, "", 10), [""; 0]);
    let v = b
        .upload_complete(&u, &[(1, v1), (2, v2)], PutCond::IfAbsent)
        .unwrap();
    assert!(blob(b, "big") == [p1, p2].concat());
    assert_eq!(b.head("big").unwrap().unwrap().1, v);
    assert_eq!(list(b, "", 10), ["big"]);
    assert_eq!(b.uploads(None, 10).unwrap().items, []);
    assert_eq!(fs::read_dir(w.part("uploads")).unwrap().count(), 0);
    fails(b.upload_part(&u, 1, b""), ErrorKind::NotFound);
    fails(b.upload_abort(&u), ErrorKind::NotFound);
}

#[test]
fn parts_out_of_order_again_and_copied() {
    let w = TempWorld::new();
    let b = w.blobs();
    b.put("src", &part(9, 6 * MIB), PutCond::Always).unwrap();
    let u = b.upload_begin("big").unwrap();
    let bytes = w.count(names::WRITE_BYTES);
    let v3 = b.upload_part(&u, 3, b"end").unwrap();
    let old = b.upload_part(&u, 1, &part(1, 5 * MIB)).unwrap();
    let v1 = b.upload_part(&u, 1, &part(4, 5 * MIB)).unwrap();
    assert_eq!(w.count(names::WRITE_BYTES) - bytes, 10 * MIB as u64 + 3);
    let five = 5 * MIB as u64;
    let v2 = b.upload_copy_part(&u, 2, "src", 7, five).unwrap();
    assert_eq!(w.count(names::WRITE_BYTES) - bytes, 10 * MIB as u64 + 3);
    fails(
        b.upload_copy_part(&u, 2, "src", 2 * MIB as u64, five),
        ErrorKind::Io,
    );
    fails(b.upload_copy_part(&u, 2, "none", 0, 1), ErrorKind::NotFound);
    let all = [(1, v1.clone()), (2, v2.clone()), (3, v3.clone())];
    let no = |parts: &[(u32, Version)], kind| {
        fails(b.upload_complete(&u, parts, PutCond::Always), kind);
    };
    no(&[], ErrorKind::Unsupported);
    no(&[all[1].clone(), all[0].clone()], ErrorKind::Unsupported);
    no(&[(1, old)], ErrorKind::NotFound);
    no(&[(4, v1.clone())], ErrorKind::NotFound);
    b.put("big", b"old", PutCond::Always).unwrap();
    fails(
        b.upload_complete(&u, &all, PutCond::IfAbsent),
        ErrorKind::AlreadyExists,
    );
    assert_eq!(blob(b, "big"), b"old");
    // The upload stayed.
    b.upload_complete(&u, &all, PutCond::Always).unwrap();
    let want = [part(4, 5 * MIB), part(9, 5 * MIB), b"end".to_vec()].concat();
    assert!(blob(b, "big") == want);
    assert_eq!(fs::read_dir(w.part("uploads")).unwrap().count(), 0);
}

/// The parts are there once, but not in order, or with old bytes after them.
#[test]
fn only_the_parts_of_the_complete_are_in_the_blob() {
    let w = TempWorld::unsynced();
    let b = w.blobs();
    let u = b.upload_begin("swapped").unwrap();
    let v2 = b.upload_part(&u, 2, &part(2, 5 * MIB)).unwrap();
    let v1 = b.upload_part(&u, 1, &part(1, 5 * MIB)).unwrap();
    b.upload_complete(&u, &[(1, v1), (2, v2)], PutCond::Always)
        .unwrap();
    let want = [part(1, 5 * MIB), part(2, 5 * MIB)].concat();
    assert!(blob(b, "swapped") == want);
    let u = b.upload_begin("more").unwrap();
    let v1 = b.upload_part(&u, 1, b"first").unwrap();
    b.upload_part(&u, 2, b"not asked for").unwrap();
    b.upload_complete(&u, &[(1, v1)], PutCond::Always).unwrap();
    assert_eq!(blob(b, "more"), b"first");
}

#[test]
fn the_limits_of_an_upload() {
    let w = TempWorld::unsynced();
    let b = w.blobs();
    let u = b.upload_begin("x").unwrap();
    let max = b.limits().max_parts;
    fails(b.upload_part(&u, 0, b""), ErrorKind::Unsupported);
    fails(b.upload_part(&u, max + 1, b""), ErrorKind::Unsupported);
    let v1 = b.upload_part(&u, 1, b"small").unwrap();
    let v2 = b.upload_part(&u, max, b"small").unwrap();
    fails(
        b.upload_complete(&u, &[(1, v1), (max, v2)], PutCond::Always),
        ErrorKind::Unsupported,
    );
    b.upload_abort(&u).unwrap();
    fails(b.upload_abort(&u), ErrorKind::NotFound);
    let (upper, other) = (u.0.to_uppercase(), format!("{}y", u.0));
    for id in ["", "/", "../../x", "00/x", &upper, &other] {
        let id = UploadId(id.to_string());
        fails(b.upload_part(&id, 1, b""), ErrorKind::NotFound);
    }
    fails(b.uploads(Some(b"../x"), 3), ErrorKind::Unsupported);
}

#[test]
fn a_saved_upload_goes_on_after_a_reopen() {
    let w = TempWorld::new();
    let b = w.blobs();
    let u = b.upload_begin("a/../b").unwrap();
    let v1 = b.upload_part(&u, 1, &part(1, 5 * MIB)).unwrap();
    b.sync().unwrap();
    let v2 = b.upload_part(&u, 2, &part(2, 5 * MIB)).unwrap();
    b.sync().unwrap();
    let lost = b.upload_part(&u, 3, b"lost").unwrap();
    let id = u.0.split('/').next().unwrap().to_string();
    let w = w
        .reopen(|s| {
            // A torn entry at the end of the list.
            let path = s.join("uploads").join(format!("{id}.parts"));
            let mut list = fs::read(&path).unwrap();
            list.extend([7; 20]);
            fs::write(&path, list).unwrap();
            fs::write(s.join("uploads").join("00.parts"), b"").unwrap();
        })
        .unwrap();
    let b = w.blobs();
    let page = b.uploads(None, 10).unwrap();
    assert_eq!(page.items, [("a/../b".to_string(), u.clone())]);
    let one = (1, v1);
    fails(
        b.upload_complete(&u, &[one.clone(), (3, lost)], PutCond::Always),
        ErrorKind::NotFound,
    );
    let v3 = b.upload_part(&u, 3, b"end").unwrap();
    b.sync().unwrap();
    let w = w.reopen(|_| {}).unwrap();
    let b = w.blobs();
    b.upload_complete(&u, &[one, (2, v2), (3, v3)], PutCond::Always)
        .unwrap();
    let want = [part(1, 5 * MIB), part(2, 5 * MIB), b"end".to_vec()].concat();
    assert!(blob(b, "a/../b") == want);
    assert_eq!(fs::read_dir(w.part("uploads")).unwrap().count(), 0);
}

#[test]
fn uploads_are_listed_in_order() {
    let w = TempWorld::unsynced();
    let b = w.blobs();
    let mut want = Vec::new();
    // More than stay in memory.
    for i in 0..40 {
        let key = format!("k{}", i % 5);
        want.push((key.clone(), b.upload_begin(&key).unwrap()));
    }
    want.sort_by(|a, b| (&a.0, &a.1.0).cmp(&(&b.0, &b.1.0)));
    let (mut got, mut after) = (Vec::new(), None);
    loop {
        let p = b.uploads(after.as_deref(), 3).unwrap();
        got.extend(p.items);
        after = p.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(got, want);
    for (key, u) in &got {
        let v = b.upload_part(u, 1, u.0.as_bytes()).unwrap();
        b.upload_complete(u, &[(1, v)], PutCond::Always).unwrap();
        assert_eq!(blob(b, key), u.0.as_bytes());
    }
}

#[test]
fn the_counters() {
    let w = TempWorld::new();
    let (b, r, l, f) = (w.blobs(), w.refs(), w.log(), w.local());
    let v = b.put("a", b"123", PutCond::Always).unwrap();
    b.put("a", b"1234", PutCond::IfMatch(&v)).unwrap();
    b.put("a", b"12345", PutCond::IfAbsent).unwrap_err();
    b.get_range("a", 1, &mut [0; 10]).unwrap();
    b.head("a").unwrap();
    b.list("", None, 1).unwrap();
    b.delete(&["a", "b"]).unwrap();
    let u = b.upload_begin("u").unwrap();
    b.upload_abort(&u).unwrap();
    b.uploads(None, 1).unwrap();
    r.cas("r", None, b"12").unwrap();
    r.get("r").unwrap();
    l.append(b"123456").unwrap();
    l.read(Lsn(0), &mut |_, _| Ok(true)).unwrap();
    f.create("f").unwrap();
    f.write_at("f", 0, b"1").unwrap();
    f.read_at("f", 0, &mut [0; 9]).unwrap();
    b.sync().unwrap();
    r.sync().unwrap();
    l.sync().unwrap();
    f.sync("f").unwrap();
    f.sync_dir().unwrap();
    f.sync("none").unwrap_err();
    for (name, n) in [
        (names::REQ_PUT, 1),
        (names::REQ_CAS, 3),
        (names::REQ_GET, 2),
        (names::REQ_HEAD, 1),
        (names::REQ_LIST, 1),
        (names::REQ_DELETE, 1),
        (names::REQ_UPLOAD, 3),
        (names::WRITE_BYTES, 3 + 4 + 2 + 6 + 1),
        (names::READ_BYTES, 3 + 2 + 6 + 1),
        (names::MAX_CALL_BYTES, 6),
        (names::SYNCS, 6),
    ] {
        assert_eq!(w.count(name), n, "{name}");
    }
    assert!(w.count(lab_local_world::FS_SYNCS) > 6);
    // Each handle has its own counters.
    assert!(w.handle().meter().snapshot().is_empty());
}

#[test]
fn there_are_no_fault_switches() {
    let w = TempWorld::new();
    assert!(w.faults().is_none() && w.device().is_none() && w.kv().is_none());
    assert!(matches!(w.location(), Location::Dir(d) if d == w.dir.path()));
    for s in [Space::Blob, Space::Ref, Space::Log, Space::Local] {
        assert_eq!(w.crash_model(s), CrashModel::DirtyWindow);
    }
    w.blobs().put("a", b"1", PutCond::Always).unwrap();
    w.crash();
    assert_eq!(blob(w.blobs(), "a"), b"1");
}
