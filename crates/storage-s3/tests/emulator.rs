//! The conformance tests on a real S3 server. `scripts/s3-emulator.sh` starts
//! one and runs them. The variables are S3_LANE_ENDPOINT, S3_LANE_ACCESS_KEY
//! and S3_LANE_SECRET_KEY.

mod common;

use common::{config, handle, shared};
use storage::conformance as c;
use storage_s3::{S3Config, S3Store};

fn server() -> S3Config {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let c = config(
        &var("S3_LANE_ENDPOINT"),
        &var("S3_LANE_ACCESS_KEY"),
        &var("S3_LANE_SECRET_KEY"),
    );
    let s = S3Store::connect(c.clone()).unwrap();
    s.create_bucket().unwrap();
    s.create_bucket().unwrap();
    c
}

#[test]
#[ignore = "needs an S3 server"]
fn store() {
    let dir = tempfile::tempdir().unwrap();
    let s = server();
    c::store(&|| handle(&s), dir.path(), 3);
}

#[test]
#[ignore = "needs an S3 server"]
fn root_create_race() {
    let mut s = server();
    let prefix = s.prefix.clone();
    for round in 0..20 {
        s.prefix = format!("{prefix}-{round}");
        c::root_create_race(&|| handle(&s));
    }
}

/// One page has the most items of S3, so the limits of the server count too.
#[test]
#[ignore = "needs an S3 server"]
fn full_pages() {
    let mut s = server();
    s.page = 1000;
    let (p, _) = handle(&s);
    c::pages(&*p, &[1001]);
}

#[test]
#[ignore = "needs an S3 server"]
fn shared_store() {
    let s = server();
    // RustFS 1.0.7 refuses a delete with If-Match also when it holds.
    let conditional = std::env::var("S3_LANE_COND_DELETE").as_deref() != Ok("no");
    c::shared(&|| shared(&s), conditional);
}
