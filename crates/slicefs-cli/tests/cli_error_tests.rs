//! The error output of the `slicefs` binary: for each offline command and
//! `unmount`, a failed run exits 1 and prints `slicefs <cmd> error: ...`
//! on stderr, or with `--json` one JSON object `{"error": "..."}`.
//! Nothing here mounts.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

fn slicefs(json: bool, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_slicefs"));
    if json {
        cmd.arg("--json");
    }
    cmd.args(args).stdin(std::process::Stdio::null()).output().expect("run slicefs")
}

/// Run `args` twice (plain, then `--json`) and check the exit code and the
/// error line of each run.
fn check_error(cmd: &str, args: &[&str]) {
    let out = slicefs(false, args);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{cmd}: {err}");
    let prefix = format!("slicefs {cmd} error: ");
    assert!(err.lines().any(|l| l.starts_with(&prefix)), "{cmd}: no {prefix:?} line in {err:?}");

    let out = slicefs(true, args);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{cmd} --json: {err}");
    let line = err.lines().last().unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{cmd} --json: {line:?} is not JSON: {e}"));
    let msg = v["error"].as_str().unwrap_or_else(|| panic!("{cmd} --json: no error field in {v}"));
    assert!(!msg.is_empty(), "{cmd} --json: empty error");
    assert!(!err.contains(&prefix), "{cmd} --json: the plain line too: {err:?}");
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// A runtime error of `seed` (not a usage error: the name is given).
#[test]
fn seed_of_a_missing_source_is_an_error() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = dir.path().join("no-such-source");
    check_error("seed", &["seed", "--name", "t", s(&store), s(&src)]);
}

#[test]
fn gc_of_a_missing_store_is_an_error() {
    let dir = TempDir::new().unwrap();
    check_error("gc", &["gc", s(&dir.path().join("no-store"))]);
}

#[test]
fn rehash_of_a_missing_store_is_an_error() {
    let dir = TempDir::new().unwrap();
    check_error("rehash", &["rehash", "--to", "sha256", s(&dir.path().join("no-store")), s(&dir.path().join("copy"))]);
}

#[test]
fn stats_of_a_missing_store_is_an_error() {
    let dir = TempDir::new().unwrap();
    check_error("stats", &["stats", s(&dir.path().join("no-store"))]);
}

/// A mount point that does not exist: no unmount step works, so the
/// command reports the failure. Nothing is mounted, and the kill step finds
/// no process under a missing path.
#[test]
fn unmount_of_a_missing_mount_point_is_an_error() {
    let dir = TempDir::new().unwrap();
    check_error("unmount", &["unmount", s(&dir.path().join("no-such-mount-point"))]);
}

/// A mount of a folder with no store is refused before any mount (the
/// header check). Linux only: no mount command runs on macOS from tests.
#[cfg(target_os = "linux")]
#[test]
fn mount_of_a_missing_store_is_an_error() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("no-store");
    let mp = dir.path().join("mnt");
    check_error("mount", &["mount", "--store", s(&store), s(&mp)]);
}
