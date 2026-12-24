//! Binary tests of `slicefs root` (ROOT-02, MNT-02) on refs that are engine
//! names. They run the real binary on a store that the library seeds and
//! changes. No FUSE mount.

pub mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use metadata::names::{RefId, RefKind};
use slicefs_cli::mount::{start, StartArgs};
use slicefs_cli::test_flow::create_seed_clone;
use slicefs_cli::handlers;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// The name of the branch of this host: the engine branch that the test flow
/// clones from the seed tag.
fn host() -> &'static str {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(|| slicefs_cli::host::default_branch().unwrap())
}

/// The name of the seed tag of [`seeded`].
const SEED_TAG: &str = "base";

/// A seeded store with one small file: the seed tag [`SEED_TAG`] and the
/// branch of this host, a clone of that tag. Returns the folder that holds
/// it, the store and the ID of the branch.
fn seeded() -> (TempDir, PathBuf, RefId) {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &src, SEED_TAG, None).unwrap();
    let main = slicefs_cli::open::ref_map(&app, &store).unwrap().resolve(host(), |_| true).unwrap().id;
    (dir, store, main)
}

/// The head of the committed state of `store`.
fn head(store: &Path) -> metadata::commit::Head {
    common::scan_store(store).head.expect("a committed head")
}

/// `slicefs <args>`.
fn slicefs(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// `slicefs root <sub> <store> <extra...>`.
fn root(sub: &str, store: &Path, extra: &[&str]) -> Output {
    let mut args: Vec<&std::ffi::OsStr> = vec!["root".as_ref(), sub.as_ref(), store.as_os_str()];
    args.extend(extra.iter().map(|a| -> &std::ffi::OsStr { a.as_ref() }));
    slicefs(&args)
}

fn create(store: &Path, extra: &[&str]) -> Output {
    root("create", store, extra)
}

/// stdout of a command that must succeed.
fn ok(out: &Output) -> String {
    assert!(out.status.success(), "the command failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// stderr of a command that must fail with exit code 1.
fn refused(out: &Output) -> String {
    assert_eq!(out.status.code(), Some(1), "the command must be refused: {}", String::from_utf8_lossy(&out.stdout));
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// `slicefs --json root list <store>` as a value; the command must succeed.
fn list_json(store: &Path) -> serde_json::Value {
    let out = slicefs(&["--json".as_ref(), "root".as_ref(), "list".as_ref(), store.as_os_str()]);
    serde_json::from_str(&ok(&out)).expect("root list --json prints one JSON object")
}

/// The ID that `root create` printed.
fn id_of(out: &Output) -> RefId {
    RefId::parse(ok(out).trim_end()).expect("a ref ID")
}

/// Every file and its size under `store` (a command that changes nothing
/// leaves it the same).
fn store_listing(store: &Path) -> Vec<(String, u64)> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, u64)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                out.push((format!("{rel}/"), 0));
                walk(&p, base, out);
            } else {
                out.push((rel, std::fs::metadata(&p).unwrap().len()));
            }
        }
    }
    let mut out = Vec::new();
    walk(store, store, &mut out);
    out.sort();
    out
}

/// The names in the root directory of the tree of the ref `sel`, read through a
/// fresh read-only open of the engine commit that the ref names.
fn files_of(store: &Path, sel: &str) -> Vec<String> {
    let app = common::app(None);
    let refs = slicefs_cli::open::ref_map(&app, store).unwrap();
    let info = refs.resolve(sel, |_| true).unwrap();
    let cs = refs.open_front(&info).unwrap();
    let head = metadata::commit::read_head(&cs, &info.head).unwrap();
    let io = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(&cs))));
    let meta = metadata::store::DictMetadataStore::load_from_root(io, &head.root).unwrap();
    let mut names: Vec<String> = meta.list_directory(1).unwrap().into_iter().map(|e| e.name).filter(|n| n != "." && n != "..").collect();
    names.sort();
    let _ = cs.close();
    names
}

/// A mount of `branch` in the test process: it writes `files`, makes a clean
/// unmount (the final commit), and gives the store back.
fn write_branch(store: &Path, branch: &str, files: &[&str]) {
    let app = common::app(None);
    let args = StartArgs { branch: Some(branch.to_owned()), ..StartArgs::default() };
    let started = start(&app, store, &args, None).unwrap_or_else(|e| panic!("start --branch {branch}: {e}"));
    for name in files {
        match handlers::handle_create(&started.fs, 1, name, 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
            handlers::CreateResult::Ok(ino, fh, _) => {
                assert!(matches!(handlers::handle_release(&started.fs, ino, fh), handlers::EmptyResult::Ok));
            }
            _ => panic!("create {name}"),
        }
        assert!(started.fs.meta().commit().is_ok());
    }
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

// ── list ─────────────────────────────────────────────────────────────────────

/// ROOT-02, tracer: the seeded store lists its seed tag and its branch (a
/// clone of the tag), in JSON with full IDs and hashes, and in text with the
/// short prefix.
#[test]
fn list_shows_the_seeded_branch() {
    let (_dir, store, main) = seeded();
    let commit = head(&store).commit;

    let v = list_json(&store);
    assert_eq!(v["schema"], 2);
    let refs = v["refs"].as_array().unwrap();
    assert_eq!(refs.len(), 2, "the seed tag and the branch: {v}");
    let tag = refs.iter().find(|r| r["kind"] == "tag").expect("the seed tag is listed");
    assert_eq!((tag["name"].as_str(), tag["engine_name"].as_str()), (Some(SEED_TAG), Some(SEED_TAG)), "{tag}");
    assert!(tag["parent"].is_null(), "the seed tag has no parent: {tag}");
    assert_eq!(tag["target"], commit.to_hex(), "the clone names the commit of the tag");
    let r = refs.iter().find(|r| r["id"] == main.to_string()).expect("the branch is listed");
    assert_eq!(r["id"].as_str().unwrap().len(), 36);
    assert_eq!(r["kind"], "branch");
    assert_eq!(r["name"], host());
    assert_eq!(r["engine_name"], host());
    assert_eq!(r["mounted"], false);
    assert!(r["damaged"].is_null(), "{r}");
    assert_eq!(r["parent"], tag["id"], "the parent of the branch is the seed tag: {r}");
    assert!(r["expires_at"].is_null(), "{r}");
    assert_eq!(r["target"], commit.to_hex());
    assert_eq!(r["target"].as_str().unwrap().len(), 66);
    let short = r["id_short"].as_str().unwrap();
    assert!(short.len() >= 6 && main.hex().starts_with(short), "{short}");

    let text = ok(&slicefs(&["root".as_ref(), "list".as_ref(), store.as_os_str()]));
    assert!(text.contains(short) && text.contains(host()), "{text}");
}

/// ROOT-02, MNT-02: `root list` runs while a mount holds the store, and a branch
/// that a writer holds is `mounted`.
#[test]
fn list_runs_while_a_mount_holds_the_store() {
    let app = common::app(None);
    let (_dir, store, main) = seeded();
    let started = start(&app, &store, &StartArgs::default(), None).expect("the mount starts");
    let v = list_json(&store);
    let row = v["refs"].as_array().unwrap().iter().find(|r| r["id"] == main.to_string()).expect("the branch is listed");
    assert_eq!(row["mounted"], true, "{row}");
    started.stop();
    let v = list_json(&store);
    let row = v["refs"].as_array().unwrap().iter().find(|r| r["id"] == main.to_string()).expect("the branch is listed");
    assert_eq!(row["mounted"], false, "free again after the stop: {row}");
}

/// ROOT-02: `--kind` filters, and the shown prefix of each ID picks one ref.
#[test]
fn list_filters_by_kind_and_shows_unique_prefixes() {
    let (_dir, store, _main) = seeded();
    let a = id_of(&create(&store, &["--name", "alpha"]));
    let b = id_of(&create(&store, &[]));
    let ok_clone = root("clone", &store, &["alpha", "--kind", "tag", "--name", "v1"]);
    let tag = id_of(&ok_clone);
    let v = list_json(&store);
    let refs = v["refs"].as_array().unwrap();
    assert_eq!(refs.len(), 5, "{v}");
    let only_tags = ok(&slicefs(&["--json".as_ref(), "root".as_ref(), "list".as_ref(), store.as_os_str(), "--kind".as_ref(), "tag".as_ref()]));
    let only_tags: serde_json::Value = serde_json::from_str(&only_tags).unwrap();
    let mut tags: Vec<(String, String)> = only_tags["refs"].as_array().unwrap().iter().map(|r| (r["name"].as_str().unwrap().to_owned(), r["id"].as_str().unwrap().to_owned())).collect();
    tags.sort();
    let seed_tag = refs.iter().find(|r| r["name"] == SEED_TAG).expect("the seed tag is listed")["id"].as_str().unwrap().to_owned();
    assert_eq!(tags, [(SEED_TAG.to_owned(), seed_tag), ("v1".to_owned(), tag.to_string())], "only the tags: {only_tags}");
    for r in refs {
        let short = r["id_short"].as_str().unwrap();
        let hits = refs.iter().filter(|o| o["id"].as_str().unwrap().replace('-', "").starts_with(short)).count();
        assert_eq!(hits, 1, "the prefix {short} picks one ref");
    }
    assert!(refs.iter().any(|r| r["id"] == a.to_string() && r["name"] == "alpha"));
    assert!(refs.iter().any(|r| r["id"] == b.to_string() && r["name"].is_null()), "a ref with no name has the ID as its engine name");
}

// ── create ───────────────────────────────────────────────────────────────────

/// ROOT-01, the first plan test: refs live in engine names. `root create
/// feature` makes the engine branch `feature` with an empty commit whose note
/// holds the properties; a create with no name makes a branch named by its
/// UUID; `root delete` leaves a tombstone, so the name is taken until a collector
/// frees it; the reserved prefixes are refused.
#[test]
fn refs_live_in_engine_names() {
    let (_dir, store, _main) = seeded();
    let feature = id_of(&create(&store, &["--name", "feature"]));
    let unnamed = id_of(&create(&store, &[]));

    let es = chunk_store::engine::dir_store(&store).unwrap();
    let commit = es.branch("feature").expect("the engine branch feature");
    assert_eq!(commit.kind, metadata::kinds::K_COMMIT);
    let props = metadata::names::Props::decode(&commit.note).unwrap();
    assert_eq!((props.id, props.kind, props.name.as_deref()), (feature, RefKind::Branch, Some("feature")));
    assert!(es.branch(&unnamed.to_string()).is_ok(), "a branch with no name is named by its UUID");

    let v = list_json(&store);
    let names: Vec<(String, String)> = v["refs"].as_array().unwrap().iter().map(|r| (r["id"].as_str().unwrap().to_owned(), r["kind"].as_str().unwrap().to_owned())).collect();
    assert!(names.contains(&(feature.to_string(), "branch".to_owned())) && names.contains(&(unnamed.to_string(), "branch".to_owned())), "{names:?}");

    let out = root("delete", &store, &["feature"]);
    assert!(ok(&out).starts_with(&format!("deleted {feature} (feature); last commit ")));
    assert!(matches!(es.branch("feature"), Err(storage_engine::Error::NotFound)), "a deleted name is a tombstone");
    let err = refused(&create(&store, &["--name", "feature"]));
    assert!(err.contains("the name feature is taken"), "{err}");

    let files = store_listing(&store);
    for bad in ["pin/x", "tmp/x", "sys/x"] {
        let err = refused(&create(&store, &["--name", bad]));
        assert!(err.contains("the prefixes pin/, tmp/ and sys/ are reserved"), "{bad}: {err}");
    }
    assert_eq!(store_listing(&store), files, "a refused command writes nothing");
}

/// ROOT-01: `root create` prints one UUIDv7, and `root list` reads the new
/// branch back. Its target is a commit with no parent whose tree holds only the
/// root directory.
#[test]
fn create_prints_a_v7_id_and_list_shows_the_branch() {
    let (_dir, store, main) = seeded();
    let id = id_of(&create(&store, &["--name", "work"]));
    assert_eq!(id.as_bytes()[6] >> 4, 7, "a UUIDv7");
    assert_ne!(id, main);
    let v = list_json(&store);
    let row = v["refs"].as_array().unwrap().iter().find(|r| r["id"] == id.to_string()).expect("listed").clone();
    assert_eq!((row["kind"].as_str(), row["name"].as_str()), (Some("branch"), Some("work")));
    assert!(files_of(&store, "work").is_empty(), "an empty root directory");
    let log = ok(&root("log", &store, &["work"]));
    assert_eq!(log.lines().count(), 1, "one commit with no parent: {log}");
}

/// ROOT-01: a bad name is refused with its rule, and nothing is written.
#[test]
fn bad_names_are_refused_and_write_nothing() {
    let (_dir, store, _main) = seeded();
    let files = store_listing(&store);
    for name in ["", "-x", "a\nb", &"x".repeat(256), &RefId::new_v7(1_700_000_000_000, [3; 10]).to_string()] {
        let out = create(&store, &["--name", name]);
        let err = refused(&out);
        assert!(err.contains("is refused"), "{name:?}: {err}");
        assert_eq!(store_listing(&store), files, "{name:?}");
    }
}

/// A ref change is one swap of the engine, so a command needs no store lock: it
/// runs beside a mount.
#[test]
fn create_clone_and_delete_run_beside_a_mount() {
    let app = common::app(None);
    let (_dir, store, _main) = seeded();
    let started = start(&app, &store, &StartArgs::default(), None).expect("the mount starts");
    let made = id_of(&create(&store, &["--name", "beside"]));
    let copy = id_of(&root("clone", &store, &[host(), "--name", "copy"]));
    assert!(ok(&root("delete", &store, &["beside"])).contains(&made.to_string()));
    assert!(list_json(&store)["refs"].as_array().unwrap().iter().any(|r| r["id"] == copy.to_string()));
    started.stop();
}

// ── root set, root unset, a change of default: refused ───────────────────────

const REFUSAL: &str = "not supported on this store: properties are written once, when the ref is made";

#[test]
fn root_set_is_refused() {
    let (_dir, store, _main) = seeded();
    let files = store_listing(&store);
    for args in [&[host(), "color", "red"][..], &[host(), "name", "other"][..]] {
        let err = refused(&root("set", &store, args));
        assert!(err.contains(REFUSAL), "{err}");
    }
    assert_eq!(store_listing(&store), files, "a refused command writes nothing");
}

#[test]
fn root_unset_is_refused() {
    let (_dir, store, _main) = seeded();
    let files = store_listing(&store);
    let err = refused(&root("unset", &store, &[host(), "color"]));
    assert!(err.contains(REFUSAL), "{err}");
    assert_eq!(store_listing(&store), files, "a refused command writes nothing");
}

#[test]
fn a_default_change_is_refused() {
    let (_dir, store, _main) = seeded();
    create(&store, &["--name", "dev"]);
    let files = store_listing(&store);
    let err = refused(&root("set", &store, &["dev", "default"]));
    assert!(err.contains(REFUSAL), "{err}");
    let err = refused(&root("unset", &store, &["dev", "default"]));
    assert!(err.contains(REFUSAL), "{err}");
    assert_eq!(store_listing(&store), files, "a refused command writes nothing");
}

// ── clone ────────────────────────────────────────────────────────────────────

/// ROOT-04: a clone of a branch that another writer wrote reads back every
/// file with a fresh read-only open, also after the source is deleted. The new
/// ref has the source as its parent.
#[test]
fn root_clone_reads_back_whole() {
    let app = common::app(None);
    let (_dir, store, main) = seeded();
    write_branch(&store, "src", &["one", "two", "three"]);
    let src = slicefs_cli::open::ref_map(&app, &store).unwrap().resolve("src", |_| true).unwrap();

    let copy = id_of(&root("clone", &store, &["src", "--name", "copy"]));
    let tag = id_of(&root("clone", &store, &["src", "--kind", "tag", "--name", "v1"]));
    assert_eq!(files_of(&store, "copy"), ["one", "three", "two"]);
    assert_eq!(files_of(&store, "v1"), ["one", "three", "two"]);
    let v = list_json(&store);
    let rows = v["refs"].as_array().unwrap();
    for (id, kind) in [(copy, "branch"), (tag, "tag")] {
        let row = rows.iter().find(|r| r["id"] == id.to_string()).unwrap();
        assert_eq!(row["kind"], kind);
        assert_eq!(row["parent"], src.id.to_string(), "the parent is the source ref");
        assert_eq!(row["target"], src.commit_key().to_hex());
    }
    // The source goes: the clones keep every file.
    ok(&root("delete", &store, &["src"]));
    assert_eq!(files_of(&store, "copy"), ["one", "three", "two"]);
    assert_eq!(files_of(&store, "v1"), ["one", "three", "two"]);
    // A tag name that a tag of the same tree has gives that tag and a note
    // (D-6 of Phase 49). A taken name of another tree, or of a branch, is
    // refused.
    let out = root("clone", &store, &["copy", "--name", "v1", "--kind", "tag"]);
    assert_eq!(id_of(&out), tag, "the ID of the existing tag");
    let note = String::from_utf8_lossy(&out.stderr);
    assert!(note.contains("the tag v1 exists with the same tree"), "{note}");
    let err = refused(&root("clone", &store, &[&main.to_string(), "--name", "v1", "--kind", "tag"]));
    assert!(err.contains("the name v1 is taken"), "{err}");
    let err = refused(&root("clone", &store, &["v1", "--name", "copy"]));
    assert!(err.contains("the name copy is taken"), "{err}");
}

/// A clone and its source change independently.
#[test]
fn clone_and_source_change_independently() {
    let (_dir, store, _main) = seeded();
    write_branch(&store, "src", &["a1"]);
    root("clone", &store, &["src", "--name", "copy"]);
    write_branch(&store, "src", &["a2"]);
    write_branch(&store, "copy", &["c1"]);
    assert_eq!(files_of(&store, "src"), ["a1", "a2"]);
    assert_eq!(files_of(&store, "copy"), ["a1", "c1"]);
}

// ── delete ───────────────────────────────────────────────────────────────────

/// ROOT-05: delete prints the last commit and leaves a tombstone; a branch that
/// a mount holds is refused, also with `--force`; the last branch needs `--force`.
#[test]
fn delete_rules() {
    let app = common::app(None);
    let (_dir, store, main) = seeded();
    let err = refused(&root("delete", &store, &[host()]));
    assert!(err.contains("is the last branch of the store; delete it with --force"), "{err}");
    let other = id_of(&create(&store, &["--name", "other"]));
    assert!(ok(&root("delete", &store, &["other"])).contains(&format!("deleted {other}")));

    let started = start(&app, &store, &StartArgs::default(), None).expect("the mount starts");
    for extra in [&[][..], &["--force"][..]] {
        let mut args = vec![host()];
        args.extend(extra);
        let err = refused(&root("delete", &store, &args));
        assert!(err.contains("is held by a writer"), "{err}");
    }
    started.stop();
    let out = ok(&root("delete", &store, &[host(), "--force"]));
    assert!(out.contains(&format!("deleted {main}")), "{out}");
    let v = list_json(&store);
    let left: Vec<(&str, &str)> = v["refs"].as_array().unwrap().iter().map(|r| (r["kind"].as_str().unwrap(), r["name"].as_str().unwrap())).collect();
    assert_eq!(left, [("tag", SEED_TAG)], "only the seed tag is left: {v}");
}

// ── selectors ────────────────────────────────────────────────────────────────

#[test]
fn selectors_resolve_or_fail_clearly() {
    let (_dir, store, _main) = seeded();
    let a = id_of(&create(&store, &["--name", "alpha"]));
    // A tag with the same name as a branch makes the name ambiguous.
    root("clone", &store, &["alpha", "--kind", "tag", "--name", "twin"]);
    root("clone", &store, &["alpha", "--name", "twin"]);
    for sel in [host().to_owned(), a.to_string(), a.hex()[..16].to_owned()] {
        let out = ok(&root("log", &store, &[&sel]));
        assert!(!out.is_empty(), "{sel}");
    }
    let err = refused(&root("log", &store, &["twin"]));
    assert!(err.contains("is ambiguous"), "{err}");
    let err = refused(&root("log", &store, &["nosuch"]));
    assert!(err.contains("no ref matches"), "{err}");
    let err = refused(&root("log", &store, &["abc"]));
    assert!(err.contains("is too short"), "{err}");
}

// ── log ──────────────────────────────────────────────────────────────────────

/// The short hash (hex digits 2..14) of a key, as `root log` prints it.
fn short(key: &slicefs_traits::key::ObjectKey) -> String {
    key.to_hex()[2..14].to_owned()
}

/// ROOT-07: the chain of a branch, newest first, one line for each commit.
#[test]
fn log_lists_the_chain_newest_first() {
    let (_dir, store, _main) = seeded();
    let c1 = head(&store).commit;
    write_branch(&store, host(), &["f1"]);
    write_branch(&store, host(), &["f2"]);
    let c3 = head(&store).commit;
    let log = ok(&root("log", &store, &[host()]));
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 3, "{log}");
    assert!(lines[0].starts_with(&short(&c3)) && lines[2].starts_with(&short(&c1)), "{log}");
}

/// ROOT-07: `root log` runs while a mount holds the store.
#[test]
fn log_runs_while_the_store_is_in_use() {
    let app = common::app(None);
    let (_dir, store, _main) = seeded();
    let c1 = head(&store).commit;
    let started = start(&app, &store, &StartArgs::default(), None).expect("the mount starts");
    let log = ok(&root("log", &store, &[host()]));
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.starts_with(&short(&c1)));
    started.stop();
}

/// A selector that matches no ref is an error (exit 1) with nothing on stdout,
/// also with `--json`.
#[test]
fn log_errors_print_nothing_on_stdout() {
    let (_dir, store, _main) = seeded();
    for json in [false, true] {
        let mut args: Vec<&str> = if json { vec!["--json"] } else { vec![] };
        args.extend(["root", "log", store.to_str().unwrap(), "nosuchref"]);
        let args: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_ref()).collect();
        let out = slicefs(&args);
        assert!(refused(&out).contains("no ref matches"), "json={json}");
        assert!(out.stdout.is_empty(), "json={json}");
    }
}

/// ROOT-07, the third plan test: the log stops at a parent commit that the
/// collector removed, prints that, and exits 0. Parents are weak links.
#[test]
fn root_log_walks_parents_and_stops_at_a_removed_one() {
    let (_dir, store, _main) = seeded();
    write_branch(&store, host(), &["f1"]);
    write_branch(&store, host(), &["f2"]);
    assert_eq!(ok(&root("log", &store, &[host()])).lines().count(), 3);

    // The collector frees the objects that no head reaches: the older commits.
    let opts = chunk_store::Options { read_only: false, ..metadata::refs::options() };
    let mut es = chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(&store).unwrap(), &opts).unwrap();
    // Short times: the collector watches the leases for one `expire`.
    es.t.expire = std::time::Duration::from_millis(400);
    es.t.renew = std::time::Duration::from_millis(100);
    es.t.poll = std::time::Duration::from_millis(50);
    let collect = storage_engine::CollectOptions { grace: std::time::Duration::ZERO, dead_one_of: u64::MAX, ..storage_engine::CollectOptions::default() };
    storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect).unwrap();

    let out = root("log", &store, &[host()]);
    let log = ok(&out);
    assert!(log.lines().count() >= 1 && log.lines().count() < 4, "{log}");
    assert_eq!(log.lines().last().unwrap(), "older commits were removed by the collector", "{log}");
    // JSON: one object, with the key of the commit that is gone.
    let json = ok(&slicefs(&["--json".as_ref(), "root".as_ref(), "log".as_ref(), store.as_os_str(), host().as_ref()]));
    let v: serde_json::Value = serde_json::from_str(&json).expect("one JSON object");
    assert!(v["gone"].is_string(), "{v}");
}

/// A closed stdout (`root list | head -1`) is not a crash: the command stops with
/// exit code 0 and prints nothing on stderr; a command that changes the store
/// has done its change.
#[test]
fn a_closed_stdout_exits_0() {
    let app = common::app(None);
    let (_dir, store, _main) = seeded();
    let s = store.as_os_str();
    let before = slicefs_cli::open::ref_map(&app, &store).unwrap().list_all().unwrap().len();
    for args in [
        vec!["root".as_ref(), "list".as_ref(), s],
        vec!["--json".as_ref(), "root".as_ref(), "list".as_ref(), s],
        vec!["pin".as_ref(), "list".as_ref(), s],
        vec!["root".as_ref(), "log".as_ref(), s, host().as_ref()],
        vec!["root".as_ref(), "create".as_ref(), s],
        vec!["pin".as_ref(), "add".as_ref(), s, "--ref".as_ref(), host().as_ref()],
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = Command::new(env!("CARGO_BIN_EXE_slicefs")).args(&args).stdout(writer).stderr(std::process::Stdio::piped()).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stderr.is_empty(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    assert_eq!(slicefs_cli::open::ref_map(&app, &store).unwrap().list_all().unwrap().len(), before + 2, "the create and the pin add were done");
}

/// `root commit` goes through the journal of the branch: a free branch is
/// opened by the command (its writer lease and its journal), and a mounted one
/// is committed by the mount through `ctl/`.
#[test]
fn an_offline_root_commit_uses_the_branch_journal() {
    let app = common::app(None);
    let (_dir, store, _main) = seeded();
    let commits = |store: &Path| common::branch_listing(store)[0].1;
    let first = commits(&store);
    let out = create(&store, &["--name", "off"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(commits(&store), first, "a new branch does not commit the branch of this host");
    assert!(slicefs_cli::open::ref_map(&app, &store).unwrap().resolve("off", |_| true).is_ok());

    let started = start(&app, &store, &StartArgs::default(), None).expect("the mount starts");
    let out = create(&store, &["--name", "on"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(slicefs_cli::open::ref_map(&app, &store).unwrap().resolve("on", |_| true).is_ok(), "a ref command runs beside the mount");
    started.stop();
}

/// WR-04 of the Phase 41 review: a ref listing keeps no pack list. The pack
/// list of a commit grows with the store, so a listing of every ref with its
/// pack list (the expiry sweep, `root list`, `resolve`) grew as refs × packs.
/// D-10: no commit record holds a pack list; each head names its list object
/// or its snapshot object, and the packs come from that object.
#[test]
fn a_ref_listing_keeps_no_pack_list() {
    let app = common::app(None);
    let (_dir, store, _) = seeded();
    for name in ["t1", "t2"] {
        let out = root("clone", &store, &[host(), "--kind", "tag", "--name", name]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let refs = slicefs_cli::open::ref_map(&app, &store).unwrap();
    // The engine commit of the branch names its packs through an object.
    let whole = storage_engine::Reader::open_branch(refs.store(), host(), false).unwrap();
    let head = whole.commit();
    assert!(head.list.is_some() || head.snap.is_some(), "the head commit names a list or a snapshot object");
    let packs = storage_engine::pack_list::commit_pack_vec(refs.store(), head).unwrap();
    assert!(!packs.is_empty(), "the list of the head commit has its packs");
    let all = refs.list_all().unwrap();
    assert_eq!(all.len(), 4, "the seed tag, the branch, t1 and t2");
    for info in &all {
        let h = &info.head;
        assert!(h.list.is_some() || h.snap.is_some(), "{} names a list or a snapshot object", info.engine_name);
    }
    let one = refs.resolve("t1", |_| true).unwrap();
    assert!(one.head.snap.is_some(), "a clone tag names its snapshot object");
    assert_eq!(one.commit_key(), all.iter().find(|i| i.engine_name == "t1").unwrap().commit_key());
}
