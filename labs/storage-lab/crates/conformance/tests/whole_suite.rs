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
            for model in lab.models() {
                let got = (property(stringify!($name)).run)(&lab, model);
                assert_eq!(got, Outcome::Pass, "{model:?}");
            }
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
    removed_object_reads
    list_pages
    batch_equivalence
    fencing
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
        for model in lab.models() {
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
    assert_eq!(lines, 2 * NAMES.len());
}
