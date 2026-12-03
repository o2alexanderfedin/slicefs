//! The damage report of `slicefs scrub` (#159), on the real binary: a bad
//! object is listed with the paths of the files that use it, in text and
//! in JSON, and the exit status tells clean (0) from damage (1).

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use chunk_store::{ObjectHasher, ObjectId};
use metadata::registry::{RefEntry, RefId, RefKind};
use metadata::store_io::get_value;
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::content;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::seed::run_seed;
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

/// Open the store as a mount does (attached to its default branch), with a
/// write log per operation.
fn open_fs(store: &Path) -> SliceFsFilesystem {
    let next = std::fs::read_dir(store.join("segments"))
        .unwrap()
        .filter_map(|e| {
            let n = e.ok()?.file_name().to_string_lossy().to_string();
            n.strip_prefix("segment-")?.strip_suffix(".seg")?.parse::<u64>().ok()
        })
        .max()
        .unwrap_or(0)
        + 1;
    let io = Arc::new(Mutex::new(content::store_io(store).unwrap()));
    let mut meta = common::load_attached(store, io.clone());
    meta.set_wal(create_wal(WalConfig::PerOp, store, next).unwrap());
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

/// A store whose seed holds `big.bin` (the bytes `big`).
fn seeded_with_big(big: &[u8]) -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), big).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    (dir, store)
}

/// CMT-03: a parent commit that GC removed is pruned, not damage. Scrub
/// never reads parents, so it finds nothing and exits 0.
#[test]
fn a_pruned_parent_gives_no_scrub_finding() {
    let (_dir, store) = seeded_with_big(&data(51, 128 << 10));
    let fs = open_fs(&store);
    write_file(&fs, "one.txt", b"first change");
    let parent = fs.meta().commit_head().unwrap();
    write_file(&fs, "two.txt", b"second change");
    let head = fs.meta().commit_head().unwrap();
    assert_ne!(head, parent);
    fs.gc_online(&AtomicBool::new(false)).unwrap().expect("not stopped");
    assert!(get_value(fs.content(), &parent).is_err(), "the parent commit is gone after the GC");
    assert!(get_value(fs.content(), &head).is_ok(), "the head commit stays");
    close_fs(fs);

    let out = scrub(&store, true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert_eq!(v["bad_objects"], 0, "{stdout}");
    assert_eq!(v["damaged"], serde_json::json!([]), "{stdout}");
}

/// Phase 36 review WR-03: a parent that a ref names is kept whole by every
/// GC, so if it is gone, that is damage. `root log` of main must fail on it,
/// not end the chain with `(pruned)`; scrub reports it too. The damage here:
/// a GC whose roots leave out the tag on the parent (a GC bug).
#[test]
fn root_log_fails_on_a_parent_that_a_ref_names_and_that_is_gone() {
    let (_dir, store) = seeded_with_big(&data(54, 64 << 10));
    let fs = open_fs(&store);
    write_file(&fs, "one.txt", b"first change");
    let parent = fs.meta().commit_head().unwrap();
    put_ref_on_head(&fs, RefKind::Tag, 9, Some("t"));
    write_file(&fs, "two.txt", b"second change");
    let head = fs.meta().commit_head().unwrap();
    assert_ne!(head, parent);
    close_fs(fs);
    let log = |store: &Path| slicefs(&["root".as_ref(), "log".as_ref(), store.as_os_str(), "main".as_ref()]);
    let out = log(&store);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    // The damage: a GC with the head only as its roots frees the parent.
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    let root = state.head.as_ref().unwrap().root;
    let cs = content::open(&store).unwrap();
    let roots = metadata::gc::GcRoots { meta_roots: vec![root], file_roots: vec![head] };
    slicefs_cli::gc::gc_on_open_store(&cs, &roots, true).unwrap();
    assert!(get_value(&cs, &parent).is_err(), "the GC freed the parent");
    cs.close().unwrap();
    drop(cs);

    let out = log(&store);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(1), "{stdout}{stderr}");
    assert!(!stdout.contains("(pruned)"), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "the head commit is printed: {stdout}");
    assert!(stderr.contains(&parent.to_hex()), "{stderr}");
    assert_eq!(scrub(&store, true).status.code(), Some(1), "scrub reports the lost target of the tag");
}

/// A ref of `kind` on the head commit of `fs`, with the name `name`.
/// Returns its ID.
fn put_ref_on_head(fs: &SliceFsFilesystem, kind: RefKind, seed: u8, name: Option<&str>) -> RefId {
    let id = RefId::new_v7(1_700_000_000_000, [seed; 10]);
    let props = name.map(|n| BTreeMap::from([("name".to_owned(), n.to_owned())])).unwrap_or_default();
    let entry = RefEntry { id, kind, target: fs.meta().head_commit().unwrap(), created_at: 1_700_000_000, parent: None, props };
    fs.meta().put_ref(entry).unwrap();
    id
}

/// The store of `a_tag_only_chunk_is_scrubbed`: a tag `v1` on the seed
/// commit, then `big.bin` (the bytes `big`) removed from the head, so only
/// the tag holds it. The store is clean. Returns the ID of the tag.
fn tag_only_store(big: &[u8]) -> (TempDir, std::path::PathBuf, RefId) {
    let (dir, store) = seeded_with_big(big);
    let fs = open_fs(&store);
    let tag = put_ref_on_head(&fs, RefKind::Tag, 7, Some("v1"));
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
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    let lens = state.registry.short_prefix_lens();
    let (_, len) = state.registry.iter().zip(lens).find(|(e, _)| e.id == *id).expect("the ref is in the registry");
    id.hex()[..len].to_owned()
}

/// GC-01: scrub takes its roots from `gc_roots`, so a tree that only a tag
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
    put_ref_on_head(&fs, RefKind::Branch, 8, Some("b2"));
    put_ref_on_head(&fs, RefKind::Tag, 9, Some("t1"));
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
