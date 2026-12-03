//! One test per property. A test passes only with the outcome Pass under
//! each crash model of the rule.

mod common;

use common::run;
use lab_conformance::{Outcome, all};

macro_rules! passes {
    ($($name:ident)*) => {
        $(#[test]
        fn $name() {
            for (model, got) in run(stringify!($name)) {
                assert_eq!(got, Outcome::Pass, "{model}");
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
    offload_equivalence
    offload_refusal
    fencing
    abandoned_uploads
}

#[test]
fn each_property_has_a_test() {
    let names: Vec<&str> = all().iter().map(|p| p.name).collect();
    // bounded_memory has a test file of its own.
    assert_eq!(names, [&["bounded_memory"], NAMES].concat());
}
