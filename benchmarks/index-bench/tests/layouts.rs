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

#[test]
fn mapped_answers_from_the_same_files_and_the_passes_are_interleaved() {
    let v = small("current,mapped", "2");
    let runs = v["build"]["runs"].as_f64().expect("runs");
    let current = layout(&v, "current");
    let mapped = layout(&v, "mapped");
    assert!(mapped["mapped"].as_u64().expect("mapped") > 0, "{v}");
    assert!(mapped["resident"]["side"].is_u64(), "{v}");
    assert!(v["build"]["side_bytes"].as_u64().expect("side") > 0, "{v}");
    // A miss checks every run.
    let miss: Vec<_> = mapped["passes"].as_array().expect("passes").iter().filter(|p| p["kind"] == "miss").collect();
    assert_eq!(miss.len(), 2);
    for p in miss {
        assert_eq!(p["runs_checked"].as_f64(), Some(runs), "{p}");
    }
    // Round 1: current, then mapped. Round 2: the reverse.
    let order = |l: &serde_json::Value, pass: u64| {
        l["passes"].as_array().expect("passes").iter().find(|p| p["pass"] == pass).expect("pass")["order"].as_u64().expect("order")
    };
    assert_eq!((order(current, 1), order(mapped, 1)), (0, 1), "{v}");
    assert_eq!((order(current, 2), order(mapped, 2)), (1, 0), "{v}");
}

#[test]
fn all_three_layouts_and_the_linux_counters() {
    let v = small("current,mapped,mapped-checked", "2");
    for name in ["current", "mapped", "mapped-checked"] {
        let passes = layout(&v, name)["passes"].as_array().expect("passes");
        assert_eq!(passes.len(), 4, "{name}: {v}");
        for p in passes {
            // Linux counts them from /proc; other systems give null.
            assert_eq!(p["major_faults"].is_number(), cfg!(target_os = "linux"), "{name}: {p}");
            assert_eq!(p["read_bytes"].is_number(), cfg!(target_os = "linux"), "{name}: {p}");
        }
    }
    assert!(v["heap_peak"].as_u64().expect("heap_peak") > 0, "{v}");
    assert!(v["exe_bytes"].as_u64().expect("exe_bytes") > 0, "{v}");
}

/// Runs `--layouts none --shards LIST` on the small case; returns the JSON.
fn sharded(shards: &str) -> serde_json::Value {
    let tmp = tempfile::tempdir().expect("temp dir");
    let json = tmp.path().join("a.json");
    let args = [
        "layouts", "--ids", "20000", "--in-ram", "1024", "--cache", "16384", "--lookups", "2000", "--passes", "2", "--layouts", "none",
        "--shards", shards, "--json", p(&json),
    ];
    let (code, out) = run(&args);
    assert_eq!(code, 0, "{out}");
    serde_json::from_str(&std::fs::read_to_string(&json).expect("json")).expect("parse")
}

fn entry(v: &serde_json::Value, s: u64) -> &serde_json::Value {
    v["shards"].as_array().expect("shards").iter().find(|e| e["shards"] == s).unwrap_or_else(|| panic!("no shard count {s} in {v}"))
}

#[test]
fn one_and_four_shards_give_runs_and_runs_checked() {
    let v = sharded("1,4");
    assert_eq!(v["shards"].as_array().map(Vec::len), Some(2), "{v}");
    assert_eq!(v["layouts"].as_array().map(Vec::len), Some(0), "{v}");
    let (one, four) = (entry(&v, 1), entry(&v, 4));
    assert!(four["runs"]["min"].as_u64().expect("min") >= 1, "{four}");
    // A miss checks every run of its shard.
    assert_eq!(one["lookup"]["miss"]["runs_checked"].as_f64(), one["runs"]["max"].as_f64(), "{one}");
    let miss = four["lookup"]["miss"]["runs_checked"].as_f64().expect("miss");
    assert!(four["runs"]["min"].as_f64().expect("min") <= miss && miss <= four["runs"]["max"].as_f64().expect("max"), "{four}");
    for e in [one, four] {
        // Merges rewrite entries, so more bytes were written than the files hold.
        assert!(e["bytes_written"].as_u64().expect("written") > e["file_bytes"].as_u64().expect("file_bytes"), "{e}");
        assert!(e["largest_file"].as_u64().expect("largest") > 0, "{e}");
        assert_eq!(e["lookup"]["hit"]["ns"].as_array().map(Vec::len), Some(2), "{e}");
        assert_eq!(e["lookup"]["miss"]["ns"].as_array().map(Vec::len), Some(2), "{e}");
    }
    assert_eq!(four["shard_in_ram"], 256);
}

#[test]
fn too_many_shards_for_in_ram_exit_1() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let json = tmp.path().join("a.json");
    // 1024 / 32 = 32 is below 64.
    let (code, _) = run(&["layouts", "--ids", "2000", "--in-ram", "1024", "--layouts", "none", "--shards", "32", "--json", p(&json)]);
    assert_eq!(code, 1);
}

#[test]
fn the_full_merge_of_shard_0_leaves_one_run() {
    let v = sharded("1,4");
    let (one, four) = (entry(&v, 1), entry(&v, 4));
    // 20000 ids, flushes of 1024: the last 20000 mod 1024 entries stay in the map.
    assert_eq!(one["full_merge"]["entries"].as_u64(), Some(20000 - 20000 % 1024), "{one}");
    let small = four["full_merge"]["entries"].as_u64().expect("entries");
    assert!(small > 0 && small < one["full_merge"]["entries"].as_u64().expect("entries"), "{four}");
    for e in [one, four] {
        let m = &e["full_merge"];
        assert_eq!(m["shard"], 0, "{e}");
        assert!(m["runs_in"].as_u64().expect("runs_in") >= 1, "{e}");
        assert!(m["out_bytes"].as_u64().expect("out_bytes") > 0, "{e}");
        assert!(m["bytes_written"].as_u64().expect("bytes_written") > 0, "{e}");
        assert!(m["bytes_read"].as_u64().expect("bytes_read") > 0, "{e}");
        // One run is left in shard 0: a miss checks one run, a hit at most one.
        assert!(m["after"]["miss"].as_f64().expect("after miss") <= 1.0, "{e}");
        assert!(m["after"]["hit"].as_f64().expect("after hit") <= 1.0, "{e}");
        // Before the merge a miss checks every run of the shard.
        assert_eq!(m["before"]["miss"].as_f64(), m["runs_in"].as_f64(), "{e}");
    }
}
