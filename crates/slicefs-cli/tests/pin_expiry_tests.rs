//! Binary and library tests of the pin commands (PIN-01) and the expiry pass
//! (PIN-02) on refs that are engine names: a pin is the engine tag
//! `pin/<uuid>`, a temporary branch is the engine branch `tmp/<uuid>`, and the
//! sweep deletes ended ones by name. No FUSE mount.

pub mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use metadata::names::{Fresh, RefId, RefKind, RefMap};
use slicefs_cli::mount::{start, StartArgs};
use slicefs_cli::test_flow::create_seed_clone;
use slicefs_cli::handlers;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// The name of the branch of this host.
fn host() -> &'static str {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(|| slicefs_cli::host::default_branch().unwrap())
}

/// A seeded store with one small file.
fn seeded() -> (TempDir, PathBuf) {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &src, "base", None).unwrap();
    (dir, store)
}

fn slicefs(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// `slicefs <group> <sub> <store> <extra...>`.
fn run(group: &str, sub: &str, store: &Path, extra: &[&str]) -> Output {
    let mut args: Vec<&std::ffi::OsStr> = vec![group.as_ref(), sub.as_ref(), store.as_os_str()];
    args.extend(extra.iter().map(|a| -> &std::ffi::OsStr { a.as_ref() }));
    slicefs(&args)
}

fn ok(out: &Output) -> String {
    assert!(out.status.success(), "the command failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn refused(out: &Output) -> String {
    assert_eq!(out.status.code(), Some(1), "the command must be refused: {}", String::from_utf8_lossy(&out.stdout));
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn pin_id(out: &Output) -> RefId {
    RefId::parse(ok(out).trim_end()).expect("a pin ID")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

fn fresh(n: u8) -> Fresh {
    Fresh { ms: now_ms(), rand: [n; 10] }
}

fn refs(store: &Path) -> RefMap {
    let app = common::app(None);
    slicefs_cli::open::ref_map_for_write(&app, store).unwrap()
}

fn pins(store: &Path) -> Vec<RefId> {
    let app = common::app(None);
    slicefs_cli::open::ref_map(&app, store).unwrap().list(&[RefKind::Pin]).unwrap().into_iter().map(|p| p.id).collect()
}

/// The names in the root directory of the tree of the commit that the ref `sel`
/// names.
fn files_of(store: &Path, sel: &str) -> Vec<String> {
    let app = common::app(None);
    let map = slicefs_cli::open::ref_map(&app, store).unwrap();
    let info = map.resolve(sel, |_| true).unwrap();
    let cs = map.open_front(&info).unwrap();
    let head = metadata::commit::read_head(&cs, &info.head).unwrap();
    let io = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(&cs))));
    let meta = metadata::store::DictMetadataStore::load_from_root(io, &head.root).unwrap();
    let mut names: Vec<String> = meta.list_directory(1).unwrap().into_iter().map(|e| e.name).filter(|n| n != "." && n != "..").collect();
    names.sort();
    let _ = cs.close();
    names
}

/// A mount of the branch of this host that adds `name` and unmounts cleanly.
fn add_file(store: &Path, name: &str) {
    let app = common::app(None);
    let started = start(&app, store, &StartArgs::default(), None).expect("the mount starts");
    match handlers::handle_create(&started.fs, 1, name, 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => {
            assert!(matches!(handlers::handle_release(&started.fs, ino, fh), handlers::EmptyResult::Ok));
        }
        _ => panic!("create {name}"),
    }
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

/// The commits of the log of `sel`, newest first.
fn log_keys(store: &Path, sel: &str) -> Vec<ObjectKey> {
    let app = common::app(None);
    let map = slicefs_cli::open::ref_map(&app, store).unwrap();
    let info = map.resolve(sel, |_| true).unwrap();
    let mut keys = Vec::new();
    map.log(&info, &mut |item| {
        if let metadata::names::LogItem::Commit(k, _) = item {
            keys.push(k);
        }
        Ok(true)
    })
    .unwrap();
    keys
}

// ── pin add, list, rm ────────────────────────────────────────────────────────

/// PIN-01: a pin at a ref keeps its commit after the branch moved on; a fresh
/// read of the pin reads every file of that commit.
#[test]
fn a_pin_at_a_ref_keeps_its_commit_after_the_owner_branch_moved_on() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let id = pin_id(&run("pin", "add", &store, &["--ref", host(), "--name", "old"]));
    add_file(&store, "b.txt");
    assert_eq!(files_of(&store, host()), ["a.txt", "b.txt"]);
    assert_eq!(files_of(&store, &id.to_string()), ["a.txt"], "the pin has the commit that it was made at");
    let info = slicefs_cli::open::ref_map(&app, &store).unwrap().resolve("old", |k| k == RefKind::Pin).unwrap();
    assert_eq!(info.engine_name, format!("pin/{id}"));
}

/// The plan test: `pin add <hash>` of an older commit of another branch (found
/// by walking the log of that branch) makes `pin/<uuid>`; a fresh read of the pin
/// reads every file of that commit.
#[test]
fn pin_add_of_a_commit_of_another_branch_reads_back_whole() {
    let (_dir, store) = seeded();
    let first = log_keys(&store, host())[0];
    add_file(&store, "b.txt");
    add_file(&store, "c.txt");
    let log = log_keys(&store, host());
    assert_eq!(log.len(), 3);
    // A second branch: the holder of the commit is found by walking the
    // histories of the refs (no `--ref`).
    ok(&run("root", "create", &store, &["--name", "other"]));
    let id = pin_id(&run("pin", "add", &store, &[&first.to_hex()]));
    assert_eq!(files_of(&store, &id.to_string()), ["a.txt"]);
    let second = log[1];
    let id2 = pin_id(&run("pin", "add", &store, &[&second.to_hex()]));
    assert_eq!(files_of(&store, &id2.to_string()), ["a.txt", "b.txt"]);
    // Both pins hold their commit when the branch is deleted.
    ok(&run("root", "delete", &store, &[host(), "--force"]));
    assert_eq!(files_of(&store, &id.to_string()), ["a.txt"]);
    assert_eq!(files_of(&store, &id2.to_string()), ["a.txt", "b.txt"]);
    let v: serde_json::Value = serde_json::from_str(&ok(&slicefs(&["--json".as_ref(), "pin".as_ref(), "add".as_ref(), store.as_os_str(), "--ref".as_ref(), "other".as_ref()]))).unwrap();
    assert_eq!(v["expires_at"], serde_json::Value::Null);
}

#[test]
fn pin_list_shows_pins_only() {
    let (_dir, store) = seeded();
    ok(&run("root", "create", &store, &["--name", "b2"]));
    let id = pin_id(&run("pin", "add", &store, &["--ref", host(), "--name", "p1"]));
    let v: serde_json::Value = serde_json::from_str(&ok(&slicefs(&["--json".as_ref(), "pin".as_ref(), "list".as_ref(), store.as_os_str()]))).unwrap();
    let rows = v["refs"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{v}");
    assert_eq!((rows[0]["id"].as_str(), rows[0]["kind"].as_str(), rows[0]["name"].as_str()), (Some(id.to_string().as_str()), Some("pin"), Some("p1")));
}

#[test]
fn pin_rm_removes_the_pin() {
    let (_dir, store) = seeded();
    let id = pin_id(&run("pin", "add", &store, &["--ref", host()]));
    let out = ok(&run("pin", "rm", &store, &[&id.to_string()]));
    assert!(out.starts_with(&format!("removed pin {id}; commit ")), "{out}");
    assert!(pins(&store).is_empty());
    // A tombstone: the pin is gone from the engine listing.
    assert!(chunk_store::engine::dir_store(&store).unwrap().tag(&format!("pin/{id}")).is_err());
}

#[test]
fn pin_rm_takes_pins_only() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let err = refused(&run("pin", "rm", &store, &[host()]));
    assert!(err.contains("is a branch; this command does not take that kind"), "{err}");
    assert_eq!(slicefs_cli::open::ref_map(&app, &store).unwrap().list_all().unwrap().len(), 2, "the tag of the seed and the branch of this host stay");
}

#[test]
fn pin_add_refuses_bad_targets_and_writes_nothing() {
    let (_dir, store) = seeded();
    let before = pins(&store).len();
    let bad_hash = refused(&run("pin", "add", &store, &["notahash"]));
    assert!(bad_hash.contains("is not a commit hash"), "{bad_hash}");
    // No hash and no `--ref` is a usage error of the command line (exit 2).
    assert_eq!(run("pin", "add", &store, &[]).status.code(), Some(2));
    let unknown = refused(&run("pin", "add", &store, &[&ObjectKey::example(9).to_hex()]));
    assert!(unknown.contains("no branch, tag or pin has the commit"), "{unknown}");
    let missing = refused(&run("pin", "add", &store, &["--ref", "nosuch"]));
    assert!(missing.contains("no ref matches"), "{missing}");
    let ttl = refused(&run("pin", "add", &store, &["--ref", host(), "--ttl", "7x"]));
    assert!(ttl.contains("the TTL 7x is refused"), "{ttl}");
    assert_eq!(pins(&store).len(), before, "nothing was made");
}

/// PIN-01: `--ttl` is stored as an absolute end time.
#[test]
fn pin_ttl_is_an_absolute_expiry() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let t0 = now_ms() / 1000;
    let id = pin_id(&run("pin", "add", &store, &["--ref", host(), "--ttl", "2h"]));
    let t1 = now_ms() / 1000;
    let info = slicefs_cli::open::ref_map(&app, &store).unwrap().resolve(&id.to_string(), |_| true).unwrap();
    let expires = info.props.expires.expect("an end time");
    assert!(expires >= t0 + 7_200 && expires <= t1 + 7_200, "{expires}");
}

/// REG-04: the names of a pin follow the rules of every ref, and the prefixes
/// pin/, tmp/ and sys/ are reserved.
#[test]
fn pin_names_follow_reg04() {
    let (_dir, store) = seeded();
    for bad in ["", "-x", "pin/x", "tmp/x", "sys/x"] {
        let err = refused(&run("pin", "add", &store, &["--ref", host(), "--name", bad]));
        assert!(err.contains("is refused"), "{bad:?}: {err}");
    }
    assert!(pins(&store).is_empty());
}

// ── the expiry pass ──────────────────────────────────────────────────────────

/// The plan test: an ended pin and an ended temporary branch are deleted by the
/// sweep (`slicefs gc`, and the next changing command); a pin with no end time
/// stays.
#[test]
fn an_expired_pin_and_temp_are_deleted_by_the_sweep() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let map = refs(&store);
    let host_ref = map.resolve(host(), |_| true).unwrap();
    let ended = map.pin(host_ref.commit_key(), &host_ref, Some("ended"), Some(10), fresh(1)).unwrap();
    let keep = map.pin(host_ref.commit_key(), &host_ref, Some("keep"), None, fresh(2)).unwrap();
    let temp = map.create_temp(Some(10), fresh(3)).unwrap();
    assert_eq!(temp.kind, RefKind::Temp);
    assert_eq!(temp.engine_name, format!("tmp/{}", temp.id));

    let out = slicefs(&["gc".as_ref(), store.as_os_str()]);
    let text = ok(&out);
    assert!(text.contains("expiry: removed 2 ended ref(s)"), "{text}");
    let left: Vec<RefId> = slicefs_cli::open::ref_map(&app, &store).unwrap().list_all().unwrap().into_iter().map(|r| r.id).collect();
    assert!(left.contains(&keep.id), "a pin with no end time stays");
    assert!(!left.contains(&ended.id) && !left.contains(&temp.id), "the ended refs are gone: {left:?}");
    // A tombstone stays in the engine for each.
    let es = chunk_store::engine::dir_store(&store).unwrap();
    assert!(es.tag(&ended.engine_name).is_err() && es.branch(&temp.engine_name).is_err());
}

/// PIN-02: a changing command deletes an ended pin first, and says so.
#[test]
fn a_mutating_command_removes_an_ended_pin_first() {
    let (_dir, store) = seeded();
    let map = refs(&store);
    let host_ref = map.resolve(host(), |_| true).unwrap();
    let ended = map.pin(host_ref.commit_key(), &host_ref, None, Some(5), fresh(1)).unwrap();
    let out = run("root", "create", &store, &["--name", "x"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("removed expired ref {}", ended.id)), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(pins(&store).is_empty());
}

/// PIN-02: while the clock is behind the newest ref, nothing is deleted.
#[test]
fn expiry_waits_while_the_clock_is_behind() {
    let (_dir, store) = seeded();
    let map = refs(&store);
    let host_ref = map.resolve(host(), |_| true).unwrap();
    // A pin made in the future: the clock of the command is behind it.
    let future = Fresh { ms: (now_ms() / 1000 + 1_000_000) * 1000, rand: [4; 10] };
    let pin = map.pin(host_ref.commit_key(), &host_ref, None, Some(5), future).unwrap();
    let out = slicefs(&["gc".as_ref(), store.as_os_str()]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    assert!(err.contains("expiry skipped") && err.contains("behind"), "{err}");
    assert_eq!(pins(&store), vec![pin.id]);
}

/// A reader never expires anything: `pin list` shows an ended pin that no command
/// deleted yet.
#[test]
fn readers_never_expire() {
    let (_dir, store) = seeded();
    let map = refs(&store);
    let host_ref = map.resolve(host(), |_| true).unwrap();
    let ended = map.pin(host_ref.commit_key(), &host_ref, None, Some(5), fresh(1)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&ok(&slicefs(&["--json".as_ref(), "pin".as_ref(), "list".as_ref(), store.as_os_str()]))).unwrap();
    assert_eq!(v["refs"][0]["id"], ended.id.to_string());
    assert_eq!(v["refs"][0]["expires_at"], 5);
    ok(&run("root", "log", &store, &[host()]));
    assert_eq!(pins(&store), vec![ended.id], "no reader deleted it");
}

/// PIN-02: a mount start deletes ended refs; a temporary branch that a writer
/// holds stays.
#[test]
fn mount_start_removes_ended_refs() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let map = refs(&store);
    let host_ref = map.resolve(host(), |_| true).unwrap();
    let ended = map.pin(host_ref.commit_key(), &host_ref, None, Some(5), fresh(1)).unwrap();
    let started = start(&app, &store, &StartArgs::default(), None).expect("the mount starts");
    assert!(!pins(&store).contains(&ended.id), "the mount start ran the pass");
    started.stop();
}

/// A bad `expires` cannot be made: the end time is a number in the note, so a
/// note that does not read lists as damaged and never stops the store.
#[test]
fn a_damaged_note_never_stops_the_store() {
    let (_dir, store) = seeded();
    // A tag with a note that does not decode, made by the engine.
    let opts = metadata::refs::options();
    let es = chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(&store).unwrap(), &opts).unwrap();
    let w = storage_engine::Writer::open(&es).unwrap();
    let head = es.branch(host()).unwrap();
    let reader = storage_engine::Reader::open_branch(&es, host(), true).unwrap();
    w.publish_from("pin/00000000-0000-7000-8000-000000000001", &reader, head.root, head.kind, &[1, 2, 3]).unwrap();
    w.close().unwrap();
    reader.close().unwrap();

    let v: serde_json::Value = serde_json::from_str(&ok(&slicefs(&["--json".as_ref(), "pin".as_ref(), "list".as_ref(), store.as_os_str()]))).unwrap();
    assert_eq!(v["refs"].as_array().unwrap().len(), 1, "{v}");
    assert!(v["refs"][0]["damaged"].is_string(), "{v}");
    let gc = slicefs(&["gc".as_ref(), store.as_os_str()]);
    assert!(gc.status.success(), "{}", String::from_utf8_lossy(&gc.stderr));
    assert!(String::from_utf8_lossy(&gc.stderr).contains("a note that does not read"), "{}", String::from_utf8_lossy(&gc.stderr));
    ok(&run("root", "create", &store, &["--name", "still-works"]));
}
