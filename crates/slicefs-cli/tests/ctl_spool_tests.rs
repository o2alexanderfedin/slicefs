//! Tests of the `ctl/` request spool (LIVE-01, LIVE-02): the request thread
//! of a mount, `root list` and `pin list` against a live mount, the client
//! when the mount ends, the stale files at a mount start, the stop of the
//! thread before the final commit, and the choice of online or offline of
//! the commands that change the store.
//!
//! The mounts run in the test process through `slicefs_cli::mount::start`
//! and `Started::stop`: nothing is mounted on the host. The client is the
//! `slicefs` binary. It runs with a 30 s deadline, and its stdout and stderr
//! go to files, so a full pipe cannot block it.

mod common;

use std::ffi::OsStr;
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use metadata::registry::RefId;
use slicefs_cli::header;
use slicefs_cli::mount::{start, Started, StartArgs};
use slicefs_cli::roots::RootLock;
use slicefs_cli::seed::run_seed;
use tempfile::TempDir;

/// How long a client may run before the test kills it and fails.
const DEADLINE: Duration = Duration::from_secs(30);

/// A seeded store with one small file `a.txt`. Returns the folder that
/// holds it, the store and the ID of its branch `main`.
fn seeded() -> (TempDir, PathBuf, RefId) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let main = metadata::segment::scan_store(&store.join("segments")).unwrap().head.expect("a head").owner;
    (dir, store, main)
}

/// The names and sizes of the segment files of `store`.
fn segment_listing(store: &Path) -> Vec<(String, u64)> {
    common::segment_paths(store)
        .into_iter()
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::metadata(&p).unwrap().len()))
        .collect()
}

/// A writable mount of the default branch, with no commit timer and no
/// automatic GC.
fn mount(store: &Path) -> Started {
    start(store, &StartArgs::default(), None).unwrap_or_else(|e| panic!("start: {e}"))
}

/// A crash: sync the write log, then stop with no `shutdown`.
fn crash(started: Started) {
    started.fs.meta().flush_wal().unwrap();
    started.stop();
}

/// A clean unmount: `shutdown` (the final commit), then stop.
fn unmount(started: Started) {
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

/// The result of one client run.
struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Start `slicefs <args>`, with stdout and stderr in files under `dir`
/// (named by `tag`).
fn spawn(dir: &Path, tag: &str, args: &[&OsStr]) -> (Child, PathBuf, PathBuf) {
    let out = dir.join(format!("{tag}.out"));
    let err = dir.join(format!("{tag}.err"));
    let child = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(File::create(&out).unwrap())
        .stderr(File::create(&err).unwrap())
        .spawn()
        .expect("run slicefs");
    (child, out, err)
}

/// Wait for `child` until `limit`; kill it and fail after that.
fn wait(mut child: Child, out: &Path, err: &Path, limit: Duration) -> Run {
    let t = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if t.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the client ran for more than {limit:?}; stderr: {}", std::fs::read_to_string(err).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Run { code: status.code(), stdout: std::fs::read_to_string(out).unwrap(), stderr: std::fs::read_to_string(err).unwrap() }
}

/// `slicefs <args>` to the end, with the 30 s deadline.
fn client(dir: &Path, tag: &str, args: &[&OsStr]) -> Run {
    let (child, out, err) = spawn(dir, tag, args);
    wait(child, &out, &err, DEADLINE)
}

/// `slicefs [--json] <group> <sub> <store> <extra...>` to the end.
fn command(dir: &Path, tag: &str, json: bool, group: &str, sub: &str, store: &Path, extra: &[&str]) -> Run {
    let mut args: Vec<&OsStr> = Vec::new();
    if json {
        args.push("--json".as_ref());
    }
    args.extend([OsStr::new(group), OsStr::new(sub), store.as_os_str()]);
    args.extend(extra.iter().map(OsStr::new));
    client(dir, tag, &args)
}

/// The JSON of a list, with the `mounted` field of each ref masked.
fn masked(run: &Run) -> serde_json::Value {
    assert_eq!(run.code, Some(0), "the list failed: {}", run.stderr);
    let mut v: serde_json::Value = serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("{e}: {}", run.stdout));
    for r in v["refs"].as_array_mut().expect("a refs array") {
        r["mounted"] = serde_json::Value::Null;
    }
    v
}

/// The names in `ctl/` other than `server.lock`.
fn spool_files(store: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(store.join("ctl"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "server.lock")
        .collect();
    names.sort();
    names
}

/// `ctl/server.lock` of `store`.
fn server_lock(store: &Path) -> PathBuf {
    store.join("ctl").join("server.lock")
}

/// A `flock` that the test holds. The drop unlocks it before the close, as
/// the locks of the crate do: a child process that another test thread
/// starts holds a copy of the handle until its exec ends, and a close alone
/// leaves the lock to that copy.
struct Held(File);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Take the exclusive flock on `ctl/server.lock`, with a retry of up to
/// 250 ms (a client probe holds the lock shared for a moment). `None`:
/// another holder keeps it.
fn take_server_lock(store: &Path) -> Option<Held> {
    let file = File::open(server_lock(store)).unwrap();
    let t = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Some(Held(file)),
            Err(std::fs::TryLockError::WouldBlock) if t.elapsed() < Duration::from_millis(250) => std::thread::sleep(Duration::from_millis(10)),
            Err(std::fs::TryLockError::WouldBlock) => return None,
            Err(e) => panic!("flock of server.lock: {e:?}"),
        }
    }
}

/// A UUIDv7 text for a planted request.
fn v7(n: u8) -> String {
    RefId::new_v7(1_700_000_000_000 + u64::from(n), [n; 10]).to_string()
}

/// LIVE-01 tracer: a writable mount makes `ctl/` (mode 0700) with
/// `server.lock`; `root list` and `pin list` go to the mount and give the
/// same JSON as the offline lists after the unmount (`mounted` masked); no
/// spool file stays after a call.
#[test]
fn list_on_a_mounted_store_goes_to_the_mount() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let ctl = store.join("ctl");
    let m = std::fs::symlink_metadata(&ctl).expect("ctl/ exists");
    assert!(m.is_dir(), "ctl is a directory");
    assert_eq!(m.permissions().mode() & 0o777, 0o700, "ctl/ has mode 0700");
    assert!(server_lock(&store).is_file(), "ctl/server.lock exists");

    let roots_online = command(dir.path(), "roots-on", true, "root", "list", &store, &[]);
    assert!(roots_online.stderr.is_empty(), "no note: {}", roots_online.stderr);
    assert_eq!(spool_files(&store), Vec::<String>::new(), "no spool file stays after root list");
    let pins_online = command(dir.path(), "pins-on", true, "pin", "list", &store, &[]);
    assert_eq!(spool_files(&store), Vec::<String>::new(), "no spool file stays after pin list");
    let online = (masked(&roots_online), masked(&pins_online));
    let v: serde_json::Value = serde_json::from_str(&roots_online.stdout).unwrap();
    assert_eq!(v["refs"][0]["mounted"], true, "the mount holds its ref");

    unmount(started);
    let roots_offline = command(dir.path(), "roots-off", true, "root", "list", &store, &[]);
    let pins_offline = command(dir.path(), "pins-off", true, "pin", "list", &store, &[]);
    assert_eq!(online, (masked(&roots_offline), masked(&pins_offline)), "the mount gives the refs of the store");
}

/// Start `slicefs <args>` against a mount whose request thread is stopped,
/// while the test holds the server lock, so the client sees a live server
/// that takes no request. When the request file is there, the lock goes
/// free. Returns the run and the name of the request file.
fn run_while_the_server_goes(dir: &Path, store: &Path, started: &Started, tag: &str, args: &[&OsStr]) -> (Run, String) {
    started.fs.stop_ctl();
    let held = take_server_lock(store).expect("the request thread let go of server.lock");
    let (mut child, out, err) = spawn(dir, tag, args);
    let t = Instant::now();
    let req = loop {
        if let Some(name) = spool_files(store).into_iter().find(|n| n.ends_with(".req")) {
            break name;
        }
        if let Some(s) = child.try_wait().unwrap() {
            panic!("the client ended ({s}) before it wrote a request: {}", std::fs::read_to_string(&err).unwrap_or_default());
        }
        assert!(t.elapsed() < DEADLINE, "the client wrote no request");
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(held);
    (wait(child, &out, &err, Duration::from_secs(2)), req)
}

/// Review IN-05: when the mount ends before it answers `root list`, the
/// list reads the store and prints a note.
#[test]
fn list_reads_the_store_when_the_mount_ends_first() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let (run, _req) = run_while_the_server_goes(dir.path(), &store, &started, "list-gone", &["root".as_ref(), "list".as_ref(), store.as_os_str()]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stdout.contains("main"), "{}", run.stdout);
    assert!(
        run.stderr.contains(&format!("note: the mount of {} gave no answer; the list shows the last committed state of the store", store.display())),
        "{}",
        run.stderr
    );
    started.stop();
}

/// LIVE-01, [Client wait]: when the server lock goes free before an answer,
/// the client stops at once with a message that names its request file.
#[test]
fn the_client_stops_when_the_server_is_gone() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let args: [&OsStr; 6] = ["root".as_ref(), "set".as_ref(), store.as_os_str(), "main".as_ref(), "k".as_ref(), "v".as_ref()];
    let (run, req) = run_while_the_server_goes(dir.path(), &store, &started, "gone", &args);
    assert_eq!(run.code, Some(1), "stderr: {}", run.stderr);
    assert!(
        run.stderr.contains(&format!("the mount of {} ended before it answered request", store.display()))
            && run.stderr.contains(&req)
            && run.stderr.contains("the request may or may not have run; root list shows the refs now"),
        "{}",
        run.stderr
    );
    started.stop();
}

/// LIVE-01, SC3: a mount start removes every file in `ctl/` except
/// `server.lock` before its server starts; a planted request never runs.
#[test]
fn stale_spool_files_are_removed_at_mount_start() {
    let (_dir, store, _main) = seeded();
    let ctl = store.join("ctl");
    std::fs::create_dir_all(&ctl).unwrap();
    let id = v7(1);
    std::fs::write(ctl.join(format!("{id}.req")), format!(r#"{{"schema":1,"id":"{id}","op":"list"}}"#)).unwrap();
    std::fs::write(ctl.join(format!("{}.running", v7(2))), b"{}").unwrap();
    std::fs::write(ctl.join(format!("{}.res", v7(3))), b"{}").unwrap();
    std::fs::write(ctl.join(format!("{}.req.tmp", v7(4))), b"{").unwrap();
    // The registry bytes of a list reply (Phase 35 review IN-06).
    std::fs::write(ctl.join(format!("{}.res.bin", v7(5))), b"\x02").unwrap();
    std::fs::write(ctl.join(format!("{}.res.bin.tmp", v7(6))), b"\x02").unwrap();
    std::fs::write(ctl.join("junk"), b"x").unwrap();

    let started = mount(&store);
    assert_eq!(spool_files(&store), Vec::<String>::new(), "only server.lock stays");
    std::thread::sleep(Duration::from_secs(1));
    assert!(!ctl.join(format!("{id}.res")).exists(), "the planted request did not run");
    assert_eq!(spool_files(&store), Vec::<String>::new());
    started.stop();
}

/// F2, Pitfall 1: `shutdown()` (the FUSE `destroy`) stops and joins the
/// request thread before the final commit, so the server lock is free when
/// it returns, while the store lock stays held until `stop`.
#[test]
fn shutdown_stops_the_server_before_the_final_commit() {
    let (_dir, store, _main) = seeded();
    let started = mount(&store);
    assert!(take_server_lock(&store).is_none(), "the request thread holds server.lock");
    assert!(started.fs.shutdown(), "the final commit");
    drop(take_server_lock(&store).expect("server.lock is free after shutdown"));
    assert!(header::lock_offline(&store).is_err(), "the store lock is held until stop");
    started.stop();
    drop(header::lock_offline(&store).expect("the store is free after stop"));
}

/// F2: a stop with no shutdown (a crash) also joins the request thread.
#[test]
fn a_stop_with_no_shutdown_joins_the_server() {
    let (_dir, store, _main) = seeded();
    let started = mount(&store);
    crash(started);
    drop(take_server_lock(&store).expect("server.lock is free after the stop"));
}

/// Wait up to the deadline until `f` is true.
fn wait_for(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < DEADLINE, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Review WR-01: a stop with no shutdown (a crash) claims no request after
/// the stop, and the join waits for at most the one request in flight.
/// The two requests come together, so one look of the server sees both.
/// Request 1 (`root commit` on a mount with a change) waits for the gate
/// that the test holds. The stop starts, then the gate goes free: request 1
/// ends, and request 2 stays unclaimed.
#[test]
fn a_stop_with_no_shutdown_claims_no_more_requests() {
    let (_dir, store, _main) = seeded();
    let started = mount(&store);
    write_file(&started.fs, "dirty.txt", b"change");
    let ctl = store.join("ctl");
    let (first, second) = (v7(1), v7(2));
    let gate = started.fs.gate_shared();
    std::fs::write(ctl.join(format!("{first}.req")), format!(r#"{{"schema":1,"id":"{first}","op":{{"commit":{{"sel":null,"message":null,"snapshot":false,"name":null}}}}}}"#)).unwrap();
    std::fs::write(ctl.join(format!("{second}.req")), format!(r#"{{"schema":1,"id":"{second}","op":"list"}}"#)).unwrap();
    wait_for("request 1 waits for the gate", || ctl.join(format!("{first}.running")).exists() && started.fs.test_gate_exclusive_waiters() > 0);
    let fs = std::sync::Arc::clone(&started.fs);
    let stopper = std::thread::spawn(move || fs.stop_ctl());
    // The stop sets its signal before it joins; give it that moment.
    std::thread::sleep(Duration::from_millis(300));
    drop(gate);
    stopper.join().unwrap();
    assert!(ctl.join(format!("{first}.res")).exists(), "request 1 got its reply");
    assert!(ctl.join(format!("{second}.req")).exists(), "request 2 was not claimed: {:?}", spool_files(&store));
    assert!(!ctl.join(format!("{second}.res")).exists(), "request 2 did not run");
    crash(started);
}

/// [Spool layout], T-35-06: a `ctl` that is not a directory refuses the
/// mount. The refused start leaves the store lock and the root lock free,
/// and an offline command works.
#[test]
fn a_ctl_file_refuses_the_mount() {
    let (dir, store, main) = seeded();
    std::fs::write(store.join("ctl"), b"not a directory").unwrap();
    let err = match start(&store, &StartArgs::default(), None) {
        Ok(started) => {
            started.stop();
            panic!("a ctl file must refuse the mount");
        }
        Err(e) => e.to_string(),
    };
    assert_eq!(err, format!("{}/ctl is not a directory; remove it, then mount again", store.display()));
    drop(header::lock_offline(&store).expect("the store lock is free"));
    drop(RootLock::try_acquire(&store, &main, false).unwrap().expect("the root lock is free"));
    assert!(!store.join("mount.lock").exists(), "the refused mount left no mount.lock");
    let run = command(dir.path(), "create", false, "root", "create", &store, &["--name", "b"]);
    assert_eq!(run.code, Some(0), "an offline command works: {}", run.stderr);
    assert!(std::fs::symlink_metadata(store.join("ctl")).unwrap().is_file(), "the ctl file stays");
}

/// LIVE-02: with a free store lock, a changing command runs on the store,
/// and it makes no `ctl/`.
#[test]
fn mode_is_offline_when_the_store_is_free() {
    let (dir, store, _main) = seeded();
    let run = command(dir.path(), "create", false, "root", "create", &store, &["--name", "a"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(RefId::parse(run.stdout.trim_end()).is_some(), "an ID: {}", run.stdout);
    assert!(std::fs::symlink_metadata(store.join("ctl")).is_err(), "no ctl entry");
}

/// LIVE-02, IN-10: a busy store lock and no server: the store-in-use text,
/// and nothing is written.
#[test]
fn mode_is_in_use_when_an_offline_command_holds_the_lock() {
    let (dir, store, _main) = seeded();
    let before = segment_listing(&store);
    let held = header::lock_offline(&store).unwrap();
    let run = command(dir.path(), "set", false, "root", "set", &store, &["main", "x", "1"]);
    drop(held);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(
        run.stderr.contains(&format!(
            "{} is in use: another command (gc, seed, rehash, root or pin) runs now, or a mount starts or stops now; retry when it ends",
            store.display()
        )),
        "{}",
        run.stderr
    );
    assert_eq!(segment_listing(&store), before, "a refused command writes nothing");
}

/// Review WR-04: a busy store lock, and a `ctl/server.lock` that the
/// command cannot read (here `ctl` is a file, so the open fails with `Not a
/// directory`). A changing command names the lock file and the cause, not
/// "in use, retry"; it writes nothing. `root list` reads the store and
/// prints a note that names the cause.
#[test]
fn an_unreadable_server_lock_is_named() {
    let (dir, store, _main) = seeded();
    let before = segment_listing(&store);
    std::fs::write(store.join("ctl"), b"not a directory").unwrap();
    let held = header::lock_offline(&store).unwrap();
    let run = command(dir.path(), "create", false, "root", "create", &store, &["--name", "b"]);
    let list = command(dir.path(), "list", false, "root", "list", &store, &[]);
    drop(held);
    let lock = server_lock(&store);
    let err = refused(&run);
    let head = format!("{} is in use, and {} cannot be read (Not a directory", store.display(), lock.display());
    let tail = "), so the command cannot ask a mount; run it as the user of the mount, or retry when the store is free";
    assert!(err.contains(&head) && err.contains(tail), "{err}");
    assert_eq!(segment_listing(&store), before, "a refused command writes nothing");
    assert_eq!(list.code, Some(0), "{}", list.stderr);
    assert!(list.stdout.contains("main"), "{}", list.stdout);
    let note = format!("note: {} cannot be read (Not a directory", lock.display());
    assert!(list.stderr.contains(&note) && list.stderr.contains("); the list shows the last committed state of the store"), "{}", list.stderr);
}

/// P10, T-35-11: a `mount.lock` that a crash left does not decide; the
/// command runs on the store.
#[test]
fn a_crash_leftover_mount_lock_does_not_decide() {
    let (dir, store, _main) = seeded();
    std::fs::write(store.join("mount.lock"), b"").unwrap();
    let run = command(dir.path(), "create", false, "root", "create", &store, &["--name", "b"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let names: Vec<String> = metadata::segment::scan_store(&store.join("segments"))
        .unwrap()
        .registry
        .iter()
        .filter_map(|e| e.props.get("name").cloned())
        .collect();
    assert!(names.iter().any(|n| n == "b"), "the branch was made: {names:?}");
}

// ── Registry changes on a mounted store (35-05) ───────────────────────────────

/// Create `name` in the root directory with `bytes`, through the request
/// handlers.
fn write_file(fs: &slicefs_cli::filesystem::SliceFsFilesystem, name: &str, bytes: &[u8]) {
    use slicefs_cli::handlers;
    let (ino, fh) = match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
}

/// The stdout of a client run that must succeed, with each ID in `ids`
/// replaced by `<id>`.
fn ok_masked(run: &Run, ids: &[RefId]) -> String {
    assert_eq!(run.code, Some(0), "the command failed: {}", run.stderr);
    ids.iter().fold(run.stdout.clone(), |s, id| s.replace(&id.to_string(), "<id>"))
}

/// The stderr of a client run that must fail with exit code 1.
fn refused(run: &Run) -> &str {
    assert_eq!(run.code, Some(1), "the command must be refused: {} {}", run.stdout, run.stderr);
    &run.stderr
}

/// The read-only text of a mount of `store` that holds the tag `id`.
fn read_only_text(store: &Path, id: &RefId) -> String {
    format!("{} is mounted read-only (ref {id}, a tag); a read-only mount changes no ref; unmount it, then run the command again", store.display())
}

/// A mount of the ref that `sel` names.
fn mount_ref(store: &Path, sel: &str) -> Started {
    let args = StartArgs { root: Some(sel.to_owned()), ..StartArgs::default() };
    start(store, &args, None).unwrap_or_else(|e| panic!("start --root {sel}: {e}"))
}

/// The value of the property `key` of `id` in the registry of the mount.
fn prop_of(started: &Started, id: &RefId, key: &str) -> Option<String> {
    started.fs.meta().registry().get(id).and_then(|e| e.props.get(key).cloned())
}

/// SC3, research F12: on a mounted store `root set` goes to the mount, and
/// its output is the output of the offline command (the ID masked). After
/// a commit moved the mounted ref, a second `root set` of it works (no
/// `OwnerRef`).
#[test]
fn set_on_a_mounted_store_goes_to_the_mount() {
    let (dir, store, main) = seeded();
    let started = mount(&store);
    let run = command(dir.path(), "set-on", false, "root", "set", &store, &["main", "color", "blue"]);
    let online = ok_masked(&run, &[main]);
    assert_eq!(online, "ref <id>: color set\n");
    assert_eq!(prop_of(&started, &main, "color").as_deref(), Some("blue"), "the registry of the mount changed");
    let json_online = ok_masked(&command(dir.path(), "set-on-json", true, "root", "set", &store, &["main", "size", "9"]), &[main]);
    assert_eq!(spool_files(&store), Vec::<String>::new(), "no spool file stays");

    write_file(&started.fs, "b.txt", b"a change");
    let commit = command(dir.path(), "commit", false, "root", "commit", &store, &[]);
    assert_eq!(commit.code, Some(0), "{}", commit.stderr);
    let head = started.fs.meta().head_commit().unwrap();
    assert_eq!(commit.stdout.trim_end(), head.to_hex(), "the commit moved main");
    let run = command(dir.path(), "set-again", false, "root", "set", &store, &["main", "color", "red"]);
    assert_eq!(ok_masked(&run, &[main]), "ref <id>: color set\n", "no OwnerRef after the commit");
    let entry = started.fs.meta().registry().get(&main).cloned().unwrap();
    assert_eq!((entry.target, entry.props.get("color").map(String::as_str)), (head, Some("red")));
    unmount(started);

    let (dir2, store2, main2) = seeded();
    let run = command(dir2.path(), "set-off", false, "root", "set", &store2, &["main", "color", "blue"]);
    assert_eq!(ok_masked(&run, &[main2]), online, "the same output offline");
    let run = command(dir2.path(), "set-off-json", true, "root", "set", &store2, &["main", "size", "9"]);
    assert_eq!(ok_masked(&run, &[main2]), json_online, "the same JSON offline");
}

/// LIVE-02: a tag mount refuses `root set` with the read-only text and
/// writes nothing.
#[test]
fn set_on_a_tag_mount_is_refused() {
    let (dir, store, _main) = seeded();
    let tag = command(dir.path(), "tag", false, "root", "clone", &store, &["main", "--kind", "tag", "--name", "v1"]);
    let v1 = RefId::parse(tag.stdout.trim_end()).unwrap_or_else(|| panic!("a tag ID: {} {}", tag.stdout, tag.stderr));
    let started = mount_ref(&store, "v1");
    let before = segment_listing(&store);
    let registry = started.fs.meta().registry();
    let run = command(dir.path(), "set", false, "root", "set", &store, &["main", "color", "blue"]);
    assert!(refused(&run).contains(&read_only_text(&store, &v1)), "{}", run.stderr);
    assert_eq!(segment_listing(&store), before, "nothing was written");
    assert_eq!(started.fs.meta().registry(), registry, "the registry did not change");
    unmount(started);
}

/// The bytes of the file `name` in the tree of the commit `commit`, read from
/// disk (`None` when the file is not there).
fn file_in(store: &Path, commit: &slicefs_traits::key::ObjectKey, name: &str) -> Option<Vec<u8>> {
    use slicefs_traits::metadata::MetadataStore;
    let cs = slicefs_cli::content::open_read_only(store).unwrap();
    let mut io = metadata::store_io::NodeReader(std::sync::Arc::clone(&cs));
    let tree = metadata::commit::read_commit(&mut io, commit).unwrap().tree;
    let sio = std::sync::Arc::new(std::sync::Mutex::new(metadata::store_io::StoreIo::new(store, std::sync::Arc::clone(&cs))));
    let meta = metadata::store::DictMetadataStore::load_from_root(sio, &tree).unwrap();
    let ino = meta.lookup(1, name).ok()?;
    let manifest = meta.get_manifest(ino).ok()?;
    slicefs_cli::content::get_all(&cs, &manifest[0])
}

/// The ID that a client run printed on its one line of stdout.
fn printed_id(run: &Run) -> RefId {
    assert_eq!(run.code, Some(0), "the command failed: {}", run.stderr);
    RefId::parse(run.stdout.trim_end()).unwrap_or_else(|| panic!("an ID: {}", run.stdout))
}

/// The JSON of a client run that must succeed, with `id` (and `target`,
/// when `mask_target`) replaced by `<id>` and `<target>`.
fn json_masked(run: &Run, mask_target: bool) -> serde_json::Value {
    assert_eq!(run.code, Some(0), "the command failed: {}", run.stderr);
    let mut v: serde_json::Value = serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("{e}: {}", run.stdout));
    v["id"] = "<id>".into();
    if mask_target {
        v["target"] = "<target>".into();
    }
    v
}

/// The outputs of `root unset` (text, JSON and `default`) and `root clone`
/// (text and JSON) on `store`, with the IDs and the target masked. On a
/// mounted store, `started` is the mount: each change is then checked in the
/// registry of the mount, and the clone has the target of `main`.
fn unset_and_clone_outputs(dir: &Path, store: &Path, main: RefId, started: Option<&Started>) -> Vec<String> {
    let tag = |s: &str| format!("{s}-{}", if started.is_some() { "on" } else { "off" });
    for (key, value) in [("color", "blue"), ("size", "9")] {
        let run = command(dir, &tag(&format!("set-{key}")), false, "root", "set", store, &["main", key, value]);
        assert_eq!(run.code, Some(0), "{}", run.stderr);
    }
    let mut out = Vec::new();
    let run = command(dir, &tag("unset"), false, "root", "unset", store, &["main", "color"]);
    out.push(ok_masked(&run, &[main]));
    let run = command(dir, &tag("unset-json"), true, "root", "unset", store, &["main", "size"]);
    out.push(ok_masked(&run, &[main]));
    let run = command(dir, &tag("unset-default"), false, "root", "unset", store, &["main", "default"]);
    out.push(ok_masked(&run, &[main]));
    if let Some(started) = started {
        let e = started.fs.meta().registry().get(&main).cloned().unwrap();
        assert_eq!(e.props.keys().collect::<Vec<_>>(), ["name"], "the mount removed the properties");
    }
    let run = command(dir, &tag("clone"), false, "root", "clone", store, &["main", "--name", "c1"]);
    let c1 = printed_id(&run);
    out.push(ok_masked(&run, &[c1]));
    let run = command(dir, &tag("clone-json"), true, "root", "clone", store, &["main", "--kind", "tag", "--name", "t1"]);
    let j = json_masked(&run, true);
    out.push(j.to_string());
    let raw: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
    if let Some(started) = started {
        let registry = started.fs.meta().registry();
        let target = registry.get(&main).unwrap().target;
        assert_eq!(registry.get(&c1).map(|e| (e.target, e.parent)), Some((target, Some(target))), "c1 is at the last commit of main");
        assert_eq!(raw["target"], target.to_hex(), "the tag is at the last commit of main");
    }
    out
}

/// SC3: on a mounted store `root unset` and `root clone` go to the mount,
/// and their output is the output of the offline commands (IDs and the
/// hash masked). `root list` of the mount shows the clone at the last commit
/// of `main`.
#[test]
fn unset_and_clone_on_a_mounted_store_go_to_the_mount() {
    let (dir, store, main) = seeded();
    let started = mount(&store);
    let online = unset_and_clone_outputs(dir.path(), &store, main, Some(&started));
    let list = command(dir.path(), "list", true, "root", "list", &store, &[]);
    let v: serde_json::Value = serde_json::from_str(&list.stdout).unwrap_or_else(|e| panic!("{e}: {} {}", list.stdout, list.stderr));
    let refs = v["refs"].as_array().unwrap();
    let target_of = |name: &str| refs.iter().find(|r| r["name"] == name).map(|r| r["target"].clone());
    let main_target = refs.iter().find(|r| r["id"] == main.to_string()).map(|r| r["target"].clone());
    assert!(main_target.is_some() && target_of("c1") == main_target, "c1 is at the commit of main: {}", list.stdout);
    unmount(started);

    let (dir2, store2, main2) = seeded();
    let offline = unset_and_clone_outputs(dir2.path(), &store2, main2, None);
    assert_eq!(online, offline, "the same output offline");
    assert_eq!(online[2], "ref <id>: default removed\nthe store has no default branch now; set one with: root set <store> <ref> default\n");
}

/// CONTEXT [Clone of the mounted ref], D18: a clone of the mounted ref takes
/// its last commit, not the writes after it.
#[test]
fn clone_of_the_mounted_ref_takes_its_last_commit() {
    let (dir, store, main) = seeded();
    let started = mount(&store);
    let before = started.fs.meta().registry().get(&main).unwrap().target;
    write_file(&started.fs, "new.txt", b"not committed");
    let c2 = printed_id(&command(dir.path(), "clone", false, "root", "clone", &store, &["main", "--name", "c2"]));
    let e = started.fs.meta().registry().get(&c2).cloned().expect("the clone is in the registry of the mount");
    assert_eq!((e.target, e.parent), (before, Some(before)), "the clone is at the last commit of main");
    unmount(started);
    assert_eq!(file_in(&store, &before, "new.txt"), None, "the tree of the clone has no new.txt");
    let main_now = metadata::segment::scan_store(&store.join("segments")).unwrap().registry.get(&main).unwrap().target;
    assert_eq!(file_in(&store, &main_now, "new.txt").as_deref(), Some(&b"not committed"[..]), "the unmount committed new.txt on main");
}

/// SC4, CONTEXT [no-wal]: on a `no-wal` mount, a registry change is one
/// synced record before the reply. After a stop with no shutdown and no
/// `flush_wal`, the scan has both changes. (An in-process stop keeps each
/// record that reached the kernel, so the test shows the write, not the
/// sync: research Pitfall 2.)
#[test]
fn registry_changes_under_no_wal_survive_a_crash() {
    let (dir, store, main) = seeded();
    let args = StartArgs { wal_strategy: Some("no-wal".to_owned()), ..StartArgs::default() };
    let started = start(&store, &args, None).unwrap_or_else(|e| panic!("start --wal-strategy no-wal: {e}"));
    let c3 = printed_id(&command(dir.path(), "clone", false, "root", "clone", &store, &["main", "--name", "c3"]));
    let run = command(dir.path(), "set", false, "root", "set", &store, &["main", "color", "green"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    started.stop();
    let registry = metadata::segment::scan_store(&store.join("segments")).unwrap().registry;
    assert_eq!(registry.get(&c3).and_then(|e| e.props.get("name")).map(String::as_str), Some("c3"));
    assert_eq!(registry.get(&main).and_then(|e| e.props.get("color")).map(String::as_str), Some("green"));
}

/// LIVE-02: a tag mount refuses `root unset` and `root clone` with the
/// read-only text and writes nothing.
#[test]
fn unset_and_clone_on_a_tag_mount_are_refused() {
    let (dir, store, _main) = seeded();
    let v1 = printed_id(&command(dir.path(), "tag", false, "root", "clone", &store, &["main", "--kind", "tag", "--name", "v1"]));
    let run = command(dir.path(), "set", false, "root", "set", &store, &["main", "color", "blue"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let started = mount_ref(&store, "v1");
    let before = segment_listing(&store);
    let registry = started.fs.meta().registry();
    for (sub, extra) in [("unset", &["main", "color"][..]), ("clone", &["main", "--name", "c"][..])] {
        let run = command(dir.path(), sub, false, "root", sub, &store, extra);
        assert!(refused(&run).contains(&read_only_text(&store, &v1)), "{sub}: {}", run.stderr);
    }
    assert_eq!(segment_listing(&store), before, "nothing was written");
    assert_eq!(started.fs.meta().registry(), registry, "the registry did not change");
    unmount(started);
}

// ── root create on a mounted store (35-06) ────────────────────────────────────

/// An ended pin named `name` at the head of the mount (`expires` 1), put in
/// the registry of the mount. Returns its ID.
fn plant_ended_pin(started: &Started, name: &str, n: u8) -> RefId {
    let meta = started.fs.meta();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let entry = metadata::registry::RefEntry {
        id: RefId::new_v7(now * 1000, [n; 10]),
        kind: metadata::registry::RefKind::Pin,
        target: meta.head_commit().unwrap(),
        created_at: now,
        parent: None,
        props: [("name".to_owned(), name.to_owned()), ("expires".to_owned(), "1".to_owned())].into(),
    };
    let id = entry.id;
    meta.put_ref(entry).unwrap();
    id
}

/// The handoff of 35-05 (research F10): on a mounted store the mount runs
/// the expiry pass of a change, and the client prints its notes on stderr.
/// When the pass removed the ref that the command names, the second
/// `decide` refuses it, and the note is still printed. `root create` prints
/// the note of its pass too.
#[test]
fn a_change_on_a_mounted_store_prints_the_notes_of_the_pass() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let old = plant_ended_pin(&started, "old", 1);
    let run = command(dir.path(), "clone-old", false, "root", "clone", &store, &["old", "--name", "c"]);
    let err = refused(&run);
    assert!(err.contains(&format!("note: removed expired ref {old} (old)")), "{err}");
    assert!(err.contains("no ref matches \"old\""), "the second decide refused the removed ref: {err}");
    assert!(started.fs.meta().registry().get(&old).is_none(), "the pass removed the pin");
    assert!(!started.fs.meta().registry().iter().any(|e| e.props.get("name").map(String::as_str) == Some("c")), "no clone was made");

    let old2 = plant_ended_pin(&started, "old2", 2);
    let run = command(dir.path(), "create-old2", false, "root", "create", &store, &["--name", "n0"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(run.stderr, format!("note: removed expired ref {old2} (old2)\n"));
    unmount(started);
}

/// The names of the refs of `kind` in the JSON of `root list`.
fn listed(run: &Run, kind: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("{e}: {} {}", run.stdout, run.stderr));
    v["refs"].as_array().unwrap().iter().filter(|r| r["kind"] == kind).filter_map(|r| r["name"].as_str().map(str::to_owned)).collect()
}

/// The names in the root directory of the mount, without `.` and `..`.
fn root_names(started: &Started) -> Vec<String> {
    use slicefs_traits::metadata::MetadataStore;
    let meta = started.fs.meta();
    meta.list_directory(meta.root_ino()).unwrap().into_iter().map(|e| e.name).filter(|n| n != "." && n != "..").collect()
}

/// SC3: on a mounted store `root create` goes to the mount, and its output
/// is the output of the offline command (the ID masked; the JSON with `id`
/// and `target`). The new branch is in the list of the mount, and a mount of
/// it shows an empty root folder.
#[test]
fn create_on_a_mounted_store_goes_to_the_mount() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let run = command(dir.path(), "create-on", false, "root", "create", &store, &["--name", "n1"]);
    let n1 = printed_id(&run);
    let online = ok_masked(&run, &[n1]);
    assert_eq!(online, "<id>\n");
    let run = command(dir.path(), "create-on-json", true, "root", "create", &store, &["--name", "n2"]);
    let json_online = json_masked(&run, true);
    let raw: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
    let n2 = RefId::parse(raw["id"].as_str().unwrap()).expect("an ID");
    assert_eq!(started.fs.meta().registry().get(&n2).map(|e| e.target.to_hex()), raw["target"].as_str().map(str::to_owned), "the target is the target of the ref");
    assert_eq!(spool_files(&store), Vec::<String>::new(), "no spool file stays");
    let list = command(dir.path(), "list", true, "root", "list", &store, &[]);
    assert_eq!(listed(&list, "branch").iter().filter(|n| *n == "n1" || *n == "n2").count(), 2, "{}", list.stdout);
    assert_eq!(started.fs.meta().registry().get(&n1).map(|e| e.kind), Some(metadata::registry::RefKind::Branch));
    unmount(started);

    let started = mount_ref(&store, "n1");
    assert_eq!(root_names(&started), Vec::<String>::new(), "the new branch has an empty root folder");
    unmount(started);

    let (dir2, store2, _main2) = seeded();
    let run = command(dir2.path(), "create-off", false, "root", "create", &store2, &["--name", "n1"]);
    let id = printed_id(&run);
    assert_eq!(ok_masked(&run, &[id]), online, "the same output offline");
    let run = command(dir2.path(), "create-off-json", true, "root", "create", &store2, &["--name", "n2"]);
    assert_eq!(json_masked(&run, true), json_online, "the same JSON offline");
}

/// Research F14: the commit of `root create` on a mount has a `StoreIo` of
/// its own. A put error that the `StoreIo` of the mount keeps does not reach
/// the create, and it stays for the next commit of the mount.
#[test]
fn create_does_not_take_the_put_error_of_the_mount() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    started.fs.meta().io().lock().unwrap().test_keep_put_error(std::io::Error::other("a planted put error"));
    let run = command(dir.path(), "create", false, "root", "create", &store, &["--name", "n2"]);
    let n2 = printed_id(&run);
    assert!(started.fs.meta().registry().get(&n2).is_some(), "the branch was made");
    write_file(&started.fs, "b.txt", b"a change");
    let run = command(dir.path(), "commit", false, "root", "commit", &store, &[]);
    assert!(refused(&run).contains("a planted put error"), "the next commit of the mount took the error: {}", run.stderr);
    unmount(started);
}

/// LIVE-02: a tag mount refuses `root create` with the read-only text and
/// writes nothing.
#[test]
fn create_on_a_tag_mount_is_refused() {
    let (dir, store, _main) = seeded();
    let v1 = printed_id(&command(dir.path(), "tag", false, "root", "clone", &store, &["main", "--kind", "tag", "--name", "v1"]));
    let started = mount_ref(&store, "v1");
    let before = segment_listing(&store);
    let registry = started.fs.meta().registry();
    let run = command(dir.path(), "create", false, "root", "create", &store, &["--name", "n"]);
    assert!(refused(&run).contains(&read_only_text(&store, &v1)), "{}", run.stderr);
    assert_eq!(segment_listing(&store), before, "nothing was written");
    assert_eq!(started.fs.meta().registry(), registry, "the registry did not change");
    unmount(started);
}

// ── root create during a GC (35-06, research F1) ──────────────────────────────

/// How long a create during a GC may run (CONTEXT [Server thread]: no
/// request waits for a whole GC).
const GC_DEADLINE: Duration = Duration::from_secs(10);

/// A GC pacer that parks its GC at the first safe point: it signals
/// `parked`, then waits for `go` (or for the drop of its sender).
struct Park {
    parked: std::sync::Mutex<std::sync::mpsc::Sender<()>>,
    go: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    once: std::sync::atomic::AtomicBool,
}

impl chunk_store::GcPacer for Park {
    fn at_safe_point(&self) {
        if !self.once.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let _ = self.parked.lock().unwrap().send(());
            let _ = self.go.lock().unwrap().recv();
        }
    }
}

/// The objects of the commit of the ref `id` in the registry of the mount:
/// the tree nodes (one object each), and the values (the commit object, the
/// root record and the values it refers to).
struct Objects {
    nodes: Vec<slicefs_traits::key::ObjectKey>,
    values: Vec<slicefs_traits::key::ObjectKey>,
}

/// The [`Objects`] of the ref `id`, read from the chunk store of the mount.
fn objects_of(started: &Started, id: &RefId) -> Objects {
    let target = started.fs.meta().registry().get(id).expect("the ref is in the registry").target;
    let mut io = metadata::store_io::NodeReader(std::sync::Arc::clone(started.fs.content()));
    let tree = metadata::commit::read_commit(&mut io, &target).unwrap_or_else(|e| panic!("the commit of the ref reads: {e}")).tree;
    let nodes = metadata::store::tree_nodes(&mut io, &tree).unwrap_or_else(|e| panic!("the tree of the ref reads: {e}"));
    let mut values = metadata::store::referenced_roots(&mut io, &tree).unwrap_or_else(|e| panic!("the values of the tree read: {e}"));
    values.extend([target, tree]);
    Objects { nodes, values }
}

/// Assert that every node of `objects` reads, and every value of it reads
/// whole, from the chunk store of the mount.
fn assert_whole(started: &Started, objects: &Objects, when: &str) {
    let cs = started.fs.content();
    for k in &objects.nodes {
        cs.read(&metadata::store_io::to_id(k)).unwrap_or_else(|e| panic!("{when}: node {k:?}: {e}"));
    }
    for k in &objects.values {
        metadata::store_io::get_value(cs, k).unwrap_or_else(|e| panic!("{when}: value {k:?}: {e}"));
    }
}

/// One full online GC of the mount, to the end.
fn gc_once(started: &Started) {
    let stop = std::sync::atomic::AtomicBool::new(false);
    started.fs.gc_online_paced(true, &stop, &chunk_store::NoPacer, &chunk_store::NoPacer).unwrap().expect("not stopped");
}

/// The args of `root create <store> --name <name>`.
fn create_args<'a>(store: &'a Path, name: &'a str) -> [&'a OsStr; 5] {
    [OsStr::new("root"), OsStr::new("create"), store.as_os_str(), OsStr::new("--name"), OsStr::new(name)]
}

/// `root create <store> --name g1` while a GC of the mount is parked in its
/// mark (`in_sweep` false) or at the start of its sweep. The create returns
/// within [`GC_DEADLINE`] while the GC still runs, and makes the branch.
/// The GC is released on every path (the drop of `go` ends the wait of the
/// pacer) and joined. Every object of the branch reads after that GC and
/// after the next one, and the branch mounts with an empty root folder.
fn create_during_a_parked_gc(in_sweep: bool) {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let (parked_tx, parked_rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let park = Park { parked: std::sync::Mutex::new(parked_tx), go: std::sync::Mutex::new(go_rx), once: false.into() };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let fs = &started.fs;
    let (run, gc) = std::thread::scope(|s| {
        let gc = s.spawn(|| {
            let none = chunk_store::NoPacer;
            if in_sweep {
                fs.gc_online_paced(false, &stop, &none, &park)
            } else {
                fs.gc_online_paced(false, &stop, &park, &none)
            }
        });
        // The GC goes on at the drop of `go`, also when an assert fails.
        let go = go_tx;
        parked_rx.recv_timeout(Duration::from_secs(5)).expect("the GC parked");
        assert!(fs.content().gc_state().active, "a GC runs");
        let (child, out, err) = spawn(dir.path(), "create-gc", &create_args(&store, "g1"));
        let run = wait(child, &out, &err, GC_DEADLINE);
        assert!(fs.content().gc_state().active, "the GC still runs after the create");
        drop(go);
        (run, gc.join().expect("the GC thread"))
    });
    let g1 = printed_id(&run);
    assert!(gc.expect("the GC works").is_some(), "the GC was not stopped");
    let objects = objects_of(&started, &g1);
    assert_whole(&started, &objects, "after the GC");
    gc_once(&started);
    assert_whole(&started, &objects, "after the next GC");
    unmount(started);
    let started = mount_ref(&store, "g1");
    assert_eq!(root_names(&started), Vec::<String>::new(), "the branch has an empty root folder");
    unmount(started);
}

/// Review WR-02: the head lock is not held for the mark of a GC. While a GC
/// of the mount is parked in its mark, `root commit --snapshot` (with a
/// change), `root clone` and `pin add --ref` of the mounted ref return
/// within [`GC_DEADLINE`] and work, and the GC still runs after them. The
/// GC is released on every path and joined; then the commit timer commits.
#[test]
fn head_requests_return_during_a_gc_parked_in_the_mark() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    write_file(&started.fs, "change.txt", b"change");
    let (parked_tx, parked_rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let park = Park { parked: std::sync::Mutex::new(parked_tx), go: std::sync::Mutex::new(go_rx), once: false.into() };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let fs = &started.fs;
    let (runs, gc) = std::thread::scope(|s| {
        let gc = s.spawn(|| fs.gc_online_paced(false, &stop, &park, &chunk_store::NoPacer));
        let go = go_tx;
        parked_rx.recv_timeout(Duration::from_secs(5)).expect("the GC parked");
        let mut runs = Vec::new();
        for (tag, group, sub, extra) in [
            ("snap-gc", "root", "commit", &["--snapshot"][..]),
            ("clone-gc", "root", "clone", &["main", "--name", "c"][..]),
            ("pin-gc", "pin", "add", &["--ref", "main"][..]),
        ] {
            let mut args: Vec<&OsStr> = vec![OsStr::new(group), OsStr::new(sub), store.as_os_str()];
            args.extend(extra.iter().map(OsStr::new));
            let (child, out, err) = spawn(dir.path(), tag, &args);
            runs.push(wait(child, &out, &err, GC_DEADLINE));
            assert!(fs.content().gc_state().active, "the GC still runs after {tag}");
        }
        drop(go);
        (runs, gc.join().expect("the GC thread"))
    });
    for run in &runs {
        assert_eq!(run.code, Some(0), "the command failed: {}", run.stderr);
    }
    assert!(gc.expect("the GC works").is_some(), "the GC was not stopped");
    write_file(&started.fs, "after.txt", b"after");
    slicefs_cli::commit_timer::timed_commit(&started.fs, &started.fs.commit_gate()).expect("a timer commit after the GC");
    unmount(started);
}

/// SC3, F1: `root create` during a GC parked in its mark.
#[test]
fn create_during_a_gc_parked_in_the_mark() {
    create_during_a_parked_gc(false);
}

/// SC3, F1: `root create` during a GC parked at the start of its sweep.
#[test]
fn create_during_a_gc_parked_in_the_sweep() {
    create_during_a_parked_gc(true);
}

/// F1, research A1: `root create` between two parts of a partitioned GC.
/// The part after it takes its roots after the publish (its `commit_cut`
/// waits for `commit_lock`), so it roots the branch; the objects of the
/// branch were put before the start of that part, so they are in its packs
/// (`gc_begin` seals the active pack).
#[test]
fn create_between_two_parts_of_a_partitioned_gc() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut calls = 0;
    let mut runs = None;
    let mut before_part = || {
        if calls == 1 {
            let (child, out, err) = spawn(dir.path(), "create-gp", &create_args(&store, "gp"));
            let create = wait(child, &out, &err, GC_DEADLINE);
            // A commit and a pin between two parts wait for one commit only.
            write_file(&started.fs, "gp.txt", b"between two parts");
            let commit = gc_client(dir.path(), "commit-gp", &[OsStr::new("root"), OsStr::new("commit"), store.as_os_str()]);
            let pin = gc_client(dir.path(), "pin-gp", &[OsStr::new("pin"), OsStr::new("add"), store.as_os_str(), OsStr::new("--ref"), OsStr::new("main")]);
            runs = Some((create, commit, pin));
        }
        calls += 1;
    };
    started.fs.test_gc_partitioned(3, &stop, &mut before_part).unwrap().expect("not stopped");
    assert_eq!(calls, 3, "one start for each part");
    let (create, commit, pin) = runs.expect("the commands ran before the second part");
    let gp = printed_id(&create);
    let pin = printed_id(&pin);
    let hash = commit_hash(&commit, "root commit");
    assert_eq!(started.fs.meta().registry().get(&pin).map(|e| e.target), Some(hash), "the pin is at the new commit");
    let objects = [objects_of(&started, &gp), objects_of(&started, &pin)];
    for o in &objects {
        assert_whole(&started, o, "after the partitioned GC");
    }
    gc_once(&started);
    for o in &objects {
        assert_whole(&started, o, "after the next GC");
    }
    unmount(started);
}

/// Set the verify hook of the mount to run `f` on its first call only; the
/// counter of the calls is returned. The hook holds the file system weakly,
/// so the mount can end.
fn hook_once(started: &Started, f: impl Fn(&slicefs_cli::filesystem::SliceFsFilesystem) + Send + Sync + 'static) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let seen = std::sync::Arc::clone(&calls);
    let weak = std::sync::Arc::downgrade(&started.fs);
    started.fs.meta().test_set_ref_verify_hook(Some(std::sync::Arc::new(move || {
        if seen.fetch_add(1, Ordering::SeqCst) == 0
            && let Some(fs) = weak.upgrade()
        {
            f(&fs);
        }
    })));
    calls
}

/// F1: a GC between the puts of the create and its publish refuses the
/// publish, and the create makes the commit again once. Case 1: a whole GC
/// (it sweeps the first commit; no GC runs at the publish). Case 2: a GC
/// that begins and still runs at the publish (`GcRunning`); the second try
/// is made during it.
#[test]
fn create_retries_when_a_gc_runs_between_its_puts_and_its_publish() {
    use std::sync::atomic::Ordering;
    let (dir, store, _main) = seeded();
    let started = mount(&store);

    let calls = hook_once(&started, |fs| {
        let stop = std::sync::atomic::AtomicBool::new(false);
        fs.gc_online_paced(true, &stop, &chunk_store::NoPacer, &chunk_store::NoPacer).unwrap().expect("not stopped");
    });
    let g3 = printed_id(&client(dir.path(), "create-g3", &create_args(&store, "g3")));
    gc_once(&started);
    assert_whole(&started, &objects_of(&started, &g3), "after a GC");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "the create made its commit twice");

    let calls = hook_once(&started, |fs| {
        fs.content().gc_begin_full().unwrap();
    });
    let g4 = printed_id(&client(dir.path(), "create-g4", &create_args(&store, "g4")));
    assert_eq!(calls.load(Ordering::SeqCst), 2, "the create made its commit twice");
    assert!(started.fs.content().gc_state().active, "the GC of the hook still runs");
    started.fs.content().gc_abort();
    started.fs.meta().test_set_ref_verify_hook(None);
    gc_once(&started);
    assert_whole(&started, &objects_of(&started, &g4), "after a GC");
    unmount(started);
}

// ── root delete on a mounted store (35-07) ────────────────────────────────────

/// The ID of a new clone of `main` named `name` (`kind`: `branch` or `tag`).
fn clone_of_main(dir: &Path, store: &Path, name: &str, kind: &str) -> RefId {
    printed_id(&command(dir, &format!("clone-{name}"), false, "root", "clone", store, &["main", "--kind", kind, "--name", name]))
}

/// The outputs of `root delete` of two clones of `main` (`c` in text, `c2`
/// in JSON) on `store`, with the IDs and the hash masked. On a mounted
/// store, `started` is the mount: each delete is then checked in the
/// registry of the mount and on the lock file of the ref.
fn delete_outputs(dir: &Path, store: &Path, started: Option<&Started>) -> Vec<String> {
    let c = clone_of_main(dir, store, "c", "branch");
    let c2 = clone_of_main(dir, store, "c2", "branch");
    let registry = match started {
        Some(started) => started.fs.meta().registry(),
        None => metadata::segment::scan_store(&store.join("segments")).unwrap().registry,
    };
    let hash = registry.get(&c).unwrap().target.to_hex();
    let mask = |s: &str, id: &RefId| s.replace(&id.to_string(), "<id>").replace(&hash, "<hash>");
    let run = command(dir, "delete-c", false, "root", "delete", store, &["c"]);
    let text = mask(&ok_masked(&run, &[]), &c);
    let run = command(dir, "delete-c2", true, "root", "delete", store, &["c2"]);
    let json = mask(&ok_masked(&run, &[]), &c2);
    if let Some(started) = started {
        let registry = started.fs.meta().registry();
        assert!(registry.get(&c).is_none() && registry.get(&c2).is_none(), "the mount removed both refs");
        for id in [c, c2] {
            assert!(!RootLock::path(store, &id).exists(), "the lock file of {id} is gone");
        }
    }
    vec![text, json]
}

/// SC3: on a mounted store `root delete` goes to the mount, and its output
/// is the output of the offline command (the ID and the hash masked; the
/// JSON with `gc` null).
#[test]
fn delete_on_a_mounted_store_goes_to_the_mount() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let online = delete_outputs(dir.path(), &store, Some(&started));
    assert_eq!(online[0], "deleted <id> (c); last commit <hash>\n");
    assert_eq!(online[1], "{\"deleted\":\"<id>\",\"last_commit\":\"<hash>\",\"gc\":null}\n");
    assert_eq!(spool_files(&store), Vec::<String>::new(), "no spool file stays");
    unmount(started);

    let (dir2, store2, _main2) = seeded();
    assert_eq!(delete_outputs(dir2.path(), &store2, None), online, "the same output offline");
}

/// CONTEXT [Delete online], T-35-29: the mounted ref is refused by its ID,
/// also with `--force`, and nothing changes.
#[test]
fn delete_of_the_mounted_ref_is_refused_also_with_force() {
    let (dir, store, _main) = seeded();
    let dev = clone_of_main(dir.path(), &store, "dev", "branch");
    let started = mount_ref(&store, "dev");
    let before = segment_listing(&store);
    let registry = started.fs.meta().registry();
    for (tag, extra) in [("delete", &["dev"][..]), ("delete-force", &["dev", "--force"][..])] {
        let run = command(dir.path(), tag, false, "root", "delete", &store, extra);
        assert!(refused(&run).contains(&format!("ref {dev} is mounted; unmount it first")), "{tag}: {}", run.stderr);
    }
    assert_eq!(segment_listing(&store), before, "nothing was written");
    assert_eq!(started.fs.meta().registry(), registry, "the registry did not change");
    unmount(started);
}

/// Research F9: `root delete --gc` on a mounted store deletes in the mount,
/// then asks the GC thread of the mount for a GC and prints its outcome.
#[test]
fn delete_with_gc_on_a_mounted_store_asks_the_mount() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let c = clone_of_main(dir.path(), &store, "c", "branch");
    let run = command(dir.path(), "delete-gc", false, "root", "delete", &store, &["c", "--gc"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{}", run.stdout);
    assert!(lines[0].starts_with(&format!("deleted {c} (c); last commit ")), "{}", run.stdout);
    assert!(lines[1].starts_with("GC: ok"), "{}", run.stdout);
    assert!(started.fs.meta().registry().get(&c).is_none(), "the mount removed the ref");

    let c2 = clone_of_main(dir.path(), &store, "c2", "branch");
    let run = command(dir.path(), "delete-gc-json", true, "root", "delete", &store, &["c2", "--gc"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let v: serde_json::Value = serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("{e}: {}", run.stdout));
    assert_eq!(v["deleted"], c2.to_string());
    assert!(v["gc"].as_str().is_some_and(|g| g.starts_with("ok")), "{}", run.stdout);
    unmount(started);
}

/// LIVE-02: a tag mount refuses `root delete` with the read-only text, also
/// with `--force`, and writes nothing.
#[test]
fn delete_on_a_tag_mount_is_refused() {
    let (dir, store, _main) = seeded();
    let v1 = clone_of_main(dir.path(), &store, "v1", "tag");
    let started = mount_ref(&store, "v1");
    let before = segment_listing(&store);
    let registry = started.fs.meta().registry();
    let run = command(dir.path(), "delete", false, "root", "delete", &store, &["main", "--force"]);
    assert!(refused(&run).contains(&read_only_text(&store, &v1)), "{}", run.stderr);
    assert_eq!(segment_listing(&store), before, "nothing was written");
    assert_eq!(started.fs.meta().registry(), registry, "the registry did not change");
    unmount(started);
}

// ── pin add and pin rm on a mounted store (35-07) ─────────────────────────────

/// The outputs of `pin add` and `pin rm` (text and JSON) on `store`, with
/// the IDs and the target masked. On a mounted store, `started` is the
/// mount: each change is then checked in the registry of the mount, and
/// `pin list` (online) shows the end time of `p1`.
fn pin_outputs(dir: &Path, store: &Path, main: RefId, started: Option<&Started>) -> Vec<String> {
    let hash = match started {
        Some(started) => started.fs.meta().registry(),
        None => metadata::segment::scan_store(&store.join("segments")).unwrap().registry,
    }
    .get(&main)
    .unwrap()
    .target
    .to_hex();
    let mask = |s: &str, id: &RefId| s.replace(&id.to_string(), "<id>").replace(&hash, "<hash>");
    let mut out = Vec::new();
    let run = command(dir, "pin-add", false, "pin", "add", store, &["--ref", "main", "--name", "p1", "--ttl", "1d"]);
    let p1 = printed_id(&run);
    out.push(mask(&run.stdout, &p1));
    let run = command(dir, "pin-add-json", true, "pin", "add", store, &["--ref", "main", "--name", "p2"]);
    let raw: serde_json::Value = serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("{e}: {} {}", run.stdout, run.stderr));
    let p2 = RefId::parse(raw["id"].as_str().unwrap()).expect("an ID");
    out.push(mask(&ok_masked(&run, &[]), &p2));
    let list = command(dir, "pin-list", true, "pin", "list", store, &[]);
    let v: serde_json::Value = serde_json::from_str(&list.stdout).unwrap_or_else(|e| panic!("{e}: {} {}", list.stdout, list.stderr));
    let row = v["refs"].as_array().unwrap().iter().find(|r| r["name"] == "p1").cloned().unwrap_or_else(|| panic!("p1 in the list: {}", list.stdout));
    assert!(row["expires_at"].is_u64(), "p1 has an end time: {row}");
    if let Some(started) = started {
        let registry = started.fs.meta().registry();
        assert_eq!(registry.get(&p1).map(|e| e.kind), Some(metadata::registry::RefKind::Pin), "the mount made p1");
        assert!(registry.get(&p1).is_some_and(|e| e.props.contains_key("expires")), "p1 has an end time in the mount");
    }
    let run = command(dir, "pin-rm", false, "pin", "rm", store, &["p1"]);
    out.push(mask(&ok_masked(&run, &[]), &p1));
    let run = command(dir, "pin-rm-json", true, "pin", "rm", store, &["p2"]);
    out.push(mask(&ok_masked(&run, &[]), &p2));
    if let Some(started) = started {
        let registry = started.fs.meta().registry();
        assert!(registry.get(&p1).is_none() && registry.get(&p2).is_none(), "the mount removed both pins");
    }
    out
}

/// SC3: on a mounted store `pin add` and `pin rm` go to the mount, and their
/// output is the output of the offline commands (IDs and the hash masked).
#[test]
fn pin_add_and_rm_on_a_mounted_store_go_to_the_mount() {
    let (dir, store, main) = seeded();
    let started = mount(&store);
    let online = pin_outputs(dir.path(), &store, main, Some(&started));
    assert_eq!(online[0], "<id>\n");
    assert_eq!(online[1], "{\"id\":\"<id>\",\"target\":\"<hash>\",\"expires_at\":null}\n");
    assert_eq!(online[2], "removed pin <id>; commit <hash>\n");
    assert_eq!(online[3], "{\"removed\":\"<id>\",\"commit\":\"<hash>\"}\n");
    assert_eq!(spool_files(&store), Vec::<String>::new(), "no spool file stays");
    unmount(started);

    let (dir2, store2, main2) = seeded();
    assert_eq!(pin_outputs(dir2.path(), &store2, main2, None), online, "the same output offline");
}

/// Move `main` of the mount from its commit h0 to a new commit: write a
/// file, then `root commit`. Returns h0, which no ref names now.
fn move_main(dir: &Path, store: &Path, started: &Started, main: RefId) -> slicefs_traits::key::ObjectKey {
    let h0 = started.fs.meta().registry().get(&main).unwrap().target;
    write_file(&started.fs, "b.txt", b"a change");
    let run = command(dir, "commit", false, "root", "commit", store, &[]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let registry = started.fs.meta().registry();
    assert!(registry.iter().all(|e| e.target != h0), "no ref names h0 now");
    h0
}

/// Protocol C on a mount: `pin add` of a hash that no ref names is verified
/// whole in the mount and made.
#[test]
fn pin_add_of_a_hash_that_no_ref_names_on_a_mounted_store() {
    let (dir, store, main) = seeded();
    let started = mount(&store);
    let h0 = move_main(dir.path(), &store, &started, main);
    let p = printed_id(&command(dir.path(), "pin-h0", false, "pin", "add", &store, &[&h0.to_hex(), "--name", "old"]));
    assert_eq!(started.fs.meta().registry().get(&p).map(|e| (e.kind, e.target)), Some((metadata::registry::RefKind::Pin, h0)));
    unmount(started);
}

/// T-35-31, protocol C: during a GC of the mount, `pin add` of a hash that
/// no ref names is refused with the `GcRunning` text and changes nothing;
/// `pin add --ref main` in the same GC works (the target is named). Both
/// return within [`GC_DEADLINE`] while the GC still runs.
#[test]
fn pin_add_of_a_hash_that_no_ref_names_during_a_gc_is_refused() {
    let (dir, store, main) = seeded();
    let started = mount(&store);
    let h0 = move_main(dir.path(), &store, &started, main);
    let (parked_tx, parked_rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let park = Park { parked: std::sync::Mutex::new(parked_tx), go: std::sync::Mutex::new(go_rx), once: false.into() };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let fs = &started.fs;
    let (raw, named, registry_before, registry_after, gc) = std::thread::scope(|s| {
        let gc = s.spawn(|| fs.gc_online_paced(false, &stop, &park, &chunk_store::NoPacer));
        // The GC goes on at the drop of `go`, also when an assert fails.
        let go = go_tx;
        parked_rx.recv_timeout(Duration::from_secs(5)).expect("the GC parked");
        // The refs only: the pass of the command moves the high-water time.
        let refs = || fs.meta().registry().iter().cloned().collect::<Vec<_>>();
        let registry_before = refs();
        let h0_hex = h0.to_hex();
        let (child, out, err) = spawn(dir.path(), "pin-h0-gc", &[OsStr::new("pin"), OsStr::new("add"), store.as_os_str(), OsStr::new(&h0_hex)]);
        let raw = wait(child, &out, &err, GC_DEADLINE);
        let registry_after = refs();
        let (child, out, err) = spawn(dir.path(), "pin-ref-gc", &[OsStr::new("pin"), OsStr::new("add"), store.as_os_str(), OsStr::new("--ref"), OsStr::new("main")]);
        let named = wait(child, &out, &err, GC_DEADLINE);
        assert!(fs.content().gc_state().active, "the GC still runs after both commands");
        drop(go);
        (raw, named, registry_before, registry_after, gc.join().expect("the GC thread"))
    });
    let want = format!("a GC is running and target {} is not the head and no ref names it; retry after the GC", h0.to_hex());
    assert!(refused(&raw).contains(&want), "{}", raw.stderr);
    assert_eq!(registry_after, registry_before, "the refused pin changed no ref");
    let p = printed_id(&named);
    assert!(gc.expect("the GC works").is_some(), "the GC was not stopped");
    assert_eq!(started.fs.meta().registry().get(&p).map(|e| e.target), Some(started.fs.meta().registry().get(&main).unwrap().target));
    unmount(started);
}

/// LIVE-02: a tag mount refuses `pin add` and `pin rm` with the read-only
/// text and writes nothing.
#[test]
fn pin_add_and_rm_on_a_tag_mount_are_refused() {
    let (dir, store, _main) = seeded();
    let v1 = clone_of_main(dir.path(), &store, "v1", "tag");
    printed_id(&command(dir.path(), "pin", false, "pin", "add", &store, &["--ref", "main", "--name", "p"]));
    let started = mount_ref(&store, "v1");
    let before = segment_listing(&store);
    let registry = started.fs.meta().registry();
    for (sub, extra) in [("add", &["--ref", "main"][..]), ("rm", &["p"][..])] {
        let run = command(dir.path(), sub, false, "pin", sub, &store, extra);
        assert!(refused(&run).contains(&read_only_text(&store, &v1)), "{sub}: {}", run.stderr);
    }
    assert_eq!(segment_listing(&store), before, "nothing was written");
    assert_eq!(started.fs.meta().registry(), registry, "the registry did not change");
    unmount(started);
}

// ── Every root and pin command during a GC (35-08, SC3) ───────────────────────

/// A client run that must end within [`GC_DEADLINE`]. The tag names the
/// command in each failure.
fn gc_client(dir: &Path, tag: &str, args: &[&OsStr]) -> Run {
    let (mut child, out, err) = spawn(dir, tag, args);
    let t = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if t.elapsed() > GC_DEADLINE {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{tag}: the client ran for more than {GC_DEADLINE:?}; stderr: {}", std::fs::read_to_string(&err).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    eprintln!("{tag}: {} ms", t.elapsed().as_millis());
    Run { code: status.code(), stdout: std::fs::read_to_string(&out).unwrap(), stderr: std::fs::read_to_string(&err).unwrap() }
}

/// The commit hash on the first line of a `root commit` run that must
/// succeed.
fn commit_hash(run: &Run, tag: &str) -> slicefs_traits::key::ObjectKey {
    assert_eq!(run.code, Some(0), "{tag}: {}", run.stderr);
    let line = run.stdout.lines().next().unwrap_or_default();
    assert_eq!(line.len(), 66, "{tag}: a hash of 66 hex digits: {}", run.stdout);
    slicefs_traits::key::ObjectKey::from_hex(line).unwrap_or_else(|| panic!("{tag}: a hash: {}", run.stdout))
}

/// Where the GC of [`matrix`] parks.
#[derive(Clone, Copy, Debug)]
enum Phase {
    Mark,
    Sweep,
}

/// SC3, LIVE-01: every root and pin command against a GC of the mount that
/// is parked in its mark or at the start of its sweep. Before the GC, `main`
/// moves off its first commit `h_raw` (a write and `root commit`), so no ref
/// names `h_raw`; then the clone `c1` and the pin `p1`. While the GC is
/// parked, each command returns within [`GC_DEADLINE`] with its exact
/// outcome: `pin add <h_raw>` is refused with the `GcRunning` text
/// (protocol C), every other command works. The GC is released on every
/// path (the drop of `go`) and joined. Each new ref reads whole after that
/// GC and after one more, and `slicefs scrub` finds no damage after the
/// unmount.
fn matrix(phase: Phase) {
    let (dir, store, main) = seeded();
    let d = dir.path();
    let started = mount(&store);
    let h_raw = move_main(d, &store, &started, main);
    let c1 = clone_of_main(d, &store, "c1", "branch");
    let p1 = printed_id(&command(d, "pin-p1", false, "pin", "add", &store, &["--ref", "main", "--name", "p1"]));
    assert!(started.fs.meta().registry().iter().all(|e| e.target != h_raw), "no ref names h_raw");
    let h1 = started.fs.meta().registry().get(&main).unwrap().target;

    let (parked_tx, parked_rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let park = Park { parked: std::sync::Mutex::new(parked_tx), go: std::sync::Mutex::new(go_rx), once: false.into() };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let fs = &started.fs;
    let h_raw_hex = h_raw.to_hex();
    let (runs, gc) = std::thread::scope(|s| {
        let gc = s.spawn(|| {
            let none = chunk_store::NoPacer;
            match phase {
                Phase::Mark => fs.gc_online_paced(false, &stop, &park, &none),
                Phase::Sweep => fs.gc_online_paced(false, &stop, &none, &park),
            }
        });
        // The GC goes on at the drop of `go`, also when an assert fails.
        let go = go_tx;
        parked_rx.recv_timeout(Duration::from_secs(5)).expect("the GC parked");
        assert!(fs.content().gc_state().active, "a GC runs");
        let st = store.as_os_str();
        let o = OsStr::new;
        let mut runs = std::collections::BTreeMap::new();
        let mut run = |tag: &'static str, args: &[&OsStr]| {
            runs.insert(tag, gc_client(d, tag, args));
        };
        run("root list", &[o("root"), o("list"), st]);
        run("pin list", &[o("pin"), o("list"), st]);
        run("root create g1", &[o("root"), o("create"), st, o("--name"), o("g1")]);
        run("root set", &[o("root"), o("set"), st, o("main"), o("color"), o("blue")]);
        run("root unset", &[o("root"), o("unset"), st, o("main"), o("color")]);
        run("root clone g2", &[o("root"), o("clone"), st, o("main"), o("--name"), o("g2")]);
        run("root delete c1", &[o("root"), o("delete"), st, o("c1")]);
        write_file(fs, "during.txt", b"a write during the GC");
        run("root commit -m", &[o("root"), o("commit"), st, o("-m"), o("during")]);
        run("root commit --snapshot g3", &[o("root"), o("commit"), st, o("--snapshot"), o("--name"), o("g3")]);
        run("pin add --ref g4", &[o("pin"), o("add"), st, o("--ref"), o("main"), o("--name"), o("g4")]);
        run("pin add h_raw", &[o("pin"), o("add"), st, o(&h_raw_hex)]);
        run("pin rm p1", &[o("pin"), o("rm"), st, o("p1")]);
        assert!(fs.content().gc_state().active, "the GC still runs after every command");
        drop(go);
        (runs, gc.join().expect("the GC thread"))
    });
    assert!(gc.expect("the GC works").is_some(), "the GC was not stopped");

    for tag in ["root list", "pin list", "root set", "root unset", "root delete c1", "pin rm p1"] {
        assert_eq!(runs[tag].code, Some(0), "{tag}: {}", runs[tag].stderr);
    }
    let g1 = printed_id(&runs["root create g1"]);
    let g2 = printed_id(&runs["root clone g2"]);
    let g4 = printed_id(&runs["pin add --ref g4"]);
    let during = commit_hash(&runs["root commit -m"], "root commit -m");
    let snap = &runs["root commit --snapshot g3"];
    assert_eq!(commit_hash(snap, "root commit --snapshot"), during, "no change after the commit: the same hash");
    let g3 = RefId::parse(snap.stdout.lines().nth(1).unwrap_or_default()).unwrap_or_else(|| panic!("a tag ID: {}", snap.stdout));
    let raw = &runs["pin add h_raw"];
    let want = format!("a GC is running and target {h_raw_hex} is not the head and no ref names it; retry after the GC");
    assert!(refused(raw).contains(&want), "pin add h_raw: {}", raw.stderr);

    let registry = started.fs.meta().registry();
    assert_eq!(registry.get(&main).map(|e| e.target), Some(during), "main is at the commit of the GC time");
    assert!(registry.get(&main).is_some_and(|e| !e.props.contains_key("color")), "set, then unset");
    assert!(registry.get(&c1).is_none() && registry.get(&p1).is_none(), "c1 and p1 are gone");
    assert!(registry.iter().all(|e| e.target != h_raw), "the refused pin made no ref");
    for (id, target, what) in [(g2, h1, "g2"), (g3, during, "g3"), (g4, during, "g4")] {
        assert_eq!(registry.get(&id).map(|e| e.target), Some(target), "{what} is at the commit of main at its time");
    }
    let objects: Vec<Objects> = [g1, g2, g3, g4].iter().map(|id| objects_of(&started, id)).collect();
    for o in &objects {
        assert_whole(&started, o, "after the GC");
    }
    gc_once(&started);
    for o in &objects {
        assert_whole(&started, o, "after the next GC");
    }
    unmount(started);
    let scrub = client(d, "scrub", &[OsStr::new("scrub"), store.as_os_str()]);
    assert_eq!(scrub.code, Some(0), "scrub finds no damage: {} {}", scrub.stdout, scrub.stderr);
}

/// SC3: every root and pin command returns while a GC of the mount is
/// parked in its mark.
#[test]
fn every_command_returns_while_a_gc_is_parked_in_the_mark() {
    matrix(Phase::Mark);
}

/// SC3: every root and pin command returns while a GC of the mount is
/// parked at the start of its sweep (it holds the GC lock of the chunk
/// store then).
#[test]
fn every_command_returns_while_a_gc_is_parked_in_the_sweep() {
    matrix(Phase::Sweep);
}

// ── A commit between the read of a target and the write of a ref (WR-02) ────

/// The result of [`with_a_commit_in_the_gap`].
struct Gap {
    run: Run,
    /// The target of `main` before the request.
    before: slicefs_traits::key::ObjectKey,
    started: Started,
    _dir: TempDir,
    main: RefId,
}

/// What moves the head in the gap of [`with_a_commit_in_the_gap`].
#[derive(Clone, Copy)]
enum Mover {
    /// A commit of the commit timer.
    Timer,
    /// A full online GC: its start makes a commit.
    Gc,
}

/// Run `slicefs <group> <sub> <store> <extra...>` on a mount with a change.
/// The request reads a target of the mounted ref, then writes a ref at it.
/// Between the two, the request hook starts `mover` (with one more change)
/// on another thread and waits for it for up to 500 ms. The command must
/// work, and its ref must go in with no verify of the state: no commit moves
/// the head between the read and the write.
fn with_a_commit_in_the_gap(tag: &str, group: &str, sub: &str, extra: &[&str]) -> Gap {
    with_a_mover_in_the_gap(Mover::Timer, tag, group, sub, extra)
}

/// [`with_a_commit_in_the_gap`] with the mover `mover`.
fn with_a_mover_in_the_gap(mover: Mover, tag: &str, group: &str, sub: &str, extra: &[&str]) -> Gap {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    let (dir, store, main) = seeded();
    let started = mount(&store);
    write_file(&started.fs, "first.txt", b"first");
    let verifies = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&verifies);
    started.fs.meta().test_set_ref_verify_hook(Some(Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    })));
    let committer: Arc<Mutex<Option<std::thread::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&committer);
    let weak = Arc::downgrade(&started.fs);
    started.fs.test_set_request_hook(Some(Arc::new(move || {
        let mut slot = slot.lock().unwrap();
        if slot.is_some() {
            return;
        }
        let fs = weak.upgrade().expect("the mount lives");
        let (tx, rx) = std::sync::mpsc::channel();
        *slot = Some(std::thread::spawn(move || {
            write_file(&fs, "later.txt", b"later");
            match mover {
                Mover::Timer => {
                    slicefs_cli::commit_timer::timed_commit(&fs, &fs.commit_gate()).expect("the timer commit");
                }
                Mover::Gc => {
                    let stop = std::sync::atomic::AtomicBool::new(false);
                    let gc = fs.gc_online_paced(true, &stop, &chunk_store::NoPacer, &chunk_store::NoPacer);
                    assert!(gc.expect("the GC works").is_some(), "the GC was not stopped");
                }
            }
            let _ = tx.send(());
        }));
        // With no head lock, the commit ends in this wait.
        let _ = rx.recv_timeout(Duration::from_millis(500));
    })));
    let before = started.fs.meta().registry().get(&main).unwrap().target;
    let run = command(dir.path(), tag, false, group, sub, &store, extra);
    let h = committer.lock().unwrap().take().expect("the request hook ran");
    h.join().unwrap();
    started.fs.test_set_request_hook(None);
    started.fs.meta().test_set_ref_verify_hook(None);
    assert_eq!(run.code, Some(0), "the command failed: {}", run.stderr);
    assert_eq!(verifies.load(Ordering::SeqCst), 0, "the ref went in with no verify of the state");
    assert_ne!(started.fs.meta().registry().get(&main).unwrap().target, before, "the timer commit ran after the request");
    Gap { run, before, started, _dir: dir, main }
}

/// The target of the ref `id` in the registry of the mount of `gap`.
fn gap_target(gap: &Gap, id: &RefId) -> slicefs_traits::key::ObjectKey {
    gap.started.fs.meta().registry().get(id).unwrap_or_else(|| panic!("ref {id}")).target
}

/// Review WR-02: `root commit --snapshot` on a mount. The tag is at the
/// printed commit, also when the commit timer wants to commit right after
/// the commit of the request.
#[test]
fn snapshot_tags_its_commit_with_a_timer_commit_in_the_gap() {
    let gap = with_a_commit_in_the_gap("snap", "root", "commit", &["--snapshot"]);
    let mut lines = gap.run.stdout.lines();
    let commit = lines.next().expect("the commit line");
    let tag = RefId::parse(lines.next().expect("the tag line")).expect("a tag ID");
    assert_eq!(gap_target(&gap, &tag).to_hex(), commit, "the tag is at the printed commit");
    assert_ne!(commit, gap.before.to_hex(), "the request made a new commit");
    crash(gap.started);
}

/// Review WR-02: `root commit --snapshot` with a GC in the gap. The start
/// of the GC waits for the head lock, so the tag is at the printed commit,
/// and the GC runs to its end after the request.
#[test]
fn snapshot_tags_its_commit_with_a_gc_start_in_the_gap() {
    let gap = with_a_mover_in_the_gap(Mover::Gc, "snap-gc-gap", "root", "commit", &["--snapshot"]);
    let mut lines = gap.run.stdout.lines();
    let commit = lines.next().expect("the commit line");
    let tag = RefId::parse(lines.next().expect("the tag line")).expect("a tag ID");
    assert_eq!(gap_target(&gap, &tag).to_hex(), commit, "the tag is at the printed commit");
    crash(gap.started);
}

/// Review WR-02: `root clone` of the mounted ref with a GC in the gap.
#[test]
fn clone_of_the_mounted_ref_with_a_gc_start_in_the_gap() {
    let gap = with_a_mover_in_the_gap(Mover::Gc, "clone-gc-gap", "root", "clone", &["main", "--name", "c"]);
    let id = printed_id(&gap.run);
    assert_eq!(gap_target(&gap, &id), gap.before, "the clone is at the target that the request read");
    crash(gap.started);
}

/// Review WR-02: `root clone` of the mounted ref takes the target that it
/// read, with a timer commit in the gap.
#[test]
fn clone_of_the_mounted_ref_with_a_timer_commit_in_the_gap() {
    let main = "main";
    let gap = with_a_commit_in_the_gap("clone", "root", "clone", &[main, "--name", "c"]);
    let id = printed_id(&gap.run);
    assert_eq!(gap_target(&gap, &id), gap.before, "the clone is at the target that the request read");
    let _ = gap.main;
    crash(gap.started);
}

/// Review WR-02: `pin add --ref` of the mounted ref takes the target that
/// it read, with a timer commit in the gap.
#[test]
fn pin_of_the_mounted_ref_with_a_timer_commit_in_the_gap() {
    let gap = with_a_commit_in_the_gap("pin", "pin", "add", &["--ref", "main"]);
    let id = printed_id(&gap.run);
    assert_eq!(gap_target(&gap, &id), gap.before, "the pin is at the target that the request read");
    crash(gap.started);
}
