//! Smoke test of the `layouts` mode at small sizes. No gate on time: the
//! tool is run by hand.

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

/// Runs the small case with the layouts and passes; returns the JSON.
fn small(layouts: &str, passes: &str) -> serde_json::Value {
    let tmp = tempfile::tempdir().expect("temp dir");
    let json = tmp.path().join("a.json");
    let args = [
        "layouts", "--ids", "20000", "--in-ram", "1024", "--cache", "16384", "--lookups", "2000", "--passes", passes, "--layouts", layouts,
        "--json", p(&json),
    ];
    let (code, out) = run(&args);
    assert_eq!(code, 0, "{out}");
    serde_json::from_str(&std::fs::read_to_string(&json).expect("json")).expect("parse")
}

fn layout<'a>(v: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    v["layouts"].as_array().expect("layouts").iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("no layout {name} in {v}"))
}

#[test]
fn current_gives_the_facts_and_four_passes() {
    let v = small("current", "2");
    assert_eq!(v["mode"], "layouts");
    assert!(v["commit"].is_string(), "{v}");
    assert!(v["load"]["before"].is_string(), "{v}");
    assert!(v["build"]["runs"].as_u64().expect("runs") >= 1, "{v}");
    assert!(v["build"]["bytes_written"].as_u64().expect("written") > 0, "{v}");
    assert_eq!(v["layouts"].as_array().map(Vec::len), Some(1), "{v}");
    let passes = layout(&v, "current")["passes"].as_array().expect("passes");
    assert_eq!(passes.len(), 4, "{v}");
    assert_eq!(passes.iter().filter(|x| x["kind"] == "hit").count(), 2);
    assert_eq!(passes.iter().filter(|x| x["kind"] == "miss").count(), 2);
}

#[test]
fn an_unknown_layout_exits_1() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let json = tmp.path().join("a.json");
    let (code, _) = run(&["layouts", "--ids", "2000", "--layouts", "nosuch", "--json", p(&json)]);
    assert_eq!(code, 1);
}
