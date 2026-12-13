//! The in-memory shared backend: the conformance run and its fault switches.
//!
//! Each switch has a test that asserts the effect and `fired(switch) > 0`, and
//! that the same call works when the switch is off.

use std::sync::Arc;
use std::time::{Duration, Instant};
use storage::conformance::{shared, snap_objects, test_key};
use storage::mem_shared::{MemShared, Switch};
use storage::{ErrorKind, PackName, SharedPacks, Space, Values};

fn name(num: u64, len: usize) -> PackName {
    PackName {
        key: test_key(num, &[]),
        len: len as u64,
    }
}

/// A pack of `len` bytes that is the number `num`.
fn put(m: &MemShared, num: u64, len: usize) -> PackName {
    let n = name(num, len);
    m.write(n, &vec![num as u8; len]).unwrap();
    n
}

fn packs(m: &MemShared) -> Vec<PackName> {
    let mut out = Vec::new();
    m.each(&mut |l| {
        out.push(l.name);
        Ok(())
    })
    .unwrap();
    out
}

fn kind<T: std::fmt::Debug>(r: storage::Result<T>) -> ErrorKind {
    r.unwrap_err().kind
}

fn read(m: &MemShared, n: PackName) -> storage::Result<usize> {
    m.read(n, 0, &mut [0; 4])
}

/// Waits until a count reaches `n`; the hold is a real wait.
fn wait_for(count: impl Fn() -> usize, n: usize) {
    let end = Instant::now() + Duration::from_secs(5);
    while count() != n {
        assert!(Instant::now() < end, "the call did not reach the hold");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn mem_shared_passes_the_shared_conformance() {
    // One store, many handles, as the conformance run wants.
    let m = Arc::new(MemShared::new());
    shared(&|| (m.clone(), m.clone()), true);
}

/// A map of keys can hold no name of another form, so `stray` does nothing.
#[test]
fn mem_shared_passes_the_snapshot_object_conformance() {
    let dir = tempfile::tempdir().unwrap();
    snap_objects(&MemShared::new(), dir.path(), &|| {});
}

#[test]
fn space_left_fails_a_pack_write_and_writes_nothing() {
    let m = MemShared::new();
    m.set_space_left(Some(10));
    let a = put(&m, 1, 8);
    let b = name(2, 4);
    assert_eq!(kind(m.write(b, &[2; 4])), ErrorKind::NoSpace);
    assert_eq!(m.fired(Switch::SpaceLeft), 1);
    assert_eq!(packs(&m), [a]);
    assert_eq!(kind(read(&m, b)), ErrorKind::NotFound);
    m.set_space_left(None);
    m.write(b, &[2; 4]).unwrap();
    assert_eq!(packs(&m), [a, b]);
    assert_eq!(m.fired(Switch::SpaceLeft), 1);
}

#[test]
fn fail_reads_fails_every_pack_read() {
    let m = MemShared::new();
    let a = put(&m, 1, 8);
    m.fail_reads(true);
    for _ in 0..3 {
        assert_eq!(kind(read(&m, a)), ErrorKind::Io);
    }
    assert_eq!(m.fired(Switch::FailReads), 3);
    m.fail_reads(false);
    assert_eq!(read(&m, a).unwrap(), 4);
    assert_eq!(m.fired(Switch::FailReads), 3);
}

#[test]
fn fail_reads_after_lets_n_reads_pass_then_fails_until_cleared() {
    let m = MemShared::new();
    let a = put(&m, 1, 8);
    m.fail_reads_after(2);
    assert_eq!(read(&m, a).unwrap(), 4);
    assert_eq!(read(&m, a).unwrap(), 4);
    assert_eq!(m.fired(Switch::FailReadsAfter), 0);
    for _ in 0..2 {
        assert_eq!(kind(read(&m, a)), ErrorKind::Io);
    }
    assert_eq!(m.fired(Switch::FailReadsAfter), 2);
    m.clear_fail_reads_after();
    assert_eq!(read(&m, a).unwrap(), 4);
    assert_eq!(m.fired(Switch::FailReadsAfter), 2);
}

#[test]
fn fail_read_once_after_fails_one_read_then_reads_work() {
    let m = MemShared::new();
    let a = put(&m, 1, 8);
    m.fail_read_once_after(1);
    assert_eq!(read(&m, a).unwrap(), 4);
    assert_eq!(kind(read(&m, a)), ErrorKind::Io);
    assert_eq!(m.fired(Switch::FailReadOnce), 1);
    assert_eq!(read(&m, a).unwrap(), 4);
    assert_eq!(m.fired(Switch::FailReadOnce), 1);
    // It fired, so there is nothing left to take.
    assert_eq!(m.take_fail_read_once_after(), None);
    m.fail_read_once_after(5);
    assert_eq!(read(&m, a).unwrap(), 4);
    assert_eq!(m.take_fail_read_once_after(), Some(4));
    assert_eq!(read(&m, a).unwrap(), 4);
    assert_eq!(m.fired(Switch::FailReadOnce), 1);
}

#[test]
fn fail_writes_makes_no_pack_appear() {
    let m = MemShared::new();
    m.fail_writes(true);
    let a = name(1, 8);
    assert_eq!(kind(m.write(a, &[1; 8])), ErrorKind::Io);
    assert_eq!(m.fired(Switch::FailWrites), 1);
    assert_eq!(packs(&m), []);
    assert_eq!(kind(read(&m, a)), ErrorKind::NotFound);
    m.fail_writes(false);
    m.write(a, &[1; 8]).unwrap();
    assert_eq!(packs(&m), [a]);
    assert_eq!(m.fired(Switch::FailWrites), 1);
}

#[test]
fn fail_next_writes_fails_the_next_n_writes() {
    let m = MemShared::new();
    m.fail_next_writes(2);
    for num in 1..=2 {
        assert_eq!(kind(m.write(name(num, 1), &[1])), ErrorKind::Io);
    }
    assert_eq!(m.fired(Switch::FailWrites), 2);
    assert_eq!(packs(&m), []);
    let c = put(&m, 3, 1);
    assert_eq!(packs(&m), [c]);
    assert_eq!(m.fired(Switch::FailWrites), 2);
}

#[test]
fn fail_write_after_skips_then_fails() {
    let m = MemShared::new();
    m.fail_write_after(1);
    let a = put(&m, 1, 1);
    assert_eq!(m.fired(Switch::FailWrites), 0);
    assert_eq!(kind(m.write(name(2, 1), &[2])), ErrorKind::Io);
    assert_eq!(m.fired(Switch::FailWrites), 1);
    // It fails once only.
    let c = put(&m, 3, 1);
    assert_eq!(packs(&m), [a, c]);
    assert_eq!(m.fired(Switch::FailWrites), 1);
}

/// A swap that works: the version of `key`.
fn first(m: &MemShared) -> storage::Version {
    m.swap(Space::Branch, "b", None, b"one").unwrap()
}

#[test]
fn fail_next_swaps_keeps_the_old_value() {
    let m = MemShared::new();
    let v1 = first(&m);
    m.fail_next_swaps(1);
    assert_eq!(
        kind(m.swap(Space::Branch, "b", Some(&v1), b"two")),
        ErrorKind::Io
    );
    assert_eq!(m.fired(Switch::FailSwaps), 1);
    assert_eq!(
        m.get(Space::Branch, "b").unwrap(),
        Some((b"one".to_vec(), v1.clone()))
    );
    let v2 = m.swap(Space::Branch, "b", Some(&v1), b"two").unwrap();
    assert_ne!(v1, v2);
    assert_eq!(m.fired(Switch::FailSwaps), 1);
}

#[test]
fn fail_swap_after_skips_then_fails() {
    let m = MemShared::new();
    m.fail_swap_after(1);
    let v1 = first(&m);
    assert_eq!(m.fired(Switch::FailSwaps), 0);
    let bad = m.swap(Space::Branch, "b", Some(&v1), b"two");
    assert_eq!(kind(bad), ErrorKind::Io);
    assert_eq!(m.fired(Switch::FailSwaps), 1);
    assert_eq!(m.get(Space::Branch, "b").unwrap().unwrap().1, v1);
    m.swap(Space::Branch, "b", Some(&v1), b"two").unwrap();
    assert_eq!(m.fired(Switch::FailSwaps), 1);
}

#[test]
fn hold_writes_parks_pack_writes_until_released() {
    let m = Arc::new(MemShared::new());
    let a = put(&m, 1, 4);
    let b = name(2, 4);
    m.hold_writes(true);
    let t = std::thread::spawn({
        let m = m.clone();
        move || m.write(b, &[2; 4])
    });
    wait_for(|| m.held_writes(), 1);
    assert_eq!(m.fired(Switch::HoldWrites), 1);
    // Other kinds of call pass, and the pack is not there yet.
    assert_eq!(read(&m, a).unwrap(), 4);
    first(&m);
    assert_eq!(packs(&m), [a]);
    m.hold_writes(false);
    t.join().unwrap().unwrap();
    assert_eq!(m.held_writes(), 0);
    assert_eq!(packs(&m), [a, b]);
    // With no hold a write does not wait.
    put(&m, 3, 4);
    assert_eq!(m.fired(Switch::HoldWrites), 1);
}

/// With no cap, the end of the hold or a crash ends a held call.
#[test]
fn hold_with_no_cap_ends_only_at_release_or_crash() {
    let m = Arc::new(MemShared::new());
    let a = put(&m, 1, 4);
    m.hold_with_no_cap(true);
    m.hold_writes(true);
    let write = |n| {
        let m = m.clone();
        std::thread::spawn(move || m.write(name(n, 4), &[n as u8; 4]))
    };
    let t = write(2);
    wait_for(|| m.held_writes(), 1);
    m.hold_writes(false);
    t.join().unwrap().unwrap();
    assert_eq!(packs(&m), [a, name(2, 4)]);
    // A crash also ends a held call with no cap.
    m.hold_writes(true);
    let t = write(3);
    wait_for(|| m.held_writes(), 1);
    m.crash();
    assert_eq!(kind(t.join().unwrap()), ErrorKind::Io);
    assert_eq!(m.held_writes(), 0);
    m.hold_writes(false);
    m.hold_with_no_cap(false);
    assert_eq!(packs(&m), [a, name(2, 4)]);
}

#[test]
fn hold_swaps_parks_swaps_until_released() {
    let m = Arc::new(MemShared::new());
    m.hold_swaps(true);
    let t = std::thread::spawn({
        let m = m.clone();
        move || m.swap(Space::Branch, "b", None, b"one")
    });
    wait_for(|| m.held_swaps(), 1);
    assert_eq!(m.fired(Switch::HoldSwaps), 1);
    // Other kinds of call pass, and the value is not there yet.
    let a = put(&m, 1, 4);
    assert_eq!(read(&m, a).unwrap(), 4);
    assert_eq!(m.get(Space::Branch, "b").unwrap(), None);
    m.hold_swaps(false);
    let v = t.join().unwrap().unwrap();
    assert_eq!(m.held_swaps(), 0);
    assert_eq!(m.get(Space::Branch, "b").unwrap().unwrap().1, v);
    m.swap(Space::Branch, "c", None, b"x").unwrap();
    assert_eq!(m.fired(Switch::HoldSwaps), 1);
}

#[test]
fn hold_reads_parks_pack_reads_until_released() {
    let m = Arc::new(MemShared::new());
    let a = put(&m, 1, 4);
    m.hold_reads(true);
    let t = std::thread::spawn({
        let m = m.clone();
        move || read(&m, a)
    });
    wait_for(|| m.held_reads(), 1);
    assert_eq!(m.fired(Switch::HoldReads), 1);
    // Other kinds of call pass.
    let b = put(&m, 2, 4);
    first(&m);
    assert_eq!(packs(&m), [a, b]);
    m.hold_reads(false);
    assert_eq!(t.join().unwrap().unwrap(), 4);
    assert_eq!(m.held_reads(), 0);
    assert_eq!(read(&m, b).unwrap(), 4);
    assert_eq!(m.fired(Switch::HoldReads), 1);
}

#[test]
fn fail_removes_keeps_every_pack() {
    let m = MemShared::new();
    let all = [put(&m, 1, 1), put(&m, 2, 1)];
    m.fail_removes(true);
    assert_eq!(kind(SharedPacks::remove(&m, &all)), ErrorKind::Io);
    assert_eq!(m.fired(Switch::FailRemoves), 1);
    assert_eq!(packs(&m), all);
    m.fail_removes(false);
    SharedPacks::remove(&m, &all[..1]).unwrap();
    assert_eq!(packs(&m), all[1..]);
    assert_eq!(m.fired(Switch::FailRemoves), 1);
}

#[test]
fn crash_drops_writes_in_flight_and_keeps_written_packs() {
    let m = Arc::new(MemShared::new());
    let a = put(&m, 1, 4);
    let v1 = first(&m);
    m.hold_writes(true);
    m.hold_swaps(true);
    let write = std::thread::spawn({
        let m = m.clone();
        move || m.write(name(2, 4), &[2; 4])
    });
    let swap = std::thread::spawn({
        let m = m.clone();
        move || m.swap(Space::Branch, "b", Some(&v1), b"two")
    });
    wait_for(|| m.held_writes(), 1);
    wait_for(|| m.held_swaps(), 1);
    m.crash();
    assert_eq!(m.fired(Switch::Crash), 1);
    assert_eq!(kind(write.join().unwrap()), ErrorKind::Io);
    assert_eq!(kind(swap.join().unwrap()), ErrorKind::Io);
    assert_eq!((m.held_writes(), m.held_swaps()), (0, 0));
    m.hold_writes(false);
    m.hold_swaps(false);
    // What finished stays; what was in flight is gone.
    assert_eq!(packs(&m), [a]);
    assert_eq!(m.get(Space::Branch, "b").unwrap().unwrap().0, b"one");
    // The store works after the crash.
    put(&m, 3, 4);
    assert_eq!(packs(&m).len(), 2);
}

#[test]
fn damage_changes_one_byte_and_counts() {
    let m = MemShared::new();
    let a = put(&m, 7, 4);
    m.damage(a, 2);
    assert_eq!(m.fired(Switch::Damage), 1);
    let mut b = [0; 4];
    assert_eq!(m.read(a, 0, &mut b).unwrap(), 4);
    assert_eq!(b, [7, 7, 7 ^ 0xff, 7]);
}
