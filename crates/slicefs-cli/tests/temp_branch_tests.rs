//! Tests of temporary branches (plan 41-20, task 2). `mount --commit <hash>
//! --temp` mounts a commit writable through the new engine branch `tmp/<uuid>`
//! (made by fork from the ref that has the commit), and every bad hash or flag
//! mix is refused before any ref is made. A clean unmount deletes the branch
//! and reports its final commit; a stop with no shutdown keeps it, and the
//! expiry pass removes it when it ends. `root keep` turns a temporary branch
//! into a branch. The commands run through the real binary on a store that
//! the library seeds and changes. A mount runs in the test process through
//! `slicefs_cli::mount::start`: nothing is mounted on the host.

mod common;

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use metadata::names::{RefInfo, RefKind};
use slicefs_cli::content;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::mount::{start, temp_end_line, StartArgs, Started, StopReport, TempEnd};
use slicefs_cli::test_flow::create_seed_clone;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// No wait of this file is longer than this.
const LIMIT: Duration = Duration::from_secs(60);

/// A seeded store with one small file `a.txt`: the seed tag `base` and the
/// branch of this host, a clone of it. Returns the folder that holds it and
/// the store.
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

fn host() -> String {
    common::branch()
}

/// The ref that `sel` names now.
fn info_of(store: &Path, sel: &str) -> RefInfo {
    let app = common::app(None);
    slicefs_cli::open::ref_map(&app, store).unwrap().resolve(sel, |_| true).unwrap_or_else(|e| panic!("{sel}: {e}"))
}

/// The commit that the branch of this host names now.
fn host_commit(store: &Path) -> ObjectKey {
    info_of(store, &host()).commit_key()
}

/// The temporary branches of `store`.
fn temps_of(store: &Path) -> Vec<RefInfo> {
    let app = common::app(None);
    slicefs_cli::open::ref_map(&app, store).unwrap().list(&[RefKind::Temp]).unwrap()
}

/// Every ref of `store` with its commit: what a refused command must not change.
fn listing(store: &Path) -> Vec<(String, String)> {
    let app = common::app(None);
    slicefs_cli::open::ref_map(&app, store).unwrap().list_all().unwrap().iter().map(|i| (i.engine_name.clone(), i.commit_key().to_hex())).collect()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// `slicefs <args>` with plain strings.
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// `slicefs root <sub> <store> <extra...>`.
fn root(sub: &str, store: &Path, extra: &[&str]) -> Output {
    let store = store.to_str().unwrap();
    let mut args = vec!["root", sub, store];
    args.extend_from_slice(extra);
    run(&args)
}

fn stdout_of(out: &Output) -> String {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// The text of stderr of a command that must fail with exit code 1.
fn refused(out: &Output) -> String {
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(1), "stdout: {} stderr: {err}", String::from_utf8_lossy(&out.stdout));
    err
}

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

fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
}

fn sees(fs: &SliceFsFilesystem, name: &str) -> bool {
    matches!(handlers::handle_lookup(fs, 1, name), handlers::EntryResult::Ok(..))
}

/// A crash: sync the write log, then stop with no `shutdown`.
fn crash(started: Started) -> StopReport {
    started.fs.meta().flush_wal().unwrap();
    started.stop()
}

/// A clean unmount: the final commit, then stop. Returns the report.
fn unmount(started: Started) -> StopReport {
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop()
}

/// Mount the branch of this host, write the file `name`, and unmount: the host
/// branch then has a commit that only its own history has, not the seed tag.
fn host_moves_on(store: &Path, name: &str) {
    let started = start(&common::app(None), store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, name, b"only on the host branch");
    unmount(started);
}

/// The start values of a temp mount of the commit `hash`.
fn temp_args(hash: &str) -> StartArgs {
    StartArgs { commit: Some(hash.to_owned()), temp: true, ..StartArgs::default() }
}

/// The error text of a `start` with `args` that must be refused.
fn start_error(store: &Path, args: &StartArgs) -> String {
    let app = common::app(None);
    match start(&app, store, args, None) {
        Ok(started) => {
            started.stop();
            panic!("start {:?} must be refused", (&args.commit, args.temp, &args.root));
        }
        Err(e) => e.to_string(),
    }
}

/// TMP-01, tracer: `--commit H --temp` mounts the commit H writable through a
/// new branch `tmp/<uuid>`: its head is H, its parent is the ref that had H,
/// it has an end time 24 h away, and the mount holds its lease. The mount
/// shows the tree of H (the host branch moved on after H), and a write moves
/// only the temp branch.
#[test]
fn a_temp_mount_writes_its_own_branch() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    host_moves_on(&store, "own.txt");
    let h = host_commit(&store);
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "later.txt", b"after H");
    assert!(started.fs.shutdown());
    started.stop();
    let host_head = host_commit(&store);
    assert_ne!(host_head, h);
    let host_id = info_of(&store, &host()).id;

    let t0 = now_secs();
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    let temps = temps_of(&store);
    assert_eq!(temps.len(), 1);
    let t = &temps[0];
    assert!(t.engine_name.starts_with("tmp/"), "{}", t.engine_name);
    assert_eq!(t.kind, RefKind::Temp);
    assert_eq!(t.props.parent, Some(host_id), "the ref that had the commit is the parent");
    let ends = t.expires_at().expect("a temporary branch has an end time");
    assert!((t0 + 86_400..=now_secs() + 86_400).contains(&ends), "the end time is 24 h after the start: {ends}");
    assert!(slicefs_cli::open::ref_map(&app, &store).unwrap().is_leased(t).unwrap(), "the mount holds the lease of its branch");
    assert!(sees(&started.fs, "a.txt"));
    assert!(!sees(&started.fs, "later.txt"), "the mount shows the tree of H");

    write_file(&started.fs, "t.txt", b"on the temp branch");
    started.fs.meta().commit().unwrap();
    assert_eq!(host_commit(&store), host_head, "the host branch did not change");
    assert_ne!(info_of(&store, &t.id.to_string()).commit_key(), h, "the write moved the temp branch");
    let report = unmount(started);
    let Some(TempEnd::Removed { commit, .. }) = report.temp else { panic!("{report:?}") };
    assert_eq!(file_in(&store, &commit, "t.txt").as_deref(), Some(&b"on the temp branch"[..]));
    assert_eq!(file_in(&store, &commit, "later.txt"), None, "the temp branch never had the later file");
    assert_eq!(host_commit(&store), host_head, "the host branch did not change");
}

/// TMP-01: a clean unmount deletes the temp branch and reports its final
/// commit in the line of the unmount; the line is text, or one JSON line.
#[test]
fn a_clean_unmount_deletes_the_temp_branch_and_prints_its_line() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let before = listing(&store);
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    let id = temps_of(&store)[0].id;
    write_file(&started.fs, "new.txt", b"written on the temp branch");
    let report = unmount(started);
    assert!(!report.final_commit_failed);
    let Some(end @ TempEnd::Removed { id: removed, commit }) = report.temp.clone() else { panic!("the temp branch must be removed: {report:?}") };
    assert_eq!(removed, id);
    assert_ne!(commit, h, "the final commit is a new commit");
    assert_eq!(temp_end_line(&end, false), Some(format!("temp branch {id} removed; final commit {}", commit.to_hex())));
    assert!(temp_end_line(&end, true).unwrap().contains(r#""removed":true"#));
    assert!(temps_of(&store).is_empty(), "no temp branch is left");
    assert_eq!(listing(&store), before, "the other refs are as they were");
    assert_eq!(file_in(&store, &commit, "new.txt").as_deref(), Some(&b"written on the temp branch"[..]), "the final commit stays in the store");
    // No ref names the final commit now, so `pin add` cannot keep it: a pin needs a ref that has the commit.
    let err = refused(&run(&["pin", "add", store.to_str().unwrap(), &commit.to_hex()]));
    assert!(err.contains("no branch, tag or pin has the commit"), "{err}");
}

/// While a temp mount runs, `root commit --snapshot --name N` on its branch
/// makes a tag at the commit, so the writes outlive the deleted branch.
#[test]
fn a_temp_mount_can_keep_its_writes_with_a_snapshot_tag() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    let t = temps_of(&store)[0].clone();
    write_file(&started.fs, "keep.txt", b"kept by a tag");
    let out = root("commit", &store, &[&t.id.to_string(), "-m", "keep", "--snapshot", "--name", "saved"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report = unmount(started);
    assert!(matches!(report.temp, Some(TempEnd::Removed { .. })), "{report:?}");
    assert!(temps_of(&store).is_empty());
    let saved = info_of(&store, "saved");
    assert_eq!(saved.kind, RefKind::Tag);
    assert_eq!(file_in(&store, &saved.commit_key(), "keep.txt").as_deref(), Some(&b"kept by a tag"[..]));
}

/// A temp mount that wrote nothing still ends with a removed branch.
#[test]
fn a_temp_mount_with_no_write_cleans_up() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    let report = unmount(started);
    assert!(matches!(report.temp, Some(TempEnd::Removed { .. })), "{report:?}");
    assert!(temps_of(&store).is_empty());
}

/// An older commit of a branch mounts too: the closure of the commit is checked
/// before the branch is made, and the mount shows that older tree.
#[test]
fn a_temp_mount_of_an_older_commit() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    host_moves_on(&store, "own.txt");
    let old = host_commit(&store);
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "later.txt", b"newer");
    unmount(started);
    assert_ne!(host_commit(&store), old);

    let started = start(&app, &store, &temp_args(&old.to_hex()), None).unwrap();
    assert!(sees(&started.fs, "a.txt") && !sees(&started.fs, "later.txt"));
    unmount(started);
    assert!(temps_of(&store).is_empty());
}

/// Every bad hash or flag mix is refused before the store is touched; a hash
/// that no ref has in its history (a tree, a key that is not there) is
/// refused before any ref is made.
#[test]
fn temp_refusals_write_nothing() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let tree = {
        let cs = slicefs_cli::open::open_read_only(&app, &store).unwrap();
        metadata::commit::read_commit(&mut metadata::store_io::NodeReader(Arc::clone(&cs)), &h).unwrap().tree
    };
    let hex = h.to_hex();
    let absent = format!("{}{}", &hex[..65], if hex.ends_with('0') { '1' } else { '0' });
    assert!(ObjectKey::from_hex(&absent).is_some_and(|k| !slicefs_cli::open::open_read_only(&app, &store).unwrap().contains(&content::to_id(&k))), "the absent key is not in the store");
    let non_hex = format!("{}g{}", &hex[..10], &hex[11..]);
    let refs = listing(&store);

    let mut cases: Vec<(StartArgs, &str)> = [&hex[..65], non_hex.as_str(), ""].iter().map(|t| (temp_args(t), "66 hex digits")).collect();
    cases.push((StartArgs { commit: Some(hex.clone()), ..StartArgs::default() }, "--commit needs --temp"));
    cases.push((StartArgs { temp: true, ..StartArgs::default() }, "--temp needs --commit"));
    cases.push((StartArgs { root: Some(host()), ..temp_args(&hex) }, "--commit and --root cannot be used together"));
    for key in [tree.to_hex(), absent] {
        cases.push((temp_args(&key), "no branch, tag or pin has it in its history"));
    }
    for (args, want) in cases {
        let err = start_error(&store, &args);
        assert!(err.contains(want), "{:?}: {err}", args.commit);
        assert_eq!(listing(&store), refs, "{:?}", args.commit);
    }
    // The store is as it was: a good temp mount starts.
    let started = start(&app, &store, &temp_args(&hex), None).unwrap();
    assert_eq!(temps_of(&store).len(), 1);
    unmount(started);
}

/// TMP-01: a stop with no shutdown is a crash: the temp branch stays with its
/// write log and its end time, and the note on stderr says how to keep it.
#[test]
fn a_temp_mount_that_did_not_shut_down_keeps_its_branch() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    let t = temps_of(&store)[0].clone();
    write_file(&started.fs, "t.txt", b"before the crash");
    let report = crash(started);
    assert_eq!(report.temp, Some(TempEnd::Kept { id: t.id }), "the crash keeps the temp branch");
    assert_eq!(temp_end_line(report.temp.as_ref().unwrap(), false), None, "a kept branch prints no stdout line");
    let kept = temps_of(&store);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].expires_at(), t.expires_at(), "its end time is the one it had");
    assert_eq!(host_commit(&store), h, "the host branch did not change");
}

/// T-41-37: a temp branch that a crash left (the writer gave its lease back
/// here, as a stop with no shutdown does) is removed by the expiry pass after
/// its end time, and not before.
#[test]
fn a_temp_mount_that_stopped_with_no_shutdown_is_removed_by_the_sweep() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    let t = temps_of(&store)[0].clone();
    crash(started);

    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let ends = t.expires_at().unwrap();
    let early = slicefs_cli::expiry::sweep(&refs, ends - 1).unwrap();
    assert!(early.removed.is_empty(), "the branch has not ended");
    assert_eq!(temps_of(&store).len(), 1);
    let late = slicefs_cli::expiry::sweep(&refs, ends + 1).unwrap();
    assert_eq!(late.removed, vec![t.id]);
    assert!(temps_of(&store).is_empty());
    assert_eq!(host_commit(&store), h);
}

/// `root keep` makes a branch at the head of the temp branch, with no end
/// time, and deletes the temp branch. What the temp branch committed stays.
#[test]
fn root_keep_turns_a_temp_branch_into_a_branch() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    let t = temps_of(&store)[0].clone();
    write_file(&started.fs, "kept.txt", b"kept");
    started.fs.meta().commit().unwrap();
    let head = info_of(&store, &t.id.to_string()).commit_key();
    crash(started);

    let out = root("keep", &store, &[&t.id.to_string(), "--name", "saved"]);
    let id = stdout_of(&out).trim_end().to_owned();
    assert!(temps_of(&store).is_empty(), "the temp branch is deleted");
    let saved = info_of(&store, "saved");
    assert_eq!((saved.id.to_string(), saved.kind), (id, RefKind::Branch));
    assert_eq!(saved.expires_at(), None, "a kept branch has no end time");
    assert_eq!(saved.commit_key(), head, "the branch is at the head of the temp branch");
    assert_eq!(file_in(&store, &saved.commit_key(), "kept.txt").as_deref(), Some(&b"kept"[..]));

    // The new branch mounts like any other.
    let started = start(&app, &store, &StartArgs { root: Some("saved".into()), ..StartArgs::default() }, None).unwrap();
    assert!(sees(&started.fs, "kept.txt"));
    unmount(started);
}

/// WR-07 of the Phase 41 review: a crash of a temp mount leaves acknowledged
/// (synced) writes in the write log of the temp branch on this machine. `root
/// keep` replays that log onto the head of the temp branch and commits it before
/// it keeps the branch, so the kept branch has the writes.
#[test]
fn root_keep_keeps_the_write_log_of_a_crashed_temp_mount() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    let t = temps_of(&store)[0].clone();
    write_file(&started.fs, "logged.txt", b"only in the write log");
    let report = crash(started);
    assert_eq!(report.temp, Some(TempEnd::Kept { id: t.id }), "the crash keeps the temp branch");
    assert_eq!(info_of(&store, &t.id.to_string()).commit_key(), h, "the write is in no commit");

    let out = root("keep", &store, &[&t.id.to_string(), "--name", "saved"]);
    stdout_of(&out);
    assert!(String::from_utf8_lossy(&out.stderr).contains("Replayed "), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(temps_of(&store).is_empty(), "the temp branch is deleted");
    let saved = info_of(&store, "saved");
    assert_eq!(file_in(&store, &saved.commit_key(), "logged.txt").as_deref(), Some(&b"only in the write log"[..]), "the acknowledged write is kept");
    assert_eq!(host_commit(&store), h, "the host branch did not change");
}

/// `root keep` is refused, with nothing made, for a temp branch that a mount
/// holds, for a ref that is not a temporary branch, and for a bad name.
#[test]
fn root_keep_refusals_write_nothing() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    let t = temps_of(&store)[0].clone();
    let before = listing(&store);
    let err = refused(&root("keep", &store, &[&t.id.to_string(), "--name", "saved"]));
    assert!(err.contains("held by a writer"), "{err}");
    assert_eq!(listing(&store), before);
    let report = unmount(started);
    assert!(matches!(report.temp, Some(TempEnd::Removed { .. })));

    let err = refused(&root("keep", &store, &[&host(), "--name", "saved"]));
    assert!(err.contains("is a branch; this command does not take that kind"), "a branch is not a temporary branch: {err}");
    let started = start(&app, &store, &temp_args(&h.to_hex()), None).unwrap();
    crash(started);
    let t = temps_of(&store)[0].clone();
    let before = listing(&store);
    let err = refused(&root("keep", &store, &[&t.id.to_string(), "--name", "pin/x"]));
    assert!(err.contains("reserved"), "{err}");
    assert_eq!(listing(&store), before);
}

/// The start of the error of a `no-wal` mount whose final commit failed
/// (exit code 1). It must not promise a replay: `no-wal` keeps no write log
/// of requests (CR-01 of the #846 review).
const FINAL_COMMIT_FAILED: &str = "the final commit at the unmount failed (";

/// The error of a failed final commit of a `no-wal` mount: it says that the
/// changes are lost and names the mode, and it promises no replay.
fn assert_no_wal_commit_error(text: &str) {
    assert!(text.starts_with(FINAL_COMMIT_FAILED), "{text}");
    assert!(text.contains("the changes since the last commit are lost") && text.contains("no-wal"), "{text}");
    assert!(!text.contains("replay"), "no-wal keeps no write log: {text}");
}

/// WR-01: a shutdown whose final commit fails is not a clean unmount. Under
/// `no-wal` the store has no write log, so only the result of the final
/// commit can show that the last writes are not in the head. The temp branch
/// stays; no "removed" report gives a stale final commit.
#[test]
fn a_failed_final_commit_keeps_the_temp_branch() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let h = host_commit(&store);
    let args = StartArgs { wal_strategy: Some("no-wal".to_owned()), ..temp_args(&h.to_hex()) };
    let started = start(&app, &store, &args, None).unwrap();
    let t = temps_of(&store)[0].id;
    write_file(&started.fs, "x.txt", b"not in a commit");
    started.fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply);
    assert!(!started.fs.shutdown(), "the final commit must fail");
    let report = started.stop();
    assert_eq!(report.temp, Some(TempEnd::Kept { id: t }), "a failed final commit keeps the temp branch");
    assert!(report.final_commit_failed, "the report says that the final commit failed");
    assert_no_wal_commit_error(&report.result().unwrap_err().to_string());
    assert_eq!(temps_of(&store).len(), 1, "the temp branch stays");
}

/// Owner decision (a): a failed final commit of a mount of a branch (not a
/// temp mount) also fails the mount process. A clean unmount and a stop
/// with no shutdown (a crash) report no failed final commit.
#[test]
fn a_failed_final_commit_fails_the_mount() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let args = StartArgs { wal_strategy: Some("no-wal".to_owned()), ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    write_file(&started.fs, "x.txt", b"not in a commit");
    started.fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply);
    assert!(!started.fs.shutdown(), "the final commit must fail");
    let report = started.stop();
    assert!(report.temp.is_none() && report.final_commit_failed, "{report:?}");
    assert_no_wal_commit_error(&report.result().unwrap_err().to_string());

    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    assert!(started.fs.shutdown(), "the final commit must work");
    let report = started.stop();
    assert!(!report.final_commit_failed && report.result().is_ok(), "{report:?}");

    // A stop with no shutdown is a crash, not a failed final commit.
    let report = start(&app, &store, &StartArgs::default(), None).unwrap().stop();
    assert!(!report.final_commit_failed && report.result().is_ok(), "{report:?}");
}

/// The writer of the lease of the branch of this host now (`None`: no lease).
fn lease_writer(store: &Path) -> Option<String> {
    let app = common::app(None);
    let refs = slicefs_cli::open::ref_map(&app, store).unwrap();
    let info = refs.list(&[RefKind::Branch]).unwrap().into_iter().find(|i| i.engine_name == host())?;
    refs.writer(&info).map(|w| format!("{w:?}"))
}

/// #849 (IN-05 of the #846 review): a mount with a write log that keeps the
/// requests (`per-op`, the default) whose final commit fails leaves the log
/// for the next mount, and the lease of the branch stays in the store, as
/// after a crash: a writer with another journal cannot take the branch and
/// commit first (its open would set the log aside, so the log would not be
/// replayed). The text of the error says so. The next mount on this machine
/// (the same journal folder) takes the branch at once, replays the log and
/// reads the file. Its clean unmount gives the lease back.
#[test]
fn a_failed_final_commit_with_a_write_log_keeps_the_lease_and_the_next_mount_replays() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "x.txt", b"only in the write log");
    started.fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply);
    assert!(!started.fs.shutdown(), "the final commit must fail");
    let report = started.stop();
    let text = report.result().expect_err("a failed final commit fails the mount").to_string();
    let kept = lease_writer(&store);
    assert!(report.final_commit_failed, "{report:?}");
    assert!(kept.is_some(), "the lease of the branch must stay after a failed final commit that left the write log");
    assert!(text.contains("the next mount replays a write log") && text.contains(slicefs_cli::filesystem::LEASE_STAYS), "{text}");

    let started = start(&app, &store, &StartArgs::default(), None).expect("the next mount here takes the branch at once");
    assert!(sees(&started.fs, "x.txt"), "the next mount replays the write log");
    assert!(started.fs.shutdown(), "the final commit must work");
    let report = started.stop();
    assert!(!report.final_commit_failed && report.result().is_ok(), "{report:?}");
    assert_eq!(lease_writer(&store), None, "a clean unmount gives the lease back");
}

/// #849 (IN-05 of the #846 review): a mount start whose replay of the write log
/// fails keeps the log for the next start, and the lease of the branch
/// stays in the store, as after a crash. Here a crash left a record that
/// cannot apply (a link into a directory that is not there). The error of
/// the start says that the log and the lease stay.
#[test]
fn a_start_whose_replay_fails_keeps_the_lease() {
    use slicefs_cli::oplog::{Op, Record};
    let app = common::app(None);
    let (_dir, store) = seeded();
    let (meta, io, log) = slicefs_cli::mount::load_store(&app, &store, metadata::wal::WalConfig::PerOp, None).unwrap();
    meta.log_op(Record { time: (1_700_000_000, 0), op: Op::Link { ino: 1, newparent: 999_999, newname: "x".into() } }.encode());
    meta.flush_wal().unwrap();
    drop(meta);
    drop(io);
    drop(log);
    assert_eq!(lease_writer(&store), None, "the writer of the crash gave its lease back (a drop, not a real crash)");
    let err = start(&app, &store, &StartArgs::default(), None).err().expect("a replay that fails fails the start").to_string();
    assert!(lease_writer(&store).is_some(), "a start whose replay failed must keep the lease of the branch: {err}");
    assert!(err.contains("write log replay failed: write log record 0 (link) did not replay"), "{err}");
    assert!(err.contains(slicefs_cli::filesystem::LEASE_STAYS), "{err}");
}

/// A folder store whose next pack write on the armed thread fails, once.
#[derive(Default)]
struct FailArmedWrite {
    armed: Mutex<Option<std::thread::ThreadId>>,
    fired: std::sync::atomic::AtomicUsize,
}

impl FailArmedWrite {
    /// Arm the calling thread.
    fn arm(&self) {
        *self.armed.lock().unwrap() = Some(std::thread::current().id());
    }

    fn before_write(&self) -> storage::Result<()> {
        let mut armed = self.armed.lock().unwrap();
        if *armed != Some(std::thread::current().id()) {
            return Ok(());
        }
        *armed = None;
        self.fired.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(storage::StoreError::with(storage::ErrorKind::Io, "packs.write", "the hook of the test fails this write"))
    }
}

/// The backend of a [`FailArmedWrite`] store (a folder).
struct FailArmedBackend(Arc<FailArmedWrite>);

impl slicefs::Backend for FailArmedBackend {
    fn scheme(&self) -> &str {
        slicefs::DirBackend.scheme()
    }

    fn home_key(&self, at: &slicefs::Location) -> Vec<u8> {
        slicefs::DirBackend.home_key(at)
    }

    fn connect(&self, at: &slicefs::Location, home: &Path) -> std::io::Result<slicefs::Parts> {
        let inner = slicefs::DirBackend.connect_with(at, home, storage::FileSync::Skip)?;
        Ok(slicefs::Parts { packs: Arc::new(FailArmedPacks { inner: inner.packs, hook: Arc::clone(&self.0) }), values: inner.values, scratch: inner.scratch })
    }
}

/// The packs of a [`FailArmedWrite`] store.
struct FailArmedPacks {
    inner: Arc<dyn storage::SharedPacks>,
    hook: Arc<FailArmedWrite>,
}

impl storage::SharedPacks for FailArmedPacks {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: storage::PackName, data: &[u8]) -> storage::Result<()> {
        self.hook.before_write()?;
        self.inner.write(name, data)
    }
    fn write_shared(&self, name: storage::PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
        self.hook.before_write()?;
        self.inner.write_shared(name, data)
    }
    fn read(&self, name: storage::PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.inner.read(name, off, buf)
    }
    fn remove(&self, names: &[storage::PackName]) -> storage::Result<()> {
        self.inner.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.each(f)
    }
    fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.inner.snap_write(name, from)
    }
    fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.inner.snap_read(name, off, buf)
    }
    fn snap_copy(&self, name: storage::SnapName, to: &mut dyn FnMut(u64, &[u8]) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.snap_copy(name, to)
    }
    fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.snap_each(f)
    }
    fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
        self.inner.snap_remove(names)
    }
}

/// #849 (IN-05 of the #846 review): a mount start replays the write log of a crash
/// (a change of the root directory: its replay puts no content), and the
/// commit after the replay fails (its pack write fails, before the head
/// moves). The log stays for the next start, and the lease of the branch
/// stays in the store, as after a crash. The error says so. The next start
/// here takes the branch at once, replays the log and sees the change.
#[test]
fn a_start_whose_commit_after_the_replay_fails_keeps_the_lease() {
    use slicefs_cli::oplog::{Op, Record};
    let hook = Arc::new(FailArmedWrite::default());
    let app = common::builder(slicefs::Config::default()).backend(Arc::new(FailArmedBackend(Arc::clone(&hook)))).build().unwrap();
    let (_dir, store) = seeded();
    let (meta, io, log) = slicefs_cli::mount::load_store(&app, &store, metadata::wal::WalConfig::PerOp, None).unwrap();
    meta.log_op(Record { time: (1_700_000_000, 0), op: Op::Setxattr { ino: 1, name: "user.ok".into(), value: vec![1] } }.encode());
    meta.flush_wal().unwrap();
    drop(meta);
    drop(io);
    drop(log);
    hook.arm();
    let failed = start(&app, &store, &StartArgs::default(), None).map(|s| s.stop());
    let kept = lease_writer(&store);
    let err = failed.expect_err("a commit after the replay that fails fails the start").to_string();
    assert_eq!(hook.fired.load(std::sync::atomic::Ordering::SeqCst), 1, "the hook failed the pack write of the commit");
    assert!(kept.is_some(), "a start whose commit after the replay failed must keep the lease of the branch: {err}");
    assert!(err.contains("commit after replay failed: ") && err.contains(slicefs_cli::filesystem::LEASE_STAYS), "{err}");

    let started = start(&app, &store, &StartArgs::default(), None).expect("the next start here takes the branch at once");
    let ok = match handlers::handle_getxattr(&started.fs, 1, "user.ok", 64, 0) {
        handlers::XattrResult::Data(v) => Some(v),
        _ => None,
    };
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
    assert_eq!(ok, Some(vec![1]), "the next start replays the log that stayed");
}

// ── A temp mount that is really killed ───────────────────────────────────────

/// The child: a temp mount that writes and commits, says `READY`, and waits to
/// be killed. It ends by itself when its parent is gone or after `LIMIT`.
#[test]
#[ignore = "runs as the child of a_crashed_temp_mount_is_removed_by_the_expiry_sweep, with TEMP_CHILD set"]
fn temp_child() {
    let app = common::app(None);
    let Ok(spec) = std::env::var("TEMP_CHILD") else { return };
    let (store, hash) = spec.split_once('|').expect("store|hash");
    let started = start(&app, Path::new(store), &temp_args(hash), None).unwrap();
    write_file(&started.fs, "t.txt", b"before the kill");
    started.fs.meta().commit().unwrap();
    println!("READY");
    std::io::stdout().flush().unwrap();
    let parent = std::os::unix::process::parent_id();
    let begin = Instant::now();
    while begin.elapsed() < LIMIT && std::os::unix::process::parent_id() == parent {
        // real time: event poll: the end of the parent test process (no event; a real process)
        std::thread::sleep(Duration::from_millis(100));
    }
    // The parent is gone or too slow: end with no clean stop, like a kill.
    std::process::exit(3);
}

/// Starts the child on `store` and returns it when it printed `READY`.
fn spawn_temp_mount(dir: &Path, store: &Path, hash: &str) -> Child {
    let out = dir.join("child.out");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "temp_child", "--ignored", "--nocapture", "--test-threads", "1"])
        .env("TEMP_CHILD", format!("{}|{hash}", store.display()))
        // A child that is killed leaves a profile that the coverage merge refuses.
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .stdin(Stdio::null())
        .stdout(File::create(&out).unwrap())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let begin = Instant::now();
    loop {
        if std::fs::read_to_string(&out).unwrap_or_default().contains("READY") {
            return child;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the child ended with {status} before it was ready:\n{}", std::fs::read_to_string(&out).unwrap_or_default());
        }
        if begin.elapsed() >= LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the child was not ready after {LIMIT:?}");
        }
        // real time: event poll: the READY line of the child process
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// TMP-02, T-41-37: after a `kill -9` of the temp mount, the expiry pass
/// removes `tmp/<uuid>` once its end time is over. The dead mount still has
/// its lease record, but the proof in it (same kernel, same journal lock file)
/// shows that the writer is dead, so the pass ends the lease and deletes the
/// branch at once, with no wait for `expire` (plan 41-35).
#[test]
fn a_crashed_temp_mount_is_removed_by_the_expiry_sweep() {
    let app = common::app(None);
    let (dir, store) = seeded();
    let h = host_commit(&store);
    let mut child = spawn_temp_mount(dir.path(), &store, &h.to_hex());
    child.kill().unwrap();
    child.wait().unwrap();
    let t = temps_of(&store)[0].clone();

    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let late = slicefs_cli::expiry::sweep(&refs, t.expires_at().unwrap() + 1).unwrap();
    assert_eq!(late.removed, vec![t.id], "{:?}", late.notes);
    assert!(temps_of(&store).is_empty());
}

/// Ends the child when the test ends, also on a panic.
struct Reaper(Option<Child>);

impl Reaper {
    fn kill(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        self.kill();
    }
}

/// T-41-67: a temp mount that lives holds its journal lock, so the pass keeps
/// its branch after its end time, with the note that it is mounted. A killed
/// mount (the lock is free and the lease proves it dead) is removed.
#[test]
fn a_live_temp_mount_stays_after_its_end_time() {
    let app = common::app(None);
    let (dir, store) = seeded();
    let h = host_commit(&store);
    let mut child = Reaper(Some(spawn_temp_mount(dir.path(), &store, &h.to_hex())));
    let t = temps_of(&store)[0].clone();
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let late = slicefs_cli::expiry::sweep(&refs, t.expires_at().unwrap() + 1).unwrap();
    assert!(late.removed.is_empty(), "{:?}", late.notes);
    assert_eq!(late.skipped, vec![(t.id, slicefs_cli::expiry::Skip::Held)]);
    assert!(late.notes.iter().any(|n| n.contains("stays: it is mounted")), "{:?}", late.notes);
    assert_eq!(temps_of(&store).len(), 1);
    child.kill();
    let after = slicefs_cli::expiry::sweep(&refs, t.expires_at().unwrap() + 1).unwrap();
    assert_eq!(after.removed, vec![t.id], "{:?}", after.notes);
}

/// `root keep` takes a temp branch whose mount was killed, with no wait: a
/// writer that is not proven dead gives a refusal (exit 1), never a wait.
#[test]
fn root_keep_takes_a_killed_temp_mount() {
    let (dir, store) = seeded();
    let h = host_commit(&store);
    let mut child = Reaper(Some(spawn_temp_mount(dir.path(), &store, &h.to_hex())));
    let t = temps_of(&store)[0].clone();
    // While the mount lives, the command refuses.
    let refusal = refused(&root("keep", &store, &[&t.id.to_string(), "--name", "kept"]));
    assert!(refusal.contains("is held by a writer"), "{refusal}");
    child.kill();
    // A writer that is not proven dead gives a refusal, not a wait for `expire`, so the exit status is the check.
    let text = stdout_of(&root("keep", &store, &[&t.id.to_string(), "--name", "kept"]));
    assert!(!text.is_empty());
    assert!(temps_of(&store).is_empty(), "the temp branch is gone");
    info_of(&store, "kept");
}

/// `root delete` takes a temp branch whose mount was killed, with no wait.
#[test]
fn root_delete_takes_a_killed_temp_mount() {
    let (dir, store) = seeded();
    let h = host_commit(&store);
    let mut child = Reaper(Some(spawn_temp_mount(dir.path(), &store, &h.to_hex())));
    let t = temps_of(&store)[0].clone();
    let refusal = refused(&root("delete", &store, &[&t.id.to_string()]));
    assert!(refusal.contains("is held by a writer"), "{refusal}");
    child.kill();
    stdout_of(&root("delete", &store, &[&t.id.to_string()]));
    assert!(temps_of(&store).is_empty());
}
