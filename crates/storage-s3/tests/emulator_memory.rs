//! INT-07 on a real S3 server. This file has one test, so no other test
//! changes the memory of the process.

mod common;

use common::{config, handle};
use storage_s3::S3Store;

const MIB: u64 = 1 << 20;

#[test]
#[ignore = "needs an S3 server"]
fn bounded_memory() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let c = config(
        &var("S3_LANE_ENDPOINT"),
        &var("S3_LANE_ACCESS_KEY"),
        &var("S3_LANE_SECRET_KEY"),
    );
    S3Store::connect(c.clone())
        .unwrap()
        .create_bucket()
        .unwrap();
    let (p, _) = handle(&c);
    // The allocator of macOS keeps freed blocks, 130 to 250 MiB at any size of
    // the pack (512, 1024 and 2048 MiB). On Linux the process grows by 11 MiB.
    let most = if cfg!(target_os = "linux") { 64 } else { 384 };
    storage::conformance::bounded_memory(&*p, 1024 * MIB, 8 << 20, most * MIB);
}
