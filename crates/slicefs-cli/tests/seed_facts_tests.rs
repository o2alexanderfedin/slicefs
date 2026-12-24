//! The seed keeps the facts of the source tree (D-4 of 49-OWNER-DECISIONS):
//! it never follows a symlink below the source root, it stores hard links
//! as links, directory mtimes, raw (non-UTF-8) names, FIFOs and devices, and
//! it skips sockets with a note. The walk holds bounded RAM: a huge
//! directory is sorted in scratch files, and the hard-link map spills.

pub mod common;

use std::ffi::OsStr;
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use metadata::store::DictMetadataStore;
use slicefs_cli::seed;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeId, MetadataStore};
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(300);

const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;

/// The name of the tag that each seed of these tests makes.
const TAG: &str = "t";

/// The tree of the tag [`TAG`] in `store`, and the root key of the tree
/// (equal trees have equal root keys).
fn stored(app: &slicefs::App, store: &Path) -> (DictMetadataStore, slicefs_cli::content::Content, ObjectKey) {
    let (io, commit) = slicefs_cli::open::store_io_read_tag(app, store, TAG, false).expect("the tag opens");
    let cs = Arc::clone(io.store());
    let head = metadata::commit::read_head(&cs, &commit).expect("the head commit reads");
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &head.root).expect("the tree loads");
    (meta, cs, head.root)
}

/// Seed `src` into the new store `store` (the tag [`TAG`]).
fn seed_new(app: &slicefs::App, store: &Path, src: &Path) {
    seed_opts(app, store, src, &seed::SeedOptions::default());
}

/// The inode at the name bytes `path` (parts split at '/') below the root.
fn ino_at(meta: &DictMetadataStore, path: &[u8]) -> InodeId {
    let mut ino = 1;
    for part in path.split(|b| *b == b'/') {
        ino = meta.lookup_name(ino, part).unwrap_or_else(|e| panic!("{}: {e}", String::from_utf8_lossy(path)));
    }
    ino
}

/// The content of the inode `ino` (its one content key).
fn content_of(meta: &DictMetadataStore, cs: &slicefs_cli::content::Content, ino: InodeId) -> Vec<u8> {
    let manifest = meta.get_manifest(ino).expect("a manifest");
    assert_eq!(manifest.len(), 1, "one content key");
    slicefs_cli::content::get_all(cs, &manifest[0]).expect("the content reads")
}

/// The counts of a stored tree: (regular files, directories, other names),
/// each name counted once (no `.` and `..`). A recursive walk: the test trees
/// are small and shallow.
fn counts(meta: &DictMetadataStore, dir: InodeId) -> (u64, u64, u64) {
    let mut children = Vec::new();
    meta.for_each_dir_entry_after_name(dir, None, &mut |name, ino, _| {
        if name != b"." && name != b".." {
            children.push(ino);
        }
        ControlFlow::Continue(())
    })
    .expect("the listing works");
    let mut out = (0, 0, 0);
    for ino in children {
        let mode = meta.get_inode(ino).unwrap().mode & S_IFMT;
        match mode {
            S_IFREG => out.0 += 1,
            S_IFDIR => {
                out.1 += 1;
                let (f, d, o) = counts(meta, ino);
                out = (out.0 + f, out.1 + d, out.2 + o);
            }
            _ => out.2 += 1,
        }
    }
    out
}

/// Make a file named by the raw bytes `name` in `dir`. `false` when the
/// volume refuses a name that is not UTF-8 (APFS does: EILSEQ); the caller
/// then names the volume and leaves that case to the Linux run.
fn make_raw_name(dir: &Path, name: &[u8], data: &[u8]) -> bool {
    match std::fs::write(dir.join(OsStr::from_bytes(name)), data) {
        Ok(()) => true,
        Err(e) if e.raw_os_error() == Some(libc::EILSEQ) => {
            eprintln!(
                "NOTE: the volume of {} refuses the non-UTF-8 name {:?} ({e}); the raw-name case runs on Linux (scripts/docker-linux-test/run.sh seed-root)",
                dir.display(),
                String::from_utf8_lossy(name)
            );
            false
        }
        Err(e) => panic!("make {:?}: {e}", String::from_utf8_lossy(name)),
    }
}

/// Run the system tool `tool` with `args`, then `path`, then `tail` (no
/// libc call in the test). It must succeed.
fn run_tool(tool: &str, args: &[&str], path: &Path, tail: &[&str]) {
    let out = std::process::Command::new(tool).args(args).arg(path).args(tail).output().unwrap_or_else(|e| panic!("{tool}: {e}"));
    assert!(out.status.success(), "{tool} {}: {}", path.display(), String::from_utf8_lossy(&out.stderr));
}

/// Set the mtime of `path` (a file or a directory) to `secs` after the epoch.
fn set_mtime(path: &Path, secs: u64) {
    let f = std::fs::File::open(path).unwrap();
    f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
}

/// The source of the tracer test, in `dir/src`, and the folder `dir/outside`
/// (3 files) that its symlink `link` names. Returns (source, raw name made).
fn tracer_source(dir: &Path) -> (PathBuf, bool) {
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    for n in ["x", "y", "z"] {
        std::fs::write(outside.join(n), format!("outside {n}")).unwrap();
    }
    let src = dir.join("src");
    std::fs::create_dir_all(src.join("dir")).unwrap();
    std::os::unix::fs::symlink("../outside", src.join("link")).unwrap();
    std::fs::write(src.join("dir/a.txt"), b"in dir a").unwrap();
    std::fs::write(src.join("dir/b.txt"), b"in dir b").unwrap();
    let raw = make_raw_name(&src, b"caf\xe9", b"a raw name");
    // After the files of `dir` are made: their links changed its mtime.
    set_mtime(&src.join("dir"), 1_000_000_000);
    (src, raw)
}

#[test]
fn a_seed_keeps_symlinks_links_mtimes_and_raw_names() {
    let _dog = common::watchdog("a_seed_keeps_symlinks_links_mtimes_and_raw_names", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let (src, raw) = tracer_source(dir.path());
    let store = dir.path().join("store");
    seed_new(&app, &store, &src);
    let (meta, cs, root) = stored(&app, &store);

    // The symlink is a symlink with its target bytes; nothing of `outside`.
    let link = meta.get_inode(ino_at(&meta, b"link")).unwrap();
    assert_eq!(link.mode, S_IFLNK | 0o777, "the link is stored as a symlink: mode {:o}", link.mode);
    assert_eq!(link.size, b"../outside".len() as u64);
    assert_eq!(content_of(&meta, &cs, link.ino), b"../outside");
    let files = if raw { 3 } else { 2 };
    assert_eq!(counts(&meta, 1), (files, 1, 1), "(files, dirs, others): no file of the folder outside the source");

    // The directory mtime.
    let d = meta.get_inode(ino_at(&meta, b"dir")).unwrap();
    assert_eq!((d.mtime_sec, d.mtime_nsec), (1_000_000_000, 0), "the mtime of dir");
    assert_eq!(content_of(&meta, &cs, ino_at(&meta, b"dir/a.txt")), b"in dir a");

    // The raw name, as its bytes.
    if raw {
        let f = meta.lookup_name(1, b"caf\xe9").expect("the raw name is stored as its bytes");
        assert_eq!(content_of(&meta, &cs, f), b"a raw name");
        assert!(meta.lookup_name(1, "caf\u{fffd}".as_bytes()).is_err(), "no lossy name");
    }

    // A second seed of the same tree gives the same root.
    let store2 = dir.path().join("store2");
    seed_new(&app, &store2, &src);
    assert_eq!(stored(&app, &store2).2, root, "two seeds of one tree give one root ID");
}

const S_IFIFO: u32 = 0o010_000;

/// Make the new store `store` (`store create`) and seed `src` into it with
/// `opts`, as the tag [`TAG`].
fn seed_opts(app: &slicefs::App, store: &Path, src: &Path, opts: &seed::SeedOptions) -> seed::SeedStats {
    slicefs_cli::store_create::create(app, store, &slicefs_cli::store_create::Request::default()).expect("store create works");
    seed::run_seed_opts(app, store, src, &seed::SeedOptions { name: TAG.to_owned(), ..opts.clone() }).expect("the seed works")
}

/// The children of the directory `dir` (no `.` and `..`), in name order.
fn children(meta: &DictMetadataStore, dir: InodeId) -> Vec<(Vec<u8>, InodeId)> {
    let mut out = Vec::new();
    meta.for_each_dir_entry_after_name(dir, None, &mut |name, ino, _| {
        if name != b"." && name != b".." {
            out.push((name.to_vec(), ino));
        }
        ControlFlow::Continue(())
    })
    .expect("the listing works");
    out
}

#[test]
fn hard_links_stay_links() {
    let _dog = common::watchdog("hard_links_stay_links", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    for d in ["a", "b", "c"] {
        std::fs::create_dir_all(src.join(d)).unwrap();
    }
    std::fs::write(src.join("a/f"), b"three names").unwrap();
    std::fs::hard_link(src.join("a/f"), src.join("a/g")).unwrap();
    std::fs::hard_link(src.join("a/f"), src.join("b/h")).unwrap();
    std::fs::write(src.join("c/p"), b"two names").unwrap();
    std::fs::hard_link(src.join("c/p"), src.join("c/q")).unwrap();
    let store = dir.path().join("store");
    let stats = seed_opts(&app, &store, &src, &seed::SeedOptions::default());
    let (meta, cs, _) = stored(&app, &store);

    let f = ino_at(&meta, b"a/f");
    assert_eq!((ino_at(&meta, b"a/g"), ino_at(&meta, b"b/h")), (f, f), "one inode for the three names");
    assert_eq!(meta.get_inode(f).unwrap().nlinks, 3);
    assert_eq!(content_of(&meta, &cs, f), b"three names", "one content key");
    let p = ino_at(&meta, b"c/p");
    assert_eq!(ino_at(&meta, b"c/q"), p, "two names in one directory");
    assert_eq!(meta.get_inode(p).unwrap().nlinks, 2);
    assert_ne!(f, p);
    assert_eq!((stats.files, stats.hard_links), (2, 3), "2 inodes stored, 3 further names");
}

#[test]
fn hard_links_past_the_budget() {
    let _dog = common::watchdog("hard_links_past_the_budget", LIMIT);
    const N: usize = 5_000;
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("a")).unwrap();
    std::fs::create_dir_all(src.join("b")).unwrap();
    for i in 0..N {
        let f = src.join(format!("a/f{i:05}"));
        std::fs::write(&f, i.to_string()).unwrap();
        std::fs::hard_link(&f, src.join(format!("b/g{i:05}"))).unwrap();
    }
    let store = dir.path().join("store");
    // A map of 16 records of (dev, ino) to the stored inode in RAM.
    let opts = seed::SeedOptions { scratch: Some(dir.path().join("scratch")), link_budget: Some(16 * 24), ..seed::SeedOptions::default() };
    let stats = seed_opts(&app, &store, &src, &opts);
    assert!(stats.links.spills > 0, "the map spilled: {:?}", stats.links);
    assert!(stats.links.ram_high_water <= 16 * 24, "{:?}", stats.links);
    assert_eq!((stats.files, stats.hard_links), (N as u64, N as u64));

    let (meta, _, _) = stored(&app, &store);
    let (a, b) = (ino_at(&meta, b"a"), ino_at(&meta, b"b"));
    let (fa, fb) = (children(&meta, a), children(&meta, b));
    assert_eq!((fa.len(), fb.len()), (N, N));
    let mut inos = std::collections::BTreeSet::new();
    for ((_, x), (_, y)) in fa.iter().zip(&fb) {
        assert_eq!(x, y, "f and g of one index are one inode");
        assert_eq!(meta.get_inode(*x).unwrap().nlinks, 2);
        inos.insert(*x);
    }
    assert_eq!(inos.len(), N, "5,000 inodes");
}

#[test]
fn fifos_are_stored_and_sockets_skipped() {
    let _dog = common::watchdog("fifos_are_stored_and_sockets_skipped", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("f"), b"a file").unwrap();
    let fifo = src.join("fifo");
    run_tool("mkfifo", &["-m", "640"], &fifo, &[]);
    let perms = std::os::unix::fs::PermissionsExt::mode(&std::fs::symlink_metadata(&fifo).unwrap().permissions()) & 0o7777;
    let _sock = std::os::unix::net::UnixListener::bind(src.join("sock")).unwrap();
    let store = dir.path().join("store");

    let slicefs = || std::process::Command::new(env!("CARGO_BIN_EXE_slicefs"));
    let made = slicefs().args(["store", "create"]).arg(&store).output().unwrap();
    assert!(made.status.success(), "store create works: {}", String::from_utf8_lossy(&made.stderr));
    let out = slicefs().args(["seed", "--name", TAG]).arg(&store).arg(&src).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "the seed works: {stderr}");
    assert!(stderr.lines().any(|l| l.contains("skipped 1 socket")), "the note of the socket: {stderr}");

    let (meta, _, _) = stored(&app, &store);
    let m = meta.get_inode(ino_at(&meta, b"fifo")).unwrap();
    assert_eq!(m.mode, S_IFIFO | perms, "the FIFO: mode {:o}", m.mode);
    assert_eq!((m.size, m.nlinks), (0, 1));
    assert!(meta.get_manifest(m.ino).map_or(true, |k| k.is_empty()), "a FIFO has no content");
    assert!(meta.lookup_name(1, b"sock").is_err(), "the socket is skipped");
    assert_eq!(counts(&meta, 1), (1, 0, 1), "(files, dirs, others): nothing else changes");
}

#[test]
fn a_huge_directory_is_sorted_in_scratch() {
    let _dog = common::watchdog("a_huge_directory_is_sorted_in_scratch", LIMIT);
    const N: usize = 5_000;
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    // Names in no sorted order of their making; names that are prefixes of
    // others.
    for i in (0..N).rev() {
        std::fs::write(src.join(format!("n{}", i * 7919 % N)), b"").unwrap();
    }
    std::fs::write(src.join("n"), b"a prefix of each name").unwrap();
    let small = seed::SeedOptions { scratch: Some(dir.path().join("scratch")), name_budget: Some(100), ..seed::SeedOptions::default() };
    let stats = seed_opts(&app, &dir.path().join("small"), &src, &small);
    assert!(stats.name_spills >= 1, "the listing is sorted in scratch files: {stats:?}");
    assert!(stats.names_in_ram_high_water <= 100, "names in RAM: {stats:?}");
    let big = seed_opts(&app, &dir.path().join("big"), &src, &seed::SeedOptions::default());
    assert_eq!(big.name_spills, 0);
    assert!(big.names_in_ram_high_water > N, "{big:?}");

    let (root_small, root_big) = (stored(&app, &dir.path().join("small")).2, stored(&app, &dir.path().join("big")).2);
    assert_eq!(root_small, root_big, "the visit order is by name bytes, so the root ID does not depend on the budget");
    let (meta, _, _) = stored(&app, &dir.path().join("small"));
    let names: Vec<Vec<u8>> = children(&meta, 1).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names.len(), N + 1);
    assert_eq!(meta.get_inode(ino_at(&meta, b"n")).unwrap().ino, 2, "the first name in byte order is the first inode");
}

const S_IFCHR: u32 = 0o020_000;
const S_IFBLK: u32 = 0o060_000;

/// Devices follow the owner answer to Q-49-2: the stored `rdev` is the
/// Linux kernel `new_encode_dev` form of the major and minor numbers. Only
/// root can make a device: the test runs in the Linux Docker runs (as root,
/// the coverage run too); with no right to make a device it prints a skip
/// line.
#[test]
fn devices_are_stored_by_the_rdev_rule() {
    let _dog = common::watchdog("devices_are_stored_by_the_rdev_rule", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let probe = std::process::Command::new("mknod").arg(dir.path().join("probe")).args(["c", "1", "3"]).output().unwrap();
    if !probe.status.success() {
        println!("SKIP devices_are_stored_by_the_rdev_rule: mknod: {}", String::from_utf8_lossy(&probe.stderr).trim());
        return;
    }
    run_tool("mknod", &["-m", "644"], &src.join("char"), &["c", "1", "3"]);
    run_tool("mknod", &["-m", "640"], &src.join("block"), &["b", "7", "0"]);
    let store = dir.path().join("store");
    let stats = seed_opts(&app, &store, &src, &seed::SeedOptions::default());
    assert_eq!(stats.devices, 2, "{stats:?}");

    let (meta, _, _) = stored(&app, &store);
    let c = meta.get_inode(ino_at(&meta, b"char")).unwrap();
    assert_eq!((c.mode, c.rdev), (S_IFCHR | 0o644, 0x103), "char (1, 3): mode {:o} rdev {:#x}", c.mode, c.rdev);
    let b = meta.get_inode(ino_at(&meta, b"block")).unwrap();
    assert_eq!((b.mode, b.rdev), (S_IFBLK | 0o640, 0x700), "block (7, 0): mode {:o} rdev {:#x}", b.mode, b.rdev);
    assert_eq!(slicefs::tar::tree::rdev_numbers(c.rdev), (1, 3), "the tar walk reads the numbers back");
    assert_eq!(counts(&meta, 1), (0, 0, 2));
}

