//! Tests of `slicefs root commit` (ROOT-06). A store is seeded and mounted
//! in the test process through `slicefs_cli::mount::start` and
//! `Started::stop`: nothing is mounted on the host. A crash is `flush_wal`
//! and then `stop` with no `shutdown` (the write log stays, as after a
//! `kill -9`). The command runs through the binary. On a store that a mount
//! holds (the `online_` tests), the binary runs with a 30 s deadline, and its
//! stdout and stderr go to files, so a client that waits for ever fails the
//! test and a full pipe cannot block it.

mod common;

use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use metadata::names::RefId;
use slicefs_cli::content;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::mount::{start, Started, StartArgs};
use slicefs_cli::test_flow::create_seed_clone;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// The name of the branch of this host: the branch that `seed` makes and a
/// mount writes.
fn host() -> &'static str {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(|| slicefs_cli::host::default_branch().unwrap())
}

/// A seeded store with one small file `a.txt`. Returns the folder that
/// holds it, the store and the ID of the branch of this host.
fn seeded() -> (TempDir, PathBuf, RefId) {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &src, "base", None).unwrap();
    let main = slicefs_cli::open::ref_map(&app, &store).unwrap().resolve(host(), |_| true).unwrap().id;
    (dir, store, main)
}

/// The scan of `store`.
fn scan(store: &Path) -> common::Scan {
    common::scan_store(store)
}

/// The head of the committed state of `store`.
fn head(store: &Path) -> metadata::commit::Head {
    scan(store).head.expect("a committed head")
}

/// `slicefs <args>`.
fn slicefs(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// Review IN-04: the help of `root commit` says that the expiry pass can
/// write when there is no change (the docs say so too).
#[test]
fn commit_help_names_the_writes_of_the_expiry_pass() {
    let out = slicefs(&["root".as_ref(), "commit".as_ref(), "--help".as_ref()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let help = String::from_utf8_lossy(&out.stdout).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        help.contains("With no change and no --snapshot, it prints the hash that the ref has and writes nothing, except the removals of the expiry pass when a ref has ended."),
        "{help}"
    );
}

/// `slicefs root <sub> <store> <extra...>`.
fn root(sub: &str, store: &Path, extra: &[&str]) -> Output {
    let mut args: Vec<&std::ffi::OsStr> = vec!["root".as_ref(), sub.as_ref(), store.as_os_str()];
    args.extend(extra.iter().map(|a| -> &std::ffi::OsStr { a.as_ref() }));
    slicefs(&args)
}

/// The tree of the commit `commit`, as a read-only metadata store.
fn tree_of(cs: &Arc<chunk_store::ChunkStore>, store: &Path, commit: &ObjectKey) -> metadata::store::DictMetadataStore {
    let mut io = metadata::store_io::NodeReader(Arc::clone(cs));
    let tree = metadata::commit::read_commit(&mut io, commit).unwrap_or_else(|e| panic!("commit {}: {e}", commit.to_hex())).tree;
    let sio = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(cs))));
    metadata::store::DictMetadataStore::load_from_root(sio, &tree).unwrap()
}

/// The bytes of the file `name` in the tree of the commit `commit`, read from
/// disk (`None` when the file or its content is gone).
fn file_in(store: &Path, commit: &ObjectKey, name: &str) -> Option<Vec<u8>> {
    let app = common::app(None);
    let cs = slicefs_cli::open::open_read_only(&app, store).unwrap();
    let meta = tree_of(&cs, store, commit);
    let ino = meta.lookup(1, name).ok()?;
    let manifest = meta.get_manifest(ino).ok()?;
    content::get_all(&cs, &manifest[0])
}

/// The commit that the ref `id` names in `store` now.
fn target_of(store: &Path, id: &RefId) -> ObjectKey {
    let app = common::app(None);
    slicefs_cli::open::ref_map(&app, store).unwrap().resolve(&id.to_string(), |_| true).expect("the ref is in the store").commit_key()
}

/// Create `name` in the root directory with `bytes`, through the request
/// handlers (they log each request).
fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
}

/// A crash: sync the write log, then stop with no `shutdown`.
fn crash(started: Started) {
    started.fs.meta().flush_wal().unwrap();
    started.stop();
}

/// `start` of `store` on the branch `branch` (`None`: the branch of this
/// host). The mount must start.
fn start_on(store: &Path, branch: Option<&str>) -> Started {
    let app = common::app(None);
    let args = StartArgs { branch: branch.map(str::to_string), ..StartArgs::default() };
    start(&app, store, &args, None).unwrap_or_else(|e| panic!("start --branch {branch:?}: {e}"))
}

/// A crash of a mount of `branch` after a write of `name` with `bytes`.
fn crash_with_write(store: &Path, branch: Option<&str>, name: &str, bytes: &[u8]) {
    let started = start_on(store, branch);
    write_file(&started.fs, name, bytes);
    crash(started);
    if branch.is_none() {
        assert!(!scan(store).log.is_empty(), "the crash leaves a write log");
    }
}

/// The text of stdout and stderr of a command that must succeed.
fn ok(out: &Output) -> (String, String) {
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
    assert!(out.status.success(), "the command failed: {stderr}");
    (stdout, stderr)
}

/// The `Replayed` line of `stderr`.
fn replayed_line(stderr: &str) -> &str {
    stderr.lines().find(|l| l.starts_with("Replayed ")).unwrap_or_else(|| panic!("no Replayed line: {stderr}"))
}

/// True when `line` is one commit hash: 66 hex digits.
fn is_hash(line: &str) -> bool {
    line.len() == 66 && line.bytes().all(|b| b.is_ascii_hexdigit())
}

/// ROOT-06 SC2, tracer: a crash left a write log of `main`. `root commit
/// <store> main -m replayed` replays it onto `main`, commits it with the
/// message, and prints the hash of that commit, which holds the writes. The
/// `Replayed` line goes to stderr.
#[test]
fn offline_commit_replays_the_log_of_the_ref_then_commits() {
    let (_dir, store, main) = seeded();
    crash_with_write(&store, None, "crash.txt", b"written before the crash");

    let (stdout, stderr) = ok(&root("commit", &store, &[host(), "-m", "replayed"]));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "one line on stdout: {stdout:?}");
    assert!(is_hash(lines[0]), "66 hex digits: {stdout:?}");
    let state = scan(&store);
    let tip = state.head.unwrap();
    assert_eq!(lines[0], tip.commit.to_hex(), "the printed hash is the head commit");
    assert_eq!(lines[0], target_of(&store, &main).to_hex(), "and the target of main");
    assert!(state.log.is_empty(), "the log was replayed and committed");
    assert_eq!(file_in(&store, &tip.commit, "crash.txt").as_deref(), Some(&b"written before the crash"[..]));

    let (log, _) = ok(&root("log", &store, &[host()]));
    assert!(log.lines().next().unwrap().ends_with("  replayed"), "the message is stored: {log}");
    assert!(replayed_line(&stderr).contains(&format!("from the write log of the branch {}", host())), "{stderr}");
    assert!(!stdout.contains("Replayed"), "{stdout}");
    // Only a mount logs its pack syncs: the replay of an offline command
    // prints no `[pack]` line.
    assert!(!stderr.contains("[pack]"), "{stderr}");
}

/// Every file under `store` (path relative to the store, and size), sorted:
/// a command that writes nothing leaves it the same.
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

/// The count of commits and of uncovered journal records of the branch of `store`.
fn segment_listing(store: &Path) -> Vec<(String, u64)> {
    common::branch_listing(store)
}

/// `root clone <store> <source> [--kind tag] --name <name>`: the new ID.
fn clone_ref(store: &Path, source: &str, name: &str, kind: Option<&str>) -> RefId {
    let mut extra = vec![source, "--name", name];
    if let Some(kind) = kind {
        extra.extend(["--kind", kind]);
    }
    let (stdout, _) = ok(&root("clone", store, &extra));
    RefId::parse(stdout.trim_end()).expect("a ref ID")
}

/// The text of stderr of a command that must fail with exit code 1.
fn refused(out: &Output) -> String {
    assert_eq!(out.status.code(), Some(1), "the command must be refused: {}", String::from_utf8_lossy(&out.stdout));
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The first line of `root log <store> <sel>`.
fn last_log_line(store: &Path, sel: &str) -> String {
    let (log, _) = ok(&root("log", store, &[sel]));
    log.lines().next().expect("a log line").to_owned()
}

/// ROOT-06 SC1 (research F3): with no write log and no ended ref, the
/// command prints the target of the ref and does not open the store for
/// writing: no file of the store changes, also with `-m`, which is then not
/// stored, and a note says so.
#[test]
fn offline_commit_with_nothing_to_do_writes_nothing() {
    let (_dir, store, main) = seeded();
    let target = target_of(&store, &main).to_hex();
    let (segments, files) = (segment_listing(&store), store_listing(&store));

    let (stdout, _) = ok(&root("commit", &store, &[host()]));
    assert_eq!(stdout, format!("{target}\n"));
    let (stdout, stderr) = ok(&root("commit", &store, &[host(), "-m", "note"]));
    assert_eq!(stdout, format!("{target}\n"), "the same hash");
    assert!(stderr.contains(&format!("note: ref {main} has no change since commit {target}; the message is not stored")), "{stderr}");

    assert_eq!(segment_listing(&store), segments, "no segment was written");
    assert_eq!(store_listing(&store), files, "no file of the store changed");
    assert!(!ok(&root("log", &store, &[host()])).0.contains("note"), "no commit carries the message");
}

/// ROOT-06, CONTEXT [root commit target]: without `<ref>` the command
/// commits the branch of this host (`--branch` names another). A host with no
/// such branch in the store is refused, and nothing is written.
#[test]
fn commit_without_a_ref_takes_the_branch_of_this_host() {
    let (_dir, store, _main) = seeded();
    let dev = clone_ref(&store, host(), "dev", None);
    crash_with_write(&store, Some("dev"), "d.txt", b"on dev");

    // `--branch dev`: the command recovers the journal of dev and commits it.
    let (stdout, _) = ok(&slicefs(&["--branch".as_ref(), "dev".as_ref(), "root".as_ref(), "commit".as_ref(), store.as_os_str()]));
    let tip = target_of(&store, &dev);
    assert_eq!(stdout, format!("{}\n", tip.to_hex()), "the branch dev was committed");
    assert_eq!(file_in(&store, &tip, "d.txt").as_deref(), Some(&b"on dev"[..]));

    let files = store_listing(&store);
    let out = slicefs(&["--branch".as_ref(), "nobody".as_ref(), "root".as_ref(), "commit".as_ref(), store.as_os_str()]);
    let err = refused(&out);
    assert!(err.contains(&format!("the branch nobody of this host is not in the store; give the ref: slicefs root commit {} <ref>", store.display())), "{err}");
    assert_eq!(store_listing(&store), files, "a refused command writes nothing");
}

/// CONTEXT [root commit kinds]: a tag and a pin name a fixed commit; each is
/// refused, and nothing is written.
#[test]
fn commit_refuses_a_tag_and_a_pin() {
    let (_dir, store, _main) = seeded();
    let tag = clone_ref(&store, host(), "t1", Some("tag"));
    let (stdout, _) = ok(&slicefs(&["pin".as_ref(), "add".as_ref(), store.as_os_str(), "--ref".as_ref(), host().as_ref(), "--name".as_ref(), "p1".as_ref()]));
    let pin = RefId::parse(stdout.trim_end()).expect("a pin ID");
    for (sel, id, kind) in [("t1", tag, "tag"), ("p1", pin, "pin")] {
        let files = store_listing(&store);
        let err = refused(&root("commit", &store, &[sel, "-m", "x"]));
        assert!(
            err.contains(&format!("ref {id} is a {kind}: a tag or a pin names a fixed commit and takes no commit; commit a branch or a temporary branch")),
            "{err}"
        );
        assert_eq!(store_listing(&store), files, "a refused command writes nothing");
    }
}

/// T-35-01: a message over the limit is refused before any write: the crash
/// log stays and no file changes. An empty message commits with no message.
#[test]
fn a_message_over_the_limit_is_refused_before_any_write() {
    let (_dir, store, _main) = seeded();
    crash_with_write(&store, None, "crash.txt", b"kept in the log");
    let files = store_listing(&store);

    let long = "x".repeat(metadata::commit::MAX_MESSAGE + 1);
    let err = refused(&root("commit", &store, &[host(), "-m", &long]));
    assert!(err.contains("the message is 65537 bytes; a commit message is at most 65536 bytes"), "{err}");
    assert!(!scan(&store).log.is_empty(), "the log is still there");
    assert_eq!(store_listing(&store), files, "a refused command writes nothing");

    ok(&root("commit", &store, &[host(), "-m", ""]));
    assert!(scan(&store).log.is_empty());
    assert!(last_log_line(&store, host()).ends_with("  -"), "an empty message is no message");
}

/// CONTEXT [Research F5], T-35-02: a crash log of `dev` is replayed onto
/// `dev` and committed with no message when the command selects the branch
/// `dev` (`--branch dev`) and names another ref; the other ref has no change,
/// so its target is printed and `-m` is not stored. Notes say both. Without
/// `--branch dev` the log of `dev` is not touched.
#[test]
fn offline_commit_of_another_ref_replays_its_owner_first() {
    let (_dir, store, main) = seeded();
    let dev = clone_ref(&store, host(), "dev", None);
    crash_with_write(&store, Some("dev"), "d.txt", b"on dev");
    let (main_before, dev_before) = (target_of(&store, &main), target_of(&store, &dev));

    // The branch of this host is selected: the log of dev stays.
    let (stdout, _) = ok(&root("commit", &store, &[host(), "-m", "m0"]));
    assert_eq!(stdout, format!("{}\n", main_before.to_hex()));
    assert_eq!(target_of(&store, &dev), dev_before, "the log of dev was not touched");

    let out = slicefs(&["--branch".as_ref(), "dev".as_ref(), "root".as_ref(), "commit".as_ref(), store.as_os_str(), host().as_ref(), "-m".as_ref(), "m1".as_ref()]);
    let (stdout, stderr) = ok(&out);
    assert_eq!(stdout, format!("{}\n", main_before.to_hex()), "main did not change");
    assert_eq!(target_of(&store, &main), main_before);
    let dev_after = target_of(&store, &dev);
    assert_ne!(dev_after, dev_before, "dev moved to the replay commit");
    assert_eq!(file_in(&store, &dev_after, "d.txt").as_deref(), Some(&b"on dev"[..]));
    assert!(!last_log_line(&store, "dev").contains("m1"), "the replay commit of dev has no message");
    assert!(!last_log_line(&store, host()).contains("m1"));

    assert!(replayed_line(&stderr).contains("from the write log of the branch dev"), "{stderr}");
    assert!(stderr.contains("note: the write log of the branch dev was replayed and committed with no message"), "{stderr}");
    assert!(
        stderr.contains(&format!("note: ref {main} has no change since commit {}; the message is not stored", main_before.to_hex())),
        "{stderr}"
    );
}

/// Research F15: with `--json`, stdout is one JSON line also after a replay;
/// the `Replayed` line is on stderr.
#[test]
fn commit_json_stays_one_line_after_a_replay() {
    let (_dir, store, main) = seeded();
    crash_with_write(&store, None, "crash.txt", b"json");

    let (stdout, stderr) = ok(&slicefs(&["--json".as_ref(), "root".as_ref(), "commit".as_ref(), store.as_os_str()]));
    assert_eq!(stdout.lines().count(), 1, "{stdout:?}");
    let j: serde_json::Value = serde_json::from_str(&stdout).expect("one JSON object");
    assert_eq!(j["ref"], main.to_string());
    assert_eq!(j["commit"], target_of(&store, &main).to_hex());
    assert_eq!(j["new"], true);
    assert!(j["tag"].is_null(), "{j}");
    assert!(!stdout.contains("Replayed"));
    replayed_line(&stderr);
}

/// A pin with the end time `expires` on the commit of the branch of this host,
/// made through the refs of `store`.
fn plant_pin(store: &Path, name: Option<&str>, expires: u64) -> RefId {
    let app = common::app(None);
    let refs = slicefs_cli::open::ref_map_for_write(&app, store).unwrap();
    let host = refs.resolve(host(), |_| true).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    refs.pin(host.commit_key(), &host, name, Some(expires), metadata::names::Fresh { ms: now, rand: [7; 10] }).unwrap().id
}

/// The carried rule "the expiry pass runs at the start of each changing
/// command": `root commit` runs it when a ref has ended (with no ended ref
/// it writes nothing, see `offline_commit_with_nothing_to_do_writes_nothing`).
#[test]
fn commit_runs_the_expiry_pass_only_for_an_ended_ref() {
    let app = common::app(None);
    let (_dir, store, main) = seeded();
    let id = plant_pin(&store, Some("old"), 1);

    let (stdout, stderr) = ok(&root("commit", &store, &[host()]));
    assert_eq!(stdout, format!("{}\n", target_of(&store, &main).to_hex()));
    assert!(stderr.contains(&format!("removed expired ref {id}")), "{stderr}");
    assert!(slicefs_cli::open::ref_map(&app, &store).unwrap().list(&[metadata::names::RefKind::Pin]).unwrap().is_empty(), "the ended pin is gone");
    let (pins, _) = ok(&slicefs(&["--json".as_ref(), "pin".as_ref(), "list".as_ref(), store.as_os_str()]));
    let j: serde_json::Value = serde_json::from_str(&pins).unwrap();
    assert_eq!(j["refs"].as_array().unwrap().len(), 0, "{j}");
}

/// The refs of `root list --json` (the binary).
fn listed(store: &Path) -> Vec<serde_json::Value> {
    let (stdout, _) = ok(&slicefs(&["--json".as_ref(), "root".as_ref(), "list".as_ref(), store.as_os_str()]));
    let j: serde_json::Value = serde_json::from_str(&stdout).expect("the JSON of root list");
    j["refs"].as_array().expect("refs").clone()
}

/// ROOT-06 SC1, CONTEXT [--snapshot], tracer: a crash log of `main`, then
/// `root commit <store> -m m1 --snapshot --name s1`. Line 1 is the replay
/// commit, line 2 is the ID of a tag `s1` at that commit, with the commit as
/// its parent too.
#[test]
fn snapshot_makes_a_tag_at_the_printed_commit() {
    let (_dir, store, main) = seeded();
    crash_with_write(&store, None, "crash.txt", b"in the snapshot");

    let (stdout, _) = ok(&root("commit", &store, &["-m", "m1", "--snapshot", "--name", "s1"]));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "the hash, then the tag ID: {stdout:?}");
    assert!(is_hash(lines[0]), "{stdout:?}");
    let tag = RefId::parse(lines[1]).expect("line 2 is a ref ID");
    assert_eq!(lines[0], target_of(&store, &main).to_hex(), "main is at the printed commit");
    assert!(scan(&store).log.is_empty(), "the log was replayed and committed");
    assert_eq!(file_in(&store, &target_of(&store, &tag), "crash.txt").as_deref(), Some(&b"in the snapshot"[..]));

    let row = listed(&store).into_iter().find(|r| r["name"] == "s1").expect("a ref named s1");
    assert_eq!(row["kind"], "tag");
    assert_eq!(row["id"], tag.to_string());
    assert_eq!(row["target"], lines[0]);
    assert_eq!(row["parent"], main.to_string(), "the parent of the tag is the branch that it came from");
    assert!(last_log_line(&store, "s1").ends_with("  m1"), "the tag shows the commit with m1");
}

/// CONTEXT [--snapshot]: with no change, the tag is at the target that the
/// ref has; a tag with no name.
#[test]
fn snapshot_with_no_change_tags_the_target() {
    let (_dir, store, main) = seeded();
    let target = target_of(&store, &main).to_hex();

    let (stdout, _) = ok(&root("commit", &store, &[host(), "--snapshot"]));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{stdout:?}");
    assert_eq!(lines[0], target, "no change: the target of main");
    assert_eq!(target_of(&store, &main).to_hex(), target, "main did not move");
    let tag = RefId::parse(lines[1]).expect("a ref ID");
    let row = listed(&store).into_iter().find(|r| r["id"] == tag.to_string()).expect("the tag is listed");
    assert_eq!(row["kind"], "tag");
    assert_eq!(row["target"], target);
    assert!(row["name"].is_null(), "no name: {row}");
}

/// CONTEXT [--snapshot]: `--name` without `--snapshot` is refused by the
/// command line (exit 2), and nothing is written.
#[test]
fn name_needs_snapshot() {
    let (_dir, store, _main) = seeded();
    let files = store_listing(&store);
    let out = root("commit", &store, &["--name", "x"]);
    assert_eq!(out.status.code(), Some(2), "a parse error");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--snapshot"), "{err}");
    assert_eq!(store_listing(&store), files, "a refused command writes nothing");
}

/// T-35-04: a bad name is refused with the text of `root create` before
/// any write: the crash log stays and no file changes.
#[test]
fn a_bad_snapshot_name_is_refused_before_any_write() {
    let (_dir, store, _main) = seeded();
    crash_with_write(&store, None, "crash.txt", b"kept in the log");
    let files = store_listing(&store);

    let err = refused(&root("commit", &store, &["--snapshot", "--name", "-x"]));
    assert!(err.contains("the name -x is refused: "), "{err}");
    assert!(!scan(&store).log.is_empty(), "the log is still there");
    assert_eq!(store_listing(&store), files, "a refused command writes nothing");
}

/// The JSON of `--snapshot`: one line whose `tag` is the ID of the new tag.
#[test]
fn snapshot_json_has_the_tag() {
    let (_dir, store, main) = seeded();
    let (stdout, _) = ok(&slicefs(&["--json".as_ref(), "root".as_ref(), "commit".as_ref(), store.as_os_str(), "--snapshot".as_ref()]));
    assert_eq!(stdout.lines().count(), 1, "{stdout:?}");
    let j: serde_json::Value = serde_json::from_str(&stdout).expect("one JSON object");
    assert_eq!(j["ref"], main.to_string());
    assert_eq!(j["new"], false);
    let tag = RefId::parse(j["tag"].as_str().expect("tag is a string")).expect("a ref ID");
    let row = listed(&store).into_iter().find(|r| r["id"] == tag.to_string()).expect("the tag is listed");
    assert_eq!(row["kind"], "tag");
    assert_eq!(row["target"], j["commit"]);
}

/// OBJ-06, D-6 (Phase 49): a name can be given when a root is made (`root
/// create --name`), or only at commit (`root commit --snapshot --name`): the
/// name at commit is a named tag at the commit of the root.
#[test]
fn a_name_at_create_and_a_name_at_commit() {
    let (_dir, store, _main) = seeded();
    let (stdout, _) = ok(&root("create", &store, &["--name", "dev"]));
    let dev = RefId::parse(stdout.trim_end()).expect("a ref ID");
    let (stdout, _) = ok(&root("create", &store, &[]));
    let unnamed = RefId::parse(stdout.trim_end()).expect("a ref ID");

    let (stdout, _) = ok(&root("commit", &store, &[&unnamed.to_string(), "--snapshot", "--name", "rel"]));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "the hash, then the tag ID: {stdout:?}");
    let tag = RefId::parse(lines[1]).expect("line 2 is a ref ID");
    let rows = listed(&store);
    let row = |name: &str| rows.iter().find(|r| r["name"] == name).unwrap_or_else(|| panic!("a ref named {name}")).clone();
    assert_eq!(row("dev")["kind"], "branch");
    assert_eq!(row("dev")["id"], dev.to_string());
    assert_eq!(row("rel")["kind"], "tag");
    assert_eq!(row("rel")["id"], tag.to_string());
    assert_eq!(row("rel")["target"], target_of(&store, &unnamed).to_hex(), "the tag is at the commit of the root");
    let root_row = rows.iter().find(|r| r["id"] == unnamed.to_string()).expect("the root is listed");
    assert!(root_row["name"].is_null(), "the root keeps no name: {root_row}");
}

/// D-6 (Phase 49): `root commit --snapshot --name` of a name that a tag of the
/// same tree has is a success: it prints the ID of that tag and a note, and
/// makes nothing. After a change of the tree the same name is refused.
#[test]
fn snapshot_name_again_is_a_success_only_for_the_same_tree() {
    let (_dir, store, _main) = seeded();
    let (stdout, _) = ok(&root("commit", &store, &["--snapshot", "--name", "rel"]));
    let first = stdout.lines().nth(1).expect("the tag ID").to_owned();
    let snaps = |store: &Path| store_listing(store).into_iter().filter(|(p, _)| p.starts_with("snap/")).count();
    let made = snaps(&store);

    let (stdout, stderr) = ok(&root("commit", &store, &["--snapshot", "--name", "rel"]));
    assert_eq!(stdout.lines().nth(1), Some(first.as_str()), "the ID of the existing tag: {stdout:?}");
    assert!(stderr.contains("the tag rel exists with the same tree"), "{stderr}");
    let (stdout, _) = ok(&slicefs(&["--json".as_ref(), "root".as_ref(), "commit".as_ref(), store.as_os_str(), "--snapshot".as_ref(), "--name".as_ref(), "rel".as_ref()]));
    let j: serde_json::Value = serde_json::from_str(&stdout).expect("one JSON object");
    assert_eq!(j["tag"], first.as_str());
    assert_eq!(j["existed"], true);
    assert_eq!(snaps(&store), made, "no new snapshot object");

    crash_with_write(&store, None, "new.txt", b"a change");
    let err = refused(&root("commit", &store, &["--snapshot", "--name", "rel"]));
    assert!(err.contains("the name rel is taken"), "{err}");
}

// ── On a mounted store (35-04) ───────────────────────────────────────────────

/// How long a client of an in-process mount may run before the test kills it
/// and fails.
const DEADLINE: Duration = Duration::from_secs(30);

/// The result of one client run.
struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// `slicefs <args>` to the end, with stdout and stderr in files under `dir`
/// (named by `tag`), and the 30 s deadline.
fn client(dir: &Path, tag: &str, args: &[&OsStr]) -> Run {
    let out = dir.join(format!("{tag}.out"));
    let err = dir.join(format!("{tag}.err"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(File::create(&out).unwrap())
        .stderr(File::create(&err).unwrap())
        .spawn()
        .expect("run slicefs");
    let t = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if t.elapsed() > DEADLINE {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the client ran for more than {DEADLINE:?}; stderr: {}", std::fs::read_to_string(&err).unwrap_or_default());
        }
        // real time: fixed wait (other-process): the pause of a poll for the end of the client child process
        std::thread::sleep(Duration::from_millis(20));
    };
    Run { code: status.code(), stdout: std::fs::read_to_string(&out).unwrap(), stderr: std::fs::read_to_string(&err).unwrap() }
}

/// `slicefs [--json] root <sub> <store> <extra...>` against a mounted store.
fn online(dir: &Path, tag: &str, json: bool, sub: &str, store: &Path, extra: &[&str]) -> Run {
    let mut args: Vec<&OsStr> = Vec::new();
    if json {
        args.push("--json".as_ref());
    }
    args.extend([OsStr::new("root"), OsStr::new(sub), store.as_os_str()]);
    args.extend(extra.iter().map(OsStr::new));
    client(dir, tag, &args)
}

/// The stdout of a client run that must succeed.
fn online_ok(run: &Run) -> &str {
    assert_eq!(run.code, Some(0), "the command failed: {}", run.stderr);
    &run.stdout
}

/// `start` of `store` with the write-log strategy `wal`, no commit timer and
/// no automatic GC.
fn start_with_wal(store: &Path, wal: &str) -> Started {
    let app = common::app(None);
    let args = StartArgs { wal_strategy: Some(wal.to_string()), commit_interval_secs: 0, ..StartArgs::default() };
    start(&app, store, &args, None).unwrap_or_else(|e| panic!("start --wal-strategy {wal}: {e}"))
}

/// ROOT-06 SC1, LIVE-02 SC4, tracer (Pitfall 2): on a mounted store, `root
/// commit -m live` commits the mounted ref and prints one hash. Then the
/// mount stops with no `shutdown` and no `flush_wal`: the scan has that
/// commit as the head of `main`, with the file and the message.
fn online_commit_is_durable_at_the_reply(wal: &str) {
    let (dir, store, main) = seeded();
    let started = start_with_wal(&store, wal);
    write_file(&started.fs, "live.txt", b"written on the mount");

    let run = online(dir.path(), "commit", false, "commit", &store, &["-m", "live"]);
    let lines: Vec<&str> = online_ok(&run).lines().collect();
    assert_eq!(lines.len(), 1, "one line on stdout: {:?}", run.stdout);
    assert!(is_hash(lines[0]), "66 hex digits: {:?}", run.stdout);
    // No shutdown and no flush_wal: only what the reply made durable stays.
    started.stop();

    let tip = head(&store);
    assert_eq!(tip.commit.to_hex(), lines[0], "the head commit is the reply");
    assert_eq!(target_of(&store, &main), tip.commit, "of the branch of this host");
    assert_eq!(file_in(&store, &tip.commit, "live.txt").as_deref(), Some(&b"written on the mount"[..]));
    assert!(last_log_line(&store, host()).ends_with("  live"), "the message is stored");
}

#[test]
fn online_commit_is_durable_at_the_reply_flush_on_fsync() {
    online_commit_is_durable_at_the_reply("flush-on-fsync");
}

#[test]
fn online_commit_is_durable_at_the_reply_per_op() {
    online_commit_is_durable_at_the_reply("per-op");
}

/// LIVE-02 SC4, CONTEXT [no-wal]: the same under `--wal-strategy no-wal`.
#[test]
fn online_commit_under_no_wal_is_durable() {
    online_commit_is_durable_at_the_reply("no-wal");
}

/// A clean unmount: `shutdown` (the final commit), then stop.
fn unmount(started: Started) {
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

/// Create `name` through the request handlers and keep it open: the inode
/// and the write handle.
fn create_open(fs: &SliceFsFilesystem, name: &str) -> (u64, u64) {
    match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    }
}

/// Write `bytes` at `offset` through the open handle `fh`, in pieces of 128
/// KiB (the largest FUSE write).
fn write_at(fs: &SliceFsFilesystem, fh: u64, offset: u64, bytes: &[u8]) {
    for (i, piece) in bytes.chunks(128 * 1024).enumerate() {
        let at = offset + (i * 128 * 1024) as u64;
        assert!(matches!(handlers::handle_write(fs, fh, at, piece), handlers::WriteResult::Ok(_)), "write at {at}");
    }
}

/// CONTEXT [No change], research F3 (a): with no change, `root commit`
/// prints the target of the mounted ref and writes nothing; also with a
/// write handle open that has no write, and with `-m`, which is then not
/// stored (the no-change note).
#[test]
fn online_commit_with_no_change_writes_nothing() {
    let (dir, store, main) = seeded();
    let started = start_on(&store, None);
    let target = target_of(&store, &main).to_hex();
    let before = segment_listing(&store);
    let run = online(dir.path(), "plain", false, "commit", &store, &[]);
    assert_eq!(online_ok(&run), format!("{target}\n"));
    assert_eq!(segment_listing(&store), before, "no change: nothing was written");

    let ino = started.fs.meta().lookup(1, "a.txt").unwrap();
    let fh = match handlers::handle_open(&started.fs, ino, libc::O_RDWR) {
        handlers::OpenResult::Ok(fh, _) => fh,
        handlers::OpenResult::Error(e) => panic!("open a.txt: errno {e}"),
    };
    let opened = segment_listing(&store);
    let run = online(dir.path(), "open", false, "commit", &store, &["-m", "x"]);
    assert_eq!(online_ok(&run), format!("{target}\n"), "the same hash");
    assert!(run.stderr.contains(&format!("note: ref {main} has no change since commit {target}; the message is not stored")), "{}", run.stderr);
    assert_eq!(segment_listing(&store), opened, "an open file with no write: nothing was written");
    assert!(matches!(handlers::handle_release(&started.fs, ino, fh), handlers::EmptyResult::Ok));
    unmount(started);
    assert!(!last_log_line(&store, host()).ends_with("  x"), "no commit carries the message");
}

/// A tag mount takes no commit. `root commit` with no ref names the mounted
/// tag and is refused with the tag message; the commit of a branch that the
/// mount does not hold is still served (its head, no write).
#[test]
fn online_commit_on_a_tag_mount() {
    let app = common::app(None);
    let (dir, store, main) = seeded();
    clone_ref(&store, host(), "v1", Some("tag"));
    let target = target_of(&store, &main).to_hex();
    let args = StartArgs { root: Some("v1".to_string()), ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    let run = online(dir.path(), "tag", false, "commit", &store, &["-m", "x"]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains("a tag or a pin names a fixed commit"), "{}", run.stderr);
    let run = online(dir.path(), "other", false, "commit", &store, &[host()]);
    assert_eq!(online_ok(&run), format!("{target}\n"), "the head of another branch, no write");
    unmount(started);
    assert_eq!(target_of(&store, &main).to_hex(), target);
}

/// Research F3 (b): a change that leaves the tree as it was (the change
/// counter moved, the tree did not) gives the old hash and no new commit
/// object; the commit still writes one root record. A file made and removed
/// is not such a change: the times of its folder change, so it gives a new
/// commit.
#[test]
fn online_commit_of_a_cancelled_change_keeps_the_hash() {
    let (dir, store, main) = seeded();
    let started = start_on(&store, None);
    let target = target_of(&store, &main).to_hex();
    let log = ok(&root("log", &store, &[host()])).0;
    let before = segment_listing(&store);
    let ino = started.fs.meta().lookup(1, "a.txt").unwrap();
    started.fs.meta().modify_inode(ino, |_| ()).unwrap();
    assert!(started.fs.meta().has_uncommitted_changes(), "the change counter moved");

    let run = online(dir.path(), "same", false, "commit", &store, &[]);
    assert_eq!(online_ok(&run), format!("{target}\n"), "the old hash");
    assert_eq!(ok(&root("log", &store, &[host()])).0, log, "no new commit");
    assert_ne!(segment_listing(&store), before, "one root record");

    let (ino, fh) = create_open(&started.fs, "tmp.txt");
    assert!(matches!(handlers::handle_release(&started.fs, ino, fh), handlers::EmptyResult::Ok));
    assert!(matches!(handlers::handle_unlink(&started.fs, 1, "tmp.txt"), handlers::EmptyResult::Ok));
    let run = online(dir.path(), "made-and-removed", false, "commit", &store, &[]);
    assert_ne!(online_ok(&run), format!("{target}\n"), "the folder times changed: a new commit");
    unmount(started);
}

/// Research F3 (c), T-35-15: writes through a handle that stays open after
/// a commit do not move the change counter; `root commit` still takes them.
#[test]
fn online_commit_takes_the_writes_of_an_open_file() {
    const MIB: usize = 1 << 20;
    let (dir, store, _main) = seeded();
    let started = start_on(&store, None);
    let bytes: Vec<u8> = (0..2 * MIB).map(|i| (i % 251) as u8).collect();
    let (ino, fh) = create_open(&started.fs, "o.txt");
    write_at(&started.fs, fh, 0, &bytes[..MIB]);
    let first = online(dir.path(), "first", false, "commit", &store, &[]);
    let h1 = online_ok(&first).trim_end().to_owned();
    write_at(&started.fs, fh, MIB as u64, &bytes[MIB..]);
    assert!(!started.fs.meta().has_uncommitted_changes(), "writes through an open handle do not move the change counter");
    let second = online(dir.path(), "second", false, "commit", &store, &[]);
    let h2 = online_ok(&second).trim_end().to_owned();
    assert_ne!(h1, h2, "a new commit");
    assert!(matches!(handlers::handle_release(&started.fs, ino, fh), handlers::EmptyResult::Ok));
    unmount(started);

    let key = |h: &str| ObjectKey::from_hex(h).expect("a hash");
    assert_eq!(file_in(&store, &key(&h1), "o.txt").as_deref(), Some(&bytes[..MIB]), "the first commit has the first MiB");
    assert_eq!(file_in(&store, &key(&h2), "o.txt").as_deref(), Some(&bytes[..]), "the second commit has the 2 MiB");
}

/// CONTEXT [Online commit]: a ref other than the mounted one has no
/// uncommitted state: the reply is its target, and nothing is written.
#[test]
fn online_commit_of_another_ref_writes_nothing() {
    let (dir, store, _main) = seeded();
    let dev = clone_ref(&store, host(), "dev", None);
    let started = start_on(&store, None);
    let target = target_of(&store, &dev).to_hex();
    let before = segment_listing(&store);
    let run = online(dir.path(), "dev", false, "commit", &store, &["dev", "-m", "d"]);
    assert_eq!(online_ok(&run), format!("{target}\n"));
    assert!(run.stderr.contains(&format!("note: ref {dev} has no change since commit {target}; the message is not stored")), "{}", run.stderr);
    assert_eq!(segment_listing(&store), before, "nothing was written");
    unmount(started);
}

/// CONTEXT [--snapshot], research F5, T-35-16: online, the tag is made in
/// the same request, at the commit of the reply; it stays after the unmount.
#[test]
fn online_snapshot_tags_the_reply_commit() {
    let (dir, store, _main) = seeded();
    let started = start_on(&store, None);
    write_file(&started.fs, "s.txt", b"in the snapshot");
    let run = online(dir.path(), "snap", false, "commit", &store, &["-m", "m", "--snapshot", "--name", "s1"]);
    let lines: Vec<&str> = online_ok(&run).lines().collect();
    assert_eq!(lines.len(), 2, "the hash, then the tag ID: {:?}", run.stdout);
    assert!(is_hash(lines[0]), "{:?}", run.stdout);
    let tag = RefId::parse(lines[1]).expect("line 2 is a ref ID");

    let list = online(dir.path(), "list", true, "list", &store, &[]);
    let j: serde_json::Value = serde_json::from_str(online_ok(&list)).expect("the JSON of root list");
    let row = j["refs"].as_array().unwrap().iter().find(|r| r["name"] == "s1").expect("the mount lists s1").clone();
    assert_eq!((row["kind"].as_str(), row["id"].as_str(), row["target"].as_str()), (Some("tag"), Some(tag.to_string().as_str()), Some(lines[0])));
    // D-6 (Phase 49): the same name again with no change gives the tag, a
    // note and `existed` in the JSON.
    let again = online(dir.path(), "again", true, "commit", &store, &["--snapshot", "--name", "s1"]);
    let j: serde_json::Value = serde_json::from_str(online_ok(&again)).expect("the JSON of root commit");
    assert_eq!((j["tag"].as_str(), j["existed"].as_bool()), (Some(tag.to_string().as_str()), Some(true)), "{j}");
    assert!(again.stderr.contains("the tag s1 exists with the same tree"), "{}", again.stderr);
    unmount(started);

    let row = listed(&store).into_iter().find(|r| r["name"] == "s1").expect("s1 stays after the unmount");
    assert_eq!(row["target"], lines[0]);
    assert!(last_log_line(&store, "s1").ends_with("  m"), "the tag shows the commit with m");
    assert_eq!(file_in(&store, &target_of(&store, &tag), "s.txt").as_deref(), Some(&b"in the snapshot"[..]));
}

/// Research F10: the notes of the expiry pass on the mount come in the
/// reply, and the client prints them on stderr.
#[test]
fn online_commit_returns_the_notes_of_the_pass() {
    let (dir, store, main) = seeded();
    let started = start_on(&store, None);
    let id = plant_pin(&store, None, 1);
    let target = target_of(&store, &main);

    let run = online(dir.path(), "commit", false, "commit", &store, &[]);
    assert_eq!(online_ok(&run), format!("{}\n", target.to_hex()));
    assert!(run.stderr.contains(&format!("note: removed expired ref {id} (-)")), "{}", run.stderr);
    let pins = client(dir.path(), "pins", &["--json".as_ref(), "pin".as_ref(), "list".as_ref(), store.as_os_str()]);
    let j: serde_json::Value = serde_json::from_str(online_ok(&pins)).unwrap();
    assert_eq!(j["refs"].as_array().unwrap().len(), 0, "{j}");
    unmount(started);
}

/// The plan test: `root commit` commits an unmounted branch offline (it replays the
/// write log of a crash and commits it), and a mounted branch through the
/// request spool of the mount; both give the commit that the branch has now.
#[test]
fn root_commit_offline_and_through_ctl() {
    let (dir, store, main) = seeded();
    crash_with_write(&store, None, "crash.txt", b"offline");
    let (stdout, _) = ok(&root("commit", &store, &[host(), "-m", "offline"]));
    let offline = target_of(&store, &main);
    assert_eq!(stdout, format!("{}\n", offline.to_hex()));
    assert_eq!(file_in(&store, &offline, "crash.txt").as_deref(), Some(&b"offline"[..]));

    let started = start_on(&store, None);
    write_file(&started.fs, "live.txt", b"through ctl");
    let run = online(dir.path(), "ctl", false, "commit", &store, &["-m", "online"]);
    let printed = online_ok(&run).trim_end().to_owned();
    assert_ne!(printed, offline.to_hex(), "a new commit");
    unmount(started);
    assert_eq!(target_of(&store, &main).to_hex(), printed);
    assert_eq!(file_in(&store, &target_of(&store, &main), "live.txt").as_deref(), Some(&b"through ctl"[..]));
    assert_eq!(file_in(&store, &target_of(&store, &main), "crash.txt").as_deref(), Some(&b"offline"[..]), "the history keeps the earlier write");
}
