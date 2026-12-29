//! The suite again, with very small sizes. So the small scale reaches the code
//! of large stores: index runs and their merges, pins that spill, many packs,
//! streams with more than one pack.
//!
//! `bounded_memory` is not here. It would move 64 MiB through packs of some
//! KiB.

mod common;

use common::{DirWorld, Dirs};
use lab_conformance::Property;
use lab_proto_b::{ProtoB, Sizes};

const TINY: ProtoB = ProtoB {
    sizes: Sizes {
        pack_bytes: 2 << 10,
        index_entries: 5,
        pin_entries: 3,
        part_bytes: 8 << 20,
        stream_pack_bytes: 100 << 10,
        small_stream: 20 << 10,
    },
};

const SLOW: [&str; 2] = ["bounded_memory", "gc_parked_writer"];

#[test]
fn whole_suite_with_tiny_sizes() {
    common::run(TINY, common::world, |p| !SLOW.contains(&p.name));
}

/// A world with no local space, as the S3 world. The scratch files are then in
/// a real directory.
fn in_a_directory(name: &str, wanted: impl Fn(&Property) -> bool) {
    let dirs = Dirs::new(name);
    let world = move |spec: &_| DirWorld::over(common::world(spec), dirs.next());
    common::run(TINY, world, wanted);
}

#[test]
fn some_properties_with_scratch_in_a_directory() {
    let some = [
        "round_trip_dedup",
        "list_pages",
        "fencing",
        "sweep_tolerance",
    ];
    in_a_directory("some", |p| some.contains(&p.name));
}

#[test]
#[cfg(feature = "extended-tests")]
fn whole_suite_with_scratch_in_a_directory() {
    in_a_directory("all", |p| !SLOW.contains(&p.name));
}

/// A GC waits 2 s at each call that can park the writer.
#[test]
#[cfg(feature = "extended-tests")]
fn gc_parked_writer_with_tiny_sizes() {
    common::run(TINY, common::world, |p| p.name == "gc_parked_writer");
}
