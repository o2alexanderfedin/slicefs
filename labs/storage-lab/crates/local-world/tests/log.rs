//! The log: positions, drops, a torn tail, damage.

pub mod common;

use common::{TempWorld, fails, records};
use lab_facade::*;
use std::fs;
use std::path::{Path, PathBuf};

/// The bytes of the header of a record.
const HEAD: u64 = 40;

fn segments(log: &Path) -> Vec<PathBuf> {
    let mut all: Vec<_> = fs::read_dir(log)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| !p.ends_with("floor"))
        .collect();
    all.sort();
    all
}

/// Changes the bytes of the first segment.
fn edit(f: impl FnOnce(&mut Vec<u8>)) -> impl FnOnce(PathBuf) {
    |spaces| {
        let seg = &segments(&spaces.join("log"))[0];
        let mut data = fs::read(seg).unwrap();
        f(&mut data);
        fs::write(seg, data).unwrap();
    }
}

#[track_caller]
fn corrupt(w: TempWorld, hand: impl FnOnce(PathBuf)) {
    match w.reopen(hand) {
        Ok(_) => panic!("the open worked"),
        Err(e) => assert_eq!(e.kind, ErrorKind::Corrupt),
    }
}

fn rec(i: u64) -> Vec<u8> {
    let mut r = i.to_le_bytes().to_vec();
    r.resize(8 + (i as usize * 37) % 500, i as u8);
    r
}

fn fill(l: &dyn LogSpace, from: u64, to: u64) {
    for i in from..to {
        assert_eq!(l.append(&rec(i)).unwrap(), Lsn(i));
    }
}

fn want(from: u64, to: u64) -> Vec<(u64, Vec<u8>)> {
    (from..to).map(|i| (i, rec(i))).collect()
}

/// Where the first record starts, and where each of the records ends.
fn layout(n: u64) -> (u64, Vec<u64>) {
    let w = TempWorld::unsynced();
    let ends = (0..n).map(|i| {
        fill(w.log(), i, i + 1);
        fs::metadata(&segments(&w.part("log"))[0]).unwrap().len()
    });
    let ends: Vec<u64> = ends.collect();
    (ends[0] - HEAD - rec(0).len() as u64, ends)
}

#[test]
fn records_come_back_in_order_from_any_position() {
    let w = TempWorld::new();
    let l = w.log();
    assert_eq!(records(l, 0).unwrap(), []);
    l.sync().unwrap();
    fill(l, 0, 100);
    for from in [0, 1, 50, 99, 100, 200, u64::MAX] {
        assert_eq!(records(l, from).unwrap(), want(from, 100));
    }
    l.sync().unwrap();
    let w = w.reopen(|_| {}).unwrap();
    assert_eq!(records(w.log(), 3).unwrap(), want(3, 100));
    fill(w.log(), 100, 110);
    assert_eq!(records(w.log(), 0).unwrap(), want(0, 110));
    // An empty record is a record.
    assert_eq!(w.log().append(b"").unwrap(), Lsn(110));
    assert_eq!(records(w.log(), 110).unwrap(), [(110, vec![])]);
}

#[test]
fn the_reader_may_stop_and_may_call_the_log() {
    let w = TempWorld::new();
    let l = w.log();
    fill(l, 0, 5);
    let mut n = 0;
    l.read(Lsn(0), &mut |at, _| {
        n += 1;
        Ok(at != Lsn(2))
    })
    .unwrap();
    assert_eq!(n, 3);
    // It sees what it appends, and nothing that it drops.
    let mut seen = Vec::new();
    l.read(Lsn(0), &mut |at, d| {
        assert_eq!(d, rec(at.0));
        seen.push(at.0);
        if at == Lsn(0) {
            fill(l, 5, 7);
            l.sync()?;
            l.drop_before(Lsn(4))?;
        }
        Ok(true)
    })
    .unwrap();
    assert_eq!(seen, [0, 4, 5, 6]);
    let e = l.read(Lsn(0), &mut |_, _| {
        Err(StoreError::new(ErrorKind::NoSpace, "f"))
    });
    fails(e, ErrorKind::NoSpace);
}

#[test]
fn a_drop_is_kept_and_positions_never_go_back() {
    let w = TempWorld::new();
    let l = w.log();
    fill(l, 0, 10);
    l.drop_before(Lsn(4)).unwrap();
    l.drop_before(Lsn(2)).unwrap();
    assert_eq!(records(l, 0).unwrap(), want(4, 10));
    let w = w.reopen(|_| {}).unwrap();
    let l = w.log();
    assert_eq!(records(l, 0).unwrap(), want(4, 10));
    // Past the end.
    l.drop_before(Lsn(50)).unwrap();
    assert_eq!(records(l, 0).unwrap(), []);
    assert_eq!(segments(&w.part("log")).len(), 0);
    let w = w.reopen(|_| {}).unwrap();
    let l = w.log();
    l.sync().unwrap();
    fill(l, 50, 55);
    l.drop_before(Lsn(55)).unwrap();
    assert_eq!(records(l, 0).unwrap(), []);
    let w = w.reopen(|_| {}).unwrap();
    fill(w.log(), 55, 57);
    assert_eq!(records(w.log(), 0).unwrap(), want(55, 57));
}

/// A crash can lose the records that a durable drop covers.
#[test]
fn a_drop_holds_when_the_dropped_records_are_lost() {
    let (_, ends) = layout(4);
    let w = TempWorld::new();
    fill(w.log(), 0, 8);
    w.log().drop_before(Lsn(6)).unwrap();
    let cut = ends[3] as usize - 1;
    let w = w.reopen(edit(|d| d.truncate(cut))).unwrap();
    assert_eq!(records(w.log(), 0).unwrap(), []);
    fill(w.log(), 6, 9);
    let w = w.reopen(|_| {}).unwrap();
    assert_eq!(records(w.log(), 0).unwrap(), want(6, 9));
}

#[test]
fn full_segments_go_when_they_are_dropped() {
    let w = TempWorld::unsynced();
    let l = w.log();
    let big = |i: u64| vec![i as u8; 1 << 20];
    for i in 0..40 {
        assert_eq!(l.append(&big(i)).unwrap(), Lsn(i));
    }
    let before = segments(&w.part("log")).len();
    assert!(before >= 4);
    let w = w.reopen(|_| {}).unwrap();
    let l = w.log();
    let all = records(l, 0).unwrap();
    assert_eq!(all.len(), 40);
    for ((at, r), i) in all.iter().zip(0..) {
        assert!(*at == i && *r == big(i));
    }
    l.drop_before(Lsn(20)).unwrap();
    assert!(segments(&w.part("log")).len() < before);
    let at: Vec<u64> = records(l, 0).unwrap().iter().map(|(at, _)| *at).collect();
    assert!(at.iter().copied().eq(20..40));
    // A segment that is lost is not an empty log.
    corrupt(w, |s| {
        fs::remove_file(&segments(&s.join("log"))[0]).unwrap()
    });
}

#[test]
fn a_lost_segment_in_the_middle_is_corrupt_and_not_a_gap() {
    let w = TempWorld::unsynced();
    for i in 0..30 {
        w.log().append(&vec![i; 1 << 20]).unwrap();
    }
    let w = w
        .reopen(|s| fs::remove_file(&segments(&s.join("log"))[1]).unwrap())
        .unwrap();
    fails(records(w.log(), 0), ErrorKind::Corrupt);
}

#[test]
fn a_torn_tail_is_cut() {
    const N: u64 = 4;
    let (start, ends) = layout(N);
    // Each length is a world, so not all of them.
    let near = |cut: &u64| ends.iter().any(|e| cut.abs_diff(*e) < 3);
    let cuts = start..=ends[N as usize - 1];
    for cut in cuts.filter(|c| near(c) || (c - start) % 9 == 0) {
        let w = TempWorld::unsynced();
        fill(w.log(), 0, N);
        let w = w.reopen(edit(|d| d.truncate(cut as usize))).unwrap();
        let whole = ends.iter().filter(|e| **e <= cut).count() as u64;
        assert_eq!(records(w.log(), 0).unwrap(), want(0, whole), "cut {cut}");
        // The log goes on after the cut.
        fill(w.log(), whole, N + 2);
        let w = w.reopen(|_| {}).unwrap();
        assert_eq!(records(w.log(), 0).unwrap(), want(0, N + 2), "cut {cut}");
    }
}

/// A crash can keep later pages, lose earlier ones, and leave zeros.
#[test]
fn a_hole_in_the_records_with_no_sync_is_a_torn_tail() {
    let (_, ends) = layout(6);
    let w = TempWorld::unsynced();
    fill(w.log(), 0, 3);
    w.log().sync().unwrap();
    fill(w.log(), 3, 6);
    let hole = edit(|d| {
        d[ends[3] as usize..ends[4] as usize].fill(0);
        d.extend([0; 5000]);
    });
    let w = w.reopen(hole).unwrap();
    assert_eq!(records(w.log(), 0).unwrap(), want(0, 4));
    fill(w.log(), 4, 8);
    let w = w.reopen(|_| {}).unwrap();
    assert_eq!(records(w.log(), 0).unwrap(), want(0, 8));
}

/// The records after a hole must not come back behind new ones.
#[test]
fn a_cut_tail_stays_away() {
    let w = TempWorld::unsynced();
    for text in [b"a", b"b", b"c"] {
        w.log().append(text).unwrap();
    }
    let size = HEAD as usize + 1;
    let hole = edit(move |d| {
        let end = d.len();
        d[end - 2 * size..end - size].fill(0);
    });
    let w = w.reopen(hole).unwrap();
    // It has the size of the one that the hole took.
    assert_eq!(w.log().append(b"B").unwrap(), Lsn(1));
    let w = w.reopen(|_| {}).unwrap();
    let got = [(0, b"a".to_vec()), (1, b"B".to_vec())];
    assert_eq!(records(w.log(), 0).unwrap(), got);
}

#[test]
fn damage_of_a_synced_record_is_corrupt_and_not_a_torn_tail() {
    let (start, ends) = layout(6);
    // In the start of the segment, in the headers and in the payloads.
    for at in [
        0,
        20,
        start,
        start + 5,
        start + 36,
        ends[1] + 44,
        ends[2] - 1,
    ] {
        let w = TempWorld::unsynced();
        fill(w.log(), 0, 4);
        w.log().sync().unwrap();
        fill(w.log(), 4, 6);
        corrupt(w, edit(|d| d[at as usize] ^= 1));
    }
}

/// The later record is far away, so the search must go on over its buffer.
#[test]
fn damage_before_a_long_record_is_found() {
    for len in [60_000, 65_470, 65_536, 70_000, 200_001] {
        let (start, _) = layout(1);
        let w = TempWorld::unsynced();
        w.log().append(&vec![5; len]).unwrap();
        w.log().sync().unwrap();
        w.log().append(b"later").unwrap();
        corrupt(w, edit(|d| d[start as usize + 4] ^= 1));
    }
}

#[test]
fn a_record_that_holds_a_copy_of_a_log_is_only_a_record() {
    let w = TempWorld::unsynced();
    let l = w.log();
    fill(l, 0, 3);
    l.sync().unwrap();
    fill(l, 3, 4);
    let copy = {
        let other = TempWorld::unsynced();
        fill(other.log(), 0, 9);
        other.log().sync().unwrap();
        fill(other.log(), 9, 20);
        fs::read(&segments(&other.part("log"))[0]).unwrap()
    };
    l.append(&copy).unwrap();
    let tear = edit(|d| {
        d.pop();
    });
    let w = w.reopen(tear).unwrap();
    assert_eq!(records(w.log(), 0).unwrap(), want(0, 4));
}

#[test]
fn a_damaged_floor_is_corrupt() {
    for damaged in [&b"short"[..], &[0; 16]] {
        let w = TempWorld::unsynced();
        fill(w.log(), 0, 4);
        w.log().drop_before(Lsn(2)).unwrap();
        corrupt(w, |s| fs::write(s.join("log/floor"), damaged).unwrap());
    }
}

#[test]
fn a_record_that_is_too_long_is_refused() {
    let w = TempWorld::unsynced();
    let big = vec![0; (64 << 20) + 1];
    fails(w.log().append(&big), ErrorKind::Unsupported);
    assert_eq!(w.log().append(&big[1..]).unwrap(), Lsn(0));
    assert!(records(w.log(), 0).unwrap()[0].1 == big[1..]);
}

#[test]
fn threads_append_sync_read_and_drop_at_one_time() {
    let w = TempWorld::unsynced();
    let l = w.log();
    std::thread::scope(|t| {
        for _ in 0..4 {
            t.spawn(|| {
                for _ in 0..200 {
                    let at = l.append(&[1; 20_000]).unwrap();
                    l.sync().unwrap();
                    l.drop_before(Lsn(at.0.saturating_sub(300))).unwrap();
                }
            });
        }
        t.spawn(|| {
            for _ in 0..20 {
                let got = records(l, 0).unwrap();
                assert!(got.is_sorted_by(|a, b| a.0 < b.0));
            }
        });
    });
    let got = records(l, 0).unwrap();
    assert_eq!(got.last().unwrap().0, 799);
    assert!(got.is_sorted_by(|a, b| a.0 + 1 == b.0));
}
