//! The peak RSS is of the whole process, so this file has one test.

mod common;

use lab_conformance::Outcome;

#[test]
fn bounded_memory() {
    for (model, got) in common::run("bounded_memory") {
        assert_eq!(got, Outcome::Pass, "{model}");
    }
}
