//! The world against a tiny S3 server in this process. No Docker is needed.

pub mod common;

use common::mini::{Fault, Mini};
use common::{check_stub, check_world, requests, world};
use lab_facade::{BlobSpace, ErrorKind, PutCond, RefSpace, UploadId, Version, World, names};
use lab_s3_world::{MAX_CALL, S3World};
use std::process::Command;

/// The gate twin of the emulator test `s3_world_smoke`.
#[test]
fn the_whole_world_on_a_tiny_server() {
    check_world(&Mini::start().url);
}

/// The gate twin of the emulator test `stub_root_after_objects_on_s3`.
#[test]
fn the_stub_on_a_tiny_server() {
    check_stub(&Mini::start().url);
}

/// One call of each kind that sends a request.
type Verb = (
    &'static str,
    &'static str,
    fn(&S3World) -> lab_facade::Result<()>,
);

fn part_of() -> UploadId {
    UploadId("00000001\nk".into())
}

const CHANGES: [Verb; 9] = [
    ("put", names::REQ_PUT, |w| {
        w.put("p", b"x", PutCond::Always).map(|_| ())
    }),
    ("put if absent", names::REQ_CAS, |w| {
        w.put("q", b"x", PutCond::IfAbsent).map(|_| ())
    }),
    ("cas", names::REQ_CAS, |w| {
        w.cas("r", None, b"x").map(|_| ())
    }),
    ("delete", names::REQ_DELETE, |w| w.delete(&["p", "q"])),
    ("upload_begin", names::REQ_UPLOAD, |w| {
        w.upload_begin("k").map(|_| ())
    }),
    ("upload_part", names::REQ_UPLOAD, |w| {
        w.upload_part(&part_of(), 1, b"x").map(|_| ())
    }),
    ("upload_copy_part", names::REQ_UPLOAD, |w| {
        w.upload_copy_part(&part_of(), 2, "p", 0, 1).map(|_| ())
    }),
    ("upload_complete", names::REQ_UPLOAD, |w| {
        let parts = [(1, Version(b"\"v\"".to_vec()))];
        w.upload_complete(&part_of(), &parts, PutCond::Always)
            .map(|_| ())
    }),
    ("upload_abort", names::REQ_UPLOAD, |w| {
        w.upload_abort(&part_of())
    }),
];

const READS: [Verb; 5] = [
    ("head", names::REQ_HEAD, |w| w.head("p").map(|_| ())),
    ("get_range", names::REQ_GET, |w| {
        w.get_range("p", 0, &mut [0; 4]).map(|_| ())
    }),
    ("list", names::REQ_LIST, |w| {
        w.list("", None, 10).map(|_| ())
    }),
    ("uploads", names::REQ_UPLOAD, |w| {
        w.uploads(None, 10).map(|_| ())
    }),
    ("ref get", names::REQ_GET, |w| {
        RefSpace::get(w, "r").map(|_| ())
    }),
];

/// One call, one request, one count, also when it fails. So the client does
/// not retry.
#[test]
fn each_request_counts_once_and_a_lost_reply_is_never_a_failure_with_no_effect() {
    let mini = Mini::start();
    let dir = tempfile::tempdir().unwrap();
    let w = world(&mini.url, "counts", dir.path());
    mini.seen();
    let faults = [
        (Fault::LostReply, ErrorKind::Ambiguous, ErrorKind::Transient),
        (
            Fault::Status("500 Internal Server Error"),
            ErrorKind::Ambiguous,
            ErrorKind::Transient,
        ),
        (
            Fault::Status("503 Slow Down"),
            ErrorKind::Transient,
            ErrorKind::Transient,
        ),
    ];
    for (fault, change, read) in faults {
        let verbs = CHANGES
            .iter()
            .map(|v| (v, change))
            .chain(READS.iter().map(|v| (v, read)));
        for ((name, counter, call), want) in verbs {
            let before = (w.meter().snapshot(), requests(&*w));
            mini.fault(fault);
            let e = call(&w).unwrap_err();
            assert!(mini.fault_used(), "{name}");
            assert_eq!(e.kind, want, "{name}: {e}");
            let after = w.meter().snapshot();
            let n = |m: &std::collections::BTreeMap<&str, u64>| m.get(counter).copied();
            assert_eq!(
                n(&after).unwrap(),
                n(&before.0).unwrap_or(0) + 1,
                "{name} {counter}"
            );
            assert_eq!(requests(&*w), before.1 + 1, "{name}");
            assert_eq!(mini.seen().len(), 1, "{name} was sent again");
        }
    }
}

#[test]
fn a_lost_reply_of_a_put_can_be_a_put_that_is_done() {
    let mini = Mini::start();
    let dir = tempfile::tempdir().unwrap();
    let w = world(&mini.url, "lost", dir.path());
    mini.fault(Fault::LostReply);
    let e = w.put("k", b"data", PutCond::IfAbsent).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Ambiguous);
    assert_eq!(w.head("k").unwrap().unwrap().0, 4);
}

/// No request, so no count.
#[test]
fn a_call_that_sends_nothing_counts_nothing() {
    let mini = Mini::start();
    let dir = tempfile::tempdir().unwrap();
    let w = world(&mini.url, "none", dir.path());
    mini.seen();
    w.delete(&[]).unwrap();
    let big = vec![0; MAX_CALL as usize + 1];
    let parts = [(2, Version(vec![])), (1, Version(vec![]))];
    let u = part_of();
    for e in [
        w.put("k", &big, PutCond::Always).map(|_| ()),
        w.upload_part(&u, 1, &big).map(|_| ()),
        w.upload_part(&u, 0, b"x").map(|_| ()),
        w.upload_part(&u, 10_001, b"x").map(|_| ()),
        w.upload_copy_part(&u, 1, "k", 0, 0).map(|_| ()),
        w.upload_complete(&u, &parts, PutCond::Always).map(|_| ()),
        w.upload_complete(&u, &[], PutCond::Always).map(|_| ()),
        w.put("a//b", b"x", PutCond::Always).map(|_| ()),
    ] {
        assert_eq!(e.unwrap_err().kind, ErrorKind::Unsupported);
    }
    let e = w.upload_abort(&UploadId("no".into())).unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    w.put("k", b"", PutCond::Always).unwrap();
    assert!(mini.seen() == ["PUT none/blob/k"] && requests(&*w) == 1);
}

/// More names than one request takes.
#[test]
fn a_long_delete_is_more_than_one_request() {
    let mini = Mini::start();
    let dir = tempfile::tempdir().unwrap();
    let w = world(&mini.url, "many", dir.path());
    w.put("k1500", b"x", PutCond::Always).unwrap();
    mini.seen();
    let names: Vec<String> = (0..2001).map(|i| format!("k{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    w.delete(&names).unwrap();
    assert_eq!(mini.seen().len(), 3);
    assert_eq!(w.meter().snapshot()[names::REQ_DELETE], 3);
    assert_eq!(w.head("k1500").unwrap(), None);
}

/// The program, from its arguments to the server.
fn bench(mini: &Mini, workload: &str, more: &[&str]) -> std::process::Output {
    let dir = tempfile::tempdir().unwrap();
    let local = format!("local={}", dir.path().join("log").display());
    Command::new(env!("CARGO_BIN_EXE_lab-bench-s3"))
        .args(["run", "--candidate", "stub", "--backend", "s3"])
        .args(["--model", "ack", "--scale", "smoke"])
        .args(["--workload", workload, "--backend-opt", "prefix=bench"])
        .args(["--backend-opt", &local])
        .args(more)
        .env("S3_LANE_ENDPOINT", &mini.url)
        .env("S3_LANE_ACCESS_KEY", "test")
        .env("S3_LANE_SECRET_KEY", "test")
        .output()
        .unwrap()
}

#[test]
fn the_bench_runs_on_s3_with_a_latency() {
    for (workload, more) in [
        ("w1", &[][..]),
        ("w3", &[]),
        ("d3", &["--latency-ms", "1"]),
        ("w5", &[]),
    ] {
        let mini = Mini::start();
        let out = bench(&mini, workload, more);
        let text = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{workload}: {text}\n{err}");
        let place = if more.is_empty() { "s3" } else { "s3-1ms" };
        assert!(text.contains(&format!("place={place} ")), "{text}");
        assert!(mini.seen().len() > 5, "{workload}");
    }
}
