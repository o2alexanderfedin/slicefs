//! Tests of the follow of a read-only mount (plan 41-24): `slicefs mount
//! --read-only --branch NAME --follow-interval SECS` shows the new commits of
//! a branch that another mount writes, and a file that is open keeps reading
//! the commit that it was opened on.
//!
//! The two mounts run in the test process through `slicefs_cli::mount::start`
//! and `Started::stop`, one on each side of the same store, as two machines
//! that share a store: the writer holds the lease of the branch and the
//! follower holds a reader of its commit. Nothing is mounted on the host.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::seed::run_seed;
use tempfile::TempDir;

/// The branch that the writer mount writes.
const BRANCH: &str = "m1";

/// A seeded store (the writer mount makes the branch `m1` itself).
fn seeded() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    (dir, store)
}

/// The writer mount: the branch `m1`, its journal in its own folder.
fn writer(store: &Path, local: &Path) -> Started {
    start(store, &StartArgs { branch: Some(BRANCH.into()), local_dir: Some(local.to_path_buf()), ..StartArgs::default() }, None).expect("the writer mount starts")
}

/// The arguments of the follower mount.
fn follower_args(secs: Option<u64>) -> StartArgs {
    StartArgs { branch: Some(BRANCH.into()), read_only: true, follow_interval_secs: secs, ..StartArgs::default() }
}

fn follower(store: &Path, secs: u64) -> Started {
    start(store, &follower_args(Some(secs)), None).expect("the follower mount starts")
}

/// Create `name` in the root directory with `bytes`.
fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
}

/// Replace the content of the file `name` with `bytes`.
fn rewrite_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let ino = lookup(fs, name).expect("the file is there");
    let fh = match handlers::handle_open(fs, ino, libc::O_RDWR | libc::O_TRUNC) {
        handlers::OpenResult::Ok(fh, _) => fh,
        _ => panic!("open {name}"),
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
}

fn lookup(fs: &SliceFsFilesystem, name: &str) -> Option<u64> {
    match handlers::handle_lookup(fs, 1, name) {
        handlers::EntryResult::Ok(ino, _) => Some(ino),
        _ => None,
    }
}

fn sees(fs: &SliceFsFilesystem, name: &str) -> bool {
    lookup(fs, name).is_some()
}

/// The bytes of `name`, read through the request handlers in blocks.
fn read_all(fs: &SliceFsFilesystem, name: &str) -> Option<Vec<u8>> {
    let ino = lookup(fs, name)?;
    let mut out = Vec::new();
    loop {
        match handlers::handle_read(fs, ino, out.len() as u64, 65_536) {
            handlers::DataResult::Ok(block) if block.is_empty() => return Some(out),
            handlers::DataResult::Ok(block) => out.extend_from_slice(&block),
            handlers::DataResult::Error(e) => panic!("read {name}: errno {e}"),
        }
    }
}

fn link_target(fs: &SliceFsFilesystem, name: &str) -> Option<String> {
    let ino = lookup(fs, name)?;
    match handlers::handle_readlink(fs, ino) {
        handlers::DataResult::Ok(t) => Some(String::from_utf8(t).unwrap()),
        handlers::DataResult::Error(e) => panic!("readlink {name}: errno {e}"),
    }
}

fn xattr(fs: &SliceFsFilesystem, name: &str, key: &str) -> Option<Vec<u8>> {
    let ino = lookup(fs, name)?;
    match handlers::handle_getxattr(fs, ino, key, 4096, 0) {
        handlers::XattrResult::Data(v) => Some(v),
        handlers::XattrResult::Error(_) => None,
        handlers::XattrResult::Size(_) => panic!("a size reply"),
    }
}

fn names(fs: &SliceFsFilesystem) -> Vec<String> {
    match handlers::handle_readdir(fs, 1, 0) {
        handlers::ReaddirResult::Ok(entries) => entries.into_iter().map(|e| e.2).filter(|n| n != "." && n != "..").collect(),
        handlers::ReaddirResult::Error(e) => panic!("readdir: errno {e}"),
    }
}

/// Commit the writer now.
fn commit(w: &Started) {
    w.fs.commit_cut().expect("the writer commits");
}

/// Wait up to `most` for `ok`. Every wait of this file is bounded.
fn wait_for(most: Duration, mut ok: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + most;
    while Instant::now() < end {
        if ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    ok()
}

/// The first commit of the writer: `a` (version one), a symlink, an xattr.
fn first_commit(w: &Started) {
    write_file(&w.fs, "a", b"version one");
    let ino = lookup(&w.fs, "a").unwrap();
    assert!(matches!(handlers::handle_setxattr(&w.fs, ino, "user.k", b"v1"), handlers::EmptyResult::Ok));
    assert!(matches!(handlers::handle_symlink(&w.fs, 1, "l", "target-v1", 501, 20), handlers::EntryResult::Ok(..)));
    commit(w);
}

/// The second commit: `a` has other bytes and another xattr, `b` is new, the
/// symlink points elsewhere.
fn second_commit(w: &Started) {
    rewrite_file(&w.fs, "a", b"version two, a longer text");
    let ino = lookup(&w.fs, "a").unwrap();
    assert!(matches!(handlers::handle_setxattr(&w.fs, ino, "user.k", b"v2"), handlers::EmptyResult::Ok));
    write_file(&w.fs, "b", b"new file");
    assert!(matches!(handlers::handle_unlink(&w.fs, 1, "l"), handlers::EmptyResult::Ok));
    assert!(matches!(handlers::handle_symlink(&w.fs, 1, "l", "target-v2", 501, 20), handlers::EntryResult::Ok(..)));
    commit(w);
}

/// A follower mount shows the next commit of the branch that a writer mount
/// writes, within a few intervals. Every read path of the mount shows the new
/// commit, not only the file bytes: a lookup, a directory listing, a link target and an
/// attribute that is stored in the tree.
#[test]
fn a_follower_sees_the_next_commit() {
    let (dir, store) = seeded();
    let w = writer(&store, &dir.path().join("local-w"));
    first_commit(&w);

    let f = follower(&store, 1);
    assert!(f.fs.is_read_only() && f.fs.is_following());
    assert_eq!(read_all(&f.fs, "a").as_deref(), Some(&b"version one"[..]));
    assert_eq!(link_target(&f.fs, "l").as_deref(), Some("target-v1"));
    assert_eq!(xattr(&f.fs, "a", "user.k").as_deref(), Some(&b"v1"[..]));
    assert!(!sees(&f.fs, "b"));

    second_commit(&w);
    assert!(wait_for(Duration::from_secs(5), || sees(&f.fs, "b")), "the follower shows the new commit");
    assert_eq!(read_all(&f.fs, "a").as_deref(), Some(&b"version two, a longer text"[..]));
    assert_eq!(read_all(&f.fs, "b").as_deref(), Some(&b"new file"[..]));
    assert_eq!(link_target(&f.fs, "l").as_deref(), Some("target-v2"), "a link target of the new commit");
    assert_eq!(xattr(&f.fs, "a", "user.k").as_deref(), Some(&b"v2"[..]), "an xattr of the new commit");
    let mut listed = names(&f.fs);
    listed.sort();
    assert!(listed.contains(&"b".to_owned()) && listed.contains(&"a".to_owned()), "{listed:?}");
    assert!(matches!(handlers::handle_create(&f.fs, 1, "x", 0o100_644, 0o022, 501, 20, libc::O_RDWR), handlers::CreateResult::Error(e) if e == libc::EROFS));

    f.stop();
    w.stop();
}
