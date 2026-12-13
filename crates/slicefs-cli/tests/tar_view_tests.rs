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

/// Seed `src` into `store` with `--tar-view` when `view`, and `--name` when
/// `name` is given.
fn seed_into(app: &slicefs::App, dir: &Path, store: &Path, src: &Path, view: bool, name: Option<&str>) {
    let opts = seed::SeedOptions {
        tar_view: view,
        name: name.map(str::to_owned),
        scratch: Some(dir.join("scratch")),
        ..seed::SeedOptions::default()
    };
    seed::run_seed_opts(app, store, src, &opts).expect("the seed works");
}

/// The node store of the head commit of a ref (the tag `tag`, else the branch
/// of this host), its commit object key and the decoded commit object.
fn head_of(app: &slicefs::App, store: &Path, tag: Option<&str>) -> (StoreIo, ObjectKey, Commit) {
    let (io, engine) = match tag {
        Some(t) => slicefs_cli::open::store_io_read_tag(app, store, t, false).expect("the tag opens"),
        None => {
            let (io, c) = slicefs_cli::open::store_io_read_branch(app, store, &common::branch()).expect("the branch opens");
            (io, c.expect("the seed made a commit"))
        }
    };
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
/// its ID. Both seed paths: the branch of this host (a new store) and a new
/// tag (the lean writer of `--name`).
#[test]
fn the_stored_view_equals_a_fresh_stream() {
    let _dog = common::watchdog("the_stored_view_equals_a_fresh_stream", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());

    for tag in [None, Some("t")] {
        let store = dir.path().join(format!("store-{}", tag.unwrap_or("branch")));
        seed_into(&app, dir.path(), &store, &src, true, tag);
        let (io, _, commit) = head_of(&app, &store, tag);
        let view = commit.view.unwrap_or_else(|| panic!("{tag:?}: the head commit links a view"));
        assert_eq!(view.kind, VIEW_TAR_V1);
        let cs = Arc::clone(io.store());
        let stored = view_bytes(&cs, &view);
        let big = content_key(head_of(&app, &store, tag).0, &commit, b"a/big.bin");
        let fresh = stream_of(io, &commit);
        assert!(stored == fresh, "{tag:?}: the view ({} bytes) is the fresh stream ({} bytes)", stored.len(), fresh.len());
        extract_and_check(&dir.path().join(format!("x-{}", tag.unwrap_or("branch"))), &stored, &src);

        // The view shares the chunks of the files: every chunk of big.bin is
        // a level-0 entry of the view, with its length.
        let in_view: BTreeSet<(ObjectId, u64)> = entries(&cs, to_id(&view.root)).into_iter().collect();
        let of_big = entries(&cs, to_id(&big));
        assert!(of_big.len() >= 3, "big.bin has {} chunks", of_big.len());
        for e in &of_big {
            assert!(in_view.contains(e), "{tag:?}: the chunk {:?} of big.bin is in the view by ID", e.0);
        }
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
    seed_into(&app, dir.path(), &store, &src, false, None);
    let (io, key, commit) = head_of(&app, &store, None);
    assert!(commit.view.is_none(), "no view");
    let raw = get_object(io.store(), &key).unwrap();
    assert_eq!(raw[18], 1, "the commit object is version 1");
}
