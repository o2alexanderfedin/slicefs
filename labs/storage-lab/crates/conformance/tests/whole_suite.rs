//! The stub passes every property in the fault world.

mod common;

use common::{lab, property};
use lab_conformance::{Backend, Outcome, all};
use lab_stub::StubBug;

/// One test per property, and the list of their names.
macro_rules! passes {
    ($($name:ident)*) => {
        $(#[test]
        fn $name() {
            let lab = lab(StubBug::None);
            let p = property(stringify!($name));
            for model in lab.models(&p) {
                let got = (p.run)(&lab, model);
                assert_eq!(got, Outcome::Pass, "{model:?}");
            }
        })*
        const NAMES: &[&str] = &[$(stringify!($name)),*];
    };
}

passes! {
    round_trip_dedup
    root_after_objects
    torn_writes
    fsync_promise
    head_cas_race
    ambiguous_outcome
    epoch_replay
    gc_pin
    gc_parked_writer
    removed_object_reads
    list_pages
    fault_matrix
    batch_equivalence
    sweep_tolerance
    fencing
    abandoned_uploads
}

#[test]
fn each_property_has_a_test_and_a_rule() {
    let names: Vec<&str> = all().iter().map(|p| p.name).collect();
    assert_eq!(names, NAMES);
    assert!(all().iter().all(|p| !p.rule.is_empty()));
    assert!(
        all()
            .iter()
            .all(|p| p.backends.contains(&Backend::FaultWorld))
    );
}

/// Prints one line per property and crash model. A line that is not Pass
/// fails, so a NotRun is never a pass.
#[test]
fn whole_suite() {
    let lab = lab(StubBug::None);
    let mut bad = Vec::new();
    let mut lines = 0;
    for p in all() {
        for model in lab.models(&p) {
            let got = (p.run)(&lab, model);
            let line = format!("{} FaultWorld {model:?} {got:?}", p.name);
            println!("{line}");
            lines += 1;
            if got != Outcome::Pass {
                bad.push(line);
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    let wanted: usize = all().iter().map(|p| p.models.len()).sum();
    assert_eq!(lines, wanted);
}
