//! Tests of `slicefs mount --root` (MNT-01, plan 41-20 task 1): a branch
//! mounts writable, a tag or a pin mounts read-only through a reader that
//! holds its commit. The mounts run in the test process through
//! `slicefs_cli::mount::start` and `Started::stop`: nothing is mounted on the
//! host. A crash is `flush_wal` and then `stop` with no `shutdown` (no commit
//! runs, the write log stays, as after a `kill -9`). A clean unmount is
//! `shutdown` and then `stop`. A test never leaks a `Started`: a leaked store
//! lock would block the next `start`.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use metadata::names::RefInfo;
use slicefs_cli::content;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::lease::LeaseSetup;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::seed::run_seed;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use storage_engine::{Clock, ManualClock};
use tempfile::TempDir;

/// A random-looking file: the same bytes for the same `seed`.
fn pseudo_random(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// A seeded store with `a.txt` (5 bytes) and `big.bin` (300 KB of bytes that
/// no other file has, so only the commits that name it keep its chunks).
fn seeded() -> (TempDir, PathBuf) {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    std::fs::write(src.join("big.bin"), pseudo_random(300_000, 7)).unwrap();
    let store = dir.path().join("store");
    run_seed(&app, &store, &src, None).unwrap();
    (dir, store)
}

fn host() -> String {
    common::branch()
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

/// `root clone <store> <source> [--kind tag] --name <name>`.
fn clone_ref(store: &Path, source: &str, name: &str, kind: Option<&str>) {
    let mut extra = vec![source, "--name", name];
    if let Some(kind) = kind {
        extra.extend(["--kind", kind]);
    }
    let out = root("clone", store, &extra);
    assert!(out.status.success(), "root clone failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// The ref that `sel` names now.
fn info_of(store: &Path, sel: &str) -> RefInfo {
    let app = common::app(None);
    slicefs_cli::open::ref_map(&app, store).unwrap().resolve(sel, |_| true).unwrap_or_else(|e| panic!("{sel}: {e}"))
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

/// True when the root directory of the mount shows `name`.
fn sees(fs: &SliceFsFilesystem, name: &str) -> bool {
    matches!(handlers::handle_lookup(fs, 1, name), handlers::EntryResult::Ok(..))
}

/// The bytes of the file `name` of the root directory, read through the
/// request handlers in blocks (`None` when the mount has no such file).
fn read_all(fs: &SliceFsFilesystem, name: &str) -> Option<Vec<u8>> {
    let ino = match handlers::handle_lookup(fs, 1, name) {
        handlers::EntryResult::Ok(ino, _) => ino,
        _ => return None,
    };
    let mut out = Vec::new();
    loop {
        match handlers::handle_read(fs, ino, out.len() as u64, 65_536) {
            handlers::DataResult::Ok(block) if block.is_empty() => return Some(out),
            handlers::DataResult::Ok(block) => out.extend_from_slice(&block),
            handlers::DataResult::Error(e) => panic!("read {name}: errno {e}"),
        }
    }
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

/// `start` of `store` with `--root root`. The mount must start.
fn start_on(store: &Path, root: &str) -> Started {
    let app = common::app(None);
    let args = StartArgs { root: Some(root.to_string()), ..StartArgs::default() };
    start(&app, store, &args, None).unwrap_or_else(|e| panic!("start --root {root:?}: {e}"))
}

/// The error text of a `start` that must be refused.
fn start_error(store: &Path, args: &StartArgs) -> String {
    let app = common::app(None);
    match start(&app, store, args, None) {
        Ok(started) => {
            started.stop();
            panic!("the start must be refused");
        }
        Err(e) => e.to_string(),
    }
}

/// Mount the branch of this host, drop the big file, and unmount: the host
/// branch then has a commit that does not name `big.bin`. Returns that commit.
fn host_drops_the_big_file(store: &Path) -> ObjectKey {
    let app = common::app(None);
    let started = start(&app, store, &StartArgs::default(), None).unwrap();
    assert!(matches!(handlers::handle_unlink(&started.fs, 1, "big.bin"), handlers::EmptyResult::Ok));
    unmount(started);
    info_of(store, &host()).commit_key()
}

/// Research assumption A5, confirmed first: `stop` with no `shutdown` commits
/// nothing and leaves the write log of a `kill -9`. Every crash test of the
/// phase rests on it.
#[test]
fn stop_without_shutdown_leaves_the_write_log() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let before = info_of(&store, &host()).commit_key();

    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "crash.txt", b"written before the crash");
    crash(started);

    let state = common::scan_store(&store);
    assert!(!state.log.is_empty(), "the stop with no shutdown must leave the write log");
    assert_eq!(state.head.unwrap().commit, before, "no commit ran");
    assert!(common::writer_of(&store, &host()).is_none(), "stop gives the lease back (a kill -9 would not)");

    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    assert!(sees(&started.fs, "crash.txt"), "the replay brings the file back");
    unmount(started);
    let tip = info_of(&store, &host()).commit_key();
    assert_eq!(file_in(&store, &tip, "crash.txt").as_deref(), Some(&b"written before the crash"[..]));
}

/// MNT-01, tracer: `--root dev` mounts the branch `dev` writable, and a write
/// moves only `dev`.
#[test]
fn mounts_the_named_branch() {
    let (_dir, store) = seeded();
    clone_ref(&store, &host(), "dev", None);
    let (dev_before, host_before) = (info_of(&store, "dev").commit_key(), info_of(&store, &host()).commit_key());

    let started = start_on(&store, "dev");
    assert!(!started.fs.is_read_only());
    assert!(sees(&started.fs, "a.txt"));
    write_file(&started.fs, "on-dev.txt", b"written on dev");
    unmount(started);

    let dev_after = info_of(&store, "dev").commit_key();
    assert_ne!(dev_after, dev_before, "the commit of the unmount moved dev");
    assert_eq!(file_in(&store, &dev_after, "on-dev.txt").as_deref(), Some(&b"written on dev"[..]));
    assert_eq!(info_of(&store, &host()).commit_key(), host_before, "the branch of this host did not move");
    assert!(common::writer_of(&store, &host()).is_none(), "stop gave the lease back");
}

/// T-41-36: a tag mounts read-only. The files read back, and every change
/// gives EROFS. The tag does not move, and the mount commits nothing.
#[test]
fn a_tag_mount_reads_and_refuses_writes() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    clone_ref(&store, &host(), "v1", Some("tag"));
    let v1 = info_of(&store, "v1");

    // The host branch moves on: its tree gets `new.txt`, the tag's tree does not have it.
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "new.txt", b"after the tag");
    unmount(started);
    let host_after = info_of(&store, &host()).commit_key();
    assert_ne!(host_after, v1.commit_key());

    let started = start_on(&store, "v1");
    assert!(started.config.mount_options.contains(&fuser::MountOption::RO), "a tag mount has the RO option");
    assert!(started.fs.is_read_only());
    assert!(started.fs.content().tuning().renew > Duration::ZERO);
    assert!(sees(&started.fs, "a.txt"));
    assert!(!sees(&started.fs, "new.txt"), "the tag's tree has no file of a later commit");
    assert_eq!(read_all(&started.fs, "a.txt").as_deref(), Some(&b"hello"[..]));
    assert_eq!(read_all(&started.fs, "big.bin").as_deref(), Some(&pseudo_random(300_000, 7)[..]));
    assert!(matches!(handlers::handle_create(&started.fs, 1, "x.txt", 0o100_644, 0o022, 501, 20, libc::O_RDWR), handlers::CreateResult::Error(e) if e == libc::EROFS));
    assert!(matches!(handlers::handle_mkdir(&started.fs, 1, "d", 0o755, 0o022, 501, 20), handlers::EntryResult::Error(e) if e == libc::EROFS));
    assert!(matches!(handlers::handle_unlink(&started.fs, 1, "a.txt"), handlers::EmptyResult::Error(e) if e == libc::EROFS));
    assert!(!sees(&started.fs, "x.txt") && !sees(&started.fs, "d"));
    unmount(started);

    assert_eq!(info_of(&store, "v1").commit_key(), v1.commit_key(), "the tag did not move");
    assert_eq!(info_of(&store, &host()).commit_key(), host_after, "the host branch did not move");
    assert!(common::scan_store(&store).log.is_empty(), "no write log");
    assert!(common::writer_of(&store, &host()).is_none(), "stop gave the lease back");
}

/// A pin mounts read-only and shows the commit that it holds, not the head of
/// its branch. The pin is made at an older commit by its hash.
#[test]
fn a_pin_mount_reads_the_pinned_commit() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let old = info_of(&store, &host()).commit_key();
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "late.txt", b"after the pin");
    unmount(started);
    let head = info_of(&store, &host()).commit_key();
    assert_ne!(head, old);

    // The pin is of the older commit; `pin add` finds the ref that has it.
    let out = slicefs(&["pin".as_ref(), "add".as_ref(), store.as_os_str(), old.to_hex().as_ref(), "--name".as_ref(), "p".as_ref()]);
    assert!(out.status.success(), "pin add failed: {}", String::from_utf8_lossy(&out.stderr));

    let started = start_on(&store, "p");
    assert!(started.fs.is_read_only());
    assert!(sees(&started.fs, "a.txt"));
    assert!(!sees(&started.fs, "late.txt"), "the pin shows the commit that it holds, not the head of the branch");
    assert!(matches!(handlers::handle_mkdir(&started.fs, 1, "d", 0o755, 0o022, 501, 20), handlers::EntryResult::Error(e) if e == libc::EROFS));
    unmount(started);

    assert_eq!(info_of(&store, "p").commit_key(), old, "the pin did not move");
    assert_eq!(info_of(&store, &host()).commit_key(), head, "the host branch did not move");
}

const RENEW: Duration = Duration::from_millis(100);
const POLL: Duration = Duration::from_millis(50);
const EXPIRE: Duration = Duration::from_secs(1);

/// The `App` of the short lease times on the clock `clock`: every store that
/// it opens waits on it.
fn manual_app(clock: &Arc<ManualClock>) -> slicefs::App {
    common::builder(slicefs::Config::default())
        .tuning(common::short_lease(RENEW, POLL, EXPIRE))
        .clock(Arc::clone(clock) as Arc<dyn Clock>)
        .build()
        .unwrap()
}

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`. A test on a [`ManualClock`] that waits on
/// another thread has one, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        // real time: fixed wait (watchdog): the bound of a hung test
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// The reader of a tag mount holds the commit, and the renew thread keeps the
/// hold: the collector, which frees what no ref and no live hold reaches,
/// keeps the data of the tag after the tag was deleted and more than `expire`
/// passed. Only the tag has `big.bin`: the host branch dropped it. The mount
/// and the collector are on one `ManualClock`.
#[test]
fn a_reader_mount_renews_its_hold() {
    let _dog = watchdog("a_reader_mount_renews_its_hold", Duration::from_secs(120));
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let (_dir, store) = seeded();
    clone_ref(&store, &host(), "v1", Some("tag"));
    host_drops_the_big_file(&store);
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = Arc::clone(&lines);
    let lease = LeaseSetup { print_every: Duration::from_secs(1), sink: Arc::new(move |l| sink.lock().unwrap().push(l.to_string())) };

    let started = start(&app, &store, &StartArgs { root: Some("v1".into()), lease, ..StartArgs::default() }, None).unwrap();
    assert_eq!(started.fs.content().tuning().renew, RENEW, "the reader front has the times of the lease");
    // The tag goes. Its name was the only ref to the commit; the hold is what keeps it.
    let out = root("delete", &store, &["v1"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    // The collector store of the App: the lease times and the clock of the mount.
    let es = slicefs_cli::open::collector_store(&app, &store).unwrap();
    assert_eq!((es.t.expire, es.t.renew, es.t.poll), (EXPIRE, RENEW, POLL));
    let collect = storage_engine::CollectOptions { grace: Duration::ZERO, ..storage_engine::CollectOptions::default() };
    // A round waits on the clock until each live writer saw it. The store
    // value keeps the time at which it saw each hold, over rounds: the first
    // round notes the hold, and a later round ends it only when its record
    // did not change for `expire` since then.
    let first = clock.drive(POLL, EXPIRE * 10, || storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect)).unwrap();
    assert_eq!((first.expired, first.packs), (0, 0), "the hold is new, so nothing is freed: {first:?}");
    // More than `expire` passes on the clock; the renew threads renew at each step.
    clock.advance(EXPIRE * 3);
    let done = clock.drive(POLL, EXPIRE * 10, || storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect)).unwrap();
    // Without the renew the hold expires: the collector would count one dead
    // reader and delete the pack that has `big.bin`.
    assert_eq!((done.expired, done.packs), (0, 0), "the hold is alive, so nothing is freed: {done:?}");

    assert_eq!(read_all(&started.fs, "big.bin").as_deref(), Some(&pseudo_random(300_000, 7)[..]), "the collector kept the held commit");
    assert!(!started.fs.content().is_failed());
    assert!(lines.lock().unwrap().iter().all(|l| !l.contains("lost")), "{:?}", lines.lock().unwrap());
    started.stop();
}

/// A tag mount opens no writer: the host branch has no lease while the tag is
/// mounted, a write log that a crash left on it stays as it is (the next
/// mount of that branch replays it), and the host head does not move.
#[test]
fn a_tag_mount_leaves_the_host_branch_alone() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    clone_ref(&store, &host(), "v1", Some("tag"));
    let before = info_of(&store, &host()).commit_key();

    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "m.txt", b"written before the crash");
    crash(started);
    assert!(!common::scan_store(&store).log.is_empty(), "the crash left a log");

    let started = start_on(&store, "v1");
    assert!(!sees(&started.fs, "m.txt"));
    let refs = slicefs_cli::open::ref_map(&app, &store).unwrap();
    assert!(!refs.is_leased(&info_of(&store, &host())), "no writer holds the host branch");
    unmount(started);
    assert_eq!(info_of(&store, &host()).commit_key(), before, "the tag mount did not replay or commit");
    assert!(!common::scan_store(&store).log.is_empty(), "the write log is still there");

    // The next mount of the host branch replays it.
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    assert_eq!(read_all(&started.fs, "m.txt").as_deref(), Some(&b"written before the crash"[..]));
    unmount(started);
}

/// Every refusal of `--root` writes nothing: no lease is left, and no
/// ref is made or moved. A temporary branch names the command that keeps it.
#[test]
fn root_selector_errors_write_nothing() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    clone_ref(&store, &host(), "v1", Some("tag"));
    clone_ref(&store, &host(), "dev", None);
    let temp = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap().create_temp(None, metadata::names::Fresh { ms: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64, rand: [9; 10] }).unwrap();
    let listing: Vec<(String, String)> = slicefs_cli::open::ref_map(&app, &store).unwrap().list_all().unwrap().iter().map(|i| (i.engine_name.clone(), i.commit_key().to_hex())).collect();

    let none = StartArgs { root: Some("nosuchref".into()), ..StartArgs::default() };
    let err = start_error(&store, &none);
    assert!(err.contains("no ref matches") && err.contains("nosuchref"), "{err}");

    let err = start_error(&store, &StartArgs { root: Some(temp.id.to_string()), ..StartArgs::default() });
    assert!(err.contains("temporary branch") && err.contains("slicefs root keep"), "{err}");

    // `--root dev` and `--branch other` name two branches.
    let err = start_error(&store, &StartArgs { root: Some("dev".into()), branch: Some("other".into()), ..StartArgs::default() });
    assert!(err.contains("--root names the branch dev and --branch names other"), "{err}");

    assert!(common::writer_of(&store, &host()).is_none(), "a refused start leaves no lease");
    let after: Vec<(String, String)> = slicefs_cli::open::ref_map(&app, &store).unwrap().list_all().unwrap().iter().map(|i| (i.engine_name.clone(), i.commit_key().to_hex())).collect();
    assert_eq!(after, listing, "no ref was made or moved");
}

/// A tag mount takes the server lock like every mount of a store that can be
/// written: a second mount on this machine is refused, and it writes nothing.
#[test]
fn a_second_mount_beside_a_tag_mount_is_refused() {
    let (_dir, store) = seeded();
    clone_ref(&store, &host(), "v1", Some("tag"));
    let started = start_on(&store, "v1");
    let err = start_error(&store, &StartArgs::default());
    assert!(err.contains("held by another process"), "{err}");
    unmount(started);
}

/// `--hash` is checked for a tag mount as for a branch mount: a store has one
/// hash, and another one is refused with nothing changed.
#[test]
fn a_tag_mount_refuses_another_hash() {
    let (_dir, store) = seeded();
    clone_ref(&store, &host(), "v1", Some("tag"));
    let err = start_error(&store, &StartArgs { root: Some("v1".into()), hash: Some("sha256".into()), ..StartArgs::default() });
    assert!(err.contains("hash"), "{err}");
    assert!(common::writer_of(&store, &host()).is_none());
    unmount(start_on(&store, "v1"));
}

// ── The lease is the only writer fence (plan 41-23) ──────────────────────────

/// The `App` of a mount that a command runs beside, and of that command:
/// short times of the lease.
fn quick() -> slicefs::App {
    common::app_with(common::short_lease(Duration::from_millis(200), Duration::from_millis(50), Duration::from_secs(3)))
}

/// The writer of the branch of this host in the JSON of `root list`, and in
/// its table.
fn listed_writer(store: &Path) -> (Option<String>, String) {
    let json = slicefs(&["--json".as_ref(), "root".as_ref(), "list".as_ref(), store.as_os_str()]);
    assert!(json.status.success(), "{}", String::from_utf8_lossy(&json.stderr));
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let row = v["refs"].as_array().unwrap().iter().find(|r| r["engine_name"] == host().as_str()).expect("the host branch is listed");
    let writer = row["writer"].as_str().map(str::to_owned);
    let table = root("list", store, &[]);
    assert!(table.status.success());
    (writer, String::from_utf8_lossy(&table.stdout).into_owned())
}

/// `root list` reads the writer of each branch from its lease: a mounted
/// branch shows its writer id, and after a clean unmount it shows `-`.
#[test]
fn root_list_shows_the_writer() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let (free, table) = listed_writer(&store);
    assert_eq!(free, None, "a branch with no mount has no writer");
    let header = table.lines().next().unwrap();
    assert!(header.contains("WRITER") && header.find("WRITER") < header.find("FLAGS"), "{header}");

    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    let held = common::writer_of(&store, &host()).expect("the mount holds the lease");
    let (writer, table) = listed_writer(&store);
    assert_eq!(writer, Some(held.to_string()), "the JSON has the whole id of the writer");
    assert!(table.contains(&held.to_string()[..12]), "the table has the start of the id: {table}");
    unmount(started);

    let (writer, table) = listed_writer(&store);
    assert_eq!(writer, None, "after a clean unmount the branch has no writer");
    assert!(!table.contains(&held.to_string()[..12]), "{table}");
}

/// `gc`, `scrub` and `stats` take no store lock: each runs while a mount
/// writes. `scrub` says which branch has a live writer, and `stats` shows the
/// store as mounted, both from the lease.
#[test]
fn gc_scrub_and_stats_run_beside_a_mount() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let quick = quick();
    let started = start(&quick, &store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "live.txt", b"written beside the commands");

    let scrub = slicefs(&["scrub".as_ref(), store.as_os_str()]);
    assert!(scrub.status.success(), "scrub beside a mount: {}", String::from_utf8_lossy(&scrub.stderr));
    let note = format!("branch {} has a live writer; its newest changes may not be committed yet", host());
    assert!(String::from_utf8_lossy(&scrub.stderr).contains(&note), "{}", String::from_utf8_lossy(&scrub.stderr));
    let stats = slicefs_cli::stats::store_stats(&app, &store).unwrap();
    assert!(stats.mounted, "stats shows the mount from the lease");
    slicefs_cli::gc::gc_report(&quick, &store, &slicefs_cli::gc::GcOptions::default()).unwrap_or_else(|e| panic!("gc beside a mount: {e}"));
    assert!(sees(&started.fs, "live.txt"), "the mount goes on");
    unmount(started);

    let scrub = slicefs(&["scrub".as_ref(), store.as_os_str()]);
    assert!(scrub.status.success());
    assert!(!String::from_utf8_lossy(&scrub.stderr).contains("live writer"), "no writer after the unmount");
    assert!(!slicefs_cli::stats::store_stats(&app, &store).unwrap().mounted);
}
