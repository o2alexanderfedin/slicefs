//! Smoke test of the bench at small sizes: every line comes, and the JSON
//! and the compare work. No gate on time: the tool is run by hand.

use std::path::Path;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_index-bench");

/// Runs the bench; returns the exit code and stdout.
fn run(args: &[&str]) -> (i32, String) {
    let out = Command::new(BIN).args(args).stdin(Stdio::null()).output().expect("run index-bench");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        eprintln!("index-bench {args:?} stderr:\n{}", String::from_utf8_lossy(&out.stderr));
    }
    (out.status.code().unwrap_or(-1), stdout)
}

fn p(path: &Path) -> &str {
    path.to_str().expect("utf-8 temp path")
}

/// The lines whose first word is `kind`.
fn lines<'a>(out: &'a str, kind: &str) -> Vec<&'a str> {
    out.lines().filter(|l| l.split_whitespace().next() == Some(kind)).collect()
}

const SMALL: [&str; 8] = ["--sizes", "2000,20000", "--in-ram", "1024", "--cache", "16384", "--lookups", "2000"];

/// Runs the small sizes and writes the JSON to `json`.
fn small(json: &Path, extra: &[&str]) -> (i32, String) {
    let mut args = SMALL.to_vec();
    args.extend(["--json", p(json)]);
    args.extend(extra);
    run(&args)
}

#[test]
fn the_bench_prints_every_line() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let json = tmp.path().join("a.json");
    let (code, out) = small(&json, &[]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(lines(&out, "size").len(), 2, "{out}");
    assert_eq!(lines(&out, "lookup").len(), 8, "{out}");
    assert_eq!(lines(&out, "ratio").len(), 1, "{out}");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&json).expect("json")).expect("parse");
    assert_eq!(v["sizes"].as_array().map(Vec::len), Some(2), "{v}");
}

#[test]
fn compare_prints_a_line_for_each_size_and_kind() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let (base, new) = (tmp.path().join("a.json"), tmp.path().join("b.json"));
    assert_eq!(small(&base, &[]).0, 0);
    // 0 or 2: the exit code depends on time and on the model ratio of the
    // code; this test does not gate on either. 1 is a wrong answer.
    let (code, out) = small(&new, &["--compare", p(&base)]);
    assert!(code == 0 || code == 2, "exit {code}:\n{out}");
    assert_eq!(lines(&out, "compare").len(), 8, "{out}");
}
