//! `slicefs --config FILE` and the variables `SLICEFS_*` in the binary: the
//! precedence flag > variable > file, and the errors. Each run has a clean
//! environment (only `PATH` and the `LLVM_*` variables of a coverage run).
//! Nothing here mounts: the mount uses the same `config_file::load`.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

/// `slicefs ARGS` with the variables `env`, `PATH` and the `LLVM_*` variables
/// only. A coverage run sets `LLVM_PROFILE_FILE`: with no such variable the
/// instrumented child writes a profile error to its stderr.
fn slicefs(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_slicefs"));
    cmd.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.envs(std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(|k| k.starts_with("LLVM_"))));
    cmd.envs(env.iter().copied()).args(args).stdin(std::process::Stdio::null()).output().expect("run slicefs")
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn ok(out: &Output) -> String {
    assert!(out.status.success(), "the command failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A store whose branch `b1` holds one file of 5 bytes (`store create`, a
/// seed into the tag `t`, `root clone` of `t` to `b1`), and a config file
/// with `text`.
fn store_and_file(dir: &TempDir, text: &str) -> (String, String) {
    let src = dir.path().join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    ok(&slicefs(&["store", "create", s(&store)], &[]));
    ok(&slicefs(&["seed", "--name", "t", s(&store), s(&src)], &[]));
    ok(&slicefs(&["root", "clone", s(&store), "t", "--name", "b1"], &[]));
    let file = dir.path().join("f.toml");
    std::fs::write(&file, text).unwrap();
    (s(&store).to_string(), s(&file).to_string())
}

/// The logical bytes of the branch that `stats --json` reads.
fn logical_bytes(out: &Output) -> u64 {
    let v: serde_json::Value = serde_json::from_str(&ok(out)).expect("stats --json prints JSON");
    v["logical_bytes"].as_u64().unwrap_or_else(|| panic!("no logical_bytes in {v}"))
}

/// `stats` reads the branch of the file; a variable overrides the file, and
/// `--branch` overrides both.
#[test]
fn stats_reads_the_branch_of_the_file() {
    let dir = TempDir::new().unwrap();
    let (store, file) = store_and_file(&dir, "branch = \"b1\"\n");
    assert_eq!(logical_bytes(&slicefs(&["--json", "stats", &store], &[])), 0, "the branch of this host is empty");
    assert_eq!(logical_bytes(&slicefs(&["--json", "--config", &file, "stats", &store], &[])), 5, "the branch b1 of the file");
    assert_eq!(logical_bytes(&slicefs(&["--json", "--config", &file, "stats", &store, "--branch", "b2"], &[])), 0, "--branch b2 wins");
    assert_eq!(logical_bytes(&slicefs(&["--json", "--config", &file, "stats", &store], &[("SLICEFS_BRANCH", "b2")])), 0, "the variable wins over the file");
    assert_eq!(logical_bytes(&slicefs(&["--json", "stats", &store], &[("SLICEFS_BRANCH", "b1"), ("SLICEFS_FUSE_TRACE", "1")])), 5, "the variable alone");
}

/// `root commit` finds its branch through the choices of `main` (not through
/// an `App` argument): the branch of the file reaches it too.
#[test]
fn root_commit_takes_the_branch_of_the_file() {
    let dir = TempDir::new().unwrap();
    let (store, file) = store_and_file(&dir, "branch = \"b1\"\n");
    let hash = ok(&slicefs(&["--config", &file, "root", "commit", &store], &[]));
    assert_eq!(hash.trim_end().len(), 66, "a commit hash: {hash:?}");
    let other = dir.path().join("other.toml");
    std::fs::write(&other, "branch = \"b9\"\n").unwrap();
    let out = slicefs(&["--config", s(&other), "root", "commit", &store], &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("the branch b9 of this host is not in the store"), "{err}");
}

/// A bad key exits 1 and names the key, as text and with `--json`.
#[test]
fn a_bad_key_exits_1_and_names_the_key() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("f.toml");
    std::fs::write(&file, "[mount]\ncomit_interval = 10\n").unwrap();
    let store = dir.path().join("store");
    let out = slicefs(&["--config", s(&file), "stats", s(&store)], &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.starts_with("slicefs error: ") && err.contains("mount.comit_interval"), "{err}");

    let out = slicefs(&["--json", "--config", s(&file), "stats", s(&store)], &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    let v: serde_json::Value = serde_json::from_str(err.trim_end()).unwrap_or_else(|e| panic!("{err:?} is not JSON: {e}"));
    assert!(v["error"].as_str().unwrap().contains("mount.comit_interval"), "{v}");
    assert!(!store.exists(), "a refused command made no store");
}

/// A bad value in a variable exits 1 and names the variable.
#[test]
fn a_bad_variable_exits_1_and_names_it() {
    let dir = TempDir::new().unwrap();
    let out = slicefs(&["stats", s(&dir.path().join("store"))], &[("SLICEFS_MOUNT_WORKERS", "0")]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("SLICEFS_MOUNT_WORKERS"), "{err}");
}

/// `write.step_fallback` in the binary: a bad value from the variable or the
/// file exits 1 and names its source (the file as text and with `--json`),
/// the refused command makes no store; `off` in the file is accepted.
#[test]
fn a_bad_step_fallback_exits_1_and_names_its_source() {
    let rule = "use off or a whole number of 1 or more";
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let out = slicefs(&["stats", s(&store)], &[("SLICEFS_WRITE_STEP_FALLBACK", "0")]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("SLICEFS_WRITE_STEP_FALLBACK") && err.contains(rule), "{err}");

    let file = dir.path().join("f.toml");
    std::fs::write(&file, "[write]\nstep_fallback = 0\n").unwrap();
    let out = slicefs(&["--config", s(&file), "stats", s(&store)], &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.starts_with("slicefs error: ") && err.contains("write.step_fallback") && err.contains(rule), "{err}");

    let out = slicefs(&["--json", "--config", s(&file), "stats", s(&store)], &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    let v: serde_json::Value = serde_json::from_str(err.trim_end()).unwrap_or_else(|e| panic!("{err:?} is not JSON: {e}"));
    let text = v["error"].as_str().unwrap();
    assert!(text.contains("write.step_fallback") && text.contains(rule), "{v}");
    assert!(!store.exists(), "a refused command made no store");

    let (store, off) = store_and_file(&dir, "[write]\nstep_fallback = \"off\"\n");
    let out = slicefs(&["--json", "--config", &off, "stats", &store], &[]);
    ok(&out);
}

#[test]
fn a_missing_file_exits_1_and_names_it() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("missing.toml");
    let out = slicefs(&["--config", s(&missing), "stats", s(&dir.path().join("store"))], &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains(s(&missing)), "{err}");
}
