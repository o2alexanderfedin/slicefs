//! The stored tar view of a seed and `slicefs root tar` (OBJ-07, plan 49-17).
//!
//! - D-1 (49-OWNER-DECISIONS): `seed --tar-view` stores the canonical tar of
//!   the seeded tree as an SFM1 manifest, and the commit object (version 2)
//!   links it. Without `--tar-view` the commit object stays version 1.
//! - The view and a fresh canonical stream of the same tree are the same
//!   bytes: both come from the walker of plan 49-08 (`ViewSink` and
//!   `StreamSink`).
//! - The file data of the view is the level-0 chunks of the files (by ID):
//!   only the headers, the padding and the end blocks are new chunks.

mod common;

#[cfg(feature = "s3")]
#[path = "../../storage-s3/tests/common/stub.rs"]
#[allow(dead_code, reason = "these tests use a part of the stub")]
mod stub_server;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::file::for_each_entry;
use chunk_store::ObjectId;
use metadata::commit::{Commit, View, VIEW_TAR_V1};
use metadata::store::DictMetadataStore;
use metadata::store_io::{get_object, to_id, StoreIo};
use slicefs_cli::seed;
use slicefs_cli::tar::tree::{walk_tree, StreamSink};
use slicefs_cli::tar::view::read_view;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeId, MetadataStore};
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(300);

/// The size of the file `big.bin`: more than three chunks of the default
/// profile (4/8/32 KiB).
const BIG: usize = 200 << 10;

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

/// Make a file named by the raw bytes `name` in `dir`. `false` when the
/// volume refuses a name that is not UTF-8 (APFS does: EILSEQ).
fn make_raw_name(dir: &Path, name: &[u8], data: &[u8]) -> bool {
    match std::fs::write(dir.join(OsStr::from_bytes(name)), data) {
        Ok(()) => true,
        Err(e) if e.raw_os_error() == Some(libc::EILSEQ) => {
            eprintln!("NOTE: the volume of {} refuses a non-UTF-8 name ({e}); the tree has no raw name here", dir.display());
            false
        }
        Err(e) => panic!("make {:?}: {e}", String::from_utf8_lossy(name)),
    }
}

/// The source tree in `dir/src`: nested directories, files of several sizes
/// (empty, small, `big.bin` of more than three chunks), two names of one
/// file (a hard link), a symlink and a raw name (where the volume takes
/// one). The modes and times are fixed, so two copies give the same tree.
fn source(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    for (i, rel) in ["a/b/c", "a/d", "e"].iter().enumerate() {
        std::fs::create_dir_all(src.join(rel)).unwrap();
        std::fs::write(src.join(rel).join(format!("f{i}.txt")), bytes(i as u64, 100 + i * 3_000)).unwrap();
    }
    std::fs::write(src.join("empty"), b"").unwrap();
    std::fs::write(src.join("hello.txt"), b"hello").unwrap();
    std::fs::write(src.join("a/big.bin"), bytes(99, BIG)).unwrap();
    std::fs::hard_link(src.join("hello.txt"), src.join("e/hello-link")).unwrap();
    std::os::unix::fs::symlink("../a/big.bin", src.join("e/sym")).unwrap();
    make_raw_name(&src, b"raw-\xff", b"a raw name");
    fix_times(&src);
    src
}

/// Sets the mtime of every file and directory below `dir` (and of `dir`) to
/// a fixed time, deepest first, so two copies of a tree are the same tree.
fn fix_times(dir: &Path) {
    let when = std::fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        let m = std::fs::symlink_metadata(&p).unwrap();
        if m.is_dir() {
            fix_times(&p);
        }
        if !m.file_type().is_symlink() {
            std::fs::File::open(&p).unwrap().set_times(when).unwrap();
        }
    }
    std::fs::File::open(dir).unwrap().set_times(when).unwrap();
}

/// Seed `src` into `store` as the tag `name`, with `--tar-view` when `view`.
/// `store create` makes the store first when it is not there (an existing
/// store of the default settings stays as it is).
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

/// The node store of the commit of the tag `tag`, its commit object key and
/// the decoded commit object.
fn head_of(app: &slicefs::App, store: &Path, tag: &str) -> (StoreIo, ObjectKey, Commit) {
    let (io, engine) = slicefs_cli::open::store_io_read_tag(app, store, tag, false).expect("the tag opens");
    let head = metadata::commit::read_head(io.store(), &engine).expect("the head commit reads");
    let commit = Commit::decode(&get_object(io.store(), &head.commit).unwrap()).expect("the commit object decodes");
    (io, head.commit, commit)
}

/// A fresh canonical stream of the tree of `commit` (the walker of 49-08 with
/// `StreamSink`).
fn stream_of(io: StoreIo, commit: &Commit) -> Vec<u8> {
    let cs = Arc::clone(io.store());
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &commit.tree).expect("the tree loads");
    let mut sink = StreamSink::new(Vec::new(), &cs);
    walk_tree(&meta, &cs, &mut sink).expect("the walk works");
    sink.into_inner().unwrap()
}

/// The bytes of the view `view`.
fn view_bytes(cs: &chunk_store::ChunkStore, view: &View) -> Vec<u8> {
    let mut out = Vec::new();
    let n = read_view(cs, &view.root, &mut out).expect("the view reads");
    assert_eq!(n, out.len() as u64);
    out
}

/// The level-0 entries (chunk ID, length) of the content `key`, in order.
fn entries(cs: &chunk_store::ChunkStore, key: ObjectId) -> Vec<(ObjectId, u64)> {
    let mut out = Vec::new();
    for_each_entry(cs, key, |id, len| out.push((id, len))).expect("the manifest reads");
    out
}

/// The content key of the file at the name bytes `path` of the tree of
/// `commit`.
fn content_key(io: StoreIo, commit: &Commit, path: &[u8]) -> ObjectKey {
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &commit.tree).expect("the tree loads");
    let mut ino: InodeId = 1;
    for part in path.split(|b| *b == b'/') {
        ino = meta.lookup_name(ino, part).unwrap();
    }
    meta.get_manifest(ino).unwrap()[0]
}

/// The system tar extracts `archive` into `dir/out`; the files there have the
/// bytes of the source.
fn extract_and_check(dir: &Path, archive: &[u8], src: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join("view.tar");
    std::fs::write(&file, archive).unwrap();
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let run = std::process::Command::new("tar").arg("-xf").arg(&file).arg("-C").arg(&out).output().unwrap();
    assert!(run.status.success(), "tar -xf: {}", String::from_utf8_lossy(&run.stderr));
    for rel in ["a/big.bin", "hello.txt", "e/hello-link", "a/b/c/f0.txt", "a/d/f1.txt", "e/f2.txt", "empty"] {
        assert_eq!(std::fs::read(out.join(rel)).unwrap(), std::fs::read(src.join(rel)).unwrap(), "{rel} extracts with its bytes");
    }
    assert_eq!(std::fs::read_link(out.join("e/sym")).unwrap(), PathBuf::from("../a/big.bin"));
}

/// D-1: `seed --tar-view` stores a view that the head commit object links;
/// its bytes are the bytes of a fresh canonical stream of the same tree, and
/// the system tar extracts them. The view names every chunk of `big.bin` by
/// its ID. The seed has one path: the lean writer of the tag `--name`.
#[test]
fn the_stored_view_equals_a_fresh_stream() {
    let _dog = common::watchdog("the_stored_view_equals_a_fresh_stream", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());

    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, true, "t");
    let (io, _, commit) = head_of(&app, &store, "t");
    let view = commit.view.expect("the commit of the tag links a view");
    assert_eq!(view.kind, VIEW_TAR_V1);
    let cs = Arc::clone(io.store());
    let stored = view_bytes(&cs, &view);
    let big = content_key(head_of(&app, &store, "t").0, &commit, b"a/big.bin");
    let fresh = stream_of(io, &commit);
    assert!(stored == fresh, "the view ({} bytes) is the fresh stream ({} bytes)", stored.len(), fresh.len());
    extract_and_check(&dir.path().join("x"), &stored, &src);

    // The view shares the chunks of the files: every chunk of big.bin is a
    // level-0 entry of the view, with its length.
    let in_view: BTreeSet<(ObjectId, u64)> = entries(&cs, to_id(&view.root)).into_iter().collect();
    let of_big = entries(&cs, to_id(&big));
    assert!(of_big.len() >= 3, "big.bin has {} chunks", of_big.len());
    for e in &of_big {
        assert!(in_view.contains(e), "the chunk {:?} of big.bin is in the view by ID", e.0);
    }
}

/// Without `--tar-view` nothing changes: the commit object has no view and
/// keeps version 1 (its version byte is 1).
#[test]
fn a_seed_without_tar_view_has_no_view() {
    let _dog = common::watchdog("a_seed_without_tar_view_has_no_view", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, false, "t");
    let (io, key, commit) = head_of(&app, &store, "t");
    assert!(commit.view.is_none(), "no view");
    let raw = get_object(io.store(), &key).unwrap();
    assert_eq!(raw[18], 1, "the commit object is version 1");
}

// ── root tar ──────────────────────────────────────────────────────────────────

/// Runs the `slicefs` binary with `args`.
fn slicefs(args: &[&OsStr]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// `slicefs root tar STORE REF` with the further `args`; the command must
/// work. Returns its stdout.
fn root_tar(store: &Path, sel: &str, args: &[&OsStr]) -> Vec<u8> {
    let out = slicefs(&[&[OsStr::new("root"), OsStr::new("tar"), store.as_os_str(), OsStr::new(sel)], args].concat());
    assert!(out.status.success(), "root tar {sel}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// `root tar` of a tag with a view writes the stored bytes of the view: to
/// the file of `-o`, to stdout with no `-o`, and to stdout with `-o -`. The
/// store, the seed and the command run through the binary (`store create`,
/// `seed --tar-view --name`).
/// A ref that is not there fails and leaves no output file.
#[test]
fn root_tar_writes_the_stored_view() {
    let _dog = common::watchdog("root_tar_writes_the_stored_view", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    let made = slicefs(&[OsStr::new("store"), OsStr::new("create"), store.as_os_str()]);
    assert!(made.status.success(), "store create: {}", String::from_utf8_lossy(&made.stderr));
    let seeded = slicefs(&[OsStr::new("seed"), store.as_os_str(), src.as_os_str(), OsStr::new("--tar-view"), OsStr::new("--name"), OsStr::new("v")]);
    assert!(seeded.status.success(), "seed: {}", String::from_utf8_lossy(&seeded.stderr));
    // The same seed again is a success that makes nothing (#623).
    let again = slicefs(&[OsStr::new("seed"), store.as_os_str(), src.as_os_str(), OsStr::new("--tar-view"), OsStr::new("--name"), OsStr::new("v")]);
    assert!(again.status.success(), "seed again: {}", String::from_utf8_lossy(&again.stderr));
    assert_eq!(String::from_utf8_lossy(&again.stderr), "note: tag v exists with the same tree; nothing was made\n");
    assert_eq!(again.stdout, seeded.stdout, "the line of the tag that was there");

    let (io, _, commit) = head_of(&app, &store, "v");
    let view = commit.view.expect("the seed of the binary stored a view");
    let stored = view_bytes(io.store(), &view);

    let file = dir.path().join("out.tar");
    assert!(root_tar(&store, "v", &[OsStr::new("-o"), file.as_os_str()]).is_empty(), "with -o FILE, stdout is empty");
    assert!(std::fs::read(&file).unwrap() == stored, "-o FILE has the view bytes");
    assert!(root_tar(&store, "v", &[]) == stored, "no -o: stdout has the view bytes");
    assert!(root_tar(&store, "v", &[OsStr::new("-o"), OsStr::new("-")]) == stored, "-o -: stdout has the view bytes");

    let bad = dir.path().join("bad.tar");
    let out = slicefs(&[OsStr::new("root"), OsStr::new("tar"), store.as_os_str(), OsStr::new("nosuch"), OsStr::new("-o"), bad.as_os_str()]);
    assert!(!out.status.success(), "a ref that is not there fails");
    assert!(!bad.exists(), "a failed root tar leaves no output file");
    // A file that is there stays as it was when the ref does not resolve.
    let out = slicefs(&[OsStr::new("root"), OsStr::new("tar"), store.as_os_str(), OsStr::new("nosuch"), OsStr::new("-o"), file.as_os_str()]);
    assert!(!out.status.success(), "a ref that is not there fails");
    assert!(std::fs::read(&file).unwrap() == stored, "a failed root tar does not touch a file that is there");
}

/// `root tar` of a commit with no view writes the canonical stream of its
/// tree; for a commit with a view, the stored view and the stream are the
/// same bytes. The library call says where the bytes came from.
#[test]
fn root_tar_streams_a_commit_with_no_view() {
    let _dog = common::watchdog("root_tar_streams_a_commit_with_no_view", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());

    for (with_view, from) in [(false, slicefs_cli::roots::TarFrom::Stream), (true, slicefs_cli::roots::TarFrom::View)] {
        let store = dir.path().join(format!("store-{with_view}"));
        seed_into(&app, dir.path(), &store, &src, with_view, "t");
        slicefs_cli::roots::clone(&app, &store, "t", Some(&common::branch()), metadata::names::RefKind::Branch, false).unwrap();
        let (io, _, commit) = head_of(&app, &store, "t");
        assert_eq!(commit.view.is_some(), with_view);
        let fresh = stream_of(io, &commit);
        for sel in ["t".to_owned(), common::branch()] {
            let mut out = Vec::new();
            let got = slicefs_cli::roots::write_tar(&app, &store, &sel, &mut out).expect("root tar works");
            assert_eq!(got, from, "{sel}: the bytes come from the view when there is one");
            assert!(out == fresh, "{sel} (view {with_view}): root tar ({} bytes) is the canonical stream ({} bytes)", out.len(), fresh.len());
        }
        assert!(root_tar(&store, "t", &[]) == fresh, "the binary writes the same bytes");
    }
}

/// D-1 into a store with data: a seed with `--tar-view` of a tree that the
/// store holds already (as the tag `a`), with `--dedup-from a` (its writer
/// finds the objects of `a` and does not store them again) and without it.
/// Each new tag has a view, and `root tar` of it is the canonical stream.
#[test]
fn a_view_into_a_store_with_data() {
    let _dog = common::watchdog("a_view_into_a_store_with_data", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, true, "a");
    let deduped = seed::SeedOptions {
        tar_view: true,
        name: "b".to_owned(),
        dedup_from: vec!["a".to_owned()],
        scratch: Some(dir.path().join("scratch")),
        ..seed::SeedOptions::default()
    };
    seed::run_seed_opts(&app, &store, &src, &deduped).expect("the seed with --dedup-from works");
    seed_into(&app, dir.path(), &store, &src, true, "c");
    let (_, _, first) = head_of(&app, &store, "a");
    for tag in ["a", "b", "c"] {
        let (io, _, commit) = head_of(&app, &store, tag);
        let view = commit.view.unwrap_or_else(|| panic!("{tag}: the commit links a view"));
        assert_eq!(view.root, first.view.unwrap().root, "{tag}: the same tree gives the same view");
        let mut out = Vec::new();
        let from = slicefs_cli::roots::write_tar(&app, &store, tag, &mut out).expect("root tar works");
        assert_eq!(from, slicefs_cli::roots::TarFrom::View);
        assert!(out == stream_of(io, &commit), "{tag}: root tar is the canonical stream");
    }
}

/// A tag never changes. `seed --tar-view --name X`, where the tag X has the
/// same tree and no view, is refused: the tag cannot get a view. When X has
/// a view, the seed is a success (D-6). Without `--tar-view`, nothing
/// changes: a taken name of the same tree is a success.
#[test]
fn a_named_view_seed_refuses_a_tag_with_no_view() {
    let _dog = common::watchdog("a_named_view_seed_refuses_a_tag_with_no_view", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::store_create::create(&app, &store, &slicefs_cli::store_create::Request::default()).unwrap();
    let seed_named = |view: bool, name: &str| {
        let opts = seed::SeedOptions { tar_view: view, name: name.to_owned(), scratch: Some(dir.path().join("scratch")), ..seed::SeedOptions::default() };
        seed::run_seed_opts(&app, &store, &src, &opts).map(drop).map_err(|e| e.to_string())
    };
    seed_named(false, "x").expect("the first seed of x works");
    let err = seed_named(true, "x").expect_err("x has no view: a --tar-view seed of x is refused");
    assert!(err.contains("exists with the same tree but has no tar view"), "the message names the cause: {err}");
    assert!(err.contains("use another name"), "the message names the way out: {err}");
    assert!(head_of(&app, &store, "x").2.view.is_none(), "the tag x does not change");
    seed_named(false, "x").expect("without --tar-view, a taken name of the same tree is a success");

    seed_named(true, "y").expect("a new name with a view works");
    seed_named(true, "y").expect("y has a view: the same seed again is a success");
    seed_named(false, "y").expect("without --tar-view, y of the same tree is a success");
}

/// D-3: two seeds of one tree into two new stores with `--tar-view` give the
/// same view root ID and the same `root tar` bytes (so the same SHA-256).
#[test]
fn two_seeds_give_the_same_view() {
    let _dog = common::watchdog("two_seeds_give_the_same_view", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let mut views = Vec::new();
    for n in 0..2 {
        let store = dir.path().join(format!("store-{n}"));
        seed_into(&app, dir.path(), &store, &src, true, "t");
        let (_, _, commit) = head_of(&app, &store, "t");
        let root = commit.view.expect("a view").root;
        views.push((root, root_tar(&store, "t", &[])));
    }
    assert_eq!(views[0].0, views[1].0, "the same view root ID");
    assert!(views[0].1 == views[1].1, "the same root tar bytes ({} and {})", views[0].1.len(), views[1].1.len());
}

// ── The collector and a tag view on S3 ───────────────────────────────────────

/// The chunks of the view `view` that are no chunk of a file of the tree of
/// `commit`: the literal chunks (headers, padding, end blocks).
fn literal_chunks(io: StoreIo, commit: &Commit, view: &View) -> BTreeSet<ObjectId> {
    let cs = Arc::clone(io.store());
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &commit.tree).expect("the tree loads");
    let mut files = BTreeSet::new();
    let mut todo: Vec<InodeId> = vec![1];
    while let Some(dir) = todo.pop() {
        // Names as bytes: a raw name (Linux) is no UTF-8 text.
        let mut children = Vec::new();
        meta.for_each_dir_entry_after_name(dir, None, &mut |name, child, _| {
            if name != b"." && name != b".." {
                children.push(child);
            }
            std::ops::ControlFlow::Continue(())
        })
        .unwrap();
        for ino in children {
            let m = meta.get_inode(ino).unwrap();
            match m.mode & 0o170_000 {
                0o040_000 => todo.push(ino),
                0o100_000 if m.size > 0 => {
                    for (id, _) in entries(&cs, to_id(&meta.get_manifest(ino).unwrap()[0])) {
                        files.insert(id);
                    }
                }
                _ => {}
            }
        }
    }
    entries(&cs, to_id(&view.root)).into_iter().map(|(id, _)| id).filter(|id| !files.contains(id)).collect()
}

/// D-2: a collector round after a seed with a view deletes no chunk of the
/// view. After the tag is deleted (and the hold of `root tar` ended), later
/// rounds free the literal chunks of the view.
#[test]
fn a_round_keeps_the_seed_view() {
    const POLL: Duration = Duration::from_millis(50);
    const EXPIRE: Duration = Duration::from_secs(1);
    let _dog = common::watchdog("a_round_keeps_the_seed_view", LIMIT);
    let clock = storage_engine::ManualClock::new();
    let app = common::manual_app(Arc::clone(&clock), common::short_lease(Duration::from_millis(100), POLL, EXPIRE));
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed_into(&app, dir.path(), &store, &src, true, "t");
    let (io, _, commit) = head_of(&app, &store, "t");
    let view = commit.view.expect("a view");
    let stored = view_bytes(io.store(), &view);
    let all: Vec<ObjectId> = entries(io.store(), to_id(&view.root)).into_iter().map(|(id, _)| id).collect();
    let literals = literal_chunks(io, &commit, &view);
    assert!(!literals.is_empty(), "the view has literal chunks");
    eprintln!("view: {} bytes, {} level-0 entries, {} literal chunks", stored.len(), all.len(), literals.len());

    let es = slicefs_cli::open::collector_store(&app, &store).unwrap();
    let collect = storage_engine::CollectOptions { grace: Duration::ZERO, ..storage_engine::CollectOptions::default() };
    let round = || clock.drive(POLL, EXPIRE * 10, || storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect)).unwrap();
    let first = round();
    clock.advance(EXPIRE * 3);
    let second = round();
    eprintln!("rounds with the tag: {first:?} {second:?}");
    let after = slicefs_cli::open::open_read_only(&app, &store).unwrap();
    for id in &all {
        assert!(after.contains(id), "the view chunk {id:?} is kept");
    }
    drop(after);
    let mut out = Vec::new();
    let from = clock.drive(POLL, EXPIRE * 10, || slicefs_cli::roots::write_tar(&app, &store, "t", &mut out).map_err(|e| e.to_string())).unwrap();
    assert_eq!(from, slicefs_cli::roots::TarFrom::View);
    assert!(out == stored, "root tar after the rounds gives the whole view");

    // The tag goes; the hold of root tar ended with the command.
    slicefs_cli::roots::delete(&app, &store, "t", false, false).unwrap();
    let freed = round();
    clock.advance(EXPIRE * 3);
    let freed2 = round();
    eprintln!("rounds after the delete: {freed:?} {freed2:?}");
    let after = slicefs_cli::open::open_read_only(&app, &store).unwrap();
    for id in &literals {
        assert!(!after.contains(id), "the literal chunk {id:?} of the deleted view is freed");
    }
}

#[cfg(feature = "s3")]
mod s3 {
    use super::*;
    use std::collections::BTreeMap;
    use slicefs::{Backend, Location, Parts};
    use storage_s3::{Login, S3Config, S3Store};
    use stub_server::Stub;

    /// The backend of `s3://` stores on the stub, with keys (as in
    /// `fixed_commit_mount_tests`).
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

    /// The classes of the stub, with the reads of the store header in the
    /// class `header` (its tag and the GETs in `header_packs`), as in
    /// `fixed_commit_mount_tests`.
    fn counts(seen: &[(&'static str, String)], header_packs: &BTreeSet<String>) -> BTreeMap<&'static str, usize> {
        let mut out: BTreeMap<&'static str, usize> =
            ["header", "value", "lease", "snap_get", "pack_table_get", "pack_data_get", "other"].iter().map(|c| (*c, 0)).collect();
        for (class, what) in seen {
            let class = if header_packs.contains(what) { "header" } else { class };
            *out.entry(class).or_default() += 1;
        }
        out
    }

    /// D-7 on a tag with a view: `root tar` reads the whole view with
    /// exactly one GET of the snapshot object and no GET of a pack table. The
    /// header, tag record and hold lease requests are counted on their own.
    /// The bytes are the canonical stream of the tree.
    #[test]
    fn a_tag_view_reads_with_one_snapshot_get() {
        let _dog = common::watchdog("a_tag_view_reads_with_one_snapshot_get", LIMIT);
        let stub = Stub::start();
        let dir = TempDir::new().unwrap();
        let local = dir.path().join("local");
        let config = slicefs::Config::builder().local_dir(&local).build().unwrap();
        let app = common::builder(config).backend(Arc::new(StubBackend { url: stub.url.clone() })).build().unwrap();
        let store = PathBuf::from("s3://views/store");
        let src = source(dir.path());
        seed_into(&app, dir.path(), &store, &src, true, "v");
        let _ = stub.seen_with_class();

        // One read of the store header alone: which GETs belong to it.
        slicefs_cli::header::check(&app, &store, slicefs_cli::header::Want::Read).unwrap();
        let one = stub.seen_with_class();
        let of_header = |c: &str| c.starts_with("pack_") || c == "snap_get";
        let header_packs: BTreeSet<String> = one.iter().filter(|(c, _)| of_header(c)).map(|(_, w)| w.clone()).collect();
        let tags = one.iter().filter(|(c, _)| *c == "header").count();
        let header_gets_per_read = one.iter().filter(|(c, _)| of_header(c)).count();
        assert!(!header_packs.is_empty() && tags > 0, "a header read GETs its tag and its pack: {one:?}");

        let mut out = Vec::new();
        let from = slicefs_cli::roots::write_tar(&app, &store, "v", &mut out).expect("root tar works");
        let seen = stub.seen_with_class();
        assert_eq!(from, slicefs_cli::roots::TarFrom::View);
        let c = counts(&seen, &header_packs);
        let header_reads = seen.iter().filter(|(c, _)| *c == "header").count() / tags;
        eprintln!("requests of root tar of a tag with a view: {} (header reads: {header_reads})", c.iter().map(|(k, n)| format!("{k}={n}")).collect::<Vec<_>>().join(" "));
        let header_pack_gets = seen.iter().filter(|(_, w)| header_packs.contains(w)).count();
        assert_eq!(header_pack_gets, header_reads * header_gets_per_read, "the GETs of the header pack are header reads only: {seen:?}");
        assert_eq!(c["snap_get"], 1, "one GET of the snapshot object: {seen:?}");
        assert_eq!(c["pack_table_get"], 0, "no GET of a pack table: {seen:?}");

        let (io, _, commit) = head_of(&app, &store, "v");
        assert!(out == stream_of(io, &commit), "the view is the canonical stream");
    }
}
