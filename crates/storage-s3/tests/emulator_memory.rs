//! INT-07 on a real S3 server. This file has one test, so no other test
//! changes the memory of the process.

mod common;

use common::{config, handle};
use storage_s3::S3Store;

const MIB: usize = 1 << 20;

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
    storage::conformance::bounded_memory(
        &*p,
        std::env::var("SZ").map_or(1024, |v| v.parse().unwrap()) * MIB as u64,
        8 * MIB,
        128 * MIB as u64,
    );
}
