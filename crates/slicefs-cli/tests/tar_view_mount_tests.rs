//! The `.tar` view as a mount (OBJ-07 on the fixed-commit mount of OBJ-05,
//! plan 49-19).
//!
//! - `TarViewFs` is a file system with one read-only file, `<name>.tar`,
//!   whose bytes are the stored tar view of a commit (D-1 of Phase 49). A
//!   read at any offset reads the chunks of the view; nothing builds a view
//!   at read time.
//! - `slicefs mount --root REF --tar` serves it on the fixed-commit mount of
//!   plan 49-09: one hold lease, no store lock, `FIXED_TTL`,
//!   `FOPEN_KEEP_CACHE`, and (D-7) one GET of the snapshot object at open.
//! - A commit with no stored view, a branch, and the flag mixes that do not
//!   mount one fixed commit are refused, with nothing written.
//!
//! No kernel: the tests call the plain methods of `TarViewFs` (the fuser
//! callbacks are thin wrappers of them) and run the real `mount::start`.
//! `scripts/docker-linux-test/tar-view.sh` reads the file through the Linux
//! kernel.

mod common;

#[cfg(feature = "s3")]
#[path = "../../storage-s3/tests/common/stub.rs"]
#[allow(dead_code, reason = "these tests use a part of the stub")]
mod stub_server;

use std::collections::BTreeMap;
#[cfg(feature = "s3")]
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
#[cfg(feature = "s3")]
use std::sync::Arc;
use std::time::Duration;

use fuser::{FileType, FopenFlags};
use metadata::names::RefKind;
use slicefs_cli::filesystem::FIXED_TTL;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::tar::mount::{TarViewFs, FILE_INO, READ_MAX};
use slicefs_cli::{roots, seed};
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(300);

/// `len` pseudo-random bytes from `seed` (xorshift).
fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut x = (seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// The source tree: a directory, small files, an empty file, a symlink and
/// `big.bin` of more than ten chunks of the default profile (4/8/32 KiB).
fn source(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(src.join("d/e")).unwrap();
    std::fs::write(src.join("hello.txt"), b"hello").unwrap();
    std::fs::write(src.join("empty"), b"").unwrap();
    std::fs::write(src.join("d/e/small.bin"), bytes(3, 7_777)).unwrap();
    std::fs::write(src.join("d/big.bin"), bytes(9, 400_000)).unwrap();
    std::os::unix::fs::symlink("d/big.bin", src.join("sym")).unwrap();
    src
}

/// Seed `src` into `store`, with `--tar-view` when `view`, and with `--name`
/// when `name` is given.
fn seed_into(app: &slicefs::App, dir: &Path, store: &Path, src: &Path, view: bool, name: Option<&str>) {
    let opts = seed::SeedOptions {
        tar_view: view,
        name: name.map(str::to_owned),
        scratch: Some(dir.join("scratch")),
        ..seed::SeedOptions::default()
    };
    seed::run_seed_opts(app, store, src, &opts).expect("the seed works");
}

/// The bytes of `slicefs root tar STORE REF` (in the test process).
fn root_tar(app: &slicefs::App, store: &Path, sel: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let from = roots::write_tar(app, store, sel, &mut out).expect("root tar works");
    assert_eq!(from, roots::TarFrom::View, "{sel} has a stored view");
    out
}

/// The `TarViewFs` of the tag `tag`, through a reader of the tag with no
/// hold (`store_io_read_tag`), as `mount::start` makes it.
fn tar_fs_of(app: &slicefs::App, store: &Path, tag: &str, file: &str) -> Option<TarViewFs> {
    let (io, engine) = slicefs_cli::open::store_io_read_tag(app, store, tag, false).expect("the tag opens");
    let head = metadata::commit::read_head(io.store(), &engine).expect("the head commit reads");
    TarViewFs::of_commit(std::sync::Arc::clone(io.store()), &head.commit, file, (1000, 1000)).expect("the commit object reads")
}

/// The names of the root directory, `.` and `..` too.
fn names(fs: &TarViewFs) -> Vec<String> {
    fs.entries(1).expect("the root lists").into_iter().map(|(_, _, n)| String::from_utf8(n.to_vec()).unwrap()).collect()
}

/// The range `[offset, offset + size)` of `all`, cut at its end.
fn range(all: &[u8], offset: u64, size: u32) -> &[u8] {
    let len = all.len() as u64;
    let from = offset.min(len) as usize;
    let to = offset.saturating_add(u64::from(size)).min(len) as usize;
    &all[from..to]
}

/// Every file of the store directory `store` (relative names, with their
/// length), except the host-local folders `local/` and `ctl/`.
fn records(store: &Path) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    let mut todo = vec![store.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(store).unwrap().display().to_string();
            if rel == "local" || rel == "ctl" {
                continue;
            }
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                todo.push(p);
            } else {
                out.insert(rel, m.len());
            }
        }
    }
    out
}

/// OBJ-07: the file system of a tag with a view has one file, `rel.tar`,
/// whose size is the size of the view, and whose bytes at any offset are the
/// bytes of `root tar` at that offset. Reads past the end are empty; a huge
/// read size is cut to the view (T-49-43). A write open is refused with
/// EROFS (T-49-44).
#[test]
fn the_tar_file_reads_the_view_at_any_offset() {
    let _dog = common::watchdog("the_tar_file_reads_the_view_at_any_offset", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, true, Some("rel"));
    let expected = root_tar(&app, &store, "rel");
    let len = expected.len() as u64;
    assert!(len > 400_000, "the view holds big.bin: {len} bytes");

    let fs = tar_fs_of(&app, &store, "rel", "rel.tar").expect("the tag has a view");
    assert_eq!(fs.size(), len);
    assert_eq!(fs.ttl(), FIXED_TTL);
    assert_eq!(names(&fs), vec![".", "..", "rel.tar"]);

    let root = fs.attr(1).expect("the root has attributes");
    assert_eq!((root.kind, root.perm), (FileType::Directory, 0o555));
    let file = fs.lookup_name(1, b"rel.tar").expect("rel.tar is there");
    assert_eq!(file.ino.0, FILE_INO);
    assert_eq!((file.kind, file.perm, file.size, file.nlink), (FileType::RegularFile, 0o444, len, 1));
    assert_eq!((file.uid, file.gid), (1000, 1000));
    assert_eq!(fs.attr(FILE_INO).expect("the file has attributes").size, len);
    assert_eq!(fs.lookup_name(1, b"rel").unwrap_err(), libc::ENOENT);
    assert_eq!(fs.lookup_name(FILE_INO, b"x").unwrap_err(), libc::ENOTDIR);
    assert_eq!(fs.attr(3).unwrap_err(), libc::ENOENT);

    // Opens: read-only with the cache kept; a write access or O_TRUNC is EROFS.
    assert_eq!(fs.open_file(FILE_INO, libc::O_RDONLY), Ok(FopenFlags::FOPEN_KEEP_CACHE));
    assert_eq!(fs.open_file(FILE_INO, libc::O_WRONLY), Err(libc::EROFS));
    assert_eq!(fs.open_file(FILE_INO, libc::O_RDWR), Err(libc::EROFS));
    assert_eq!(fs.open_file(FILE_INO, libc::O_RDONLY | libc::O_TRUNC), Err(libc::EROFS));
    assert_eq!(fs.open_file(1, libc::O_RDONLY), Err(libc::EISDIR));
    assert_eq!(fs.open_dir(1), Ok(FopenFlags::FOPEN_KEEP_CACHE | FopenFlags::FOPEN_CACHE_DIR));
    assert_eq!(fs.open_dir(FILE_INO), Err(libc::ENOTDIR));

    // 200 reads at seeded offsets and sizes, then the edges.
    let mut x = 0x5EED_u64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut cases: Vec<(u64, u32)> = (0..200).map(|_| (next() % (len + 2_000), (next() % 200_000) as u32 + 1)).collect();
    cases.extend([(0, 1), (len - 1, 1), (len - 1, 4096), (len, 4096), (len + 10, 10), (0, u32::MAX), (len - 3, u32::MAX)]);
    for (offset, size) in cases {
        let got = fs.read_at(FILE_INO, offset, size).unwrap_or_else(|e| panic!("read at {offset}, {size} bytes: errno {e}"));
        assert!(got.len() <= READ_MAX as usize, "a reply holds at most READ_MAX bytes");
        assert!(got.as_slice() == range(&expected, offset, size), "read at {offset}, {size} bytes: {} bytes differ from root tar", got.len());
    }
    assert_eq!(fs.read_at(1, 0, 10).unwrap_err(), libc::EISDIR);
}

/// A commit with no stored view gives no `TarViewFs`.
#[test]
fn a_commit_with_no_view_has_no_tar_file() {
    let _dog = common::watchdog("a_commit_with_no_view_has_no_tar_file", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, false, Some("plain"));
    assert!(tar_fs_of(&app, &store, "plain", "plain.tar").is_none());
}
