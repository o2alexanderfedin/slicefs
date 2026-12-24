//! The properties of the suite that apply to a local file system, on the stub
//! over this world. `crash()` does nothing on real storage. So the crash
//! parts of the properties only show that the world goes on as it is.
//!
//! The tests of each commit use a world that does not sync: the real syncs
//! take some minutes, and a property cannot see them. `with_real_syncs` is the
//! same run by hand with them.

pub mod common;

use common::{TempWorld, lab, property};
use lab_conformance::{Backend, Outcome, Property, all};
use lab_facade::CrashModel;
use lab_stub::StubBug;

fn run(name: &str, bug: StubBug) -> Outcome {
    let lab = lab(bug, TempWorld::unsynced);
    let p = property(name);
    assert!(p.backends.contains(&Backend::LocalFs));
    assert_eq!(lab.models(&p), [CrashModel::DirtyWindow]);
    (p.run)(&lab, CrashModel::DirtyWindow)
}

/// One test per property, and the list of their names.
macro_rules! passes {
    ($($name:ident)*) => {
        $(#[test]
        fn $name() {
            assert_eq!(run(stringify!($name), StubBug::None), Outcome::Pass);
        })*
        const NAMES: &[&str] = &[$(stringify!($name)),*];
    };
}

passes! {
    round_trip_dedup
    root_after_objects
    fsync_promise
    head_cas_race
    epoch_replay
    gc_pin
    gc_parked_writer
    removed_object_reads
    list_pages
    batch_equivalence
    fencing
    old_writer
    two_openers
    calls_at_once
    stale_reads
}

/// The properties whose rule does not name a local file system. They need
/// faults, a device or S3 uploads. They do not count here in any way.
const ELSEWHERE: &[&str] = &[
    "torn_writes",
    "ambiguous_outcome",
    "fault_matrix",
    "sweep_tolerance",
    "offload_equivalence",
    "offload_refusal",
    "abandoned_uploads",
    "two_hosts",
    "killed_process",
    "failed_sync",
    "damaged_store",
    "conditional_faults",
];

#[test]
fn every_property_is_in_one_list() {
    let (here, elsewhere): (Vec<_>, Vec<_>) = all()
        .into_iter()
        .partition(|p| p.backends.contains(&Backend::LocalFs));
    let names = |l: &[Property]| l.iter().map(|p| p.name).collect::<Vec<_>>();
    // bounded_memory has a test file of its own.
    let mut here = names(&here);
    here.retain(|n| *n != "bounded_memory");
    assert_eq!(here, NAMES);
    assert_eq!(names(&elsewhere), ELSEWHERE);
}

/// Two of them need no fault, so their cases run on a directory too and can
/// pass. Their rule does not name a local file system, so a pass here does not
/// count.
const RUNS_ALL_THE_SAME: &[&str] = &["two_hosts", "killed_process"];

/// What they say when they run here all the same.
#[test]
fn a_property_of_another_backend_is_never_a_pass() {
    let lab = lab(StubBug::None, TempWorld::unsynced);
    for name in ELSEWHERE {
        let got = (property(name).run)(&lab, CrashModel::DirtyWindow);
        println!("{name} LocalFs {got:?}");
        if !RUNS_ALL_THE_SAME.contains(name) {
            assert_ne!(got, Outcome::Pass, "{name}");
        }
    }
}

/// A property that cannot fail here shows nothing. The other bugs of the stub
/// need a crash.
#[test]
fn the_bugs_that_need_no_crash_are_found() {
    for (name, bug) in [
        ("round_trip_dedup", StubBug::DoubleStore),
        ("head_cas_race", StubBug::CasIgnoresVersion),
        ("gc_pin", StubBug::GcIgnoresTouched),
        ("removed_object_reads", StubBug::ReaderGivesWrongBytes),
        ("list_pages", StubBug::ScanLosesLastOfPage),
        ("batch_equivalence", StubBug::BatchDropsLast),
        ("fencing", StubBug::EpochNotChecked),
    ] {
        let got = run(name, bug);
        assert!(matches!(got, Outcome::Fail(_)), "{name}: {got:?}");
    }
}

#[test]
#[ignore = "long: many real syncs"]
fn with_real_syncs() {
    let lab = lab(StubBug::None, TempWorld::new);
    let mut bad = Vec::new();
    for name in [&["bounded_memory"], NAMES].concat() {
        let got = (property(name).run)(&lab, CrashModel::DirtyWindow);
        println!("{name} LocalFs DirtyWindow {got:?}");
        if got != Outcome::Pass {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}
