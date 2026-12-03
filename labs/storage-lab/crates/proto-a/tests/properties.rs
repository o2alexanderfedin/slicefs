//! One test per property and place. The official result is the one of
//! `auto`: local files under DirtyWindow, blobs under AckDurable. The other
//! two run each backend under both crash models.

mod common;

use common::run;
use lab_conformance::{Outcome, all};
use lab_proto_a::Place;

/// Local files have no wrong list and no upload, and a barrier on blobs that
/// are durable at once makes no sync that can fail. So these properties do not
/// run there. That is never a pass.
fn cannot_run(name: &str, place: Place, model: &str) -> bool {
    let local = place == Place::Local || (place == Place::Auto && model == "DirtyWindow");
    match name {
        "sweep_tolerance" | "abandoned_uploads" => local,
        "failed_sync" => !local && model == "AckDurable",
        _ => false,
    }
}

/// The pairs that `auto` never uses. Two hosts cannot share local files. And
/// blobs that are not durable at once are not written again after a failed
/// sync: on S3 there is no such sync.
fn known_fail(name: &str, place: Place, model: &str) -> bool {
    match (place, model) {
        (Place::Local, "AckDurable") => {
            ["old_writer", "two_openers", "two_hosts"].contains(&name)
        }
        (Place::Remote, "DirtyWindow") => name == "failed_sync",
        _ => false,
    }
}

fn check(name: &str, place: Place) {
    for (model, got) in run(name, place) {
        if known_fail(name, place, &model) {
            assert!(matches!(got, Outcome::Fail(_)), "{model}: {got:?}");
        } else if cannot_run(name, place, &model) {
            assert!(matches!(got, Outcome::NotRun(_)), "{model}: {got:?}");
        } else {
            assert_eq!(got, Outcome::Pass, "{model}");
        }
    }
}

macro_rules! passes {
    ($($name:ident)*) => {
        mod auto {
            $(#[test]
            fn $name() {
                super::check(stringify!($name), super::Place::Auto);
            })*
        }
        mod local {
            $(#[test]
            fn $name() {
                super::check(stringify!($name), super::Place::Local);
            })*
        }
        mod remote {
            $(#[test]
            fn $name() {
                super::check(stringify!($name), super::Place::Remote);
            })*
        }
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
fn each_property_has_a_test() {
    let names: Vec<&str> = all().iter().map(|p| p.name).collect();
    // bounded_memory has a test file of its own.
    assert_eq!(names, [&["bounded_memory"], NAMES].concat());
}
