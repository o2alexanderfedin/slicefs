//! Local files.

pub mod common;

use common::{TempWorld, fails};
use lab_facade::*;
use std::fs;

fn all(l: &dyn LocalSpace, name: &str) -> Vec<u8> {
    let len = l.len(name).unwrap() as usize;
    let mut buf = vec![0xaa; len + 1];
    assert_eq!(l.read_at(name, 0, &mut buf).unwrap(), len);
    buf.truncate(len);
    buf
}

#[test]
fn files_are_written_cut_and_grown() {
    let w = TempWorld::new();
    let l = w.local();
    l.create("a").unwrap();
    fails(l.create("a"), ErrorKind::AlreadyExists);
    l.write_at("a", 0, b"0123456789").unwrap();
    l.write_at("a", 12, b"end").unwrap();
    assert_eq!(all(l, "a"), b"0123456789\0\0end");
    l.set_len("a", 4).unwrap();
    l.set_len("a", 6).unwrap();
    assert_eq!(all(l, "a"), b"0123\0\0");
    l.sync("a").unwrap();
    l.sync_dir().unwrap();
    let mut buf = [1; 3];
    assert_eq!(l.read_at("a", 5, &mut buf).unwrap(), 1);
    assert_eq!(l.read_at("a", 6, &mut buf).unwrap(), 0);
    assert_eq!(l.read_at("a", u64::MAX, &mut buf).unwrap(), 0);
    fails(l.write_at("a", u64::MAX, b"1"), ErrorKind::Io);
    fails(l.write_at("a", i64::MAX as u64, b"1"), ErrorKind::Io);
    l.write_at("a", 100, b"").unwrap();
    assert_eq!(l.len("a").unwrap(), 6);
    let w = w.reopen(|_| {}).unwrap();
    assert_eq!(all(w.local(), "a"), b"0123\0\0");
    // The file is only its bytes.
    assert_eq!(fs::read(w.part("local").join("ka")).unwrap(), b"0123\0\0");
}

#[test]
fn a_missing_file_is_not_found() {
    let w = TempWorld::new();
    let l = w.local();
    let long = "x".repeat(300);
    for n in ["a", "../lock", long.as_str()] {
        let nf = ErrorKind::NotFound;
        fails(l.write_at(n, 0, b"1"), nf);
        fails(l.write_at(n, 0, b""), nf);
        fails(l.read_at(n, 0, &mut [0]), nf);
        fails(l.len(n), nf);
        fails(l.set_len(n, 1), nf);
        fails(l.sync(n), nf);
        fails(l.rename(n, "b"), nf);
        fails(l.remove(n), nf);
        fails(l.punch(n, 0, 1), nf);
    }
    fails(l.create(&long), ErrorKind::Unsupported);
    l.create("a").unwrap();
    fails(l.rename("a", &long), ErrorKind::Unsupported);
    assert_eq!(l.list("", None, 10).unwrap().items, ["a"]);
}

#[test]
fn a_rename_replaces_and_a_removal_removes() {
    let w = TempWorld::new();
    let l = w.local();
    for n in ["a", "b"] {
        l.create(n).unwrap();
        l.write_at(n, 0, n.as_bytes()).unwrap();
    }
    l.rename("a", "b").unwrap();
    assert_eq!(all(l, "b"), b"a");
    fails(l.len("a"), ErrorKind::NotFound);
    l.rename("b", "b").unwrap();
    l.write_at("b", 1, b"!").unwrap();
    assert_eq!(all(l, "b"), b"a!");
    l.sync_dir().unwrap();
    l.create("a").unwrap();
    assert_eq!(all(l, "a"), b"");
    l.remove("b").unwrap();
    fails(l.remove("b"), ErrorKind::NotFound);
    fails(l.len("b"), ErrorKind::NotFound);
    let w = w.reopen(|_| {}).unwrap();
    let l = w.local();
    assert_eq!(l.list("", None, 10).unwrap().items, ["a"]);
    // The target is open, the source is not.
    l.create("c").unwrap();
    l.write_at("c", 0, b"new").unwrap();
    l.sync("c").unwrap();
    let w = w.reopen(|_| {}).unwrap();
    let l = w.local();
    assert_eq!(all(l, "a"), b"");
    l.rename("c", "a").unwrap();
    assert_eq!(all(l, "a"), b"new");
}

#[test]
fn hostile_names_and_pages() {
    let w = TempWorld::unsynced();
    let l = w.local();
    let mut names = vec!["../x", "..", "", "a/b", "A", "a", "\0", "\u{ff}", "a.b"];
    for n in &names {
        l.create(n).unwrap();
        l.write_at(n, 0, n.as_bytes()).unwrap();
    }
    names.sort_unstable();
    let (mut got, mut after) = (Vec::new(), None);
    loop {
        let p = l.list("", after.as_deref(), 2).unwrap();
        got.extend(p.items);
        after = p.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(got, names);
    assert_eq!(l.list("a", None, 10).unwrap().items, ["a", "a.b", "a/b"]);
    for n in &names {
        assert_eq!(all(l, n), n.as_bytes());
    }
    assert_eq!(fs::read_dir(w.dir.path()).unwrap().count(), 1);
}

#[test]
fn a_punched_range_reads_as_zeros_and_frees_blocks() {
    use std::os::unix::fs::MetadataExt;
    let w = TempWorld::new();
    let l = w.local();
    l.create("a").unwrap();
    let mut want = vec![7; 1 << 20];
    l.write_at("a", 0, &want).unwrap();
    l.sync("a").unwrap();
    let blocks = || fs::metadata(w.part("local").join("ka")).unwrap().blocks();
    let before = blocks();
    for (off, len) in [
        (10, 20),
        (4000, 200),
        (100_001, 500_003),
        (1 << 20, 10),
        ((1 << 20) - 5, u64::MAX),
        (5, 0),
    ] {
        l.punch("a", off, len).unwrap();
        let end = off.saturating_add(len).min(1 << 20);
        if off < end {
            want[off as usize..end as usize].fill(0);
        }
        assert!(all(l, "a") == want, "{off} {len}");
    }
    l.sync("a").unwrap();
    assert!(blocks() < before, "{} {before}", blocks());
}

/// More files than stay open.
#[test]
fn many_files_keep_their_bytes() {
    let w = TempWorld::unsynced();
    let l = w.local();
    let name = |i: usize| format!("f{i}");
    for i in 0..300usize {
        l.create(&name(i)).unwrap();
        l.write_at(&name(i), 0, &i.to_le_bytes()).unwrap();
    }
    std::thread::scope(|t| {
        for k in 0..4 {
            t.spawn(move || {
                for i in (k..300).step_by(4) {
                    l.write_at(&name(i), 8, b"x").unwrap();
                    l.sync(&name(i)).unwrap();
                }
            });
        }
    });
    for i in 0..300usize {
        let want = [&i.to_le_bytes()[..], b"x"].concat();
        assert_eq!(all(l, &name(i)), want);
    }
}
