//! Every workload at smoke scale on the stub and a real directory, through
//! the binary `lab-bench-local`. The numbers are not kept. The CSV file is
//! read with `tolerance.py`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const WORKLOADS: [&str; 8] = ["w1", "w2", "w3", "w4-full", "w4-online", "w5", "n1", "d3"];

/// The script that `tolerance.py` is checked with. It reads the file, then
/// compares the rows with themselves, as 10 warm and 5 cold runs.
const CHECK: &str = r#"
import copy, importlib.util, sys
spec = importlib.util.spec_from_file_location("tolerance", sys.argv[1])
t = importlib.util.module_from_spec(spec)
spec.loader.exec_module(t)
rows = t.read_rows(sys.argv[2])
print("cells", " ".join(sorted(set(t.cell_of(r) for r in rows))))
assert all("fs_syncs_info" in r["metrics"] for r in rows)
assert all(r["place"] == "local" for r in rows)
many = []
for r in rows:
    for cache, n in (("warm", t.WARM_RUNS), ("cold", t.COLD_RUNS)):
        for seq in range(1, n + 1):
            c = copy.deepcopy(r)
            c["cache"], c["seq"] = cache, str(seq)
            many.append(c)
lines, verdict = t.compare(many, many)
print("verdict", verdict)
print("\n".join(l for l in lines if "metric=fs_syncs_info " in l))
"#;

/// A directory that goes away at the end of a test.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir =
            std::env::temp_dir().join(format!("lab-bench-local-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn bench(workload: &str, dir: &Path, more: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lab-bench-local"))
        .args(["run", "--candidate", "stub", "--backend", "local"])
        .args(["--backend-opt", &format!("dir={}", dir.display())])
        .args(["--model", "dirty", "--scale", "smoke"])
        .args(["--workload", workload])
        .args(more)
        .output()
        .unwrap()
}

/// The value of a metric in the table of a report.
fn metric(text: &str, name: &str) -> f64 {
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if words.next() == Some(name) {
            return words.next().unwrap().parse().unwrap();
        }
    }
    panic!("no {name} in {text}")
}

#[test]
fn every_workload_runs_on_a_real_directory_and_tolerance_reads_the_csv() {
    let t = Temp::new("all");
    let csv = |w: &str| match w {
        "w5" | "n1" | "d3" => t.0.join(format!("{w}.csv")),
        _ => t.0.join("w1-w4.csv"),
    };
    for w in WORKLOADS {
        let store = t.0.join(format!("store-{w}"));
        let file = csv(w);
        let mut more = vec!["--csv", file.to_str().unwrap()];
        if w == "n1" {
            // Fewer objects than the smoke scale: each file is synced.
            more.extend(["--chunks", "50", "--packs", "1", "--pack-bytes", "65536"]);
            more.extend(["--objects", "200"]);
        }
        let out = bench(w, &store, &more);
        let text = String::from_utf8(out.stdout).unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{w}: {text}\n{err}");
        assert_eq!(text.lines().last(), Some("status=ok"), "{w}");
        assert!(text.contains(" place=local "), "{w}: {text}");
        // The syncs are real: the files were synced at least once for each
        // sync call of the spaces. W2 only reads in the measured part. The
        // counts are not kept.
        let (fs, calls) = (metric(&text, "fs_syncs_info"), metric(&text, "syncs_count"));
        assert!(fs >= calls, "{w}: {fs} {calls}");
        assert!(fs > 0.0 || w == "w2", "{w}: no sync of a file");
        assert!(store.join("spaces").is_dir(), "{w}");
    }
    for (file, cells) in [
        (
            "w1-w4.csv",
            "lab-w1-local lab-w2-local lab-w3-local lab-w4-full-local lab-w4-online-local",
        ),
        ("w5.csv", "lab-w5-local"),
        ("n1.csv", "lab-n1-local"),
        ("d3.csv", "lab-d3-local"),
    ] {
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../scripts/baseline/tolerance.py"
        );
        let mut cmd = Command::new("python3");
        cmd.args(["-I", "-c", CHECK, script]).arg(t.0.join(file));
        let out = cmd.output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{file}: {text}\n{err}");
        assert_eq!(
            text.lines().next(),
            Some(format!("cells {cells}").as_str()),
            "{file}"
        );
        assert!(text.contains("verdict pass"), "{file}: {text}");
        assert!(text.contains("result=info"), "{file}: {text}");
    }
}

#[test]
fn the_backend_needs_the_dirty_model_and_a_directory() {
    let t = Temp::new("usage");
    let store = t.0.join("store");
    let ack = Command::new(env!("CARGO_BIN_EXE_lab-bench-local"))
        .args(["run", "--candidate", "stub", "--backend", "local"])
        .args(["--backend-opt", &format!("dir={}", store.display())])
        .args(["--model", "ack", "--scale", "smoke", "--workload", "w1"])
        .output()
        .unwrap();
    assert_eq!(ack.status.code(), Some(2));
    let no_dir = Command::new(env!("CARGO_BIN_EXE_lab-bench-local"))
        .args(["run", "--candidate", "stub", "--backend", "local"])
        .args(["--model", "dirty", "--scale", "smoke", "--workload", "w1"])
        .output()
        .unwrap();
    assert_eq!(no_dir.status.code(), Some(2));
    assert!(!store.exists());
}

#[test]
fn a_used_directory_stops_the_run() {
    let t = Temp::new("used");
    let store = t.0.join("store");
    assert!(bench("w1", &store, &[]).status.success());
    assert_eq!(bench("w1", &store, &[]).status.code(), Some(2));
}
