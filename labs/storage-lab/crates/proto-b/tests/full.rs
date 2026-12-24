//! Gate G2 at its full scale: 1 GiB written, 256 MiB read. By hand only.

pub mod common;

use lab_conformance::Scale;
use lab_proto_b::ProtoB;

#[test]
#[ignore = "1 GiB, by hand"]
fn bounded_memory_1gib() {
    common::run_at(Scale::Full, ProtoB::default(), common::world, |p| {
        p.name == "bounded_memory"
    });
}
