//! Every workload at smoke scale on the stub, through the binary. The
//! numbers are not kept.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A directory that goes away at the end of a test.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir =
            std::env::temp_dir().join(format!("lab-bench-smoke-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn bench(workload: &str, more: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lab-bench"))
        .args(["run", "--candidate", "stub", "--backend", "mem"])
        .args(["--workload", workload, "--scale", "smoke"])
        .args(more)
        .output()
        .unwrap()
}

/// The standard output of a run that must be good.
fn good(workload: &str, more: &[&str]) -> String {
    let out = bench(workload, more);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success(),
        "{workload}: {text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(text.lines().last(), Some("status=ok"));
    text
}

/// The line of a metric in the table, and its value.
fn metric(text: &str, name: &str) -> (usize, f64) {
    for (i, line) in text.lines().enumerate() {
        let mut words = line.split_whitespace();
        if words.next() == Some(name) {
            return (i, words.next().unwrap().parse().unwrap());
        }
    }
    panic!("no {name} in {text}")
}

fn value(text: &str, name: &str) -> f64 {
    metric(text, name).1
}

/// The header and the rows of a CSV file.
fn csv(path: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| l.split(',').map(str::to_string).collect())
        .collect()
}

#[test]
fn w1_seeds_a_tree_and_the_report_shows_counts_first() {
    let t = Temp::new("w1");
    let tree = t.0.join("tree");
    std::fs::create_dir_all(tree.join("b/c")).unwrap();
    std::fs::write(tree.join("b/c/one"), vec![1u8; 3 << 20]).unwrap();
    std::fs::write(tree.join("b/empty"), b"").unwrap();
    std::fs::write(tree.join("a"), b"two").unwrap();
    for model in ["ack", "dirty"] {
        let file = t.0.join(format!("{model}.csv"));
        let text = good(
            "w1",
            &[
                "--model",
                model,
                "--tree",
                tree.to_str().unwrap(),
                "--csv",
                file.to_str().unwrap(),
                "--seq",
                "3",
            ],
        );
        let line = |name| metric(&text, name).0;
        assert!(line("syncs_count") < line("cpu_s"));
        assert!(line("maxrss_bytes") < line("cpu_s"));
        assert!(line("cpu_s") < line("wall_s"));
        assert!(value(&text, "write_bytes") > (2 << 20) as f64);
        let rows = csv(&file);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].len(), rows[1].len());
        let cell = |name: &str| &rows[1][rows[0].iter().position(|c| c == name).unwrap()];
        assert_eq!(cell("job"), "lab-w1");
        assert_eq!(cell("place"), "mem");
        assert_eq!(cell("cache"), "warm");
        assert_eq!(cell("seq"), "3");
        assert_eq!(cell("attempt"), "1");
        assert_eq!(cell("rc"), "0");
        assert!(cell("log").contains("candidate=stub"));
        // A counter that no call changed is 0, not empty.
        assert_eq!(cell("gc_copy_bytes"), "0");
    }
}

#[test]
fn w2_reads_ranges_and_writes_nothing() {
    let text = good("w2", &["--model", "ack"]);
    assert!(value(&text, "read_bytes") > 0.0);
    assert!(value(&text, "req_get_count") >= 200.0);
    assert_eq!(value(&text, "write_bytes"), 0.0);
}

#[test]
fn a_csv_file_takes_only_rows_of_one_kind() {
    let t = Temp::new("csv");
    let path = t.0.join("a.csv");
    let file = path.to_str().unwrap();
    good("w1", &["--model", "ack", "--csv", file]);
    good("w2", &["--model", "ack", "--csv", file]);
    // Another crash model, other sizes.
    let dirty = ["--csv", file, "--model", "dirty"];
    let sizes = ["--csv", file, "--model", "ack", "--files", "3"];
    assert_eq!(bench("w1", &dirty).status.code(), Some(2));
    assert_eq!(bench("w1", &sizes).status.code(), Some(2));
    assert_eq!(csv(&path).len(), 3);
}

#[test]
fn a_name_that_is_not_known_is_a_usage_error() {
    for (candidate, backend) in [("stub", "nothing"), ("nothing", "mem")] {
        let out = Command::new(env!("CARGO_BIN_EXE_lab-bench"))
            .args(["run", "--candidate", candidate, "--backend", backend])
            .args(["--model", "ack", "--workload", "w1", "--scale", "smoke"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
    }
}

#[test]
fn w3_has_a_sync_for_each_write() {
    let text = good("w3", &["--model", "dirty"]);
    assert!(value(&text, "syncs_count") >= 100.0);
    assert!(value(&text, "write_bytes") >= (100 * 4096) as f64);
}

#[test]
fn w3_with_writes_after_the_last_commit() {
    good("w3", &["--model", "ack", "--writes", "73"]);
}

#[test]
fn w4_full_removes_the_dead_files() {
    for model in ["ack", "dirty"] {
        let text = good("w4-full", &["--model", model]);
        assert!(value(&text, "req_delete_count") >= 1.0);
        assert_eq!(value(&text, "gc_copy_bytes"), 0.0);
    }
}

#[test]
fn w4_online_loses_no_write() {
    for model in ["ack", "dirty"] {
        let text = good("w4-online", &["--model", model]);
        assert!(value(&text, "req_delete_count") >= 1.0);
        assert!(value(&text, "syncs_count") >= 100.0);
    }
}

#[test]
fn n1_counts_the_calls_of_each_operation() {
    let text = good("n1", &["--model", "ack"]);
    // 1,000 chunks of 8 KiB are two batches of the stub.
    assert_eq!(value(&text, "n1_put_calls_count"), 2.0);
    assert_eq!(value(&text, "n1_read_calls_count"), 1.0);
    // Begin, one batch of live ids, finish.
    assert_eq!(value(&text, "n1_sweep_calls_count"), 3.0);
    assert_eq!(value(&text, "n1_compact_calls_count"), 1.0);
    assert_eq!(value(&text, "n1_verify_calls_count"), 1.0);
    assert_eq!(value(&text, "n1_sweep_items_info"), 2000.0);
    assert_eq!(value(&text, "call_put_count"), 2.0);
    assert_eq!(value(&text, "call_get_count"), 1.0);
    assert_eq!(value(&text, "call_gc_feed_count"), 1.0);
    assert_eq!(value(&text, "call_gc_finish_count"), 2.0);
}

#[test]
fn d3_counts_the_requests_of_a_ref_change() {
    let text = good("d3", &["--model", "ack"]);
    // The stub reads its ref, swaps it, and lists its notes of failed syncs twice.
    assert_eq!(value(&text, "req_per_ref_change_count"), 4.0);
    assert_eq!(value(&text, "req_list_count"), 10.0);
    assert!(value(&text, "write_bytes") >= 4_000_000.0);
}

#[test]
fn a_latency_changes_the_place_and_not_the_counts() {
    let t = Temp::new("latency");
    let file = t.0.join("a.csv");
    let args = ["--model", "ack", "--csv", file.to_str().unwrap()];
    let fast = good("d3", &args);
    let slow = good("d3", &[&args[..], &["--latency-ms", "2"]].concat());
    for name in ["req_all_count", "write_bytes", "syncs_count"] {
        assert_eq!(value(&fast, name), value(&slow, name));
    }
    // 5 changes of 4 requests.
    assert!(value(&slow, "wall_s") >= 0.02);
    let rows = csv(&file);
    assert_eq!(rows[1][1], "mem");
    assert_eq!(rows[2][1], "mem-2ms");
}

#[test]
fn w5_passes_its_rounds() {
    for model in ["ack", "dirty"] {
        let text = good("w5", &["--model", model]);
        assert_eq!(value(&text, "rounds_ok_count_info"), 3.0);
        assert!(value(&text, "reopen_read_bytes") > 0.0);
        assert!(value(&text, "reopen_wall_s") > 0.0);
    }
}

#[test]
fn w5_child_prints_what_is_acknowledged() {
    let out = bench("w5", &["--model", "ack", "--child-round", "0"]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let words: Vec<&str> = text.lines().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(words.first(), Some(&"open"));
    assert_eq!(words.last(), Some(&"done"));
    assert!(words.contains(&"commit") && words.contains(&"fsync"));
}
