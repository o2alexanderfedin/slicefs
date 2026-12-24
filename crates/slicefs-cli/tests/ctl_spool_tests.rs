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

pub mod common;

use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use metadata::names::RefId;
use metadata::wal::WalConfig;
use slicefs_cli::filesystem::CtlState;
use slicefs_cli::mount::{start, Started, StartArgs};
use slicefs_cli::test_flow::create_seed_clone;
use tempfile::TempDir;

/// How long a client may run before the test kills it and fails.
const DEADLINE: Duration = Duration::from_secs(30);

/// A seeded store with one small file `a.txt`. Returns the folder that
/// holds it, the store and the ID of its branch `main`.
fn seeded() -> (TempDir, PathBuf, RefId) {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &src, "base", None).unwrap();
    let host = slicefs_cli::host::default_branch().unwrap();
    let main = slicefs_cli::open::ref_map(&app, &store).unwrap().resolve(&host, |_| true).unwrap().id;
    (dir, store, main)
}

/// The count of commits and of uncovered journal records of the branch of `store`.
fn segment_listing(store: &Path) -> Vec<(String, u64)> {
    common::branch_listing(store)
}

/// The stderr of a client run that must fail with exit code 1.
fn refused(run: &Run) -> &str {
    assert_eq!(run.code, Some(1), "the command must be refused: {} {}", run.stdout, run.stderr);
    &run.stderr
}

/// Create `name` in the root directory with `bytes`, through the request
/// handlers.
fn write_file(fs: &slicefs_cli::filesystem::SliceFsFilesystem, name: &str, bytes: &[u8]) {
    use slicefs_cli::handlers;
    let (ino, fh) = match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
}

/// A writable mount of the default branch, with no commit timer and no
/// automatic GC.
fn mount(store: &Path) -> Started {
    let app = common::app(None);
    start(&app, store, &StartArgs::default(), None).unwrap_or_else(|e| panic!("start: {e}"))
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
        // real time: event poll: the end of a real client process
        std::thread::sleep(Duration::from_millis(20));
        if t.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the client ran for more than {limit:?}; stderr: {}", std::fs::read_to_string(err).unwrap_or_default());
        }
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

/// True for the name of a mount record file (`mount-*.json`), which a
/// mount keeps in `ctl/` while it runs.
fn is_mount_record(name: &str) -> bool {
    name.starts_with("mount-") && name.ends_with(".json")
}

/// The names in `ctl/` other than the two lock files and the mount records.
fn spool_files(store: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(store.join("ctl"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "server.lock" && n != "mounted.lock" && !is_mount_record(n))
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
            Err(std::fs::TryLockError::WouldBlock) if t.elapsed() < Duration::from_millis(250) => {
                // real time: event poll: the flock of another holder (a client probe holds it for a moment)
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::WouldBlock) => return None,
            Err(e) => panic!("flock of server.lock: {e:?}"),
        }
    }
}

/// A UUIDv7 text for a planted request.
fn v7(n: u8) -> String {
    RefId::new_v7(1_700_000_000_000 + u64::from(n), [n; 10]).to_string()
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
        // real time: event poll: the request file of a real client process
        std::thread::sleep(Duration::from_millis(20));
        if let Some(s) = child.try_wait().unwrap() {
            panic!("the client ended ({s}) before it wrote a request: {}", std::fs::read_to_string(&err).unwrap_or_default());
        }
        assert!(t.elapsed() < DEADLINE, "the client wrote no request");
    };
    drop(held);
    (wait(child, &out, &err, Duration::from_secs(2)), req)
}

/// LIVE-01, [Client wait]: when the server lock goes free before an answer,
/// the client stops at once with a message that names its request file.
#[test]
fn the_client_stops_when_the_server_is_gone() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    let args: [&OsStr; 3] = ["root".as_ref(), "commit".as_ref(), store.as_os_str()];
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
    std::fs::write(ctl.join(format!("{id}.req")), format!(r#"{{"schema":1,"id":"{id}","op":{{"commit":{{"sel":null,"message":null,"snapshot":false,"name":null}}}}}}"#)).unwrap();
    std::fs::write(ctl.join(format!("{}.running", v7(2))), b"{}").unwrap();
    std::fs::write(ctl.join(format!("{}.res", v7(3))), b"{}").unwrap();
    std::fs::write(ctl.join(format!("{}.req.tmp", v7(4))), b"{").unwrap();
    std::fs::write(ctl.join("junk"), b"x").unwrap();
    // The record of a crashed mount (PD-05).
    let stale = format!("mount-{}.json", "0".repeat(32));
    std::fs::write(ctl.join(&stale), br#"{"schema":1}"#).unwrap();

    let started = mount(&store);
    assert_eq!(spool_files(&store), Vec::<String>::new(), "only server.lock stays");
    let records: Vec<String> = std::fs::read_dir(&ctl).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| is_mount_record(n)).collect();
    assert_eq!(records.len(), 1, "one record, of this mount: {records:?}");
    assert_ne!(records[0], stale, "the stale record is removed");
    // A later request with a schema that the server does not know gets an
    // error reply and changes nothing. The server takes the requests in the
    // order of their IDs, so after this reply the planted request would have
    // run if it were still in the spool.
    let probe = v7(9);
    std::fs::write(ctl.join(format!("{probe}.req")), format!(r#"{{"schema":999,"id":"{probe}","op":{{"commit":{{"sel":null,"message":null,"snapshot":false,"name":null}}}}}}"#)).unwrap();
    // The server writes the reply, then removes the claimed request.
    wait_for("the reply to the probe request", || ctl.join(format!("{probe}.res")).exists() && !ctl.join(format!("{probe}.running")).exists());
    assert!(!ctl.join(format!("{id}.res")).exists(), "the planted request did not run");
    std::fs::remove_file(ctl.join(format!("{probe}.res"))).unwrap();
    assert_eq!(spool_files(&store), Vec::<String>::new());
    started.stop();
}

/// F2, Pitfall 1: `shutdown()` (the FUSE `destroy`) stops and joins the
/// request thread before the final commit, so the server lock is free when
/// it returns.
#[test]
fn shutdown_stops_the_server_before_the_final_commit() {
    let (_dir, store, _main) = seeded();
    let started = mount(&store);
    assert!(take_server_lock(&store).is_none(), "the request thread holds server.lock");
    assert!(started.fs.shutdown(), "the final commit");
    drop(take_server_lock(&store).expect("server.lock is free after shutdown"));
    started.stop();
    assert!(common::writer_of(&store, &common::branch()).is_none(), "the lease is given back at stop");
}

/// `root commit` while a mount ends: the server is gone and the mount still
/// holds its writer. The command stops with a clear text and writes nothing: it
/// does not print the old head as if it were the commit of the mount.
#[test]
fn a_commit_while_the_mount_ends_is_refused() {
    let (dir, store, _main) = seeded();
    let started = mount(&store);
    write_file(&started.fs, "late.txt", b"in the final commit");
    assert!(started.fs.shutdown(), "the final commit");
    let before = segment_listing(&store);
    let run = command(dir.path(), "late", false, "root", "commit", &store, &[]);
    let err = refused(&run);
    assert!(err.contains("the mount is ending now") && err.contains("retry when the mount has ended"), "{err}");
    assert_eq!(segment_listing(&store), before, "a refused command writes nothing");
    started.stop();
    let run = command(dir.path(), "after", false, "root", "commit", &store, &[]);
    assert_eq!(run.code, Some(0), "after the stop the command runs: {}", run.stderr);
}

/// F2: a stop with no shutdown (a crash) also joins the request thread.
#[test]
fn a_stop_with_no_shutdown_joins_the_server() {
    let (_dir, store, _main) = seeded();
    let started = mount(&store);
    crash(started);
    drop(take_server_lock(&store).expect("server.lock is free after the stop"));
}

/// The state of the request thread: none on a file system with no mount,
/// running after the mount start, stopped after `stop_ctl` (also after a
/// second call).
#[test]
fn the_ctl_state_follows_the_request_thread() {
    let dir = TempDir::new().unwrap();
    let plain = common::new_fs_with(&dir.path().join("plain"), WalConfig::PerOp);
    assert_eq!(plain.ctl_state(), None, "no request thread with no mount");
    let (_dir, store, _main) = seeded();
    let started = mount(&store);
    assert_eq!(started.fs.ctl_state(), Some(CtlState::Running));
    started.fs.stop_ctl();
    assert_eq!(started.fs.ctl_state(), Some(CtlState::Stopped));
    started.fs.stop_ctl();
    assert_eq!(started.fs.ctl_state(), Some(CtlState::Stopped), "a second stop changes nothing");
    crash(started);
}

/// Wait up to the deadline until `f` is true.
fn wait_for(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < DEADLINE, "timed out: {what}");
        // real time: event poll: a state of the real-time ctl server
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
    std::fs::write(ctl.join(format!("{second}.req")), format!(r#"{{"schema":1,"id":"{second}","op":{{"commit":{{"sel":null,"message":null,"snapshot":false,"name":null}}}}}}"#)).unwrap();
    wait_for("request 1 waits for the gate", || ctl.join(format!("{first}.running")).exists() && started.fs.test_gate_exclusive_waiters() > 0);
    let fs = std::sync::Arc::clone(&started.fs);
    let stopper = std::thread::spawn(move || fs.stop_ctl());
    wait_for("the stop set its signal", || started.fs.ctl_state() == Some(CtlState::Stopping));
    drop(gate);
    stopper.join().unwrap();
    assert_eq!(started.fs.ctl_state(), Some(CtlState::Stopped));
    assert!(ctl.join(format!("{first}.res")).exists(), "request 1 got its reply");
    assert!(ctl.join(format!("{second}.req")).exists(), "request 2 was not claimed: {:?}", spool_files(&store));
    assert!(!ctl.join(format!("{second}.res")).exists(), "request 2 did not run");
    crash(started);
}

/// [Spool layout], T-35-06: a `ctl` that is not a directory refuses the
/// mount. The refused start leaves no lease, and an offline command works.
#[test]
fn a_ctl_file_refuses_the_mount() {
    let app = common::app(None);
    let (dir, store, _main) = seeded();
    std::fs::write(store.join("ctl"), b"not a directory").unwrap();
    let err = match start(&app, &store, &StartArgs::default(), None) {
        Ok(started) => {
            started.stop();
            panic!("a ctl file must refuse the mount");
        }
        Err(e) => e.to_string(),
    };
    assert_eq!(err, format!("{}/ctl is not a directory; remove it, then mount again", store.display()));
    assert!(common::writer_of(&store, &common::branch()).is_none(), "the refused mount left no lease");
    let run = command(dir.path(), "create", false, "root", "create", &store, &["--name", "b"]);
    assert_eq!(run.code, Some(0), "an offline command works: {}", run.stderr);
    assert!(std::fs::symlink_metadata(store.join("ctl")).unwrap().is_file(), "the ctl file stays");
}

/// LIVE-02: with no mount on this machine, `root commit` runs on the store, and
/// it makes no `ctl/`.
#[test]
fn mode_is_offline_when_the_store_is_free() {
    let app = common::app(None);
    let (dir, store, main) = seeded();
    let run = command(dir.path(), "commit", false, "root", "commit", &store, &[]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let target = slicefs_cli::open::ref_map(&app, &store).unwrap().resolve(&main.to_string(), |_| true).unwrap().commit_key();
    assert_eq!(run.stdout.trim_end(), target.to_hex(), "the hash of the branch");
    assert!(std::fs::symlink_metadata(store.join("ctl")).is_err(), "no ctl entry");
}

/// An offline `root commit` takes the lease of the branch that it replays, and
/// gives it back: a crash left a write log, the command replays and commits it,
/// and after it the branch has no writer.
#[test]
fn an_offline_command_of_a_free_branch_takes_its_lease_and_frees_it() {
    let app = common::app(None);
    let (dir, store, main) = seeded();
    let started = mount(&store);
    write_file(&started.fs, "crash.txt", b"written before the crash");
    crash(started);
    assert!(common::writer_of(&store, &common::branch()).is_none(), "the crash gave the lease back");
    let before = slicefs_cli::open::ref_map(&app, &store).unwrap().resolve(&main.to_string(), |_| true).unwrap().commit_key();
    let run = command(dir.path(), "recover", false, "root", "commit", &store, &[]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stderr.contains("Replayed"), "the command replayed the log: {}", run.stderr);
    let after = slicefs_cli::open::ref_map(&app, &store).unwrap().resolve(&main.to_string(), |_| true).unwrap().commit_key();
    assert_ne!(after, before, "the replay made a commit");
    assert_eq!(run.stdout.trim_end(), after.to_hex());
    assert!(common::writer_of(&store, &common::branch()).is_none(), "the command gave the lease back");
}

/// Review WR-04: a `ctl/server.lock` that the command cannot read (here `ctl`
/// is a file, so the open fails with `Not a directory`). A changing command
/// names the lock file and the cause; it writes nothing. `root list` reads the
/// store and prints a note that names the cause.
#[test]
fn an_unreadable_server_lock_is_named() {
    let (dir, store, _main) = seeded();
    let before = segment_listing(&store);
    std::fs::write(store.join("ctl"), b"not a directory").unwrap();
    let run = command(dir.path(), "commit", false, "root", "commit", &store, &[]);
    let list = command(dir.path(), "list", false, "root", "list", &store, &[]);
    let lock = server_lock(&store);
    let err = refused(&run);
    let head = format!("{} cannot be read (Not a directory", lock.display());
    let tail = "), so the command cannot tell whether a mount runs on this store; run it as the user of the mount";
    assert!(err.contains(&head) && err.contains(tail), "{err}");
    assert_eq!(segment_listing(&store), before, "a refused command writes nothing");
    assert_eq!(list.code, Some(0), "{}", list.stderr);
    // `root list` reads the engine names: it asks no mount, so it needs no
    // server lock. E2 of Phase 61: it reads the mount locks of `ctl/` for
    // its MOUNT column; a `ctl/` that cannot be listed gives one note with
    // the cause, and the list itself runs.
    assert!(list.stdout.contains(&slicefs_cli::host::default_branch().unwrap()), "{}", list.stdout);
    let notes: Vec<&str> = list.stderr.lines().collect();
    assert_eq!(notes.len(), 1, "{}", list.stderr);
    assert!(notes[0].starts_with("note: the MOUNT column is empty: the mounts of this machine cannot be read: ") && notes[0].contains("Not a directory"), "{}", list.stderr);
}

// ── root commit on a mounted store ───────────────────────────────────────────

/// `root commit` is the one command that goes through the mount: it commits the
/// mounted branch with the commit of the commit timer and the unmount, and the
/// reply holds the hash. A ref command (here `root create`) runs beside the mount
/// with no request.
#[test]
fn a_commit_goes_to_the_mount_and_a_create_runs_beside_it() {
    let app = common::app(None);
    let (dir, store, main) = seeded();
    let started = mount(&store);
    match slicefs_cli::handlers::handle_create(&started.fs, 1, "w.txt", 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        slicefs_cli::handlers::CreateResult::Ok(ino, fh, _) => {
            assert!(matches!(slicefs_cli::handlers::handle_release(&started.fs, ino, fh), slicefs_cli::handlers::EmptyResult::Ok));
        }
        _ => panic!("create w.txt"),
    }
    let before = common::scan_store(&store).head.unwrap().commit;
    let run = command(dir.path(), "commit", false, "root", "commit", &store, &["-m", "through the mount"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let printed = run.stdout.trim_end().to_owned();
    assert_ne!(printed, before.to_hex(), "a new commit");
    let run = command(dir.path(), "create", false, "root", "create", &store, &["--name", "beside"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(spool_files(&store).is_empty(), "no request file stays: {:?}", spool_files(&store));
    unmount(started);
    let infos = slicefs_cli::open::ref_map(&app, &store).unwrap().list_all().unwrap();
    let mine = infos.iter().find(|i| i.id == main).unwrap();
    assert_eq!(mine.commit_key().to_hex(), printed, "the head of the mounted branch is the reply");
    assert!(infos.iter().any(|i| i.props.name.as_deref() == Some("beside")));
}

