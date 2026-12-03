//! Tests against a real emulator. `scripts/emulator.sh` starts the server and
//! sets the variables. Without `S3_LANE_ENDPOINT` these tests fail; they never
//! pass without a server.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use s3_lane::race::{run_race, Pattern, PatternCheck, RaceConfig};
use s3_lane::{Endpoint, LaneError, PutOutcome, S3Lane};

const MIB: u64 = 1024 * 1024;

fn lane() -> S3Lane {
    let lane = S3Lane::connect(&Endpoint::from_env().unwrap()).unwrap();
    lane.ensure_bucket().unwrap();
    lane
}

/// A prefix that no earlier run used.
fn new_prefix(name: &str) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    format!("{name}-{}-{}", now.as_nanos(), std::process::id())
}

fn setting(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Ok(v) => v.parse().unwrap_or_else(|_| panic!("{name}={v}")),
        Err(_) => default,
    }
}

/// One thread, one pass over every call of the client.
#[test]
#[ignore = "needs an S3 emulator: scripts/emulator.sh smoke <server>"]
fn smoke() {
    let lane = lane();
    let dir = new_prefix("smoke");
    let key = format!("{dir}/a");
    let len = 3 * MIB + 5;

    let PutOutcome::Stored { etag } = lane.create(&key, len, &mut Pattern::new(1)).unwrap() else {
        panic!("first create lost");
    };
    let got = lane
        .get_range(&key, 0, len, &mut PatternCheck::new(1))
        .unwrap();
    assert_eq!(
        (got.etag, got.bytes, got.object_len),
        (etag.clone(), len, len)
    );

    // A second create loses, with a small body and with the body of the race.
    for body_len in [10, 40 * MIB] {
        let put = lane.create(&key, body_len, &mut Pattern::new(2)).unwrap();
        assert_eq!(put, PutOutcome::PreconditionFailed, "{body_len} bytes");
    }

    // If-Match: the right ETag wins one time, then it is old.
    let put = lane
        .replace(&key, &etag, len, &mut Pattern::new(3))
        .unwrap();
    assert!(matches!(put, PutOutcome::Stored { .. }));
    let put = lane.replace(&key, &etag, 10, &mut Pattern::new(4)).unwrap();
    assert_eq!(put, PutOutcome::PreconditionFailed);
    lane.get_range(&key, 0, len, &mut PatternCheck::new(3))
        .unwrap();

    // A range in the middle, and a range that goes past the end.
    let mut whole = Vec::new();
    lane.get_range(&key, 0, len, &mut whole).unwrap();
    let mut part = Vec::new();
    let got = lane.get_range(&key, MIB, 1000, &mut part).unwrap();
    assert_eq!((got.bytes, got.object_len), (1000, len));
    assert!(part == whole[MIB as usize..][..1000]);
    let mut tail = Vec::new();
    lane.get_range(&key, len - 5, 100, &mut tail).unwrap();
    assert!(tail == whole[len as usize - 5..]);

    // Three keys in pages of two.
    for name in ["b", "c"] {
        let put = lane
            .create(&format!("{dir}/{name}"), 8, &mut Pattern::new(5))
            .unwrap();
        assert!(matches!(put, PutOutcome::Stored { .. }));
    }
    let keys = || {
        let mut keys = Vec::new();
        lane.list(&format!("{dir}/"), 2, &mut |k| keys.push(k.to_string()))
            .unwrap();
        keys
    };
    assert_eq!(keys(), ["a", "b", "c"].map(|n| format!("{dir}/{n}")));
    for key in keys() {
        lane.delete(&key).unwrap();
    }
    assert!(keys().is_empty());
    match lane.get_range(&key, 0, 1, &mut Vec::new()) {
        Err(LaneError::Status { code: 404, .. }) => {}
        other => panic!("{other:?}"),
    }
}

/// The gate for the choice of the emulator. Many rounds with small bodies, then
/// some rounds with large bodies. With a large body, a server that checks the
/// key first and writes later lets several threads win.
#[test]
#[ignore = "long; needs an S3 emulator: scripts/emulator.sh race <server>"]
fn create_race() {
    let lane = lane();
    for (name, cfg) in [
        (
            "small",
            RaceConfig {
                rounds: setting("S3_LANE_ROUNDS", 1000),
                threads: setting("S3_LANE_THREADS", 16),
                body_len: setting("S3_LANE_BODY", 4096),
            },
        ),
        (
            "large",
            RaceConfig {
                rounds: setting("S3_LANE_LARGE_ROUNDS", 20),
                threads: setting("S3_LANE_LARGE_THREADS", 8),
                body_len: setting("S3_LANE_LARGE_BODY", 40 * MIB),
            },
        ),
    ] {
        let start = Instant::now();
        let result = run_race(&lane, &new_prefix(name), cfg);
        println!("{name}: {cfg:?} {:?} -> {result:?}", start.elapsed());
        if let Err(fault) = result {
            panic!("{name} race failed: {fault}");
        }
    }
}
