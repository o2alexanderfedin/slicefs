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
use std::sync::Arc;
use std::time::Duration;

use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::lease::LeaseSetup;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::test_flow::create_seed_clone;
use slicefs_traits::metadata::MetadataStore;
use storage_engine::ManualClock;
use tempfile::TempDir;

/// The branch that the writer mount writes.
const BRANCH: &str = "m1";

/// A seeded store (the writer mount makes the branch `m1` itself).
fn seeded() -> (TempDir, PathBuf) {
    seeded_on(&common::app(None))
}

/// [`seeded`] through `app` (an `App` on the clock of the test).
fn seeded_on(app: &slicefs::App) -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.path().join("store");
    create_seed_clone(app, &store, &src, "base", None).unwrap();
    (dir, store)
}

/// The `App` of a test on the clock `clock`, with the default times: every
/// store that it opens waits on it. A test builds each `App` of its stores
/// with the same clock.
fn manual_app(clock: &Arc<ManualClock>) -> slicefs::App {
    common::manual_app(Arc::clone(clock), storage_engine::Tuning::default())
}

/// No test waits longer than this for a thing that must happen (real time for
/// the watchdog, virtual time for a wait on the clock).
const LIMIT: Duration = Duration::from_secs(60);

/// The writer mount: the branch `m1`, its journal in its own folder.
fn writer(store: &Path, local: &Path) -> Started {
    writer_on(&common::app(None), store, local)
}

/// [`writer`] through `app`.
fn writer_on(app: &slicefs::App, store: &Path, local: &Path) -> Started {
    start(app, store, &StartArgs { branch: Some(BRANCH.into()), local_dir: Some(local.to_path_buf()), ..StartArgs::default() }, None).expect("the writer mount starts")
}

/// The arguments of the follower mount.
fn follower_args(secs: Option<u64>) -> StartArgs {
    StartArgs { branch: Some(BRANCH.into()), read_only: true, follow_interval_secs: secs, ..StartArgs::default() }
}

fn follower(store: &Path, secs: u64) -> Started {
    follower_on(&common::app(None), store, secs)
}

/// [`follower`] through `app`.
fn follower_on(app: &slicefs::App, store: &Path, secs: u64) -> Started {
    start(app, store, &follower_args(Some(secs)), None).expect("the follower mount starts")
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

/// Short times of the lease: a renew every 100 ms, a hold that is not renewed
/// ends after 1 s.
const RENEW: Duration = Duration::from_millis(100);
const POLL: Duration = Duration::from_millis(50);
const EXPIRE: Duration = Duration::from_secs(1);

fn times(renew: Duration) -> storage_engine::Tuning {
    common::short_lease(renew, POLL, EXPIRE)
}

/// `follower_args` on an `App` on the clock `clock` with the lease times `t`,
/// and the lines of the lease to `lease`.
fn follower_with(clock: &Arc<ManualClock>, store: &Path, secs: u64, t: storage_engine::Tuning, lease: LeaseSetup) -> Started {
    let app = common::manual_app(Arc::clone(clock), t);
    start(&app, store, &StartArgs { lease, ..follower_args(Some(secs)) }, None).expect("the follower mount starts")
}

/// The writer mount on the clock `clock` with short lease times, so a
/// collector that runs beside it sees it alive.
fn quick_writer(clock: &Arc<ManualClock>, store: &Path, local: &Path) -> Started {
    let app = common::manual_app(Arc::clone(clock), times(RENEW));
    let args = StartArgs { branch: Some(BRANCH.into()), local_dir: Some(local.to_path_buf()), ..StartArgs::default() };
    start(&app, store, &args, None).expect("the writer mount starts")
}

/// The names of the lease records of the store: one for each writer and one for
/// each reader that holds a commit.
fn leases(store: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(store.join("lease"))
        .map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.') && !n.ends_with(".tmp")).collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// The files that follow the first commit and the second: `a` (random bytes of
/// more than one chunk), then `a` with other random bytes that share no chunk
/// with the first.
fn big_v1() -> Vec<u8> {
    pseudo_random(300_000, 1)
}
fn big_v2() -> Vec<u8> {
    pseudo_random(260_000, 2)
}

/// Open `name` for reading on `fs`; the handle.
fn open_read(fs: &SliceFsFilesystem, name: &str) -> (u64, u64) {
    let ino = lookup(fs, name).unwrap_or_else(|| panic!("{name} is there"));
    match handlers::handle_open(fs, ino, libc::O_RDONLY) {
        handlers::OpenResult::Ok(fh, false) => (ino, fh),
        _ => panic!("open {name}"),
    }
}

/// Read `size` bytes at `offset` through the handle, as the FUSE callback
/// does (`handle_read_reply`, the pooled reply); the `Vec` handler must give
/// the same result.
fn read_at(fs: &SliceFsFilesystem, ino: u64, fh: u64, offset: u64, size: u32) -> Result<Vec<u8>, i32> {
    let reply = match handlers::handle_read_reply(fs, ino, fh, offset, size) {
        handlers::DataResult::Ok(out) => Ok(out.to_vec()),
        handlers::DataResult::Error(e) => Err(e),
    };
    let vec = match handlers::handle_read_fh(fs, ino, fh, offset, size) {
        handlers::DataResult::Ok(d) => Ok(d),
        handlers::DataResult::Error(e) => Err(e),
    };
    assert!(reply == vec, "the pooled reply and the Vec reply of ino {ino}, fh {fh} at {offset} differ");
    reply
}

fn close(fs: &SliceFsFilesystem, ino: u64, fh: u64) {
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok));
}

/// The commit that the writer made: the lines of the sink of a mount (its
/// lease times are `times(RENEW)`).
fn sink_of() -> (std::sync::Arc<std::sync::Mutex<Vec<String>>>, LeaseSetup) {
    let lines: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::default();
    let log = std::sync::Arc::clone(&lines);
    let lease = LeaseSetup { sink: std::sync::Arc::new(move |l| log.lock().unwrap().push(l.to_string())), ..LeaseSetup::default() };
    (lines, lease)
}

/// Poll once on the follower mount: the current view changed.
fn poll(f: &Started) -> bool {
    f.follower().expect("a following mount has a follower").poll_now()
}

fn live_views(f: &Started) -> usize {
    f.fs.following().expect("a following mount").live_count()
}

/// Commit the writer now.
fn commit(w: &Started) {
    w.fs.commit_cut().expect("the writer commits");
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
    let _dog = common::watchdog("a_follower_sees_the_next_commit", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let (dir, store) = seeded_on(&app);
    let w = writer_on(&app, &store, &dir.path().join("local-w"));
    first_commit(&w);

    let f = follower_on(&app, &store, 1);
    assert!(f.fs.is_read_only() && f.fs.is_following());
    assert_eq!(read_all(&f.fs, "a").as_deref(), Some(&b"version one"[..]));
    assert_eq!(link_target(&f.fs, "l").as_deref(), Some("target-v1"));
    assert_eq!(xattr(&f.fs, "a", "user.k").as_deref(), Some(&b"v1"[..]));
    assert!(!sees(&f.fs, "b"));

    second_commit(&w);
    // The follower shows the new commit within a few intervals.
    clock.advance_until(Duration::from_millis(100), Duration::from_secs(5), || sees(&f.fs, "b"));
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

/// The follower waits on the clock of its store: on a `ManualClock` with an
/// interval of 2 s, a new commit shows when the test moves the clock by the
/// interval, not after 2 s of real time.
#[test]
fn a_follower_polls_on_the_manual_clock() {
    let _dog = common::watchdog("a_follower_polls_on_the_manual_clock", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let (dir, store) = seeded_on(&app);
    let w = writer_on(&app, &store, &dir.path().join("local-w"));
    first_commit(&w);
    let f = follower_on(&app, &store, 2);
    assert!(!sees(&f.fs, "b"));

    second_commit(&w);
    clock.advance(Duration::from_millis(1900));
    assert!(!sees(&f.fs, "b"), "no poll before the interval");
    clock.advance_until(Duration::from_millis(100), Duration::from_secs(10), || sees(&f.fs, "b"));
    assert_eq!(read_all(&f.fs, "b").as_deref(), Some(&b"new file"[..]));

    f.stop();
    w.stop();
}

// ── Task 2: handles keep their commit; views end with their last user ────────

/// A handle that was opened on the first commit reads the first commit after
/// the mount moved on, also at offsets that it had not read before. A new
/// open reads the new commit.
#[test]
fn an_open_handle_keeps_its_commit() {
    let (dir, store) = seeded();
    let w = writer(&store, &dir.path().join("local-w"));
    write_file(&w.fs, "a", &big_v1());
    commit(&w);
    let f = follower(&store, 60);
    let (ino, old) = open_read(&f.fs, "a");
    assert_eq!(read_at(&f.fs, ino, old, 0, 4096).unwrap(), big_v1()[..4096], "the first bytes, before the swap");

    rewrite_file(&w.fs, "a", &big_v2());
    commit(&w);
    assert!(poll(&f), "the follower moved to the new commit");
    // The mount shows the new commit now.
    assert_eq!(read_all(&f.fs, "a").unwrap(), big_v2());
    // The old handle reads the old commit: bytes it read before, and bytes at
    // offsets that it never read.
    assert_eq!(read_at(&f.fs, ino, old, 0, 4096).unwrap(), big_v1()[..4096]);
    assert_eq!(read_at(&f.fs, ino, old, 150_000, 8192).unwrap(), big_v1()[150_000..158_192]);
    assert_eq!(read_at(&f.fs, ino, old, 290_000, 65_536).unwrap(), big_v1()[290_000..], "the old size, not the new one");
    // A new open reads the new commit; a read that has no handle too.
    let (ino2, new) = open_read(&f.fs, "a");
    assert_eq!(read_at(&f.fs, ino2, new, 150_000, 8192).unwrap(), big_v2()[150_000..158_192]);
    assert_eq!(read_at(&f.fs, ino2, 0, 0, 16).unwrap(), big_v2()[..16], "a handle that is not known reads the current commit");
    close(&f.fs, ino, old);
    close(&f.fs, ino2, new);
    f.stop();
    w.stop();
}

/// A file that the new commit removes can still be read through a handle that
/// was opened before, and an open of an inode that no commit has is ENOENT.
#[test]
fn an_open_handle_reads_a_file_that_the_next_commit_removed() {
    let (dir, store) = seeded();
    let w = writer(&store, &dir.path().join("local-w"));
    write_file(&w.fs, "gone", b"still readable");
    commit(&w);
    let f = follower(&store, 60);
    let (ino, fh) = open_read(&f.fs, "gone");
    assert!(matches!(handlers::handle_unlink(&w.fs, 1, "gone"), handlers::EmptyResult::Ok));
    commit(&w);
    assert!(poll(&f));
    assert!(!sees(&f.fs, "gone"));
    assert_eq!(read_at(&f.fs, ino, fh, 0, 64).unwrap(), b"still readable");
    assert!(matches!(handlers::handle_open(&f.fs, 0xDEAD_BEEF, libc::O_RDONLY), handlers::OpenResult::Error(e) if e == libc::ENOENT));
    // A change of the file is refused, and nothing is opened.
    assert!(matches!(handlers::handle_open(&f.fs, ino, libc::O_RDWR), handlers::OpenResult::Error(e) if e == libc::EROFS));
    assert_eq!(f.fs.test_open(ino, libc::O_WRONLY | libc::O_TRUNC).unwrap_err(), libc::EROFS);
    // A flush and an fsync of a read handle do nothing and are no error.
    assert!(matches!(handlers::handle_flush(&f.fs, ino, fh), handlers::EmptyResult::Ok));
    assert!(matches!(handlers::handle_fsync(&f.fs, ino, fh), handlers::EmptyResult::Ok));
    close(&f.fs, ino, fh);
    // The handle is gone: a second release is no error and does nothing.
    close(&f.fs, ino, fh);
    f.stop();
    w.stop();
}

/// The handles of one commit share one view: 20 handles on 20 files of the
/// first commit, and 20 on the second, make two views and two holds.
#[test]
fn one_reader_per_commit() {
    let (dir, store) = seeded();
    let w = writer(&store, &dir.path().join("local-w"));
    for i in 0..20 {
        write_file(&w.fs, &format!("f{i}"), format!("one {i}").as_bytes());
    }
    commit(&w);
    let held = leases(&store).len();
    let f = follower(&store, 60);
    assert_eq!(leases(&store).len(), held + 1, "a follower holds one commit");
    let old: Vec<(u64, u64)> = (0..20).map(|i| open_read(&f.fs, &format!("f{i}"))).collect();
    assert_eq!(live_views(&f), 1);

    for i in 0..20 {
        rewrite_file(&w.fs, &format!("f{i}"), format!("two {i}").as_bytes());
    }
    commit(&w);
    assert!(poll(&f));
    let new: Vec<(u64, u64)> = (0..20).map(|i| open_read(&f.fs, &format!("f{i}"))).collect();
    assert_eq!(live_views(&f), 2, "20 handles of each commit share one view of it");
    assert_eq!(leases(&store).len(), held + 2, "one hold for each commit, not one for each handle");
    for (i, (ino, fh)) in old.iter().enumerate() {
        assert_eq!(read_at(&f.fs, *ino, *fh, 0, 64).unwrap(), format!("one {i}").as_bytes());
    }
    for (i, (ino, fh)) in new.iter().enumerate() {
        assert_eq!(read_at(&f.fs, *ino, *fh, 0, 64).unwrap(), format!("two {i}").as_bytes());
    }
    for (ino, fh) in old.into_iter().chain(new) {
        close(&f.fs, ino, fh);
    }
    f.stop();
    w.stop();
}

/// A view ends with its last user: after the follower moved on and the last
/// handle of the first commit closed, the hold of the first commit is gone
/// (no lease record of it).
#[test]
fn a_view_ends_with_its_last_handle() {
    let _dog = common::watchdog("a_view_ends_with_its_last_handle", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let (dir, store) = seeded_on(&app);
    let w = writer_on(&app, &store, &dir.path().join("local-w"));
    first_commit(&w);
    let held = leases(&store);
    let f = follower_on(&app, &store, 60);
    let (ino, fh) = open_read(&f.fs, "a");
    let (ino2, fh2) = open_read(&f.fs, "a");
    assert_eq!(leases(&store).len(), held.len() + 1);

    second_commit(&w);
    assert!(poll(&f));
    assert_eq!(live_views(&f), 2, "the first commit is kept by its two handles");
    assert_eq!(leases(&store).len(), held.len() + 2);
    close(&f.fs, ino, fh);
    assert_eq!(live_views(&f), 2, "one handle of the first commit is open still");
    assert_eq!(leases(&store).len(), held.len() + 2);
    close(&f.fs, ino2, fh2);
    // The hold of the first commit ends with its last handle (the renew
    // thread of the views can hold the view for its pass; the move of the
    // clock waits until that pass ended).
    clock.advance_until(POLL, Duration::from_secs(5), || live_views(&f) == 1 && leases(&store).len() == held.len() + 1);
    // With no handle, a swap drops the old view at once.
    third_commit_swap(&w, &f);
    clock.advance_until(POLL, Duration::from_secs(5), || live_views(&f) == 1 && leases(&store).len() == held.len() + 1);
    f.stop();
    assert_eq!(leases(&store).len(), held.len(), "the stop of the mount ends the last hold");
    w.stop();
}

/// CONTEXT [Slot] idle trim on a follower mount: the release of a handle
/// frees the decoded-chunk slot of its inode in the view of the handle,
/// also when the view stays (here the current view of the mount).
#[test]
fn a_follower_release_frees_the_slot() {
    let app = common::app(None);
    let (dir, store) = seeded_on(&app);
    let w = writer_on(&app, &store, &dir.path().join("local-w"));
    let data = pseudo_random(64 << 10, 3);
    write_file(&w.fs, "s", &data);
    commit(&w);
    let f = follower_on(&app, &store, 60);
    let slots = Arc::clone(app.buffers().slots());
    let (ino, fh) = open_read(&f.fs, "s");
    // 1 KiB: every chunk of the default profile is larger, so it is kept.
    assert_eq!(read_at(&f.fs, ino, fh, 0, 1024).unwrap(), data[..1024]);
    assert!(slots.stats().held >= 1, "{}", slots.stats());
    close(&f.fs, ino, fh);
    assert_eq!(live_views(&f), 1, "the current view stays");
    let st = slots.stats();
    assert_eq!((st.held, st.held_bytes), (0, 0), "{st}");
    f.stop();
    w.stop();
}

/// Review WR-01 of plan 55-07: on a follower, the slot of an inode stays
/// while another handle of it is open on the same view, and goes at the
/// last close. Before, every release freed it, so the other handle fetched
/// and checked its chunk again.
#[test]
fn a_follower_frees_the_slot_at_the_last_close_only() {
    let app = common::app(None);
    let (dir, store) = seeded_on(&app);
    let w = writer_on(&app, &store, &dir.path().join("local-w"));
    let data = pseudo_random(64 << 10, 4);
    write_file(&w.fs, "s", &data);
    commit(&w);
    let f = follower_on(&app, &store, 60);
    let slots = Arc::clone(app.buffers().slots());
    let (ino, a) = open_read(&f.fs, "s");
    let (_, b) = open_read(&f.fs, "s");
    // 1 KiB: every chunk of the default profile is larger, so it is kept.
    assert_eq!(read_at(&f.fs, ino, a, 0, 1024).unwrap(), data[..1024]);
    assert!(slots.stats().held >= 1, "{}", slots.stats());
    close(&f.fs, ino, a);
    let st = slots.stats();
    assert!(st.held >= 1, "handle b is open: the slot stays: {st}");
    assert_eq!(read_at(&f.fs, ino, b, 1024, 1024).unwrap(), data[1024..2048]);
    let after = slots.stats();
    assert!(after.hits > st.hits && after.misses == st.misses, "b reads from the slot: {st} -> {after}");
    close(&f.fs, ino, b);
    let st = slots.stats();
    assert_eq!((st.held, st.held_bytes), (0, 0), "the last close frees the slot: {st}");
    f.stop();
    w.stop();
}

fn third_commit_swap(w: &Started, f: &Started) {
    write_file(&w.fs, "c", b"third");
    commit(w);
    assert!(poll(f));
    assert!(sees(&f.fs, "c"));
}

/// The hold of a directory handle: a listing that started on one commit goes on
/// with that commit, and the view ends with the handle.
#[test]
fn a_directory_handle_keeps_its_commit() {
    let _dog = common::watchdog("a_directory_handle_keeps_its_commit", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let (dir, store) = seeded_on(&app);
    let w = writer_on(&app, &store, &dir.path().join("local-w"));
    first_commit(&w);
    let f = follower_on(&app, &store, 60);
    let dh = f.fs.alloc_dir_handle();
    second_commit(&w);
    assert!(poll(&f));
    let mut seen = Vec::new();
    f.fs.readdir_handle(1, dh, 0, &mut |_, _, name, _| {
        seen.push(String::from_utf8_lossy(name).into_owned());
        std::ops::ControlFlow::Continue(())
    })
    .unwrap();
    assert!(seen.contains(&"a".to_owned()) && !seen.contains(&"b".to_owned()), "the listing of the first commit: {seen:?}");
    assert_eq!(live_views(&f), 2);
    f.fs.release_dir_handle(dh);
    clock.advance_until(POLL, Duration::from_secs(5), || live_views(&f) == 1);
    // A directory handle that is not known lists the current commit.
    let mut seen = Vec::new();
    f.fs.readdir_handle(1, 987_654, 0, &mut |_, _, name, _| {
        seen.push(String::from_utf8_lossy(name).into_owned());
        std::ops::ControlFlow::Continue(())
    })
    .unwrap();
    assert!(seen.contains(&"b".to_owned()), "{seen:?}");
    f.fs.release_dir_handle(987_654);
    f.stop();
    w.stop();
}

/// The renew thread renews the hold of every live view: the collector, which
/// frees what no branch head reaches and no live hold keeps, keeps the first
/// commit while a handle reads it, after more than `expire` passed.
#[test]
fn the_hold_of_each_live_view_is_renewed() {
    let _dog = common::watchdog("the_hold_of_each_live_view_is_renewed", LIMIT);
    let clock = ManualClock::new();
    let app = common::manual_app(Arc::clone(&clock), times(RENEW));
    let (dir, store) = seeded_on(&app);
    let w = quick_writer(&clock, &store, &dir.path().join("local-w"));
    write_file(&w.fs, "big", &big_v1());
    commit(&w);
    let f = follower_with(&clock, &store, 60, times(RENEW), LeaseSetup::default());
    let (ino, fh) = open_read(&f.fs, "big");
    assert!(matches!(handlers::handle_unlink(&w.fs, 1, "big"), handlers::EmptyResult::Ok));
    write_file(&w.fs, "other", &big_v2());
    commit(&w);
    assert!(poll(&f));
    // The writer is not needed any more. Its stop now spares the renewals of
    // its lease (one store write each) in the move of the clock below.
    w.stop();
    // The same collector sees the holds before and after `expire * 3`: they
    // renewed in between, so no round ends them.
    let es = collector_store(&app, &store);
    assert_eq!(collect_round(&clock, &es).expired, 0);
    clock.advance(EXPIRE * 3);

    let done = collect_round(&clock, &es);
    assert_eq!((done.expired, done.packs), (0, 0), "both holds are alive, so nothing is freed: {done:?}");
    assert_eq!(read_at(&f.fs, ino, fh, 200_000, 4096).unwrap(), big_v1()[200_000..204_096], "the collector kept the commit that the handle reads");
    close(&f.fs, ino, fh);
    f.stop();
}

/// The engine store of a collector through `app` (an `App` on the clock of
/// the test with the lease times `times(RENEW)`). One value of it is one
/// collector process: it keeps what it saw of the holds from one round to the
/// next.
fn collector_store(app: &slicefs::App, store: &Path) -> storage_engine::Store {
    slicefs_cli::open::collector_store(app, store).unwrap()
}

/// One round of the engine collector with no grace on `es`; `clock` moves
/// while the round waits on it.
fn collect_round(clock: &ManualClock, es: &storage_engine::Store) -> storage_engine::Collected {
    let collect = storage_engine::CollectOptions { grace: Duration::ZERO, ..storage_engine::CollectOptions::default() };
    clock.drive(POLL, LIMIT, || storage_engine::collect(es, &metadata::refs::SliceRefs, &collect).unwrap())
}

/// A hold that was lost (the collector saw no renew and freed the commit)
/// reads as an I/O error, never as damaged data: the error is `Io` at the
/// front and EIO at the handle, and the bytes that were freed are never given.
#[test]
fn a_lost_hold_reads_as_io_not_corrupt() {
    let _dog = common::watchdog("a_lost_hold_reads_as_io_not_corrupt", LIMIT);
    let clock = ManualClock::new();
    let app = common::manual_app(Arc::clone(&clock), times(RENEW));
    let (dir, store) = seeded_on(&app);
    let w = quick_writer(&clock, &store, &dir.path().join("local-w"));
    write_file(&w.fs, "big", &big_v1());
    commit(&w);
    // E4 of Phase 61: the mount of the new branch made a first commit with an
    // empty root directory at its start, and the commit above made the nodes
    // of that commit garbage. This round frees them, so the rounds below see
    // only the hold.
    let es = collector_store(&app, &store);
    collect_round(&clock, &es);
    // The renew of this mount is far away: its holds are not renewed in the
    // test. A hold renews at most each third of `expire` (`hold_renew_every`),
    // so this mount gets a long `expire`; the collector of the test has its own
    // short `expire` (`collector_store`) and ends a hold that did not change.
    let f = follower_with(&clock, &store, 60, common::short_lease(Duration::from_secs(3600), POLL, Duration::from_secs(3600)), LeaseSetup::default());
    // The handle reads nothing yet: the front of the follower keeps the pack
    // files that it read open (a deleted file that is open stays readable), so
    // a read through it would not meet the freed pack.
    let (ino, fh) = open_read(&f.fs, "big");
    let key = {
        let view = f.fs.following().unwrap().current();
        view.fs().meta().get_manifest(ino).unwrap()[0]
    };

    assert!(matches!(handlers::handle_unlink(&w.fs, 1, "big"), handlers::EmptyResult::Ok));
    write_file(&w.fs, "other", &big_v2());
    commit(&w);
    assert!(poll(&f));
    // The writer is not needed any more. Its stop now spares the renewals of
    // its lease (one store write each) in the move of the clock below.
    w.stop();
    // The collector sees the hold, which nobody renews, in a first round; a
    // round never waits for a hold. After `expire` without a change, a later
    // round of the same collector ends the hold and frees the commit.
    let first = collect_round(&clock, &es);
    assert_eq!((first.expired, first.packs), (0, 0), "the first sight of a hold ends nothing: {first:?}");
    clock.advance(EXPIRE * 3);
    let done = collect_round(&clock, &es);
    assert!(done.expired >= 1 && done.packs >= 1, "the collector freed the commit that nobody held: {done:?}");

    // The handle reads an offset that it never read. The front of the follower
    // keeps the pack files that it opened for the tables open (a deleted file
    // that is open stays readable), so the read gives the bytes of the commit;
    // a front that has no such file open (another process, a backend with no
    // files) gives EIO. It never gives other bytes, and never "damaged data":
    // the typed error is tested on the front (`front_parity`, a lost hold
    // reads as `Io`).
    match read_at(&f.fs, ino, fh, 200_000, 4096) {
        Ok(bytes) => assert_eq!(bytes, big_v1()[200_000..204_096], "the bytes of the commit, never other bytes"),
        Err(e) => assert_eq!(e, libc::EIO),
    }
    // A reader that opens the file again on the old view meets the same rule.
    let old_view = f.fs.following().unwrap().views().into_iter().find(|v| v.mark() != f.fs.following().unwrap().current_mark()).expect("the first view is alive");
    // All users of the store in this process share one cache of open pack
    // files, and the collector of this test removed the packs through it, so
    // the open of the manifest can meet the freed pack too.
    match slicefs_cli::content::Reader::open(old_view.front(), &key) {
        Ok(mut r) => match r.read(old_view.front(), 250_000, 4096) {
            Ok(bytes) => assert_eq!(bytes, big_v1()[250_000..254_096]),
            Err(e) => assert!(!e.to_string().contains("damaged"), "a lost hold must be an I/O error, got: {e}"),
        },
        Err(e) => assert!(!e.to_string().contains("damaged"), "a lost hold must be an I/O error, got: {e}"),
    }
    drop(old_view);
    // The mount shows the new commit still.
    assert_eq!(read_all(&f.fs, "other").unwrap(), big_v2());
    close(&f.fs, ino, fh);
    f.stop();
}

/// A renew that finds the hold gone says so once, with the branch, and the
/// other views are renewed on.
#[test]
fn a_hold_that_was_lost_is_told_once() {
    let _dog = common::watchdog("a_hold_that_was_lost_is_told_once", LIMIT);
    let clock = ManualClock::new();
    let (dir, store) = seeded_on(&manual_app(&clock));
    let w = quick_writer(&clock, &store, &dir.path().join("local-w"));
    first_commit(&w);
    let before = leases(&store);
    let (lines, lease) = sink_of();
    let f = follower_with(&clock, &store, 60, times(RENEW), lease);
    let ours: Vec<String> = leases(&store).into_iter().filter(|n| !before.contains(n)).collect();
    assert_eq!(ours.len(), 1, "the follower has one hold");
    std::fs::remove_file(store.join("lease").join(&ours[0])).unwrap();
    // The renew thread tells it.
    clock.advance_until(RENEW, Duration::from_secs(5), || lines.lock().unwrap().iter().any(|l| l.contains("lost")));
    clock.advance(RENEW * 5);
    let lost: Vec<String> = lines.lock().unwrap().iter().filter(|l| l.contains("lost")).cloned().collect();
    assert_eq!(lost.len(), 1, "once: {lost:?}");
    assert!(lost[0].contains(&format!("the hold on {BRANCH} is lost")), "{lost:?}");
    assert!(f.fs.following().unwrap().current().is_lost());
    // Reads of data that nobody freed go on.
    assert_eq!(read_all(&f.fs, "a").as_deref(), Some(&b"version one"[..]));
    f.stop();
    w.stop();
}

/// The entry and attribute time of a following mount is at most its poll
/// interval; a mount that does not follow has the plain time.
#[test]
fn ttl_is_at_most_the_interval() {
    let _dog = common::watchdog("ttl_is_at_most_the_interval", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let (dir, store) = seeded_on(&app);
    let w = writer_on(&app, &store, &dir.path().join("local-w"));
    first_commit(&w);
    assert_eq!(w.fs.ttl(), Duration::from_secs(1), "a writable mount");
    assert!(!w.fs.is_following() && w.fs.following().is_none());
    for secs in [1, 5, 600] {
        let f = follower_on(&app, &store, secs);
        assert!(f.fs.ttl() <= Duration::from_secs(secs) && f.fs.ttl() > Duration::ZERO, "{secs}: {:?}", f.fs.ttl());
        f.stop();
    }
    // Interval 0: no follower thread, the commit that was opened for ever, the plain time.
    let f = follower_on(&app, &store, 0);
    assert!(f.follower().is_none() && !f.fs.is_following());
    assert_eq!(f.fs.ttl(), Duration::from_secs(1));
    second_commit(&w);
    clock.advance(Duration::from_millis(1500));
    assert!(!sees(&f.fs, "b"), "no poll: the mount shows the commit that it opened");
    assert_eq!(read_all(&f.fs, "a").as_deref(), Some(&b"version one"[..]));
    f.stop();
    // The default interval is 10 s.
    let f = start(&app, &store, &follower_args(None), None).unwrap();
    assert_eq!(f.fs.following().unwrap().interval(), Duration::from_secs(10));
    assert_eq!(f.fs.ttl(), Duration::from_secs(1));
    f.stop();
    w.stop();
}

/// The read paths of the mount that are not file bytes show the current commit:
/// `statfs` counts its inodes.
#[test]
fn statfs_counts_the_current_commit() {
    let (dir, store) = seeded();
    let w = writer(&store, &dir.path().join("local-w"));
    first_commit(&w);
    let f = follower(&store, 60);
    let files = |f: &Started| match handlers::handle_statfs(&f.fs) {
        handlers::StatfsResult::Ok(_, _, _, files, _, _) => files,
    };
    let before = files(&f);
    second_commit(&w);
    assert!(poll(&f));
    assert_eq!(files(&f), before + 1, "the new commit has one more inode (`b`)");
    f.stop();
    w.stop();
}

/// A poll that sees no new commit does nothing; a branch that has no commit
/// now (deleted) keeps the last commit and says so once.
#[test]
fn a_deleted_branch_keeps_the_last_commit_and_is_told_once() {
    let app = common::app_with(times(RENEW));
    let (dir, store) = seeded();
    // A branch with no writer: a clone of the branch that the seed made.
    let src = common::branch();
    let root = |sub: &str, extra: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(["root", sub]).arg(&store).args(extra).output().unwrap()
    };
    let out = root("clone", &[&src, "--name", "c1"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let (lines, lease) = sink_of();
    let f = start(&app, &store, &StartArgs { branch: Some("c1".into()), read_only: true, follow_interval_secs: Some(60), lease, ..StartArgs::default() }, None).unwrap();
    assert!(!poll(&f), "no new commit");
    assert!(sees(&f.fs, "seed.txt"));
    let out = root("delete", &["c1"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!poll(&f));
    assert!(!poll(&f));
    let told: Vec<String> = lines.lock().unwrap().iter().filter(|l| l.contains("no commit now")).cloned().collect();
    assert_eq!(told.len(), 1, "one line for two polls: {:?}", lines.lock().unwrap());
    assert_eq!(read_all(&f.fs, "seed.txt").as_deref(), Some(&b"seed"[..]), "the last commit stays");
    f.stop();
    drop(dir);
}

/// A read-only mount of a branch that has no commit is refused with a message
/// that names the branch; a failed start leaves no hold and no thread.
#[test]
fn a_branch_with_no_commit_is_refused() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let before = leases(&store);
    let err = match start(&app, &store, &follower_args(Some(1)), None) {
        Ok(s) => {
            s.stop();
            panic!("a branch that is not in the store has no commit to show");
        }
        Err(e) => e.to_string(),
    };
    assert!(err.contains(BRANCH) && err.contains("no commit"), "{err}");
    assert_eq!(leases(&store), before, "no hold is left");
}

/// The options that do not fit are refused before the store is read.
#[test]
fn the_options_that_do_not_fit_are_refused() {
    let app = common::app(None);
    let (_dir, store) = seeded();
    let refused = |args: StartArgs, words: &[&str]| {
        let err = match start(&app, &store, &args, None) {
            Ok(s) => {
                s.stop();
                panic!("must be refused");
            }
            Err(e) => e.to_string(),
        };
        for w in words {
            assert!(err.contains(w), "{err} must say {w}");
        }
    };
    refused(StartArgs { follow_interval_secs: Some(5), ..StartArgs::default() }, &["--follow-interval needs --read-only"]);
    refused(StartArgs { follow_interval_secs: Some(0), branch: Some(BRANCH.into()), ..StartArgs::default() }, &["--follow-interval needs --read-only"]);
    for args in [
        StartArgs { read_only: true, root: Some("x".into()), ..StartArgs::default() },
        StartArgs { read_only: true, commit: Some("x".into()), ..StartArgs::default() },
        StartArgs { read_only: true, temp: true, ..StartArgs::default() },
        StartArgs { read_only: true, force_takeover: true, ..StartArgs::default() },
    ] {
        refused(args, &["--read-only", "--root, --commit, --temp or --force-takeover"]);
    }
    // A read-only mount of this host's branch (no --branch): the seed made it.
    let s = start(&app, &store, &StartArgs { read_only: true, follow_interval_secs: Some(0), ..StartArgs::default() }, None).unwrap();
    assert!(sees(&s.fs, "seed.txt"));
    s.stop();
}

/// A follower takes no `ctl/` lock: a writer and two followers run on one
/// store on one machine, and each stops with no trace.
#[test]
fn a_follower_runs_beside_a_writer_and_another_follower() {
    let (dir, store) = seeded();
    let w = writer(&store, &dir.path().join("local-w"));
    first_commit(&w);
    let f1 = follower(&store, 60);
    let f2 = follower(&store, 60);
    assert_eq!(read_all(&f1.fs, "a"), read_all(&f2.fs, "a"));
    // A write to a follower is refused, and its own journal does not exist.
    assert!(matches!(handlers::handle_mkdir(&f1.fs, 1, "d", 0o755, 0o022, 501, 20), handlers::EntryResult::Error(e) if e == libc::EROFS));
    assert!(f1.config.mount_options.contains(&fuser::MountOption::RO));
    f1.stop();
    f2.stop();
    w.stop();
}

/// WR-06 of the Phase 41 review: each open handle keeps the view of the commit
/// that it was opened on, but at most `MAX_VIEWS` views live. Then a poll keeps
/// the current commit and says so once (no reader is opened), and the mount
/// moves on when a handle of an older commit closes.
#[test]
fn the_live_views_stay_at_most_max_views() {
    use slicefs_cli::follow::MAX_VIEWS;
    let _dog = common::watchdog("the_live_views_stay_at_most_max_views", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let (dir, store) = seeded_on(&app);
    let w = writer_on(&app, &store, &dir.path().join("local-w"));
    first_commit(&w);
    let (lines, lease) = sink_of();
    let f = follower_with(&clock, &store, 60, times(RENEW), lease);
    let first = open_read(&f.fs, "a");
    let mut handles = Vec::new();
    for i in 0..MAX_VIEWS + 2 {
        write_file(&w.fs, &format!("n{i}"), b"new");
        commit(&w);
        let moved = poll(&f);
        assert_eq!(moved, i + 1 < MAX_VIEWS, "poll {i}: {:?}", lines.lock().unwrap());
        assert!(live_views(&f) <= MAX_VIEWS, "poll {i}: {} views", live_views(&f));
        // A handle on the commit that is shown now keeps it.
        handles.push(open_read(&f.fs, "a"));
    }
    assert_eq!(live_views(&f), MAX_VIEWS);
    let told = |lines: &std::sync::Mutex<Vec<String>>| lines.lock().unwrap().iter().filter(|l| l.contains("keeps the last commit that it has until")).count();
    assert_eq!(told(&lines), 1, "one note for the polls at the limit: {:?}", lines.lock().unwrap());
    assert!(!sees(&f.fs, &format!("n{}", MAX_VIEWS + 1)), "the mount keeps the commit that it shows");

    // The handle of the first commit closes: its view ends, and the next poll
    // moves on to the last commit.
    close(&f.fs, first.0, first.1);
    // The view of the first commit ends with its handle.
    clock.advance_until(POLL, Duration::from_secs(5), || live_views(&f) < MAX_VIEWS);
    assert!(poll(&f));
    assert!(sees(&f.fs, &format!("n{}", MAX_VIEWS + 1)));
    assert!(live_views(&f) <= MAX_VIEWS);
    for (ino, fh) in handles {
        close(&f.fs, ino, fh);
    }
    f.stop();
    w.stop();
}

/// `hits + misses` of the part `part` (for example `decompress`) of a
/// `pools:` line.
fn pool_uses(line: &str, part: &str) -> u64 {
    let at = line.find(&format!(" {part} hits=")).unwrap_or_else(|| panic!("no {part} part: {line}"));
    let mut words = line[at + part.len() + 2..].split(' ');
    let mut num = |key: &str| words.next().and_then(|w| w.strip_prefix(key)).and_then(|n| n.parse::<u64>().ok()).unwrap_or_else(|| panic!("no {key} in {line}"));
    num("hits=") + num("misses=")
}

/// The unmount `pools:` line of a following mount counts the reads of its
/// views (plan 55-04): the file system of the mount itself has no data (a
/// placeholder store), and every view opens its store through the same `App`,
/// so the line of the current view has the counters of all of them.
#[test]
fn the_pools_line_of_a_follower_counts_the_reads_of_its_views() {
    let (dir, store) = seeded();
    let w = writer(&store, &dir.path().join("local-w"));
    // Text that zstd compresses, so a read decodes it with a pooled context.
    let text = b"the pools line of a following mount ".repeat(10_000);
    write_file(&w.fs, "t", &text);
    commit(&w);
    let f = follower(&store, 60);
    let before = pool_uses(&f.fs.pools_line(), "decompress");
    let (ino, fh) = open_read(&f.fs, "t");
    let mut got = Vec::new();
    while got.len() < text.len() {
        got.extend(read_at(&f.fs, ino, fh, got.len() as u64, 131_072).unwrap());
    }
    close(&f.fs, ino, fh);
    assert!(got == text, "the bytes read back");
    let line = f.fs.pools_line();
    assert!(pool_uses(&line, "decompress") > before, "the reads of the view are counted: {line}");
    assert!(line.contains(" slots hits="), "{line}");
    f.stop();
    w.stop();
}

/// Owner answer Q1 of Phase 71: an open on the view of a follower whose
/// read of the inode is busy gives EIO, not ENOENT. Only a gone inode is
/// ENOENT. The next open, with reads that work, opens the file.
#[test]
fn an_open_on_a_view_whose_inode_read_is_busy_is_eio_not_enoent() {
    let _dog = common::watchdog("an_open_on_a_view_whose_inode_read_is_busy_is_eio_not_enoent", LIMIT);
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let (dir, store) = seeded_on(&app);
    let w = writer_on(&app, &store, &dir.path().join("local-w"));
    first_commit(&w);
    let f = follower_on(&app, &store, 1);
    let ino = lookup(&f.fs, "a").expect("the file of the first commit");
    let view = f.fs.following().expect("a follower").current();
    view.fs().meta().test_busy_inode_reads(ino, 1);
    let got = handlers::handle_open(&f.fs, ino, libc::O_RDONLY);
    assert!(matches!(got, handlers::OpenResult::Error(e) if e == libc::EIO), "a busy read of the inode gave {got:?}");
    assert!(matches!(handlers::handle_open(&f.fs, ino, libc::O_RDONLY), handlers::OpenResult::Ok(..)), "the next open");
    f.stop();
    w.stop();
}
