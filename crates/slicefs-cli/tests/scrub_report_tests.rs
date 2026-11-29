//! The damage report of `slicefs scrub` (#159), on the real binary: a bad
//! object is listed with the paths of the files that use it, in text and
//! in JSON, and the exit status tells clean (0) from damage (1).

use std::path::Path;
use std::process::{Command, Output};

use chunk_store::{ObjectHasher, ObjectId};
use slicefs_cli::content;
use slicefs_cli::seed::run_seed;
use tempfile::TempDir;

/// `n` bytes from `seed` (no two chunks of one file are the same).
fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}

/// `slicefs [--json] scrub <store>`.
fn scrub(store: &Path, json: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_slicefs"));
    if json {
        cmd.arg("--json");
    }
    cmd.arg("scrub").arg(store).output().expect("run slicefs scrub")
}

/// The error of a read of `id` (the store keeps the damaged object in its
/// index, so the read gets to the record and refuses its bytes).
fn corrupt_cause(store: &Path, id: &ObjectId) -> String {
    let cs = content::open_read_only(store).unwrap();
    assert!(cs.contains(id), "the open keeps the damaged object in its index");
    match cs.read(id) {
        Err(e @ chunk_store::Error::Corrupt(_)) => e.to_string(),
        other => panic!("a read of the damaged object gives {other:?}, not Corrupt"),
    }
}

/// Flip one byte of the record of the largest chunk of `bytes`, in the
/// largest pack file (the seed sealed it with an `.idx`, so an open takes
/// its entries from the `.idx` and does not cut or drop the record).
/// Returns the ID of the chunk.
fn damage_largest_chunk(store: &Path, bytes: &[u8]) -> ObjectId {
    let r = chunk_store::chunk_ranges(bytes).into_iter().max_by_key(|r| r.len()).unwrap();
    assert!(r.len() >= 4096, "{r:?}");
    let id = chunk_store::Blake3_256.id(&bytes[r]);
    let pack = std::fs::read_dir(store.join("packs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "pack"))
        .max_by_key(|p| std::fs::metadata(p).unwrap().len())
        .unwrap();
    let mut p = std::fs::read(&pack).unwrap();
    let at = p.windows(id.0.len()).position(|w| w == id.0).expect("the record of the chunk");
    p[at + 100] ^= 0x5a;
    std::fs::write(&pack, &p).unwrap();
    let cause = corrupt_cause(store, &id);
    assert!(cause.starts_with("damaged data: object"), "{cause}");
    id
}

/// Tests, [Shared chunk]: two files with the same content share every
/// chunk. One damaged chunk names both files, and scrub exits 1.
#[test]
fn shared_chunk_damage_lists_both_files_and_exits_1() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let bytes = data(31, 256 << 10);
    std::fs::write(src.join("a.bin"), &bytes).unwrap();
    std::fs::write(src.join("b.bin"), &bytes).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();

    let out = scrub(&store, false);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "clean store: {text}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.lines().any(|l| l == "Status           : clean"), "{text}");

    let id = damage_largest_chunk(&store, &bytes);
    let hex = id.to_hex();

    let out = scrub(&store, false);
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "damaged store: {text}\n{err}");
    assert!(text.contains(&hex[..18]), "the short ID {}: {text}", &hex[..18]);
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert!(lines.contains(&"live: /a.bin") && lines.contains(&"live: /b.bin"), "{text}");
    assert!(text.lines().any(|l| l == "Status           : damaged"), "{text}");
    assert!(err.contains("scrub found damage"), "{err}");

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "--json, damaged store: {stdout}");
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let damaged = v["damaged"].as_array().expect("a damaged list");
    assert_eq!(damaged.len(), 1, "{stdout}");
    let d = &damaged[0];
    assert_eq!(d["object"], hex.as_str(), "{stdout}");
    assert_eq!(d["error"], "damaged", "{stdout}");
    let file = |path: &str| serde_json::json!({ "root": "live", "version": null, "path": path });
    assert_eq!(d["files"], serde_json::json!([file("/a.bin"), file("/b.bin")]), "{stdout}");
    assert_eq!(d["files_total"], 2, "{stdout}");
    assert_eq!(v["bad_objects"], 1, "{stdout}");
    assert_eq!(v["damaged_truncated"], false, "{stdout}");
    assert!(v["objects_verified"].as_u64().is_some_and(|n| n > 0), "{stdout}");
    assert_eq!(v["status"], "damaged", "{stdout}");
}

/// `slicefs <args>`.
fn slicefs(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// Tests, [Shared chunk], the snapshot case: the same damaged chunk under
/// the live root and under snapshot 1 gives the paths of both roots.
#[test]
fn shared_chunk_damage_lists_the_paths_of_each_snapshot() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let bytes = data(37, 256 << 10);
    std::fs::write(src.join("a.bin"), &bytes).unwrap();
    std::fs::write(src.join("b.bin"), &bytes).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let out = slicefs(&["snapshot".as_ref(), "create".as_ref(), store.as_os_str(), "--name".as_ref(), "s1".as_ref()]);
    assert!(out.status.success(), "snapshot create: {}", String::from_utf8_lossy(&out.stderr));
    let id = damage_largest_chunk(&store, &bytes);

    let out = scrub(&store, false);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    for want in ["live: /a.bin", "live: /b.bin", "snapshot 1: /a.bin", "snapshot 1: /b.bin"] {
        assert!(lines.contains(&want), "{want}: {text}");
    }

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let damaged = v["damaged"].as_array().expect("a damaged list");
    assert_eq!(damaged.len(), 1, "{stdout}");
    let d = &damaged[0];
    assert_eq!(d["object"], id.to_hex().as_str(), "{stdout}");
    let file = |root: &str, version: Option<u64>, path: &str| serde_json::json!({ "root": root, "version": version, "path": path });
    let want = serde_json::json!([
        file("live", None, "/a.bin"),
        file("live", None, "/b.bin"),
        file("snapshot", Some(1), "/a.bin"),
        file("snapshot", Some(1), "/b.bin"),
    ]);
    assert_eq!(d["files"], want, "{stdout}");
    assert_eq!(d["files_total"], 4, "{stdout}");
    assert_eq!(v["corrupted_roots"], 2, "{stdout}");
    assert_eq!(v["roots_verified"], 2, "{stdout}");
    assert_eq!(v["bad_objects"], 1, "{stdout}");
}

/// Output, [Exit codes]: a folder with no store exits 2; with `--json`,
/// stderr is a JSON error.
#[test]
fn no_store_exits_2() {
    let dir = TempDir::new().unwrap();
    let out = scrub(dir.path(), false);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("store not found"), "{err}");

    let out = scrub(dir.path(), true);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.starts_with("{\"error\""), "{err}");
    assert!(out.stdout.is_empty(), "{}", String::from_utf8_lossy(&out.stdout));
}

/// `--json`: the error line is valid JSON, also when the message has a
/// quote, a backslash and a newline (the store path is in the message).
#[test]
fn json_error_line_is_escaped() {
    let dir = TempDir::new().unwrap();
    let odd = dir.path().join("a\"b\\c\nd");
    std::fs::create_dir(&odd).unwrap();
    let out = scrub(&odd, true);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    let line = err.lines().next().unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"));
    let msg = v["error"].as_str().expect("error string");
    assert!(msg.contains("a\"b\\c"), "{msg}");
}

/// Output, [Exit codes]: a legacy store (a `dictionary.bin`) exits 2.
#[test]
fn legacy_store_exits_2() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("dictionary.bin"), b"").unwrap();
    let out = scrub(dir.path(), false);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("legacy"), "{err}");
}

/// Tests, [Shared chunk]: a clean store exits 0, and the JSON says clean.
#[test]
fn clean_store_json_exits_0() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(41, 64 << 10)).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert_eq!(v["status"], "clean", "{stdout}");
    assert_eq!(v["damaged"], serde_json::json!([]), "{stdout}");
    assert_eq!(v["bad_objects"], 0, "{stdout}");
    assert_eq!(v["damaged_truncated"], false, "{stdout}");
    assert_eq!(v["errors"], serde_json::json!([]), "{stdout}");
}

/// Docs, [Docs]: `scrub --help` has the summary line and the exit status
/// block of `SCRUB_EXIT_HELP`.
#[test]
fn scrub_help_has_the_exit_status_block() {
    let out = slicefs(&["scrub".as_ref(), "--help".as_ref()]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    // clap can drop the period at the end of the summary line.
    assert!(stdout.contains("Check every stored object and list the files that a bad object damages"), "{stdout}");
    let lines: Vec<&str> = stdout.lines().collect();
    for want in slicefs_cli::cli::SCRUB_EXIT_HELP.lines() {
        assert!(lines.contains(&want), "{want:?}: {stdout}");
    }
    for line in slicefs_cli::cli::SCRUB_EXIT_HELP.lines() {
        assert!(line.len() < 80 && !line.contains('\t'), "{line:?}");
    }
    // One line per option (clap drops the period at the end).
    assert!(stdout.contains("Path to the SliceFS block store directory"), "{stdout}");
    assert!(stdout.contains("--json"), "{stdout}");
    // `-h` shows the block too.
    let out = slicefs(&["scrub".as_ref(), "-h".as_ref()]);
    let short = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{short}");
    assert!(short.contains(slicefs_cli::cli::SCRUB_EXIT_HELP), "{short}");
}
