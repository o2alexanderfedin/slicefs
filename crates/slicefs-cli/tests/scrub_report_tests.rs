//! The damage report of `slicefs scrub` (#159), on the real binary: a bad
//! object is listed with the paths of the files that use it, in text and
//! in JSON, and the exit status tells clean (0) from damage (1).

mod common;

use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use chunk_store::{ObjectHasher, ObjectId};
use metadata::names::{RefId, RefKind};
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::content;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::test_flow::{create_seed_clone, create_seed_clone_full, create_seed_clone_with};
use slicefs_traits::metadata::MetadataStore;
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
    let app = common::app(None);
    let cs = slicefs_cli::open::open_read_only(&app, store).unwrap();
    match cs.read(id) {
        Err(e @ chunk_store::Error::Corrupt(_)) => e.to_string(),
        other => panic!("a read of the damaged object gives {other:?}, not Corrupt"),
    }
}

/// Flip one byte of the record of the largest chunk of `bytes`, in the pack
/// file that has it. Returns the ID of the chunk.
fn damage_largest_chunk(store: &Path, bytes: &[u8]) -> ObjectId {
    let r = chunk_store::chunk_ranges(bytes).into_iter().max_by_key(|r| r.len()).unwrap();
    assert!(r.len() >= 4096, "{r:?}");
    let id = chunk_store::Blake3_256.id(&bytes[r]);
    common::damage_object(store, &id);
    let cause = corrupt_cause(store, &id);
    assert!(cause.starts_with("damaged data:"), "{cause}");
    id
}

/// Tests, [Shared chunk]: two files with the same content share every
/// chunk. One damaged chunk names both files, and scrub exits 1.
#[test]
fn shared_chunk_damage_lists_both_files_and_exits_1() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let bytes = data(31, 256 << 10);
    std::fs::write(src.join("a.bin"), &bytes).unwrap();
    std::fs::write(src.join("b.bin"), &bytes).unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &src, "base", None).unwrap();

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

/// Tests, [Shared chunk]: a clean store exits 0, and the JSON says clean.
#[test]
fn clean_store_json_exits_0() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(41, 64 << 10)).unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &src, "base", None).unwrap();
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
    assert!(stdout.contains("Check objects reachable from current refs and list affected files"), "{stdout}");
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

/// Open the store as a mount does (attached to its default branch), with a
/// write log per operation.
fn open_fs(store: &Path) -> SliceFsFilesystem {
    let (io, log) = common::branch_io(store);
    let io = Arc::new(Mutex::new(io));
    let mut meta = common::load_attached_with(store, io.clone(), &log);
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()))
}

fn close_fs(fs: SliceFsFilesystem) {
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
}

fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = fs.test_create(1, name, 0o644, 0, 0, 0).unwrap();
    fs.test_write(fh, 0, bytes).unwrap();
    fs.test_release(ino, fh).unwrap();
}

/// A store whose seed holds `big.bin` (the bytes `big`). The branch of this
/// host is the only ref: the tag of the seed is deleted after the clone, so a
/// later head without `big.bin` leaves it to the refs that a test makes.
fn seeded_with_big(big: &[u8]) -> (TempDir, std::path::PathBuf) {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), big).unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &src, "base", None).unwrap();
    slicefs_cli::roots::delete(&app, &store, "base", false, false).unwrap();
    (dir, store)
}

/// A ref of `kind` on the head commit of `fs`, with the name `name`.
/// Returns its ID.
fn put_ref_on_head(store: &Path, fs: &SliceFsFilesystem, kind: RefKind, seed: u8, name: Option<&str>) -> RefId {
    let app = common::app(None);
    let refs = slicefs_cli::open::ref_map_for_write(&app, store).unwrap();
    let host = refs.resolve(&slicefs_cli::host::default_branch().unwrap(), |_| true).unwrap();
    assert_eq!(host.commit_key(), fs.meta().head_commit().unwrap(), "the head is committed");
    let fresh = metadata::names::Fresh { ms: 1_700_000_000_000, rand: [seed; 10] };
    match kind {
        RefKind::Pin => refs.pin(host.commit_key(), &host, name, None, fresh).unwrap().id,
        kind => refs.clone_ref(&host, kind, name, fresh).unwrap().id,
    }
}

/// The store of `a_tag_only_chunk_is_scrubbed`: a tag `v1` on the seed
/// commit, then `big.bin` (the bytes `big`) removed from the head, so only
/// the tag holds it. The store is clean. Returns the ID of the tag.
fn tag_only_store(big: &[u8]) -> (TempDir, std::path::PathBuf, RefId) {
    let (dir, store) = seeded_with_big(big);
    let fs = open_fs(&store);
    let tag = put_ref_on_head(&store, &fs, RefKind::Tag, 7, Some("v1"));
    fs.simulate_unlink(1, "big.bin").unwrap();
    write_file(&fs, "other.bin", &data(53, 4 << 10));
    close_fs(fs);

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "clean before the damage: {stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    (dir, store, tag)
}

/// The shortest unique prefix of the ID of the ref `id`, as `root list`
/// shows it.
fn short_id(store: &Path, id: &RefId) -> String {
    let app = common::app(None);
    let infos = slicefs_cli::open::ref_map(&app, store).unwrap().list_all().unwrap();
    let lens = metadata::names::short_prefix_lens(&infos);
    let (_, len) = infos.iter().zip(lens).find(|(e, _)| e.id == *id).expect("the ref is in the listing");
    id.hex()[..len].to_owned()
}

/// GC-01: scrub walks the commit of every ref, so a tree that only a tag
/// reaches is verified: a damaged chunk of a file that only the tag still
/// holds is found.
#[test]
fn a_tag_only_chunk_is_scrubbed() {
    let big = data(52, 256 << 10);
    let (_dir, store, _) = tag_only_store(&big);

    damage_largest_chunk(&store, &big);

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert_eq!(v["bad_objects"], 1, "{stdout}");
}

/// #788: scrub checks reachability, not all physical pack bytes. The
/// identical damaged pack must remain after the final retaining tag is
/// deleted, with no collector run between the two scrub commands.
#[test]
fn scrub_does_not_scan_unreferenced_pack_damage() {
    let big = data(52, 256 << 10);
    let (_dir, store, _) = tag_only_store(&big);
    let range = chunk_store::chunk_ranges(&big).into_iter().max_by_key(|r| r.len()).unwrap();
    let id = chunk_store::Blake3_256.id(&big[range]);
    let (pack, original) = common::damage_object(&store, &id);
    let damaged_bytes = std::fs::read(&pack).unwrap();
    assert_ne!(damaged_bytes, original);

    let out = scrub(&store, true);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{v}");
    assert_eq!(v["bad_objects"], 1, "{v}");

    let app = common::app(None);
    slicefs_cli::roots::delete(&app, &store, "v1", false, false).unwrap();
    let out = scrub(&store, true);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{v}");
    assert_eq!(v["status"], "clean", "{v}");
    assert_eq!(v["bad_objects"], 0, "{v}");
    assert_eq!(std::fs::read(&pack).unwrap(), damaged_bytes);
}

/// OPS-01, [Per-ref check] and [Labels]: the path pass walks the tree of
/// each ref too. A bad chunk of a file that only the tag `v1` holds is
/// listed with the tag: `root: "ref"`, the full ID of the tag in `ref`, and
/// the path; the text line is `ref <short ID> (v1): <path>`.
#[test]
fn a_tag_only_chunk_names_the_tag_path() {
    let big = data(52, 256 << 10);
    let (_dir, store, tag) = tag_only_store(&big);
    let id = damage_largest_chunk(&store, &big);

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let d = &v["damaged"][0];
    assert_eq!(d["object"], id.to_hex().as_str(), "{stdout}");
    let want = serde_json::json!([{ "root": "ref", "version": null, "ref": tag.to_string(), "path": "/big.bin" }]);
    assert_eq!(d["files"], want, "{stdout}");
    assert_eq!(d["files_total"], 1, "{stdout}");
    assert_eq!(v["roots_verified"], 2, "the head tree and the tag tree: {stdout}");
    assert_eq!(v["corrupted_roots"], 1, "the tag tree: {stdout}");
    assert_eq!(v["damaged_truncated"], false, "{stdout}");

    let out = scrub(&store, false);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}");
    let line = format!("  ref {} (v1): /big.bin", short_id(&store, &tag));
    assert!(text.lines().any(|l| l == line), "{line:?}: {text}");
}

/// OPS-01, [Per-ref check]: a branch and a tag on the head commit have the
/// head tree, so scrub reads and walks that tree one time. A bad chunk of
/// a head file has one use (`live`), and one root is read.
#[test]
fn refs_on_one_tree_are_walked_once() {
    let big = data(57, 256 << 10);
    let (_dir, store) = seeded_with_big(&big);
    let fs = open_fs(&store);
    put_ref_on_head(&store, &fs, RefKind::Branch, 8, Some("b2"));
    put_ref_on_head(&store, &fs, RefKind::Tag, 9, Some("t1"));
    close_fs(fs);
    damage_largest_chunk(&store, &big);

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let d = &v["damaged"][0];
    assert_eq!(d["files"], serde_json::json!([{ "root": "live", "version": null, "path": "/big.bin" }]), "{stdout}");
    assert_eq!(d["files_total"], 1, "{stdout}");
    assert_eq!(v["roots_verified"], 1, "{stdout}");
    assert_eq!(v["corrupted_roots"], 1, "{stdout}");
}

/// A damaged chunk of a spilled xattr value: the text report names the
/// file with the xattr.
#[test]
fn a_damaged_xattr_value_names_the_xattr() {
    let (_dir, store) = seeded_with_big(&data(55, 8 << 10));
    let value = data(56, 200 << 10);
    let fs = open_fs(&store);
    write_file(&fs, "x.txt", b"small");
    let (ino, _) = fs.test_lookup(1, "x.txt").unwrap();
    fs.test_setxattr(ino, "user.big", &value).unwrap();
    close_fs(fs);

    damage_largest_chunk(&store, &value);

    let out = scrub(&store, false);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.lines().any(|l| l.trim() == "live: /x.txt (xattr user.big)"), "{text}");
}

/// OPS-02 (plan 41-22): a damaged object is reported with the ref that reaches
/// it. The tag `t` is the only ref that holds `big.bin`: the branch `a` and the
/// head are made after the file is gone. A clean store reports no finding and
/// exits 0.
#[test]
fn scrub_names_the_ref_of_a_damaged_object() {
    let big = data(61, 256 << 10);
    let (_dir, store) = seeded_with_big(&big);
    let fs = open_fs(&store);
    let tag = put_ref_on_head(&store, &fs, RefKind::Tag, 3, Some("t"));
    fs.simulate_unlink(1, "big.bin").unwrap();
    write_file(&fs, "other.bin", &data(62, 4 << 10));
    fs.meta().commit().unwrap();
    put_ref_on_head(&store, &fs, RefKind::Branch, 4, Some("a"));
    close_fs(fs);

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "clean: {stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert_eq!(v["damaged"], serde_json::json!([]), "{stdout}");

    let id = damage_largest_chunk(&store, &big);
    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let damaged = v["damaged"].as_array().expect("a damaged list");
    assert_eq!(damaged.len(), 1, "{stdout}");
    assert_eq!(damaged[0]["object"], id.to_hex().as_str(), "{stdout}");
    assert_eq!(damaged[0]["error"], "damaged", "{stdout}");
    let via = format!("ref {} (t)", short_id(&store, &tag));
    assert_eq!(damaged[0]["via"], serde_json::json!([via]), "only the tag reaches it: {stdout}");

    // The text report says it too.
    let out = scrub(&store, false);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.lines().any(|l| l.trim() == format!("via {via}")), "{text}");
}

/// Owner order 2026-12-04: one hash for each store, chunks up to 16 MiB. A store
/// with SHA-256 and chunks of 1/4/16 MiB scrubs clean, and a damaged chunk of
/// it is a `damaged` find, as on the default store.
#[test]
fn scrub_checks_a_sha256_store_with_16mib_chunks() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), data(71, 24 << 20)).unwrap();
    let store = dir.path().join("store");
    let profile = content::parse_chunk_profile("1024/4096/16384").unwrap();
    create_seed_clone_with(&app, &store, &src, "base", Some("sha256"), Some(profile)).unwrap();

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert_eq!((v["status"].as_str(), v["bad_objects"].as_u64()), (Some("clean"), Some(0)), "{stdout}");
    assert!(v["objects_verified"].as_u64().is_some_and(|n| n >= 4), "{stdout}");

    // A chunk of the file: a SHA-256 object of kind 0 that the head reaches.
    let es = slicefs_cli::open::collector_store(&app, &store).unwrap();
    let reader = storage_engine::Reader::open_branch(&es, &slicefs_cli::host::default_branch().unwrap(), false).unwrap();
    let mut chunk = None;
    storage_engine::walk(&reader, &metadata::refs::SliceRefs, &mut |id, kind, data| {
        if kind == metadata::kinds::K_CHUNK && data.len() > (1 << 20) {
            chunk.get_or_insert(ObjectId(id.0));
        }
        Ok(())
    })
    .unwrap();
    let id = chunk.expect("a chunk of 1 MiB or more");
    assert_eq!(id.tag(), chunk_store::hasher_by_name("sha256").unwrap().tag());
    common::damage_object(&store, &id);

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert_eq!(v["damaged"][0]["object"], id.to_hex().as_str(), "{stdout}");
    assert_eq!(v["damaged"][0]["error"], "damaged", "{stdout}");
    assert_eq!(v["bad_objects"], 1, "{stdout}");
}

/// One collector round with no grace, as `slicefs gc` runs it.
fn collect_now(store: &Path) -> storage_engine::Collected {
    let opts = chunk_store::Options { read_only: false, ..metadata::refs::options() };
    let es = chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(store).unwrap(), &opts).unwrap();
    let collect = storage_engine::CollectOptions { grace: std::time::Duration::ZERO, ..storage_engine::CollectOptions::default() };
    storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect).unwrap()
}

/// #730: a damaged filter is not user-data damage; the ordinary file walk
/// cannot see it. The forced GC repair also rebuilds when coverage is intact.
#[test]
fn scrub_reports_index_bytes_and_gc_can_rebuild_them() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("file.bin"), data(62, 256 << 10)).unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &src, "base", None).unwrap();
    collect_now(&store);

    let es = slicefs_cli::open::collector_store(&app, &store).unwrap();
    let ix = storage_engine::store_index::StoreIndex::open(&es, storage_engine::store_index::IndexCfg::default()).unwrap().unwrap();
    let shard = ix.manifest().shards.iter().find(|s| s.filter.is_some()).unwrap();
    let filter = shard.filter.unwrap();
    drop(ix);

    assert_eq!(scrub(&store, false).status.code(), Some(0));
    // Flip one byte of the filter's bitset, without touching its tail or
    // changing the content-addressed file name.
    let path = store.join("snap").join(filter.key.path());
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    drop(es);
    let out = scrub(&store, true);
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{report}");
    assert_eq!(report["bad_objects"], 0, "{report}");
    let errors = report["errors"].as_array().unwrap();
    assert!(errors.iter().any(|e| e.as_str().is_some_and(|s| s.contains(&filter.to_string()) && s.contains("--rebuild-index"))), "{report}");

    let out = Command::new(env!("CARGO_BIN_EXE_slicefs")).args(["gc", "--rebuild-index"]).arg(&store).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("store index: built "));
    let out = scrub(&store, false);
    assert_eq!(out.status.code(), Some(0), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

/// What a mount and a collector do while `scrub` or `stats` runs (WR-02 of the
/// Phase 41 review): the branch gets a new head without `big.bin`, and a
/// collector round with no grace runs. With no hold it frees what only the
/// old head has.
fn commit_and_collect(store: &Path) {
    let fs = open_fs(store);
    assert!(matches!(slicefs_cli::handlers::handle_unlink(&fs, 1, "big.bin"), slicefs_cli::handlers::EmptyResult::Ok));
    write_file(&fs, "small.txt", b"small");
    close_fs(fs);
    collect_now(store);
}

/// After the command: with its hold gone, a round frees what only the old head
/// had. So the hold, and nothing else, kept it during the command.
fn freed_after(store: &Path) {
    let done = collect_now(store);
    assert!(done.packs >= 1, "a round after the command frees the old head: {done:?}");
}

/// WR-02: every read of `scrub` goes through a hold of the commit that it
/// reads. The head that scrub read at its start is kept while scrub runs, also
/// when the branch moves on and a collector round runs: a healthy store is
/// clean.
#[test]
fn scrub_holds_the_head_that_it_reads() {
    let app = common::app(None);
    let (_dir, store) = seeded_with_big(&data(7, 3 << 20));
    let mut ran = false;
    let report = slicefs_cli::scrub::scrub_after_head(&app, &store, false, &mut || {
        commit_and_collect(&store);
        ran = true;
    })
    .unwrap();
    assert!(ran);
    assert!(report.is_clean(), "{report:?}");
    freed_after(&store);
}

/// WR-02: `stats` reads the head through a hold too.
#[test]
fn stats_holds_the_head_that_it_reads() {
    let big = data(8, 3 << 20);
    let (_dir, store) = seeded_with_big(&big);
    let stats = slicefs_cli::stats::store_stats_after_head(&common::app(None), &store, &mut || commit_and_collect(&store)).unwrap();
    assert_eq!(stats.logical_bytes, big.len() as u64, "the stats of the head that was read at the start");
    freed_after(&store);
}

/// The test-only ro_compat flag line: this build does not know the flag, so
/// the default `App` reads the store and refuses a write.
const RO_FLAG: &str = "ro_compat test-ro-feature r-test";

/// [`seeded_with_big`] with a header that has the unknown ro_compat flag. The
/// seed and the delete of its tag run with an `App` that knows the flag, as a
/// newer release would: this build refuses to write the store.
fn seeded_ro_with_big(big: &[u8]) -> (TempDir, std::path::PathBuf) {
    let app = common::builder(slicefs::Config::default()).known_flag("test-ro-feature").build().unwrap();
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), big).unwrap();
    let store = dir.path().join("store");
    create_seed_clone_full(&app, &store, &src, "base", None, None, None, &[RO_FLAG.to_string()]).unwrap();
    slicefs_cli::roots::delete(&app, &store, "base", false, false).unwrap();
    (dir, store)
}

/// Another host: a SliceFS that knows the flag, with its own local folder and
/// other host ids, mounts the store, makes a new head without `big.bin`, and
/// unmounts. Then a collector with no lease proof (a bare store handle) runs
/// a round with no grace. With no hold, it frees what only the old head has.
fn commit_and_collect_on_another_host(store: &Path) {
    let local = store.parent().unwrap().join("host2-local");
    let config = slicefs::Config::builder().branch(common::branch()).local_dir(local).build().unwrap();
    let host2 = common::builder(config)
        .known_flag("test-ro-feature")
        .host_ids(storage_engine::HostIds::new(Some([0x51; 16]), Some([0x52; 16])))
        .build()
        .unwrap();
    let w = slicefs_cli::mount::start(&host2, store, &slicefs_cli::mount::StartArgs::default(), None).expect("host 2 mounts for writing");
    assert!(matches!(slicefs_cli::handlers::handle_unlink(&w.fs, 1, "big.bin"), slicefs_cli::handlers::EmptyResult::Ok));
    write_file(&w.fs, "small.txt", b"small");
    w.fs.meta().commit().unwrap();
    w.stop();
    collect_now(store);
}

/// #356: scrub of an ro_compat store holds the head that it reads, as scrub of
/// a normal store does, so the collector of another host frees nothing that
/// scrub reads. The report has no read error.
#[test]
fn scrub_of_a_ro_compat_store_holds_against_a_collector_of_another_host() {
    let app = common::app(None);
    let (_dir, store) = seeded_ro_with_big(&data(17, 3 << 20));
    let mut ran = false;
    let report = slicefs_cli::scrub::scrub_after_head(&app, &store, false, &mut || {
        commit_and_collect_on_another_host(&store);
        ran = true;
    })
    .unwrap();
    assert!(ran);
    assert!(report.is_clean(), "{report:?}");
    freed_after(&store);
}

/// #356: `stats` of an ro_compat store holds the head that it reads too.
#[test]
fn stats_of_a_ro_compat_store_holds_against_a_collector_of_another_host() {
    let big = data(18, 3 << 20);
    let (_dir, store) = seeded_ro_with_big(&big);
    let stats = slicefs_cli::stats::store_stats_after_head(&common::app(None), &store, &mut || commit_and_collect_on_another_host(&store)).unwrap();
    assert_eq!(stats.logical_bytes, big.len() as u64, "the stats of the head that was read at the start");
    freed_after(&store);
}
