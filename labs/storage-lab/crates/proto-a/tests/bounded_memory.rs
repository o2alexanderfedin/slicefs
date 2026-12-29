//! The peak RSS is of the whole process, so this file has one test for a
//! commit. The long one runs separately in the extended-tests CI lane.

mod common;

use lab_conformance::Outcome;
#[cfg(feature = "extended-tests")]
use lab_conformance::{Scale, all};
use lab_proto_a::Place;

#[test]
fn bounded_memory() {
    for (model, got) in common::run("bounded_memory", Place::Auto) {
        assert_eq!(got, Outcome::Pass, "{model}");
    }
}

/// Gate G2: 1 GiB. See LONG-TESTS.md.
#[test]
#[cfg(feature = "extended-tests")]
fn bounded_memory_1gib() {
    let mut lab = common::lab(Place::Auto);
    lab.scale = Scale::Full;
    let p = all().into_iter().find(|p| p.name == "bounded_memory");
    let p = p.expect("the property is in the suite");
    for model in lab.models(&p) {
        assert_eq!((p.run)(&lab, model), Outcome::Pass, "{model:?}");
    }
}
