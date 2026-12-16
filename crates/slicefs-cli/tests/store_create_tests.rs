//! `slicefs store create` through the binary (#622): the result line on
//! stdout, the exit codes, the hidden `--format-line`, and a `seed` into the
//! store that it made. Nothing here mounts.

mod common;

use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

fn slicefs(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(["--branch", "store-create-test"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run slicefs")
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

const DEFAULTS: &str = "hash blake3-256  chunk-profile 4/8/32  boundary-salt none";

/// Create, repeat, other settings: the first word of the line tells the
/// result, and a refusal exits 1 and names the setting.
#[test]
fn create_then_repeat_then_other_settings() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");

    let out = slicefs(&["store", "create", s(&store)]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("created  store  {DEFAULTS}\n"));

    let out = slicefs(&["store", "create", s(&store)]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("exists   store  {DEFAULTS}\n"));
    assert!(text(&out.stderr).contains("store exists, same settings"), "{}", text(&out.stderr));

    for (flag, value, named) in [("--hash", "sha256", "hash: "), ("--chunk-profile", "16/64/256", "chunk profile: "), ("--boundary-salt", "random", "boundary salt: ")] {
        let out = slicefs(&["store", "create", s(&store), flag, value]);
        let err = text(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{flag}: {err}");
        assert!(out.stdout.is_empty(), "{flag}: no result line");
        assert!(err.starts_with("slicefs store create error: ") && err.contains(named), "{flag}: {err}");
    }

    // With --json a refusal is one JSON object on stderr.
    let out = slicefs(&["--json", "store", "create", s(&store), "--hash", "sha256"]);
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_str(text(&out.stderr).trim()).expect("one JSON object");
    assert!(v["error"].as_str().unwrap().contains("other settings"), "{v}");
}

/// The settings of the options go into the line.
#[test]
fn the_line_names_the_settings_of_the_options() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let salt = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    let args = ["store", "create", s(&store), "--hash", "sha256", "--chunk-profile", "16/64/256", "--boundary-salt", salt];
    let out = slicefs(&args);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("created  store  hash sha256  chunk-profile 16/64/256  boundary-salt {salt}\n"));
    let out = slicefs(&args);
    assert_eq!(text(&out.stdout), format!("exists   store  hash sha256  chunk-profile 16/64/256  boundary-salt {salt}\n"));
}

/// A directory with other files is refused with exit 1, and nothing is made
/// in it.
#[test]
fn a_directory_that_is_not_a_store_is_refused() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("notes.txt"), b"mine").unwrap();
    let out = slicefs(&["store", "create", s(dir.path())]);
    let err = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("is not a store"), "{err}");
    let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, ["notes.txt"]);
}

/// A `seed --name` into the store that `store create` made makes the tag,
/// with the settings of the store, and a later `store create` still gives
/// `exists`. The store settings are flags of `store create` only.
#[test]
fn seed_into_a_created_store_then_create_again() {
    let dir = TempDir::new().unwrap();
    let (store, src) = (dir.path().join("store"), dir.path().join("src"));
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let profile = ["--chunk-profile", "16/64/256"];

    let out = slicefs(&[&["store", "create", s(&store)][..], &profile].concat());
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let out = slicefs(&["root", "list", s(&store)]);
    assert_eq!(text(&out.stdout).lines().count(), 1, "the header row only: {}", text(&out.stdout));

    for name in ["v1", "v2"] {
        let out = slicefs(&["seed", s(&store), s(&src), "--name", name]);
        assert_eq!(out.status.code(), Some(0), "seed {name} keeps the recorded profile: {}", text(&out.stderr));
    }
    let out = slicefs(&["root", "list", s(&store)]);
    let list = text(&out.stdout);
    for name in ["v1", "v2"] {
        assert!(list.lines().any(|l| l.contains("tag") && l.contains(name)), "{name}: {list}");
    }
    assert!(!list.contains("store-create-test"), "a seed makes no branch: {list}");
    let out = slicefs(&["seed", s(&store), s(&src), "--name", "v3", "--chunk-profile", "4/8/32"]);
    assert_eq!(out.status.code(), Some(2), "seed has no --chunk-profile: {}", text(&out.stderr));

    let out = slicefs(&[&["store", "create", s(&store)][..], &profile].concat());
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with("exists   store  hash blake3-256  chunk-profile 16/64/256"), "{}", text(&out.stdout));
}

/// The hidden `--format-line`: a new store gets the line in its header. It
/// is a test hook for the scripts (a store with an unknown feature flag).
#[test]
fn format_line_goes_into_the_header() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let out = slicefs(&["store", "create", s(&store), "--format-line", "ro_compat test-ro-feature r-test"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("created  store  {DEFAULTS}\n"));
    let header = common::header_text(&store);
    assert!(header.lines().any(|l| l == "ro_compat test-ro-feature r-test"), "{header}");
}

/// Two `--format-line` options give two lines, in their order, after the
/// lines of the store.
#[test]
fn format_lines_keep_their_order() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let args = ["store", "create", s(&store), "--format-line", "compat test-b r-test", "--format-line", "compat test-a r-test"];
    let out = slicefs(&args);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let header = common::header_text(&store);
    assert!(header.ends_with("compat test-b r-test\ncompat test-a r-test\n"), "{header}");
}

/// A bad line is refused with exit 1 before any write: nothing is made at
/// the path.
#[test]
fn a_bad_format_line_makes_nothing() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let out = slicefs(&["store", "create", s(&store), "--format-line", "incompat Bad_Name r-test"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "no result line");
    assert!(text(&out.stderr).contains("bad feature flag line"), "{}", text(&out.stderr));
    assert!(!store.exists(), "nothing is made at the path");
}

/// An existing store does not compare the lines (a test hook, not a
/// setting): a repeat with no `--format-line`, or with another line, gives
/// `exists` and the header does not change. The line is a `compat` flag: a
/// store with an unknown `ro_compat` flag is a store that this build may not
/// write, so its repeat is refused.
#[test]
fn a_repeat_does_not_compare_format_lines() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let out = slicefs(&["store", "create", s(&store), "--format-line", "compat test-compat-feature r-test"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let header = common::header_text(&store);
    for extra in [&[][..], &["--format-line", "compat test-other r-test"][..]] {
        let out = slicefs(&[&["store", "create", s(&store)][..], extra].concat());
        assert_eq!(out.status.code(), Some(0), "{extra:?}: {}", text(&out.stderr));
        assert_eq!(text(&out.stdout), format!("exists   store  {DEFAULTS}\n"), "{extra:?}");
        assert_eq!(common::header_text(&store), header, "{extra:?}: the header does not change");
    }
}
