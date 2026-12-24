//! The world against a real emulator. `scripts/emulator.sh start <server>`
//! starts the server and prints the variables to set. Without
//! `S3_LANE_ENDPOINT` these tests fail; they never pass without a server.

pub mod common;

use common::{check_stub, check_world};

fn endpoint() -> String {
    std::env::var("S3_LANE_ENDPOINT").expect("S3_LANE_ENDPOINT is set")
}

/// Every call of the world: put, conditions, range, list, refs, uploads.
#[test]
#[ignore = "needs an S3 emulator: see LONG-TESTS.md of the lab"]
fn s3_world_smoke() {
    check_world(&endpoint());
}

/// The property `root_after_objects`, with the stub.
#[test]
#[ignore = "needs an S3 emulator: see LONG-TESTS.md of the lab"]
fn stub_root_after_objects_on_s3() {
    check_stub(&endpoint());
}
