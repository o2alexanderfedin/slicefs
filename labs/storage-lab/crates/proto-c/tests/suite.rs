//! The conformance suite over this design, in the fault world with both
//! device mocks.
//!
//! This file has one test, so the peak RSS that bounded_memory reads is the
//! one of the suite. `all()` gives bounded_memory first.
//!
//! `PROTO_C_ONLY=name` runs one property.

mod common;

use common::lab;
use lab_conformance::{Outcome, all};
use lab_proto_c::Tuning;

#[test]
fn whole_suite() {
    let only = std::env::var("PROTO_C_ONLY").ok();
    let lab = lab(Tuning::default());
    let mut bad = Vec::new();
    for p in all() {
        if only.as_ref().is_some_and(|o| o != p.name) {
            continue;
        }
        for model in lab.models(&p) {
            let start = std::time::Instant::now();
            let got = (p.run)(&lab, model);
            let took = start.elapsed().as_secs_f32();
            let line = format!("{} FaultWorld {model:?} {got:?}", p.name);
            println!("{line} ({took:.1} s)");
            if got != Outcome::Pass {
                bad.push(line);
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
