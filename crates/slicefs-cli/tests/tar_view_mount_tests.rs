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

/// Make the new store `store` (`store create`) and seed `src` into it as the
/// tag `name`, with `--tar-view` when `view`.
fn seed_into(app: &slicefs::App, dir: &Path, store: &Path, src: &Path, view: bool, name: &str) {
    slicefs_cli::store_create::create(app, store, &slicefs_cli::store_create::Request::default()).expect("store create works");
    let opts = seed::SeedOptions {
        tar_view: view,
        name: name.to_owned(),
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
/// length), except the host-local folders `local/` and `ctl/`, and the empty
/// `lock-*` files: the directory backend makes one at the first change lock
/// of a value space (for example at the first open of the refs); they hold
/// no record.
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
            } else if !(rel.starts_with("lock-") && m.len() == 0) {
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
    seed_into(&app, dir.path(), &store, &src, true, "rel");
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
    seed_into(&app, dir.path(), &store, &src, false, "plain");
    assert!(tar_fs_of(&app, &store, "plain", "plain.tar").is_none());
}

// ── mount --tar: the fixed-commit path, the hold and the refusals ───────────

/// The arguments of `mount --root sel --tar`.
fn tar_args(sel: &str) -> StartArgs {
    StartArgs { root: Some(sel.to_owned()), tar: true, ..StartArgs::default() }
}

/// The whole file of a `TarViewFs`, read in blocks of 64 KiB.
fn read_file(fs: &TarViewFs) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let block = fs.read_at(FILE_INO, out.len() as u64, 65_536).expect("the file reads");
        if block.is_empty() {
            return out;
        }
        out.extend_from_slice(&block);
    }
}

/// The error text of a mount that must be refused.
fn refused(app: &slicefs::App, store: &Path, args: &StartArgs) -> String {
    match start(app, store, args, None) {
        Ok(started) => {
            started.stop();
            panic!("the mount {args:?} must be refused")
        }
        Err(e) => e.to_string(),
    }
}

/// `mount --root rel --tar` is a fixed-commit mount (OBJ-05): the tree file
/// system is fixed, the open writes one store record (the hold lease in
/// `lease/`), and the mount serves `TarViewFs` with the bytes of `root tar`.
/// The end of the session (`destroy`) shuts the mount down, as the end of a
/// tree session does.
#[test]
fn a_tar_mount_serves_the_view_of_a_tag() {
    let _dog = common::watchdog("a_tar_mount_serves_the_view_of_a_tag", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, true, "rel");
    let expected = root_tar(&app, &store, "rel");
    let before = records(&store);

    let mut started: Started = start(&app, &store, &tar_args("rel"), None).expect("the tar mount starts");
    let added: Vec<String> = records(&store).into_keys().filter(|k| !before.contains_key(k)).collect();
    assert_eq!(added.len(), 1, "the open writes one record: {added:?}");
    assert!(added[0].starts_with("lease/"), "the one record is the hold lease: {added:?}");
    assert!(started.fs.is_fixed(), "the mount is a fixed-commit mount");
    let mut tar = started.tar.take().expect("a --tar mount has a TarViewFs");
    assert_eq!(tar.file_name(), "rel.tar");
    assert_eq!(tar.size(), expected.len() as u64);
    assert!(read_file(&tar) == expected, "the file is the bytes of root tar");

    fuser::Filesystem::destroy(&mut tar);
    assert!(started.fs.is_shut_down(), "the end of the tar session shuts the mount down");
    let report = started.stop();
    assert!(report.result().is_ok());
}

/// The file of a tag with no name is `<ID>.tar`; a branch is refused before
/// any record is written (a fixed commit only).
#[test]
fn an_unnamed_tag_gets_its_id_and_a_branch_is_refused() {
    let _dog = common::watchdog("an_unnamed_tag_gets_its_id_and_a_branch_is_refused", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    // The tag rel has a view; a tag with no name names its commit, and the
    // branch of this host is a clone of it.
    seed_into(&app, dir.path(), &store, &src, true, "rel");
    roots::clone(&app, &store, "rel", None, RefKind::Tag, false).unwrap();
    roots::clone(&app, &store, "rel", Some(&common::branch()), RefKind::Branch, false).unwrap();
    let refs = slicefs_cli::open::ref_map(&app, &store).unwrap();
    let tag = refs.list_all().unwrap().into_iter().find(|r| r.kind == RefKind::Tag && r.engine_name != "rel").expect("the tag is there");
    assert!(tag.name().is_none());
    let id = tag.id.to_string();

    let mut started = start(&app, &store, &tar_args(&id), None).expect("the tar mount of the tag starts");
    let tar = started.tar.take().expect("a --tar mount has a TarViewFs");
    assert_eq!(tar.file_name().to_str(), Some(format!("{id}.tar").as_str()));
    drop(tar);
    started.stop();

    let before = records(&store);
    let e = refused(&app, &store, &tar_args(&common::branch()));
    assert!(e.contains("is a branch") && e.contains("--tar"), "{e}");
    assert_eq!(records(&store), before, "the refusal writes nothing");
}

/// A commit with no stored view is refused at mount with the text that names
/// the two commands that make one. The hold of the open is given back: the
/// store records are the same after the refusal.
#[test]
fn a_tag_with_no_view_is_refused_at_mount() {
    let _dog = common::watchdog("a_tag_with_no_view_is_refused_at_mount", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, false, "plain");
    let before = records(&store);
    let e = refused(&app, &store, &tar_args("plain"));
    assert_eq!(e, "plain has no stored tar view; make one with slicefs seed --tar-view or slicefs import --tar-view");
    assert_eq!(records(&store), before, "the refusal leaves no record (the hold is given back)");
}

/// The flag mixes that do not mount one fixed commit are refused before the
/// store is read (the guards of a caller of the library; the command line
/// refuses them in clap).
#[test]
fn the_flag_mixes_of_tar_are_refused() {
    let _dog = common::watchdog("the_flag_mixes_of_tar_are_refused", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, true, "rel");
    let before = records(&store);
    let h = "ab".repeat(33);
    let cases = [
        StartArgs { tar: true, ..StartArgs::default() },
        StartArgs { commit: Some(h.clone()), temp: true, tar: true, ..StartArgs::default() },
        StartArgs { read_only: true, ..tar_args("rel") },
        StartArgs { follow_interval_secs: Some(5), ..tar_args("rel") },
        StartArgs { force_takeover: true, ..tar_args("rel") },
    ];
    for args in &cases {
        let e = refused(&app, &store, args);
        assert!(e.contains("--tar"), "{args:?}: {e}");
    }
    assert_eq!(records(&store), before, "the refusals write nothing");
}

// ── D-7: one GET of the snapshot object on S3 ────────────────────────────────

#[cfg(feature = "s3")]
mod s3 {
    use super::*;
    use slicefs::{Backend, Location, Parts};
    use slicefs_cli::header;
    use storage_s3::{Login, S3Config, S3Store};
    use stub_server::Stub;

    /// The backend of `s3://` stores on the stub, with keys.
    struct StubBackend {
        url: String,
    }

    impl Backend for StubBackend {
        fn scheme(&self) -> &str {
            "s3"
        }

        fn home_key(&self, at: &Location) -> Vec<u8> {
            match at {
                Location::Dir(dir) => slicefs::location::dir_key(dir),
                Location::Url { bucket, prefix, .. } => slicefs::location::url_key("s3", &[&self.url, bucket, prefix]),
            }
        }

        fn connect(&self, at: &Location, home: &Path) -> std::io::Result<Parts> {
            let Location::Url { bucket, prefix, .. } = at else {
                return Err(std::io::Error::other("not an S3 store"));
            };
            std::fs::create_dir_all(home)?;
            let config = S3Config {
                endpoint: Some(self.url.clone()),
                region: Some("us-east-1".to_string()),
                bucket: bucket.clone(),
                prefix: prefix.clone(),
                login: Login::Keys { access_key: "ACCESSKEYTEXT".to_string(), secret_key: "SECRETKEYTEXT".to_string() },
                path_style: true,
                allow_http: true,
                ca_file: None,
                page: 1000,
            };
            let s3 = Arc::new(S3Store::connect(config).map_err(|e| std::io::Error::other(e.to_string()))?);
            Ok(Parts { packs: s3.clone(), values: s3, scratch: home.join("scratch") })
        }
    }

    /// The classes of the stub, with the GETs in `header_packs` in the class
    /// `header`.
    fn counts(seen: &[(&'static str, String)], header_packs: &BTreeSet<String>) -> BTreeMap<&'static str, usize> {
        let mut out: BTreeMap<&'static str, usize> =
            ["header", "value", "lease", "snap_get", "pack_table_get", "pack_data_get", "other"].iter().map(|c| (*c, 0)).collect();
        for (class, what) in seen {
            let class = if header_packs.contains(what) { "header" } else { class };
            *out.entry(class).or_default() += 1;
        }
        out
    }

    /// One counter line: `class=count` for each class.
    fn line(counts: &BTreeMap<&'static str, usize>) -> String {
        counts.iter().map(|(c, n)| format!("{c}={n}")).collect::<Vec<_>>().join(" ")
    }

    /// D-7: `mount --root rel --tar` on S3 opens with exactly one GET of the
    /// snapshot object and no GET of a pack table; the reads of the whole
    /// file make no snapshot GET, no pack-table GET and no header read.
    #[test]
    fn a_tar_mount_opens_with_one_snapshot_get() {
        let _dog = common::watchdog("a_tar_mount_opens_with_one_snapshot_get", LIMIT);
        let stub = Stub::start();
        let dir = TempDir::new().unwrap();
        let local = dir.path().join("local");
        let config = slicefs::Config::builder().local_dir(&local).build().unwrap();
        let app = common::builder(config).backend(Arc::new(StubBackend { url: stub.url.clone() })).build().unwrap();
        let store = PathBuf::from("s3://tarview/store");
        let src = source(dir.path());
        seed_into(&app, dir.path(), &store, &src, true, "rel");
        let expected = root_tar(&app, &store, "rel");
        let _ = stub.seen_with_class();

        // One header read alone: its pack GETs and the snap GET of the list
        // object of the header commit are header reads.
        header::check(&app, &store, header::Want::Read).unwrap();
        let one = stub.seen_with_class();
        let of_header = |c: &str| c.starts_with("pack_") || c == "snap_get";
        let header_packs: BTreeSet<String> = one.iter().filter(|(c, _)| of_header(c)).map(|(_, w)| w.clone()).collect();
        let tags = one.iter().filter(|(c, _)| *c == "header").count();
        let header_packs_per_read = one.iter().filter(|(c, _)| of_header(c)).count();
        assert!(!header_packs.is_empty() && tags > 0, "a header read GETs its tag and its pack: {one:?}");

        let mut started = start(&app, &store, &tar_args("rel"), None).expect("the tar mount starts");
        let open_seen = stub.seen_with_class();
        let tar = started.tar.take().expect("a --tar mount has a TarViewFs");
        assert!(read_file(&tar) == expected, "the file is the bytes of root tar");
        let reads_seen = stub.seen_with_class();
        drop(tar);
        started.stop();

        let open = counts(&open_seen, &header_packs);
        let reads = counts(&reads_seen, &header_packs);
        let header_reads = open_seen.iter().filter(|(c, _)| *c == "header").count() / tags;
        eprintln!("requests of the open of the tar mount: {} (header reads: {header_reads})", line(&open));
        eprintln!("requests of the reads of the tar file: {}", line(&reads));
        let header_pack_gets = open_seen.iter().filter(|(_, w)| header_packs.contains(w)).count();
        assert_eq!(header_pack_gets, header_reads * header_packs_per_read, "the GETs of the header pack are header reads only: {open_seen:?}");
        assert_eq!(open["snap_get"], 1, "the open makes one GET of the snapshot object: {open:?}");
        assert_eq!(open["pack_table_get"], 0, "the open reads no pack table: {open_seen:?}");
        assert_eq!(reads["snap_get"], 0, "the reads use the copy of the open: {reads:?}");
        assert_eq!(reads["pack_table_get"], 0, "the reads find the packs in the snapshot object: {reads:?}");
        assert_eq!(reads["header"], 0, "the reads do not read the header: {reads:?}");
    }
}

/// An inode that the tar view does not have is ENOENT for each request, and
/// the file is not a directory. The text of the file system names the file
/// and the view root; `view_root` is the view of the commit.
#[test]
fn unknown_inodes_are_enoent() {
    let _dog = common::watchdog("unknown_inodes_are_enoent", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, true, "rel");
    let fs = tar_fs_of(&app, &store, "rel", "rel.tar").expect("the tag has a view");

    let (io, engine) = slicefs_cli::open::store_io_read_tag(&app, &store, "rel", false).unwrap();
    let head = metadata::commit::read_head(io.store(), &engine).unwrap();
    let commit = metadata::commit::Commit::decode(&metadata::store_io::get_object(io.store(), &head.commit).unwrap()).unwrap();
    assert_eq!(Some(fs.view_root()), commit.view.as_ref().map(|v| &v.root), "the root of the view of the commit");
    let text = format!("{fs:?}");
    assert!(text.contains("rel.tar") && text.contains("view_root"), "{text}");

    const OTHER: u64 = 7;
    assert_eq!(fs.lookup_name(OTHER, b"rel.tar").unwrap_err(), libc::ENOENT);
    assert_eq!(fs.entries(OTHER).unwrap_err(), libc::ENOENT);
    assert_eq!(fs.entries(FILE_INO).unwrap_err(), libc::ENOTDIR);
    assert_eq!(fs.open_file(OTHER, libc::O_RDONLY).unwrap_err(), libc::ENOENT);
    assert_eq!(fs.open_dir(OTHER).unwrap_err(), libc::ENOENT);
    assert_eq!(fs.read_at(OTHER, 0, 10).unwrap_err(), libc::ENOENT);
}

/// A view whose chunk does not read (a damaged byte in the store) gives EIO
/// for a read that needs that chunk; the reads before it still work.
#[test]
fn a_damaged_view_reads_as_eio() {
    use chunk_store::ObjectHasher;
    let _dog = common::watchdog("a_damaged_view_reads_as_eio", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, true, "rel");
    let expected = root_tar(&app, &store, "rel");

    let big = std::fs::read(src.join("d/big.bin")).unwrap();
    let r = chunk_store::chunk_ranges(&big).into_iter().max_by_key(|r| r.len()).unwrap();
    common::damage_object(&store, &chunk_store::Blake3_256.id(&big[r]));

    let fs = tar_fs_of(&app, &store, "rel", "rel.tar").expect("the tag has a view");
    assert_eq!(fs.read_at(FILE_INO, 0, 512).expect("the first header reads"), &expected[..512]);
    let mut errors = 0;
    let mut at = 0u64;
    while at < fs.size() {
        match fs.read_at(FILE_INO, at, 65_536) {
            Ok(block) => assert!(block.as_slice() == range(&expected, at, 65_536), "a read that works gives the right bytes at {at}"),
            Err(e) => {
                assert_eq!(e, libc::EIO, "at {at}");
                errors += 1;
            }
        }
        at += 65_536;
    }
    assert!(errors > 0, "a read of the damaged chunk fails");
}
