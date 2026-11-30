//! Binary tests of `slicefs root` (ROOT-02, MNT-02). They run the real
//! binary on a store that the library seeds and changes. No FUSE mount.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use metadata::registry::RefId;
use slicefs_cli::seed::run_seed;
use tempfile::TempDir;

/// A seeded store with one small file. Returns the folder that holds it,
/// the store and the ID of its branch (the owner of the head).
fn seeded() -> (TempDir, PathBuf, RefId) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let main = head(&store).owner;
    (dir, store, main)
}

/// The head of the committed state of `store`.
fn head(store: &Path) -> metadata::segment::Head {
    metadata::segment::scan_store(&store.join("segments")).unwrap().head.expect("a committed head")
}

/// `slicefs <args>`.
fn slicefs(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// `slicefs --json root list <store>` as a value; the command must succeed.
fn list_json(store: &Path) -> serde_json::Value {
    let out = slicefs(&["--json".as_ref(), "root".as_ref(), "list".as_ref(), store.as_os_str()]);
    assert!(out.status.success(), "root list failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("root list --json prints one JSON object")
}

/// ROOT-02, tracer: the seeded store lists its default branch, in JSON with
/// full IDs and hashes, and in text with the short prefix.
#[test]
fn list_shows_the_seeded_branch() {
    let (_dir, store, main) = seeded();
    let commit = head(&store).commit;

    let v = list_json(&store);
    assert_eq!(v["schema"], 1);
    let refs = v["refs"].as_array().unwrap();
    assert_eq!(refs.len(), 1, "{v}");
    let r = &refs[0];
    assert_eq!(r["id"], main.to_string());
    assert_eq!(r["id"].as_str().unwrap().len(), 36);
    assert_eq!(r["kind"], "branch");
    assert_eq!(r["name"], "main");
    assert_eq!(r["default"], true);
    assert_eq!(r["mounted"], false);
    assert!(r["parent"].is_null(), "{r}");
    assert!(r["expires_at"].is_null(), "{r}");
    assert_eq!(r["target"], commit.to_hex());
    assert_eq!(r["target"].as_str().unwrap().len(), 66);
    let short = r["id_short"].as_str().unwrap();
    assert!(short.len() >= 6 && main.hex().starts_with(short), "{short}");

    let out = slicefs(&["root".as_ref(), "list".as_ref(), store.as_os_str()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains(short) && text.contains("main") && text.contains("default"), "{text}");
}
