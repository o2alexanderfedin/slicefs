//! The conformance suite on prototype B, in the fault world with both device
//! mocks, at the small scale.
//!
//! This file has one test, so the peak RSS that `bounded_memory` reads is the
//! one of the suite. `all()` gives `bounded_memory` first.

pub mod common;

use lab_proto_b::ProtoB;

#[test]
fn whole_suite() {
    common::run(ProtoB::default(), common::world, |_| true);
}
