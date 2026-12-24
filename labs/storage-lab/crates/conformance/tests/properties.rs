//! One test per property: the stub passes it under each crash model of its
//! rule.

pub mod common;

use common::{lab, property};
use lab_conformance::{Outcome, all};
use lab_stub::StubBug;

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
    offload_equivalence
    offload_refusal
    fencing
    abandoned_uploads
    old_writer
    two_openers
    two_hosts
    killed_process
    failed_sync
    calls_at_once
    damaged_store
    stale_reads
    conditional_faults
}

#[test]
fn each_property_has_a_test_and_a_rule() {
    let names: Vec<&str> = all().iter().map(|p| p.name).collect();
    // bounded_memory has a test file of its own.
    assert_eq!(names, [&["bounded_memory"], NAMES].concat());
    assert!(all().iter().all(|p| !p.rule.is_empty()));
}
