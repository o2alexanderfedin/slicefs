//! The conformance suite over this design, in the fault world with both
//! device mocks: with the normal sizes, and with very small ones. Then each
//! put fills packs, the index is in scratch files, and a GC writes many packs.
//!
//! bounded_memory runs first and alone, so the peak RSS that it reads is its
//! own. It has its meaning with the normal sizes only.
//!
//! The two tests are in one file, so that they run at the same time: both wait
//! long for the syncs that the suite holds.
//!
//! `PROTO_C_ONLY=name` runs one property of the first test.

pub mod common;

use common::{Line, passed, property, small, suite};
use lab_proto_c::Tuning;
use std::sync::OnceLock;

const FIRST: &str = "bounded_memory";

fn first() -> &'static [Line] {
    static LINES: OnceLock<Vec<Line>> = OnceLock::new();
    LINES.get_or_init(|| property(Tuning::default(), FIRST))
}

#[test]
fn whole_suite() {
    let only = std::env::var("PROTO_C_ONLY").ok();
    let want = |name: &str| only.as_ref().is_none_or(|o| o == name);
    let mut lines = Vec::new();
    if want(FIRST) {
        lines.extend_from_slice(first());
    }
    lines.extend(suite(Tuning::default(), &want));
    let lines = passed(&lines);
    assert!(only.is_some() || lines == 54);
}

#[test]
fn suite_with_small_sizes() {
    // It must not start beside the first one.
    first();
    assert_eq!(passed(&suite(small(), &|_| true)), 52);
}
