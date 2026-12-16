//! #606: SIGTERM ends a mount cleanly also while a copy of the mount in
//! another mount namespace keeps the FUSE connection open (Linux only).
//!
//! The daemon unmounts in its own mount namespace only. A process that ran
//! `unshare -m` after the mount (or a container runtime that holds the mounts
//! of a new container, as `docker stop` showed) keeps a copy of the mount, so
//! the kernel does not end the FUSE connection. Before the fix the session
//! waited for that end forever: no final commit, the lease stayed, and
//! Docker killed the daemon after its stop timeout.
//!
//! The test starts `slicefs mount` as a child process (signal handlers are
//! global to a process), writes a file, starts a holder (`unshare -m sleep`)
//! with a copy of the mount, sends SIGTERM and waits (bounded) for the exit.
//! Then, with no mount and no write-log replay, the branch commit has the
//! file and the store has no live writer.
//!
//! Needs `/dev/fuse` and a working `unshare -m` (root); else the test prints
//! a skip line and passes. `scripts/docker-linux-test/run.sh test` has both.
#![cfg(target_os = "linux")]

mod common;

use std::fs::{self, File};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slicefs_cli::content;
use slicefs_cli::test_flow::create_seed_clone;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// The bound of each wait: the mount appears, the holder has its copy, the
/// daemon exits. A hang guard only: a stop that works takes about a second.
const WAIT: Duration = Duration::from_secs(30);

/// The pause of each poll of a wait above.
const POLL: Duration = Duration::from_millis(20);

/// The content of the file that the final commit must keep.
const NEW: &[u8] = b"written just before the stop\n";

/// True when the test can run here; else print a skip line.
fn can_run(test: &str) -> bool {
    if !Path::new("/dev/fuse").exists() {
        println!("SKIP {test}: no /dev/fuse");
        return false;
    }
    let unshare = Command::new("unshare").args(["-m", "true"]).stdin(Stdio::null()).stderr(Stdio::null()).status();
    if !unshare.is_ok_and(|s| s.success()) {
        println!("SKIP {test}: `unshare -m` does not work here (the holder needs it; run as root)");
        return false;
    }
    true
}

/// True when the mount table of `pid` has a mount at `mp`.
fn mounted_in(pid: &str, mp: &Path) -> bool {
    let want = mp.as_os_str().as_bytes();
    fs::read(format!("/proc/{pid}/mountinfo")).is_ok_and(|t| {
        t.split(|&b| b == b'\n').any(|line| line.split(|&b| b == b' ').nth(4) == Some(want))
    })
}

/// The mount namespace of `pid`.
fn mount_ns(pid: &str) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/ns/mnt")).ok()
}

/// Wait (bounded by [`WAIT`]) until `done` is true; `what` names it in the panic.
fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let begin = Instant::now();
    while !done() {
        assert!(begin.elapsed() < WAIT, "{what}: not after {WAIT:?}");
        // real time: event poll: a state of another process (its mount table, its mount namespace)
        std::thread::sleep(POLL);
    }
}

/// Ends a child when the test ends, also on a panic. A daemon that is still
/// there gets SIGKILL, and its mount a lazy unmount.
struct Reaper {
    child: Option<Child>,
    mp: Option<PathBuf>,
}

impl Reaper {
    /// Wait (bounded by [`WAIT`]) for the exit of the child.
    fn wait_exit(&mut self) -> Option<ExitStatus> {
        let child = self.child.as_mut()?;
        let begin = Instant::now();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                self.child = None;
                return Some(status);
            }
            if begin.elapsed() >= WAIT {
                return None;
            }
            // real time: fixed wait (other-process): the pause of a poll for the exit of the daemon process
            std::thread::sleep(POLL);
        }
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(mp) = &self.mp {
            let _ = Command::new("umount").arg("-l").arg(mp).stderr(Stdio::null()).status();
        }
    }
}

/// The commit that the branch of this host names now.
fn branch_commit(store: &Path) -> ObjectKey {
    let app = common::app(None);
    let sel = common::branch();
    slicefs_cli::open::ref_map(&app, store).unwrap().resolve(&sel, |_| true).unwrap_or_else(|e| panic!("{sel}: {e}")).commit_key()
}

/// The bytes of the file `name` in the root of the tree of `commit`, read
/// from the store on disk: no mount and no write-log replay.
fn file_in(store: &Path, commit: &ObjectKey, name: &str) -> Option<Vec<u8>> {
    let app = common::app(None);
    let cs = slicefs_cli::open::open_read_only(&app, store).unwrap();
    let mut io = metadata::store_io::NodeReader(Arc::clone(&cs));
    let tree = metadata::commit::read_commit(&mut io, commit).unwrap_or_else(|e| panic!("commit {}: {e}", commit.to_hex())).tree;
    let sio = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(&cs))));
    let meta = metadata::store::DictMetadataStore::load_from_root(sio, &tree).unwrap();
    let ino = meta.lookup(1, name).ok()?;
    let manifest = meta.get_manifest(ino).ok()?;
    content::get_all(&cs, &manifest[0])
}

/// #606: SIGTERM with a copy of the mount in another mount namespace. The
/// daemon exits with 0, and its final commit and lease release are done.
#[test]
fn sigterm_ends_a_mount_that_another_namespace_still_holds() {
    if !can_run("sigterm_ends_a_mount_that_another_namespace_still_holds") {
        return;
    }
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("hello.txt"), b"hello\n").unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&common::app(None), &store, &src, "base", None).unwrap();
    let seeded = branch_commit(&store);
    let mp = dir.path().join("mnt");
    fs::create_dir_all(&mp).unwrap();

    let log = dir.path().join("daemon.log");
    let daemon = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .arg("mount")
        .arg("--store")
        .arg(&store)
        .arg(&mp)
        // A child that is killed leaves a profile that the coverage merge refuses.
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .stdin(Stdio::null())
        .stdout(File::create(&log).unwrap())
        .stderr(File::create(dir.path().join("daemon.err")).unwrap())
        .spawn()
        .unwrap();
    let pid = daemon.id();
    let mut daemon = Reaper { child: Some(daemon), mp: Some(mp.clone()) };
    wait_for("the mount", || mounted_in("self", &mp));
    fs::write(mp.join("new.txt"), NEW).unwrap();

    // The holder: a copy of this mount namespace, with the mount in it. The
    // copy also has the mounts of other tests that run at the same time
    // (nextest), so the holder lives only until the end of this test (the
    // Reaper), and at most 60 s if this process dies first.
    let holder = Command::new("unshare")
        .args(["-m", "--propagation", "private", "sleep", "60"])
        .stdin(Stdio::null())
        .spawn()
        .expect("start `unshare -m sleep`");
    let hpid = holder.id().to_string();
    let holder = Reaper { child: Some(holder), mp: None };
    let own = mount_ns("self").unwrap();
    wait_for("the copy of the mount in the holder", || {
        mount_ns(&hpid).is_some_and(|ns| ns != own) && mounted_in(&hpid, &mp)
    });

    // The child is not reaped yet, so its pid names it.
    let term = Command::new("kill").args(["-TERM", &pid.to_string()]).status().unwrap();
    assert!(term.success(), "kill -TERM {pid}");
    let status = daemon.wait_exit();
    let err = fs::read_to_string(dir.path().join("daemon.err")).unwrap_or_default();
    let out = fs::read_to_string(&log).unwrap_or_default();
    let status = status.unwrap_or_else(|| panic!("the daemon did not exit {WAIT:?} after SIGTERM\nstdout:\n{out}\nstderr:\n{err}"));
    assert_eq!(status.code(), Some(0), "the exit of the daemon\nstdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("SliceFS unmounted."), "stdout:\n{out}");
    assert!(err.contains("commit_ok=true"), "the final commit\nstderr:\n{err}");
    assert!(!mounted_in("self", &mp), "the mount is gone from this namespace");
    drop(holder);

    // No mount and no replay: the branch commit has the file, and the store
    // has no live writer (the lease was given back).
    let committed = branch_commit(&store);
    assert_ne!(committed, seeded, "the final commit moved the branch");
    assert_eq!(file_in(&store, &committed, "new.txt").as_deref(), Some(NEW), "new.txt in the final commit");
    let stats = slicefs_cli::stats::store_stats(&common::app(None), &store).unwrap();
    assert!(!stats.mounted, "the lease of the branch was given back");
}
