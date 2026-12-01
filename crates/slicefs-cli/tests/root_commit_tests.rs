//! Tests of `slicefs root commit` (ROOT-06). A store is seeded and mounted
//! in the test process through `slicefs_cli::mount::start` and
//! `Started::stop`: nothing is mounted on the host. A crash is `flush_wal`
//! and then `stop` with no `shutdown` (the write log stays, as after a
//! `kill -9`). The command runs through the binary on a store that no mount
//! holds.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use metadata::registry::RefId;
use slicefs_cli::content;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::mount::{start, Started, StartArgs};
use slicefs_cli::seed::run_seed;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// A seeded store with one small file `a.txt`. Returns the folder that
/// holds it, the store and the ID of its branch `main`.
fn seeded() -> (TempDir, PathBuf, RefId) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let main = head(&store).owner;
    (dir, store, main)
}

/// The scan of `store`.
fn scan(store: &Path) -> metadata::segment::StoreState {
    metadata::segment::scan_store(&store.join("segments")).unwrap()
}

/// The head of the committed state of `store`.
fn head(store: &Path) -> metadata::segment::Head {
    scan(store).head.expect("a committed head")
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
    let cs = content::open_read_only(store).unwrap();
    let meta = tree_of(&cs, store, commit);
    let ino = meta.lookup(1, name).ok()?;
    let manifest = meta.get_manifest(ino).ok()?;
    content::get_all(&cs, &manifest[0])
}

/// The target of the ref `id` in the registry of `store`.
fn target_of(store: &Path, id: &RefId) -> ObjectKey {
    scan(store).registry.get(id).expect("the ref is in the registry").target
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

/// `start` of `store` with `--root root` (`None`: no `--root`). The mount
/// must start.
fn start_on(store: &Path, root: Option<&str>) -> Started {
    let args = StartArgs { root: root.map(str::to_string), ..StartArgs::default() };
    start(store, &args, None).unwrap_or_else(|e| panic!("start --root {root:?}: {e}"))
}

/// A crash of a mount of `root` after a write of `name` with `bytes`.
fn crash_with_write(store: &Path, root: Option<&str>, name: &str, bytes: &[u8]) {
    let started = start_on(store, root);
    write_file(&started.fs, name, bytes);
    crash(started);
    assert!(!scan(store).log.is_empty(), "the crash leaves a write log");
}

/// The text of stdout and stderr of a command that must succeed.
fn ok(out: &Output) -> (String, String) {
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
    assert!(out.status.success(), "the command failed: {stderr}");
    (stdout, stderr)
}

/// The `Replayed` line of `stderr` (the replay also logs its syncs there).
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

    let (stdout, stderr) = ok(&root("commit", &store, &["main", "-m", "replayed"]));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "one line on stdout: {stdout:?}");
    assert!(is_hash(lines[0]), "66 hex digits: {stdout:?}");
    let state = scan(&store);
    let tip = state.head.unwrap();
    assert_eq!(lines[0], tip.commit.to_hex(), "the printed hash is the head commit");
    assert_eq!(lines[0], target_of(&store, &main).to_hex(), "and the target of main");
    assert!(state.log.is_empty(), "the log was replayed and committed");
    assert_eq!(file_in(&store, &tip.commit, "crash.txt").as_deref(), Some(&b"written before the crash"[..]));

    let (log, _) = ok(&root("log", &store, &["main"]));
    assert!(log.lines().next().unwrap().ends_with("  replayed"), "the message is stored: {log}");
    assert!(replayed_line(&stderr).contains(&format!("from the write log of ref {main}")), "{stderr}");
    assert!(!stdout.contains("Replayed"), "{stdout}");
}
