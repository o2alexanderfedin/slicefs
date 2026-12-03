//! The suite again, with very small sizes. So the small scale reaches the code
//! of large stores: index runs and their merges, pins that spill, many packs,
//! streams with more than one pack.
//!
//! `bounded_memory` is not here. It would move 64 MiB through packs of some
//! KiB.

mod common;

use lab_proto_b::{ProtoB, Sizes};

#[test]
fn whole_suite_with_tiny_sizes() {
    let sizes = Sizes {
        pack_bytes: 2 << 10,
        index_entries: 5,
        pin_entries: 3,
        part_bytes: 8 << 20,
        stream_pack_bytes: 100 << 10,
        small_stream: 20 << 10,
    };
    common::run(ProtoB { sizes }, |p| p.name != "bounded_memory");
}
