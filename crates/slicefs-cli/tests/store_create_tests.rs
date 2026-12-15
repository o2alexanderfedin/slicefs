//! `slicefs store create` through the binary (#622): the result line on
//! stdout, the exit codes, and a `seed` into the store that it made. Nothing
//! here mounts.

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

/// A `seed` into the store that `store create` made works as the first seed
/// of a new store (a commit on the branch), and a later `store create`
/// still gives `exists`.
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

    let out = slicefs(&[&["seed", s(&store), s(&src)][..], &profile].concat());
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let out = slicefs(&["root", "list", s(&store)]);
    let list = text(&out.stdout);
    assert!(list.lines().any(|l| l.contains("branch") && l.contains("store-create-test")), "{list}");

    // The seed keeps the settings of the store: another profile is refused.
    let out = slicefs(&["seed", s(&store), s(&src), "--name", "v1"]);
    assert_eq!(out.status.code(), Some(0), "no option keeps the recorded profile: {}", text(&out.stderr));
    let out = slicefs(&["seed", s(&store), s(&src), "--chunk-profile", "4/8/32"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));

    let out = slicefs(&[&["store", "create", s(&store)][..], &profile].concat());
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with("exists   store  hash blake3-256  chunk-profile 16/64/256"), "{}", text(&out.stdout));
}
