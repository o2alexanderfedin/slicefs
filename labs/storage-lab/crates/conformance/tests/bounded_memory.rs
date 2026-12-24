//! Bounded memory. The peak RSS is of the whole process, so this file has only
//! this test and its long form, and each runs alone.

pub mod common;

use common::property;
use lab_conformance::{Lab, Outcome, Scale};
use lab_facade::CrashModel;
use lab_stub::StubBug;

fn run(scale: Scale) {
    let lab = Lab {
        scale,
        ..common::lab(StubBug::None)
    };
    let got = (property("bounded_memory").run)(&lab, CrashModel::AckDurable);
    assert_eq!(got, Outcome::Pass);
}

#[test]
fn bounded_memory_64mib() {
    run(Scale::Small);
}

#[test]
#[ignore = "long: see LONG-TESTS.md"]
fn bounded_memory_1gib() {
    run(Scale::Full);
}
