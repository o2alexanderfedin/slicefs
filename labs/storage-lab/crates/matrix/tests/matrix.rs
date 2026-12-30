//! The gate runs the fault world and the real directory with no syncs. The
//! real syncs and S3 are by hand: see `39-MATRIX.md` of Phase 39.
//!
//! A row that is not Pass fails its test, for each candidate in the same way.
//! [`RECORDED`] is the only exception. It is what the matrix gave, and no rule
//! of a candidate: a row that is in it and is not so any more fails too.

use lab_conformance::Outcome;
use lab_matrix::{CANDIDATES, Place, Plan, Row, run, table};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const EXE: &str = env!("CARGO_BIN_EXE_lab-matrix");

/// The rows of the gate that are not Pass. None of them is a pass.
const RECORDED: [&str; 1] = ["proto-a | fault world | sweep_tolerance | DirtyWindow | NotRun"];

fn plan(place: Place, jobs: usize, limit_s: u64) -> Plan {
    Plan {
        place,
        candidates: Vec::new(),
        properties: Vec::new(),
        full: false,
        limit: Duration::from_secs(limit_s),
        jobs,
    }
}

fn rows(plan: &Plan) -> Vec<Row> {
    let rows = run(plan, Path::new(EXE)).unwrap();
    println!("{}", table(&rows));
    rows
}

fn check(plan: &Plan, per_candidate: usize, recorded: &[&str]) {
    let rows = rows(plan);
    assert_eq!(rows.len(), per_candidate * CANDIDATES.len());
    let keys: BTreeSet<String> = rows.iter().map(Row::key).collect();
    assert_eq!(keys.len(), rows.len(), "a row is there twice");
    let not_pass = rows.iter().filter(|r| r.outcome != Outcome::Pass);
    let got: Vec<String> = not_pass.map(Row::key).collect();
    assert_eq!(got, recorded, "the rows that are not Pass");
}

/// 26 properties under both crash models and two under one.
#[test]
fn fault_world() {
    check(&plan(Place::Fault, 4, 240), 54, &RECORDED);
}

#[test]
fn directory_with_no_syncs() {
    check(&plan(Place::LocalNoSync, 4, 240), 16, &[]);
}

#[test]
#[cfg(feature = "extended-tests")]
fn directory_with_real_syncs() {
    // Independent rows use distinct directories and subprocesses. Overlap two
    // of them to avoid serial fsync waits consuming the candidate budget.
    // Keep every case, the 900 s budget and the strict all-Pass assertion.
    check(&plan(Place::Local, 2, 900), 16, &[]);
}

/// It needs `S3_LANE_ENDPOINT`, and fails without it.
#[test]
#[cfg(feature = "live-s3-tests")]
fn s3_server() {
    check(&plan(Place::S3, 1, 1800), 18, &[]);
}

#[test]
fn a_row_with_no_time_or_not_asked_for_is_not_run() {
    let some = Plan {
        candidates: vec!["proto-b".into()],
        properties: vec!["fencing".into()],
        ..plan(Place::LocalNoSync, 1, 0)
    };
    for r in rows(&some) {
        let asked = r.cell.candidate == "proto-b" && r.cell.property == "fencing";
        let want = match asked {
            true => "the time of the candidate was over",
            false => "not asked for",
        };
        let Outcome::NotRun(why) = r.outcome else {
            panic!("{r:?}");
        };
        assert!(why.contains(want), "{why}");
    }
}

/// gc_parked_writer waits for some seconds, so the limit stops it in the
/// middle. The rest of the candidate is then not started.
#[test]
fn a_row_that_takes_too_long_is_stopped_and_not_run() {
    let some = Plan {
        candidates: vec!["proto-a".into()],
        properties: vec!["gc_parked_writer".into()],
        ..plan(Place::Fault, 1, 1)
    };
    let rows = rows(&some);
    let why = |model: &str| {
        let key = format!("proto-a | fault world | gc_parked_writer | {model} | NotRun");
        let row = rows.iter().find(|r| r.key() == key).unwrap();
        format!("{:?}", row.outcome)
    };
    assert!(why("DirtyWindow").contains("stopped:"));
    assert!(why("AckDurable").contains("not started:"));
}

#[test]
fn a_wrong_name_is_an_error_and_no_empty_table() {
    let wrong = |candidate: &str, property: &str| {
        let plan = Plan {
            candidates: vec![candidate.into()],
            properties: vec![property.into()],
            ..plan(Place::LocalNoSync, 1, 10)
        };
        run(&plan, Path::new(EXE)).unwrap_err()
    };
    assert!(wrong("proto-d", "fencing").contains("proto-d"));
    // This property is not one of a real directory.
    assert!(wrong("proto-a", "torn_writes").contains("torn_writes"));
}

fn s3_run(endpoint: Option<&str>) -> std::process::Output {
    let mut c = Command::new(EXE);
    c.args(["run", "--place", "s3", "--property", "fencing"])
        .args(["--candidate", "proto-b", "--limit-s", "60"])
        .env_remove("S3_LANE_ENDPOINT")
        .env("S3_LANE_ACCESS_KEY", "test")
        .env("S3_LANE_SECRET_KEY", "test");
    if let Some(e) = endpoint {
        c.env("S3_LANE_ENDPOINT", e);
    }
    c.output().unwrap()
}

#[test]
fn s3_with_no_endpoint_is_an_error() {
    let out = s3_run(None);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("S3_LANE_ENDPOINT"));
}

/// A server that is not there is no fault of the candidate, and no pass.
#[test]
fn s3_with_a_dead_server_is_not_run() {
    // A port that was free a moment ago.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = format!("http://{}", port.local_addr().unwrap());
    drop(port);
    let out = s3_run(Some(&dead));
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    let row = "| proto-b | S3 | fencing | AckDurable | NotRun | no world:";
    assert!(text.contains(row), "{text}");
}
