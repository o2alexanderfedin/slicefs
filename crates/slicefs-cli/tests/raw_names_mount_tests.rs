//! The mount read path on raw byte names (plan 49-15, D-4 of phase 49:
//! a seed keeps a non-UTF-8 name as its bytes). A tag of a tree with raw
//! names is mounted in the test process (`slicefs_cli::mount::start`, no
//! kernel): lookup, the readdir pages with their resume cursor and readlink
//! work on the name bytes.
//!
//! The raw tree is made through the byte API of the metadata store of a
//! writable mount, not by a seed of a host folder: the macOS file system
//! refuses a name that is not UTF-8 (EILSEQ). The Linux FUSE check
//! `scripts/docker-linux-test/raw-names.sh` seeds a real raw source.

pub mod common;

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::Command;

use slicefs_cli::content;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::test_flow::create_seed_clone;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use tempfile::TempDir;

/// A file name that is not UTF-8 (Latin-1 `café`).
const RAW_FILE: &[u8] = b"caf\xe9";
/// A directory name that is not UTF-8.
const RAW_DIR: &[u8] = b"\xff\xfe";
/// A symlink target that is not UTF-8.
const RAW_TARGET: &[u8] = b"t\x80";

/// The content of the raw-named file.
const FILE_BYTES: &[u8] = b"bytes of the raw-named file";
/// The content of the file `in.txt` in the raw-named directory.
const INNER_BYTES: &[u8] = b"inside the raw directory";

/// A seeded store with one file, so the branch of this host exists.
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

/// The commit of the ref `sel` now.
fn commit_of(store: &Path, sel: &str) -> slicefs_traits::key::ObjectKey {
    let app = common::app(None);
    slicefs_cli::open::ref_map(&app, store).unwrap().resolve(sel, |_| true).unwrap_or_else(|e| panic!("{sel}: {e}")).commit_key()
}

/// `slicefs root clone <store> <source> --kind tag --name <name>`.
fn tag(store: &Path, source: &str, name: &str) {
    let out = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(["root".as_ref(), "clone".as_ref(), store.as_os_str(), source.as_ref(), "--name".as_ref(), name.as_ref(), "--kind".as_ref(), "tag".as_ref()] as [&std::ffi::OsStr; 8])
        .output()
        .expect("run slicefs");
    assert!(out.status.success(), "root clone failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// Create `name` in `parent` with `bytes`, through the request handlers.
fn write_file(fs: &SliceFsFilesystem, parent: u64, name: &str, bytes: &[u8]) -> u64 {
    let (ino, fh) = match handlers::handle_create(fs, parent, name, 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
    ino
}

/// A clean unmount: the final commit, then stop.
fn unmount(started: Started) {
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

/// Give the branch of this host a raw-named file, a raw-named directory
/// with `in.txt`, and the symlink `lnk` with a raw target, then tag it as
/// `raw`. The request handlers refuse a raw name, so the names and the
/// target are set through the byte API of the metadata store.
fn raw_tag(store: &Path) {
    let app = common::app(None);
    let before = commit_of(store, &common::branch());
    let started = start(&app, store, &StartArgs::default(), None).unwrap();
    let fs = &started.fs;
    let meta = fs.meta();

    let file = write_file(fs, 1, "tmp-file", FILE_BYTES);
    meta.link_name(1, RAW_FILE, file).unwrap();
    meta.unlink_name(1, b"tmp-file").unwrap();

    let dir_meta = InodeMeta {
        ino: 0,
        mode: 0o040_755,
        uid: 501,
        gid: 20,
        nlinks: 2,
        size: 0,
        mtime_sec: 1,
        mtime_nsec: 0,
        ctime_sec: 1,
        ctime_nsec: 0,
        rdev: 0,
        atime_sec: 0,
        atime_nsec: 0,
    };
    let dir = meta.create_directory_name(1, RAW_DIR, &dir_meta).unwrap();
    write_file(fs, dir, "in.txt", INNER_BYTES);

    let link = match handlers::handle_symlink(fs, 1, "lnk", "placeholder", 501, 20) {
        handlers::EntryResult::Ok(ino, _) => ino,
        _ => panic!("symlink lnk"),
    };
    let target = content::put_all(fs.content(), RAW_TARGET).unwrap();
    meta.set_manifest(link, &[target]).unwrap();
    meta.modify_inode(link, |m| m.size = RAW_TARGET.len() as u64).unwrap();

    unmount(started);
    assert_ne!(commit_of(store, &common::branch()), before, "the unmount committed the raw tree");
    tag(store, &common::branch(), "raw");
}

/// The bytes of the file `ino`, read through the request handlers.
fn read_all(fs: &SliceFsFilesystem, ino: u64) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..1_000 {
        match handlers::handle_read(fs, ino, out.len() as u64, 65_536) {
            handlers::DataResult::Ok(block) if block.is_empty() => return out,
            handlers::DataResult::Ok(block) => out.extend_from_slice(&block),
            handlers::DataResult::Error(e) => panic!("read {ino}: errno {e}"),
        }
    }
    panic!("read {ino}: no end after 1000 blocks");
}

/// The names of directory `ino` as the kernel reads them: replies of at
/// most `per_reply` entries, each next reply at the offset of the last
/// entry used (the resume cursor of the directory handle).
fn list_in_pages(fs: &SliceFsFilesystem, ino: u64, per_reply: usize) -> Vec<Vec<u8>> {
    let fh = fs.alloc_dir_handle();
    let mut names = Vec::new();
    let mut offset = 0;
    for _ in 0..1_000 {
        let mut got = 0;
        fs.readdir_handle(ino, fh, offset, &mut |_, _, name, next| {
            if got == per_reply {
                return ControlFlow::Break(());
            }
            got += 1;
            names.push(name.to_vec());
            offset = next;
            ControlFlow::Continue(())
        })
        .unwrap_or_else(|e| panic!("readdir of {ino} at offset {offset}: errno {e}"));
        if got == 0 {
            fs.release_dir_handle(fh);
            return names;
        }
    }
    panic!("readdir of {ino}: no end after 1000 replies");
}

/// Plan 49-15 task 1, tracer: a tag mount looks up, lists and reads raw
/// names, and reads a raw symlink target.
#[test]
fn a_mount_reads_raw_names() {
    let (_dir, store) = seeded();
    raw_tag(&store);
    let started = start(&common::app(None), &store, &StartArgs { root: Some("raw".into()), ..StartArgs::default() }, None).unwrap();
    let fs = &started.fs;
    assert!(fs.is_read_only());

    let (file, attr) = fs.lookup_bytes(1, RAW_FILE).unwrap_or_else(|e| panic!("lookup of the raw file: errno {e}"));
    assert_eq!(attr.size, FILE_BYTES.len() as u64);
    assert_eq!(read_all(fs, file), FILE_BYTES);
    assert!(matches!(handlers::handle_lookup(fs, 1, RAW_FILE), handlers::EntryResult::Ok(ino, _) if ino == file), "the lookup handler takes the name bytes");

    let (dir, _) = fs.lookup_bytes(1, RAW_DIR).unwrap_or_else(|e| panic!("lookup of the raw directory: errno {e}"));
    let (inner, _) = fs.lookup_bytes(dir, b"in.txt").unwrap();
    assert_eq!(read_all(fs, inner), INNER_BYTES);

    // T-49-34: the empty name is not found (no raw name maps to it).
    assert_eq!(fs.lookup_bytes(1, b"").err(), Some(libc::ENOENT));
    assert!(matches!(handlers::handle_lookup(fs, 1, b""), handlers::EntryResult::Error(e) if e == libc::ENOENT));

    let want: Vec<Vec<u8>> = vec![b".".to_vec(), b"..".to_vec(), b"a.txt".to_vec(), RAW_FILE.to_vec(), b"lnk".to_vec(), RAW_DIR.to_vec()];
    assert_eq!(list_in_pages(fs, 1, usize::MAX), want, "one reply: the names as bytes, in byte order");
    assert_eq!(list_in_pages(fs, 1, 1), want, "one entry a reply: each reply resumes after the name bytes of the last");
    assert_eq!(list_in_pages(fs, 1, 4), want, "a reply ends on the raw file name");

    let (link, _) = fs.lookup_bytes(1, b"lnk").unwrap();
    assert_eq!(fs.readlink_bytes(link).as_deref(), Ok(RAW_TARGET));
    assert!(matches!(handlers::handle_readlink(fs, link), handlers::DataResult::Ok(t) if t == RAW_TARGET));
    // The `String` form refuses a target that is not UTF-8.
    assert_eq!(fs.simulate_readlink(link).err(), Some(libc::EINVAL));

    unmount(started);
}

/// The raw-named directory of `big_raw_dir`.
const BIG_DIR: &[u8] = b"big\xff";

/// The name bytes of file `i` of `big_raw_dir` (not UTF-8).
fn big_name(i: usize) -> Vec<u8> {
    let mut name = format!("n{i:05}").into_bytes();
    name.push(0xe9);
    name
}

/// The content of file `i` of `big_raw_dir` (no two are the same).
fn big_content(i: usize) -> Vec<u8> {
    format!("content of file {i}").into_bytes()
}

/// Give the branch of this host the directory `big\xff` with `n` files,
/// each with a raw name and its own content (made under a UTF-8 name, then
/// moved to the raw name through the byte API).
fn big_raw_dir(store: &Path, n: usize) {
    let started = start(&common::app(None), store, &StartArgs::default(), None).unwrap();
    let fs = &started.fs;
    let meta = fs.meta();
    let dir_meta = InodeMeta {
        ino: 0,
        mode: 0o040_755,
        uid: 501,
        gid: 20,
        nlinks: 2,
        size: 0,
        mtime_sec: 1,
        mtime_nsec: 0,
        ctime_sec: 1,
        ctime_nsec: 0,
        rdev: 0,
        atime_sec: 0,
        atime_nsec: 0,
    };
    let dir = meta.create_directory_name(1, BIG_DIR, &dir_meta).unwrap();
    for i in 0..n {
        let ino = write_file(fs, dir, "tmp", &big_content(i));
        meta.link_name(dir, &big_name(i), ino).unwrap();
        meta.unlink_name(dir, b"tmp").unwrap();
    }
    unmount(started);
}

/// `slicefs scrub <store>`.
fn scrub(store: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).arg("scrub").arg(store).output().expect("run slicefs scrub")
}

/// Plan 49-15 task 2: `slicefs scrub` of a store with raw names is clean,
/// and `slicefs stats` counts every file, also the 5,000 files of one
/// raw-named directory with raw names (read in batches, resumed after the
/// name bytes of the last entry of a batch).
#[test]
fn scrub_and_stats_count_raw_names() {
    const N: usize = 5_000;
    let (_dir, store) = seeded();
    raw_tag(&store);
    big_raw_dir(&store, N);

    let out = scrub(&store);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "clean store: {text}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.lines().any(|l| l == "Status           : clean"), "{text}");

    let stats = slicefs_cli::stats::store_stats(&common::app(None), &store).unwrap_or_else(|e| panic!("stats: {e}"));
    let files = 3 + N; // a.txt, the raw file, in.txt in the raw directory, and the big directory
    let bytes = 5 + FILE_BYTES.len() + INNER_BYTES.len() + (0..N).map(|i| big_content(i).len()).sum::<usize>();
    assert_eq!(stats.refcount_distribution.unique, files, "every file has its own content");
    assert_eq!(stats.refcount_distribution.shared_2x + stats.refcount_distribution.shared_3plus, 0);
    assert_eq!(stats.unique_content_bytes, bytes as u64);
}

/// Flip one byte of the largest chunk of `bytes` in its pack file. Returns
/// the chunk ID.
fn damage_largest_chunk(store: &Path, bytes: &[u8]) -> chunk_store::ObjectId {
    use chunk_store::ObjectHasher;
    let r = chunk_store::chunk_ranges(bytes).into_iter().max_by_key(|r| r.len()).unwrap();
    assert!(r.len() >= 4096, "{r:?}");
    let id = chunk_store::Blake3_256.id(&bytes[r]);
    common::damage_object(store, &id);
    id
}

/// `n` bytes from `seed` (no two chunks of one file are the same).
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

/// Plan 49-15 task 2: the path pass of scrub walks raw names. A damaged
/// chunk of a file in a raw-named directory with a raw name is reported
/// with its path; a byte that is not UTF-8 is shown as `\xNN`.
#[test]
fn scrub_names_a_damaged_raw_file() {
    let (_dir, store) = seeded();
    raw_tag(&store);
    let bytes = data(49, 256 << 10);
    let started = start(&common::app(None), &store, &StartArgs::default(), None).unwrap();
    let fs = &started.fs;
    let meta = fs.meta();
    let (dir, _) = fs.lookup_bytes(1, RAW_DIR).unwrap();
    let ino = write_file(fs, dir, "tmp", &bytes);
    meta.link_name(dir, b"big\xe9.bin", ino).unwrap();
    meta.unlink_name(dir, b"tmp").unwrap();
    unmount(started);

    let id = damage_largest_chunk(&store, &bytes);
    let out = scrub(&store);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "damaged store: {text}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains(&id.to_hex()[..18]), "{text}");
    assert!(text.lines().any(|l| l.trim().ends_with(r"/\xff\xfe/big\xe9.bin")), "the path of the raw file: {text}");
    assert!(!text.contains("unreadable"), "the walk reads the raw names: {text}");
}

/// Plan 49-15 task 2: a writable mount refuses a new name that is not
/// UTF-8 with EINVAL (a stated limit: the write path takes UTF-8 names
/// only). Every FUSE write request takes its names through
/// `handlers::write_name`; the tree does not change.
#[test]
fn a_write_of_a_raw_name_is_refused() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let (_dir, store) = seeded();
    let started = start(&common::app(None), &store, &StartArgs::default(), None).unwrap();
    let fs = &started.fs;
    assert!(!fs.is_read_only());
    let before = list_in_pages(fs, 1, usize::MAX);
    for raw in [&b"x\xff"[..], RAW_FILE, RAW_DIR] {
        assert_eq!(handlers::write_name(OsStr::from_bytes(raw)), Err(libc::EINVAL), "{}", raw.escape_ascii());
    }
    assert_eq!(handlers::write_name(OsStr::new("x.txt")), Ok("x.txt"));
    assert_eq!(list_in_pages(fs, 1, usize::MAX), before, "the tree did not change");
    unmount(started);
}
