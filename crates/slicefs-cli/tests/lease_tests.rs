//! The lease lifecycle of a writable mount (phase 41, plan 41-18): the renew
//! thread, a lost lease, the busy, wait and force messages, and the quick
//! remount of the own branch after a kill (issue #313).
//!
//! The mounts run in this process with no FUSE (`mount::start`), on a
//! directory store, with an `App` of short times of the lease: renew 200 ms, poll 50 ms,
//! expire 3 s. A second writer on "another machine" is an open of the same
//! branch with another local directory. A writer that is really killed (so
//! its flock and its lease are left as a crash leaves them) is a child
//! process: this binary again, with the ignored test `lease_child`.
//!
//! Every wait in this file has a limit, and a child that outlives its parent
//! ends itself.

pub mod common;

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slicefs_cli::handlers::{self as h, CreateResult, EmptyResult, WriteResult};
use slicefs::App;
use slicefs_cli::lease::LeaseSetup;
use slicefs_cli::mount::{start, Started, StartArgs};
use slicefs_cli::test_flow;
use storage_engine::{Clock, HostIds, ManualClock, Tuning};
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

const RENEW: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_millis(50);
const EXPIRE: Duration = Duration::from_secs(3);
/// No test waits longer than this for a thing that must happen.
const LIMIT: Duration = Duration::from_secs(60);
/// The `expire` of a test that shows that an open does not wait for it.
const LONG_EXPIRE: Duration = Duration::from_secs(60);

/// The default `Tuning` with the lease times of this file.
fn short() -> Tuning {
    common::short_lease(RENEW, POLL, EXPIRE)
}

/// The `App` of a mount or an open of this file: the lease times `t`, the base
/// ids `ids` (`None`: the system's) and the machine id file `file`.
fn app_of(t: Tuning, ids: Option<HostIds>, file: Option<PathBuf>) -> App {
    builder_of(t, ids, file).build().unwrap()
}

/// [`app_of`] on the clock `clock`: the kill tests keep their host ids and
/// their machine id file, and each wait of the open is on the clock.
fn manual_app_of(clock: &Arc<ManualClock>, t: Tuning, ids: Option<HostIds>, file: Option<PathBuf>) -> App {
    builder_of(t, ids, file).clock(Arc::clone(clock) as Arc<dyn Clock>).build().unwrap()
}

fn builder_of(t: Tuning, ids: Option<HostIds>, file: Option<PathBuf>) -> slicefs::AppBuilder {
    let mut config = slicefs::Config::builder();
    if let Some(f) = file {
        config = config.machine_id_file(f);
    }
    let mut builder = common::builder(config.build().unwrap()).tuning(t);
    if let Some(ids) = ids {
        builder = builder.host_ids(ids);
    }
    builder
}

/// [`app_of`] with the short lease times and the ids of this host.
fn short_app() -> App {
    app_of(short(), None, None)
}

/// [`short_app`] on the clock `clock`: every store that it opens waits on it.
/// A test builds each `App` of its stores with the same clock.
fn manual_app(clock: &Arc<ManualClock>) -> App {
    common::manual_app(Arc::clone(clock), short())
}

/// The lines that the lease printed.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<String>>>);

impl Lines {
    fn setup(&self) -> LeaseSetup {
        let list = Arc::clone(&self.0);
        LeaseSetup { print_every: Duration::from_secs(1), sink: Arc::new(move |l| list.lock().unwrap().push(l.to_string())) }
    }

    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    fn with(&self, part: &str) -> usize {
        self.all().iter().filter(|l| l.contains(part)).count()
    }
}

fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// A seeded store in `dir/store` with the files `a.txt` (a few bytes) and `big.bin`.
fn seeded(dir: &Path) -> PathBuf {
    seeded_on(&common::app(None), dir)
}

/// [`seeded`] through `app` (an `App` on the clock of the test).
fn seeded_on(app: &App, dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"committed by the seed").unwrap();
    std::fs::write(src.join("big.bin"), data(1, 300_000)).unwrap();
    let store = dir.join("store");
    test_flow::create_seed_clone(app, &store, &src, "base", None).unwrap();
    store
}

fn args(lines: &Lines) -> StartArgs {
    StartArgs { lease: lines.setup(), ..StartArgs::default() }
}

fn host() -> String {
    slicefs_cli::host::default_branch().unwrap()
}

/// Creates `name`, writes `bytes`, and fsyncs. The fsync stores the data and
/// makes the log durable. `Err` is the errno of the first call that failed.
fn write_synced(fs: &slicefs_cli::filesystem::SliceFsFilesystem, name: &str, bytes: &[u8]) -> Result<(), i32> {
    let (ino, fh) = match h::handle_create(fs, 1, name, 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        CreateResult::Error(e) => return Err(e),
    };
    match h::handle_write(fs, fh, 0, bytes) {
        WriteResult::Ok(_) => {}
        WriteResult::Error(e) => return Err(e),
    }
    let synced = h::handle_fsync(fs, ino, fh);
    let _ = h::handle_release(fs, ino, fh);
    match synced {
        EmptyResult::Ok => Ok(()),
        EmptyResult::Error(e) => Err(e),
    }
}

/// The bytes of `path` (a name in the root) of a started mount.
fn read_file(started: &Started, name: &str) -> Vec<u8> {
    let (ino, attr) = started.fs.test_lookup(1, name).unwrap_or_else(|e| panic!("{name}: errno {e}"));
    let mut out = Vec::new();
    while (out.len() as u64) < attr.size {
        let n = (attr.size - out.len() as u64).min(1 << 20) as u32;
        out.extend(started.fs.test_read(ino, out.len() as u64, n).unwrap());
    }
    out
}

/// Opens the branch of this host as a writer of "another machine" (another
/// local directory), below the store lock of `start`, through `app` (an `App`
/// on the clock of the test).
fn open_elsewhere_with(app: &App, store: &Path, local: &Path, lines: &Lines, force: bool) -> std::io::Result<slicefs_cli::open::BranchOpen> {
    slicefs_cli::open::open_branch(app, store, &host(), Some(local), None, true, &lines.setup().open_options(force, &short()))
}

/// `slicefs <args>` to its end (at most `LIMIT`): its exit code and its stderr.
fn slicefs_client(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let err = dir.join("client.err");
    let mut child = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(&err).unwrap())
        .spawn()
        .unwrap();
    let begin = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        // real time: event poll: the end of a real child process
        std::thread::sleep(Duration::from_millis(20));
        if begin.elapsed() >= LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the client ran for more than {LIMIT:?}");
        }
    };
    (status.code(), std::fs::read_to_string(&err).unwrap_or_default())
}

// ── Task 1: the renew thread ───────────────────────────────────────────────

#[test]
fn a_live_mount_keeps_its_lease() {
    let _dog = common::watchdog("a_live_mount_keeps_its_lease", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = seeded_on(&app, dir.path());
    let lines = Lines::default();
    let started = start(&app, &store, &args(&lines), None).unwrap();
    // Another machine finds the branch held. Its open watches the record for
    // `expire` (3 s) when the record does not change; the renew thread changes
    // it every 100 ms of the clock, so the open must end as BranchBusy, and
    // sooner. The open runs on the same clock; `drive` moves it in steps of
    // `poll`, and each step lets the renew thread do its pass.
    let other = manual_app(&clock);
    let err = clock
        .drive(POLL, EXPIRE * 4, || open_elsewhere_with(&other, &store, &dir.path().join("m2"), &lines, false))
        .err()
        .expect("a live writer holds the branch")
        .to_string();
    // BranchBusy, not a takeover after `expire`: the renewals changed the record.
    assert_eq!(err, slicefs_cli::lease::busy_text(&host()));
    // The mount lives on for more than `expire` and is still the writer.
    clock.advance(EXPIRE + Duration::from_millis(500));
    assert!(!started.fs.content().is_failed());
    write_synced(&started.fs, "after-expire.txt", b"still the writer").unwrap();
    started.fs.meta().commit().unwrap();
    started.stop();
}

/// A tag mount holds no branch writer (T-41-36): it holds a reader of the
/// commit, and the renew thread keeps that hold. After more than `expire`
/// the collector finds no dead reader, the front is not failed, no line says
/// that the hold is lost, and the branch of the host stays free for another
/// machine.
#[test]
fn a_tag_mount_keeps_its_lease() {
    let _dog = common::watchdog("a_tag_mount_keeps_its_lease", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = seeded_on(&app, dir.path());
    let made = slicefs_client(dir.path(), &["root", "clone", store.to_str().unwrap(), &host(), "--kind", "tag", "--name", "v1"]);
    assert_eq!(made.0, Some(0), "{}", made.1);
    let lines = Lines::default();
    let started = start(&app, &store, &StartArgs { root: Some("v1".into()), ..args(&lines) }, None).unwrap();
    assert!(started.fs.is_read_only());
    // One collector sees the hold before and after more than `expire`: the
    // hold lives only because it is renewed. A first sight of a hold ends
    // nothing, so the first round only shows the hold to the collector.
    let es = slicefs_cli::open::collector_store(&app, &store).unwrap();
    let collect = || clock.drive(POLL, LIMIT, || storage_engine::collect(&es, &metadata::refs::SliceRefs, &storage_engine::CollectOptions::default()).unwrap());
    assert_eq!(collect().expired, 0, "the first sight of the hold");
    clock.advance(EXPIRE + Duration::from_millis(500));
    let done = collect();
    assert_eq!(done.expired, 0, "the hold of the mount was renewed: {done:?}");
    assert_eq!(lines.with("lost"), 0, "{:?}", lines.all());
    assert_eq!(lines.with("cannot renew"), 0, "{:?}", lines.all());
    assert!(!started.fs.content().is_failed());
    // The tag mount is no writer: another machine takes the host branch at once.
    let other = manual_app(&clock);
    let other = clock.drive(POLL, LIMIT, || open_elsewhere_with(&other, &store, &dir.path().join("m2"), &lines, false)).expect("no writer holds the host branch");
    other.content.close().unwrap();
    started.stop();
}

#[test]
fn a_lost_lease_makes_writes_eio_and_keeps_reads() {
    let _dog = common::watchdog("a_lost_lease_makes_writes_eio_and_keeps_reads", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = seeded_on(&app, dir.path());
    let lines = Lines::default();
    let started = start(&app, &store, &args(&lines), None).unwrap();
    write_synced(&started.fs, "before.txt", b"committed before the takeover").unwrap();
    started.fs.meta().commit().unwrap();

    // Another machine forces the branch.
    let elsewhere = manual_app(&clock);
    let other = clock.drive(POLL, LIMIT, || open_elsewhere_with(&elsewhere, &store, &dir.path().join("m2"), &lines, true)).unwrap();
    assert_eq!(lines.with("--force-takeover: taking branch"), 1, "{:?}", lines.all());

    // Within a few renews the mount knows, and says it once, with the branch.
    clock.advance_until(RENEW, LIMIT, || lines.with("lost") >= 1);
    let lost: Vec<String> = lines.all().into_iter().filter(|l| l.contains("lost")).collect();
    assert_eq!(lost, vec![slicefs_cli::lease::lost_text(&host())]);
    assert!(started.fs.content().is_failed());

    // A write that reaches the store, and a commit, fail with EIO.
    assert_eq!(write_synced(&started.fs, "after.txt", &data(2, 200_000)), Err(libc::EIO));
    // A change that only reaches the write log is refused too, so it does not
    // look done and is then lost. A read-only open is not a change.
    let created = h::handle_create(&started.fs, 1, "empty.txt", 0o100_644, 0o022, (501, 20), libc::O_RDWR);
    assert!(matches!(created, CreateResult::Error(e) if e == libc::EIO), "{created:?}");
    let made = h::handle_mkdir(&started.fs, 1, "dir", 0o755, 0o022, 501, 20);
    assert!(matches!(made, h::EntryResult::Error(e) if e == libc::EIO), "{made:?}");
    let (ino, _) = started.fs.test_lookup(1, "a.txt").unwrap();
    assert!(matches!(h::handle_open(&started.fs, ino, libc::O_RDWR), h::OpenResult::Error(e) if e == libc::EIO));
    assert!(matches!(h::handle_open(&started.fs, ino, libc::O_RDONLY), h::OpenResult::Ok(..)));
    let e = started.fs.meta().commit();
    assert!(e.is_err(), "a commit after the lease was lost must fail");

    // A `root commit` through the mount is refused too: no commit could take
    // the change that the mount holds. A `root create` is one swap of the
    // engine names that needs no lease of this branch, so it works beside it.
    let run = slicefs_client(dir.path(), &["root", "commit", store.to_str().unwrap()]);
    assert_eq!(run.0, Some(1), "{}", run.1);
    assert!(run.1.contains(slicefs_cli::lease::LOST_REFUSAL), "{}", run.1);
    let run = slicefs_client(dir.path(), &["root", "create", store.to_str().unwrap(), "--name", "n"]);
    assert_eq!(run.0, Some(0), "{}", run.1);

    // Reads of the committed data go on.
    assert_eq!(read_file(&started, "a.txt"), b"committed by the seed");
    assert_eq!(read_file(&started, "before.txt"), b"committed before the takeover");
    assert_eq!(read_file(&started, "big.bin"), data(1, 300_000));
    // The line did not repeat.
    clock.advance(RENEW * 3);
    assert_eq!(lines.with("lost"), 1);

    drop(other);
    started.stop();
}

/// The check of the lock ranks runs in the renew path: a renew with a lock of
/// the store held is a rank violation (debug builds), and the renew thread
/// holds none (the tests above renew from it).
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "lock rank violation")]
fn renew_runs_with_no_store_lock() {
    let app = common::app(None);
    use chunk_store::sync::{Mutex as RankedMutex, Rank};
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let open = slicefs_cli::open::open_branch(&app, &store, &host(), None, None, true, &storage_engine::OpenOptions::default()).unwrap();
    open.content.renew().expect("a renew with no lock held works");
    let store_lock = RankedMutex::new(Rank::Store, ());
    let _held = store_lock.lock();
    let _ = open.content.renew();
}

// ── Task 2: busy, wait, force ───────────────────────────────────────────────

/// The mount and the second open run on a `ManualClock`: a wait for a renew
/// or for `expire` moves the clock and prints waiting lines. The check is the
/// busy text, no waiting line and less than one renew of the clock, not a
/// sample of the wall clock.
#[test]
fn a_busy_branch_gives_the_busy_message_at_once() {
    let _dog = common::watchdog("a_busy_branch_gives_the_busy_message_at_once", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = seeded_on(&app, dir.path());
    let lines = Lines::default();
    let started = start(&app, &store, &args(&lines), None).unwrap();
    // The journal of the branch of this machine is locked by the live mount:
    // a second open with the same local directory is refused at once.
    let before = clock.now();
    let err = clock
        .drive(POLL, LIMIT, || slicefs_cli::open::store_io_on_branch_with(&app, &store, &host(), None, None, &lines.setup(), false))
        .err()
        .expect("the branch is busy")
        .to_string();
    let used = clock.now() - before;
    assert_eq!(err, format!("branch {} is held by a live writer; use --branch to mount another branch, or stop that mount", host()));
    // "At once" is the journal lock (`try_lock_brief`), not a wait for a renew or `expire`.
    assert!(used < RENEW, "the busy message came after {used:?} of the clock: {:?}", lines.all());
    assert!(lines.with("waiting").eq(&0), "no wait: {:?}", lines.all());
    started.stop();
}

/// A writer of another machine that died with no close: the lease stays, and
/// nothing renews it. Its flock is the one of the leaked journal of `local`.
fn leave_a_dead_writer(store: &Path, local: &Path) {
    let app = short_app();
    let lines = Lines::default();
    let open = slicefs_cli::open::open_branch(&app, store, &host(), Some(local), None, true, &lines.setup().open_options(false, &short())).unwrap();
    std::mem::forget(open);
}

#[test]
fn a_wait_for_a_dead_writer_prints_progress() {
    let app = short_app();
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    leave_a_dead_writer(&store, &dir.path().join("m1"));
    let lines = Lines::default();
    let t = Instant::now();
    let started = start(&app, &store, &StartArgs { local_dir: Some(dir.path().join("m2")), ..args(&lines) }, None).unwrap();
    // Another machine's lease is waited for until it has not changed for `expire`.
    assert!(t.elapsed() >= EXPIRE, "the mount took the branch after {:?}", t.elapsed());
    let waiting: Vec<String> = lines.all().into_iter().filter(|l| l.contains("waiting")).collect();
    assert!(!waiting.is_empty(), "no progress line: {:?}", lines.all());
    let first = &waiting[0];
    assert!(first.starts_with(&format!("branch {} is held by writer ", host())), "{first}");
    assert!(first.contains("waiting up to 3 s for it to renew (waited "), "{first}");
    assert!(first.ends_with("if that process is dead, use --force-takeover"), "{first}");
    // One line for each print period (1 s here), not one for each look (50 ms).
    assert!(waiting.len() <= 4, "{} lines: {waiting:?}", waiting.len());
    assert_eq!(read_file(&started, "a.txt"), b"committed by the seed");
    started.stop();
}

#[test]
fn force_takeover_prints_the_warning_and_mounts_at_once() {
    let app = short_app();
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    leave_a_dead_writer(&store, &dir.path().join("m1"));
    let lines = Lines::default();
    let started = start(&app, &store, &StartArgs { local_dir: Some(dir.path().join("m2")), force_takeover: true, ..args(&lines) }, None).unwrap();
    // No wait: no progress line (an open that waits prints one at its first look).
    assert_eq!(lines.with("waiting"), 0);
    let warn: Vec<String> = lines.all().into_iter().filter(|l| l.starts_with("--force-takeover")).collect();
    assert_eq!(warn.len(), 1, "{:?}", lines.all());
    assert!(warn[0].starts_with(&format!("--force-takeover: taking branch {} from writer ", host())), "{}", warn[0]);
    assert!(warn[0].ends_with("that writer loses the data that no commit has"), "{}", warn[0]);
    assert_eq!(read_file(&started, "a.txt"), b"committed by the seed");
    started.stop();
}

#[test]
fn force_takeover_of_a_free_branch_prints_nothing() {
    let app = short_app();
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let lines = Lines::default();
    let started = start(&app, &store, &StartArgs { force_takeover: true, branch: Some("fresh".into()), ..args(&lines) }, None).unwrap();
    assert!(lines.all().is_empty(), "{:?}", lines.all());
    started.stop();
}

// ── The same host, a writer that is killed ──────────────────────────────────

/// What the child writes: the number of files that it commits, and the number
/// that it only syncs to the log (no commit after them).
const COMMITTED: usize = 3;
const LOGGED: usize = 10;

fn file_name(i: usize) -> String {
    format!("f{i:02}.bin")
}

/// The child: a mount that writes, commits some files, syncs more, says
/// `READY`, and waits to be killed. It ends by itself when its parent is gone
/// or after `LIMIT`.
#[test]
#[ignore = "runs as the child of a_killed_writer_..., with LEASE_CHILD set"]
fn lease_child() {
    let Ok(spec) = std::env::var("LEASE_CHILD") else { return };
    let (store, local) = spec.split_once('|').expect("store|local");
    let lines = Lines::default();
    // The ids of the parent's test: `LEASE_CHILD_IDS` is `none-boot-XX` (no machine id, the
    // boot id XX repeated) or `system-no-machine`; `LEASE_CHILD_MACHINE_FILE` names a file.
    let host_ids = std::env::var("LEASE_CHILD_IDS").ok().map(|v| child_ids(&v));
    let machine_id_file = std::env::var_os("LEASE_CHILD_MACHINE_FILE").map(PathBuf::from);
    let app = app_of(short(), host_ids, machine_id_file);
    let lease = LeaseSetup { sink: slicefs_cli::lease::stderr_sink(), ..lines.setup() };
    let args = StartArgs { local_dir: Some(PathBuf::from(local)), lease, ..StartArgs::default() };
    let started = start(&app, Path::new(store), &args, None).unwrap();
    for i in 0..COMMITTED {
        write_synced(&started.fs, &file_name(i), &data(10 + i as u64, 50_000)).unwrap();
    }
    started.fs.meta().commit().unwrap();
    for i in COMMITTED..COMMITTED + LOGGED {
        write_synced(&started.fs, &file_name(i), &data(10 + i as u64, 50_000)).unwrap();
    }
    println!("READY");
    std::io::stdout().flush().unwrap();
    let parent = std::os::unix::process::parent_id();
    let begin = Instant::now();
    while begin.elapsed() < LIMIT && std::os::unix::process::parent_id() == parent {
        // real time: event poll: the end of the parent process (this is the child)
        std::thread::sleep(Duration::from_millis(100));
    }
    // The parent is gone or too slow: end with no clean stop, like a kill.
    std::process::exit(3);
}

/// The ids that a child gets from the text of `LEASE_CHILD_IDS`.
fn child_ids(text: &str) -> HostIds {
    match text.strip_prefix("none-boot-") {
        Some(byte) => HostIds::new(None, Some([u8::from_str_radix(byte, 16).unwrap(); 16])),
        None => HostIds::system().without_machine(),
    }
}

/// What a child gets besides the store and the journal folder.
#[derive(Default)]
struct Extra<'a> {
    ids: Option<&'a str>,
    id_file: Option<&'a Path>,
}

/// Starts the child on `store` with the journal in `local`; returns it when it
/// printed `READY`.
fn spawn_writer(dir: &Path, store: &Path, local: &Path) -> Child {
    spawn_writer_with(dir, store, local, &Extra::default())
}

fn spawn_writer_with(dir: &Path, store: &Path, local: &Path, extra: &Extra) -> Child {
    let out = dir.join("child.out");
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    if let Some(ids) = extra.ids {
        cmd.env("LEASE_CHILD_IDS", ids);
    }
    if let Some(file) = extra.id_file {
        cmd.env("LEASE_CHILD_MACHINE_FILE", file);
    }
    let mut child = cmd
        .args(["--exact", "lease_child", "--ignored", "--nocapture", "--test-threads", "1"])
        .env("LEASE_CHILD", format!("{}|{}", store.display(), local.display()))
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
        // real time: event poll: the READY line of a real child process
        std::thread::sleep(Duration::from_millis(50));
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the child ended with {status} before it was ready:\n{}", std::fs::read_to_string(&out).unwrap_or_default());
        }
        if begin.elapsed() >= LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the child was not ready after {LIMIT:?}");
        }
    }
}

/// SIGKILL, and wait for the end: the kernel then gives back its flocks.
fn kill(mut child: Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Issue #313: after `kill -9` the same kernel and the same lock file prove
/// that the old writer is dead, so the remount waits for nothing. A long
/// `expire` shows that the open does not wait for it.
///
/// The child writer is a real process and is really killed. The open of the
/// parent runs on a `ManualClock`: a wait for `expire` moves the clock past
/// `expire`, so the check is the virtual time that the open used and the
/// lease lines, not a sample of the wall clock.
#[test]
fn a_same_host_remount_after_a_kill_is_fast() {
    let _dog = common::watchdog("a_same_host_remount_after_a_kill_is_fast", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let local = store.join("local");
    kill(spawn_writer(dir.path(), &store, &local));

    // The same branch, the same local directory, no force.
    let lines = Lines::default();
    let clock = ManualClock::new();
    let expire = LONG_EXPIRE;
    let app = manual_app_of(&clock, Tuning { expire, ..short() }, None, None);
    let before = clock.now();
    let started = clock.drive(POLL, expire + LIMIT, || start(&app, &store, &StartArgs { lease: lines.setup(), ..StartArgs::default() }, None).unwrap());
    let used = clock.now() - before;
    assert!(used < expire, "the remount used {used:?} of the clock: {:?}", lines.all());
    assert_eq!(lines.with("waiting"), 0, "{:?}", lines.all());
    assert_eq!(lines.with("taking it at once"), 1, "{:?}", lines.all());
    // The commit and the synced log are there.
    for i in 0..COMMITTED + LOGGED {
        assert_eq!(read_file(&started, &file_name(i)), data(10 + i as u64, 50_000), "{}", file_name(i));
    }
    assert_eq!(read_file(&started, "a.txt"), b"committed by the seed");
    started.stop();
}

/// `slicefs rehash` after `kill -9` of a mount: the lease of the dead writer
/// stays, and the write log has synced files that no commit has. The run ends
/// the lease by the proof of the same kernel and lock file (no wait for
/// `expire`), replays the log and commits, as a mount start does, then copies.
/// The copy has each file, byte for byte. The run is on a `ManualClock`: the
/// check is the virtual time, not a sample of the wall clock.
#[test]
fn rehash_after_a_kill_replays_the_write_log_of_the_dead_writer() {
    let _dog = common::watchdog("rehash_after_a_kill_replays_the_write_log_of_the_dead_writer", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let local = store.join("local");
    kill(spawn_writer(dir.path(), &store, &local));
    assert!(common::writer_of(&store, &host()).is_some(), "the kill leaves the lease");

    let clock = ManualClock::new();
    let app = manual_app_of(&clock, Tuning { expire: LONG_EXPIRE, ..short() }, None, None);
    let dst = dir.path().join("copy");
    let mut lines = Vec::new();
    let before = clock.now();
    let args = slicefs_cli::rehash::RehashArgs::new(&store, Some(&dst), Some("sha256"), false);
    let report = clock
        .drive(POLL, LONG_EXPIRE + LIMIT, || slicefs_cli::rehash::rehash_report_with(&app, &args, &mut |l| lines.push(l.to_owned())))
        .unwrap_or_else(|e| panic!("rehash after the kill: {e}"));
    let used = clock.now() - before;
    assert!(used < LONG_EXPIRE, "the rehash used {used:?} of the clock");
    assert!(lines.iter().any(|l| l.starts_with("Replayed ")), "{lines:?}");
    assert!(report.contains("recovery commit of 1 branch(es)"), "{report}");
    assert!(common::writer_of(&store, &host()).is_none(), "the lease of the dead writer is ended");

    let started = start(&common::app(None), &dst, &StartArgs::default(), None).unwrap();
    for i in 0..COMMITTED + LOGGED {
        assert_eq!(read_file(&started, &file_name(i)), data(10 + i as u64, 50_000), "{}", file_name(i));
    }
    assert_eq!(read_file(&started, "a.txt"), b"committed by the seed");
    started.stop();
}

/// A writer is killed: some files are committed, more are only in the write
/// log. `slicefs gc` runs and frees what no ref reaches; the lease of the dead
/// writer and its marker end by the proof, so the round does not wait. The remount replays the log
/// and every file reads back: the collector does not free what the log needs.
///
/// The gc and the remount run on a `ManualClock`: a wait for the lease of the
/// dead writer moves the clock past `expire`. The check is the virtual time,
/// `expired 0;` and no waiting line, not a sample of the wall clock.
#[test]
fn gc_after_a_kill_keeps_what_only_the_write_log_names() {
    let _dog = common::watchdog("gc_after_a_kill_keeps_what_only_the_write_log_names", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let local = store.join("local");
    kill(spawn_writer(dir.path(), &store, &local));

    let lines = Lines::default();
    let opts = slicefs_cli::gc::GcOptions::default();
    let before = clock.now();
    let report = clock.drive(POLL, EXPIRE + LIMIT, || slicefs_cli::gc::gc_report(&app, &store, &opts)).unwrap_or_else(|e| panic!("gc after the kill: {e}"));
    // The proof ends the lease and its marker, so the round does not wait for `expire`.
    assert!(report.lines().any(|l| l.starts_with("gc: freed ") && l.contains("expired 0;")), "{report}");
    let started = clock.drive(POLL, EXPIRE + LIMIT, || start(&app, &store, &args(&lines), None).unwrap());
    // Nothing waited for the lease of the dead writer: not the gc, not the remount.
    let used = clock.now() - before;
    assert!(used < EXPIRE, "the gc and the remount used {used:?} of the clock:\n{report}\n{:?}", lines.all());
    assert_eq!(lines.with("waiting"), 0, "{:?}", lines.all());
    for i in 0..COMMITTED + LOGGED {
        assert_eq!(read_file(&started, &file_name(i)), data(10 + i as u64, 50_000), "{}", file_name(i));
    }
    assert_eq!(read_file(&started, "a.txt"), b"committed by the seed");
    assert_eq!(read_file(&started, "big.bin"), data(1, 300_000));
    started.stop();
}

#[test]
fn a_forced_takeover_on_the_same_home_replays_the_journal() {
    let app = short_app();
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let local = store.join("local");
    kill(spawn_writer(dir.path(), &store, &local));

    let lines = Lines::default();
    let started = start(&app, &store, &StartArgs { force_takeover: true, ..args(&lines) }, None).unwrap();
    assert_eq!(lines.with("waiting"), 0);
    assert_eq!(lines.with("--force-takeover: taking branch"), 1, "{:?}", lines.all());
    // The records after the last commit are replayed, not set aside.
    let aside: Vec<String> = std::fs::read_dir(&local)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("aside"))
        .collect();
    assert!(aside.is_empty(), "the journal was set aside: {aside:?}");
    for i in 0..COMMITTED + LOGGED {
        assert_eq!(read_file(&started, &file_name(i)), data(10 + i as u64, 50_000), "{}", file_name(i));
    }
    started.stop();
}

// ── Row 1 with no machine id, row 2 with a configured one, rows 3 ───────────

/// Writes a machine id file outside the store: 32 hex digits.
fn machine_file(dir: &Path, hex: &str) -> PathBuf {
    let place = dir.join("etc");
    std::fs::create_dir_all(&place).unwrap();
    let file = place.join("machine-id");
    std::fs::write(&file, format!("{hex}\n")).unwrap();
    file
}

/// A host with no machine id and the boot id of the system.
fn no_machine() -> HostIds {
    HostIds::system().without_machine()
}

#[test]
fn a_remount_after_a_kill_needs_no_machine_id() {
    let _dog = common::watchdog("a_remount_after_a_kill_needs_no_machine_id", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    kill(spawn_writer_with(dir.path(), &store, &store.join("local"), &Extra { ids: Some("system-no-machine"), ..Extra::default() }));
    let lines = Lines::default();
    let clock = ManualClock::new();
    let expire = LONG_EXPIRE;
    let app = manual_app_of(&clock, Tuning { expire, ..short() }, Some(no_machine()), None);
    let before = clock.now();
    let started = clock.drive(POLL, expire + LIMIT, || start(&app, &store, &StartArgs { lease: lines.setup(), ..StartArgs::default() }, None).unwrap());
    let used = clock.now() - before;
    assert!(used < expire, "the remount used {used:?} of the clock: {:?}", lines.all());
    assert_eq!(lines.with("waiting"), 0, "{:?}", lines.all());
    assert_eq!(lines.with("taking it at once"), 1, "{:?}", lines.all());
    assert_eq!(read_file(&started, "a.txt"), b"committed by the seed");
    started.stop();
}

#[test]
fn a_restart_with_a_configured_machine_id_is_taken_after_one_renew() {
    let _dog = common::watchdog("a_restart_with_a_configured_machine_id_is_taken_after_one_renew", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let file = machine_file(dir.path(), "a1b2c3d4e5f60718293a4b5c6d7e8f90");
    kill(spawn_writer_with(dir.path(), &store, &store.join("local"), &Extra { ids: Some("none-boot-a1"), id_file: Some(&file) }));
    // The machine restarted: another boot id, and the same machine id from the same file.
    let lines = Lines::default();
    let clock = ManualClock::new();
    let app = manual_app_of(&clock, short(), Some(HostIds::new(None, Some([0xb2; 16]))), Some(file));
    let before = clock.now();
    let started = clock.drive(POLL, EXPIRE + LIMIT, || start(&app, &store, &StartArgs { lease: lines.setup(), ..StartArgs::default() }, None).unwrap());
    // One watch of `renew + poll` on the clock, not a wait for `expire`.
    let used = clock.now() - before;
    assert!(used >= RENEW + POLL && used < EXPIRE, "the open used {used:?} of the clock: {:?}", lines.all());
    let waiting: Vec<String> = lines.all().into_iter().filter(|l| l.contains("waiting")).collect();
    assert!(!waiting.is_empty(), "no progress line: {:?}", lines.all());
    assert!(waiting[0].contains("waiting up to 250 ms for it to renew"), "{}", waiting[0]);
    assert_eq!(lines.with("the machine restarted"), 1, "{:?}", lines.all());
    for i in 0..COMMITTED + LOGGED {
        assert_eq!(read_file(&started, &file_name(i)), data(10 + i as u64, 50_000), "{}", file_name(i));
    }
    started.stop();
}

/// Copies a directory with all that is in it.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

#[test]
fn a_copied_store_does_not_take_over_at_once() {
    let app = short_app();
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    kill(spawn_writer(dir.path(), &store, &store.join("local")));
    // The same boot, but the lock file of the copy is another file.
    let copy = dir.path().join("copy");
    copy_dir(&store, &copy);
    let lines = Lines::default();
    let t = Instant::now();
    let started = start(&app, &copy, &args(&lines), None).unwrap();
    assert!(t.elapsed() >= EXPIRE, "the copy took the branch after {:?}", t.elapsed());
    assert!(lines.with("waiting") > 0, "{:?}", lines.all());
    assert_eq!(lines.with("taking it at once"), 0, "{:?}", lines.all());
    started.stop();
}

/// Ends the child when the test ends, also on a panic: a stopped child cannot
/// end itself.
struct Reaper(Option<Child>);

impl Drop for Reaper {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// The child is a real process that SIGSTOP stops; its flock is real. The
/// opens of the parent run on a `ManualClock`, and the clock moves past
/// `expire` between the two rounds (the stopped child renews nothing in
/// either case). The check of each round is the busy text, no waiting line
/// and less than one renew of the clock, not a sample of the wall clock.
#[test]
fn a_stopped_writer_stays_busy() {
    let _dog = common::watchdog("a_stopped_writer_stays_busy", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let child = Reaper(Some(spawn_writer(dir.path(), &store, &store.join("local"))));
    let pid = child.0.as_ref().unwrap().id().to_string();
    let stopped = Command::new("kill").args(["-STOP", &pid]).status().unwrap();
    assert!(stopped.success());
    // The hung writer holds its flock: the open is busy at once, also after `expire`.
    for round in 0..2 {
        let lines = Lines::default();
        let before = clock.now();
        // Below the store lock of `start`, which the hung mount holds.
        let e = clock
            .drive(POLL, LIMIT, || slicefs_cli::open::store_io_on_branch_with(&app, &store, &host(), Some(&store.join("local")), None, &lines.setup(), false))
            .err()
            .expect("a hung writer holds the branch")
            .to_string();
        let used = clock.now() - before;
        assert_eq!(e, slicefs_cli::lease::busy_text(&host()), "round {round}");
        assert!(used < RENEW, "round {round}: the busy message came after {used:?} of the clock: {:?}", lines.all());
        assert_eq!(lines.with("waiting"), 0, "{:?}", lines.all());
        clock.advance(EXPIRE + Duration::from_millis(500));
    }
    drop(child);
}

/// The bytes that must not be in the store: the raw id and its hex forms.
fn needles(id: &[u8; 16]) -> Vec<Vec<u8>> {
    let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
    let dashed = format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]);
    let mut out = vec![id.to_vec()];
    for t in [hex, dashed] {
        out.push(t.to_lowercase().into_bytes());
        out.push(t.to_uppercase().into_bytes());
    }
    out
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            files_under(&e.path(), out);
        } else {
            out.push(e.path());
        }
    }
}

#[test]
fn the_store_has_no_raw_host_ids() {
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let hex = "5a0f13c8d9e7b6a4120398fedcba7654";
    let machine: [u8; 16] = std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap());
    let file = machine_file(dir.path(), hex);
    kill(spawn_writer_with(dir.path(), &store, &store.join("local"), &Extra { ids: Some("none-boot-c3"), id_file: Some(&file) }));
    let lines = Lines::default();
    let app = app_of(short(), Some(HostIds::new(None, Some([0xd4; 16]))), Some(file));
    let started = start(&app, &store, &StartArgs { lease: lines.setup(), ..StartArgs::default() }, None).unwrap();
    assert_eq!(lines.with("the machine restarted"), 1, "a restart with the configured id: {:?}", lines.all());
    write_synced(&started.fs, "new.bin", &data(99, 40_000)).unwrap();
    started.fs.meta().commit().unwrap();
    started.stop();
    let mut all = Vec::new();
    files_under(&store, &mut all);
    let mut bad: Vec<Vec<u8>> = needles(&machine);
    bad.extend(needles(&[0xc3; 16]));
    bad.extend(needles(&[0xd4; 16]));
    for f in &all {
        let bytes = std::fs::read(f).unwrap();
        for n in &bad {
            assert!(!bytes.windows(n.len()).any(|w| w == n.as_slice()), "a raw host id is in {}", f.display());
        }
    }
    assert!(!all.is_empty());
    let text = lines.all().join("\n").into_bytes();
    for n in &bad {
        assert!(!text.windows(n.len()).any(|w| w == n.as_slice()), "a raw host id is in the output");
    }
}

#[test]
fn the_journal_folder_gets_no_id_file() {
    let dir = TempDir::new().unwrap();
    let store = seeded(dir.path());
    let lines = Lines::default();
    let app = app_of(short(), Some(no_machine()), None);
    let started = start(&app, &store, &StartArgs { lease: lines.setup(), ..StartArgs::default() }, None).unwrap();
    write_synced(&started.fs, "x.bin", b"x").unwrap();
    started.stop();
    let names: Vec<String> = std::fs::read_dir(store.join("local")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(!names.is_empty());
    // `scratch` is the temp folder of the engine, not an id file.
    assert!(names.iter().all(|n| n.ends_with(".lock") || n.ends_with(".journal") || n == "scratch"), "{names:?}");
}
