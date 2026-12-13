//! `slicefs import STORE TARFILE|-` (OBJ-07, plan 49-18).
//!
//! - D-5 (49-OWNER-DECISIONS): with `--tar-view` the import view keeps every
//!   byte of the input; `root tar` of the tag gives the input bytes back. The
//!   file data of the view is the chunks of the files (no second copy).
//! - Without `--tar-view` the commit object has no view (version 1) and
//!   `root tar` streams the canonical tar of the imported tree.

mod common;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::file::for_each_entry;
use chunk_store::ObjectId;
use metadata::commit::{Commit, View, VIEW_TAR_V1};
use metadata::store::DictMetadataStore;
use metadata::store_io::{get_object, to_id, StoreIo};
use slicefs_cli::tar::tree::{walk_tree, StreamSink};
use slicefs_cli::tar::view::read_view;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeId, InodeMeta, MetadataStore};
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(300);

/// The size of `big.bin`: more than three chunks of the default profile.
const BIG: usize = 200 << 10;

/// The long name of the source tree: more than the 100 bytes of the ustar
/// name field, so the system tar writes a pax or a GNU long-name record.
const LONG: &str = "a-long-name-of-more-than-one-hundred-bytes-so-that-tar-needs-a-long-name-record-for-it-0123456789.txt";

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

/// Sets the mtime of every file and directory below `dir` (and of `dir`) to
/// a fixed time, so two copies of a tree are the same tree.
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

/// The source tree in `dir/src`: nested directories, files of several sizes
/// (empty, small, `big.bin`), a long name, a symlink and two names of one
/// file (a hard link).
fn source(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    for (i, rel) in ["a/b/c", "a/d", "e"].iter().enumerate() {
        std::fs::create_dir_all(src.join(rel)).unwrap();
        std::fs::write(src.join(rel).join(format!("f{i}.txt")), bytes(i as u64, 100 + i * 3_000)).unwrap();
    }
    std::fs::write(src.join("empty"), b"").unwrap();
    std::fs::write(src.join("hello.txt"), b"hello").unwrap();
    std::fs::write(src.join("a/big.bin"), bytes(99, BIG)).unwrap();
    std::fs::write(src.join("a").join(LONG), b"long name").unwrap();
    std::fs::hard_link(src.join("hello.txt"), src.join("e/hello-link")).unwrap();
    std::os::unix::fs::symlink("../a/big.bin", src.join("e/sym")).unwrap();
    fix_times(&src);
    src
}

/// The regular files of the source tree (paths relative to it).
fn files() -> Vec<String> {
    let mut out: Vec<String> = ["a/big.bin", "hello.txt", "e/hello-link", "a/b/c/f0.txt", "a/d/f1.txt", "e/f2.txt", "empty"].iter().map(|s| (*s).to_owned()).collect();
    out.push(format!("a/{LONG}"));
    out
}

/// The system tar of `src` (`tar -cf FILE -C src .`) in `file`; its bytes.
/// On macOS, `COPYFILE_DISABLE` keeps the AppleDouble files out.
fn system_tar(src: &Path, file: &Path) -> Vec<u8> {
    let run = Command::new("tar").env("COPYFILE_DISABLE", "1").arg("-cf").arg(file).arg("-C").arg(src).arg(".").output().unwrap();
    assert!(run.status.success(), "tar -cf: {}", String::from_utf8_lossy(&run.stderr));
    std::fs::read(file).unwrap()
}

/// Runs the `slicefs` binary with `args`, and `stdin` on its input.
fn slicefs_in(args: &[&OsStr], stdin: Option<&[u8]>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_slicefs"));
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = cmd.spawn().expect("run slicefs");
    if let Some(data) = stdin {
        // The input goes from another thread: the child can fill its
        // output pipes before it reads all of its input.
        let mut pipe = child.stdin.take().unwrap();
        let data = data.to_vec();
        let feed = std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        });
        let out = child.wait_with_output().unwrap();
        feed.join().unwrap();
        return out;
    }
    child.wait_with_output().unwrap()
}

/// Runs the `slicefs` binary with `args`.
fn slicefs(args: &[&OsStr]) -> Output {
    slicefs_in(args, None)
}

/// `slicefs import STORE INPUT` with the further `args`.
fn import(store: &Path, input: &Path, args: &[&str]) -> Output {
    let mut all: Vec<&OsStr> = vec![OsStr::new("import"), store.as_os_str(), input.as_os_str()];
    all.extend(args.iter().map(OsStr::new));
    slicefs(&all)
}

/// `import` that must work; its stdout.
fn import_ok(store: &Path, input: &Path, args: &[&str]) -> String {
    let out = import(store, input, args);
    assert!(out.status.success(), "import {}: {}", input.display(), String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// `slicefs root tar STORE REF`; the command must work. Its stdout.
fn root_tar(store: &Path, sel: &str) -> Vec<u8> {
    let out = slicefs(&[OsStr::new("root"), OsStr::new("tar"), store.as_os_str(), OsStr::new(sel)]);
    assert!(out.status.success(), "root tar {sel}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// The node store of the head commit of the tag `tag`, its commit object key
/// and the decoded commit object.
fn head_of(app: &slicefs::App, store: &Path, tag: &str) -> (StoreIo, ObjectKey, Commit) {
    let (io, engine) = slicefs_cli::open::store_io_read_tag(app, store, tag, false).expect("the tag opens");
    let head = metadata::commit::read_head(io.store(), &engine).expect("the head commit reads");
    let commit = Commit::decode(&get_object(io.store(), &head.commit).unwrap()).expect("the commit object decodes");
    (io, head.commit, commit)
}

/// The tree of the tag `tag`, loaded, and its chunk store.
fn tree_of(app: &slicefs::App, store: &Path, tag: &str) -> (DictMetadataStore, Arc<chunk_store::ChunkStore>, Commit) {
    let (io, _, commit) = head_of(app, store, tag);
    let cs = Arc::clone(io.store());
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &commit.tree).expect("the tree loads");
    (meta, cs, commit)
}

/// A fresh canonical stream of the tree of `meta`.
fn stream_of(meta: &DictMetadataStore, cs: &chunk_store::ChunkStore) -> Vec<u8> {
    let mut sink = StreamSink::new(Vec::new(), cs);
    walk_tree(meta, cs, &mut sink).expect("the walk works");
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

/// The inode at the path `path` of the tree (`""`: the root), or `None`.
fn ino_at(meta: &DictMetadataStore, path: &str) -> Option<InodeId> {
    let mut ino: InodeId = 1;
    for part in path.split('/').filter(|p| !p.is_empty()) {
        ino = meta.lookup_name(ino, part.as_bytes()).ok()?;
    }
    Some(ino)
}

/// The inode at the path `path`; the path must be there.
fn meta_at(meta: &DictMetadataStore, path: &str) -> InodeMeta {
    let ino = ino_at(meta, path).unwrap_or_else(|| panic!("{path} is in the tree"));
    meta.get_inode(ino).unwrap()
}

/// The bytes of the content of the inode at `path` (a file or a symlink).
fn content_at(meta: &DictMetadataStore, cs: &chunk_store::ChunkStore, path: &str) -> Vec<u8> {
    let ino = ino_at(meta, path).unwrap_or_else(|| panic!("{path} is in the tree"));
    let key = meta.get_manifest(ino).unwrap()[0];
    slicefs_cli::content::get_all(cs, &key).expect("the content reads")
}

/// D-5: the system tar of a tree (a long name, a symlink, a hard link)
/// imports with `--tar-view` into a new store. Each file of the tag reads
/// back with the bytes of the source; `root tar` of the tag gives the input
/// bytes (so the same SHA-256); the file data of the view is the chunks of
/// the files.
#[test]
fn the_import_view_keeps_every_byte() {
    let _dog = common::watchdog("the_import_view_keeps_every_byte", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let input = system_tar(&src, &dir.path().join("in.tar"));
    let store = dir.path().join("store");

    let line = import_ok(&store, &dir.path().join("in.tar"), &["--tar-view", "--name", "t"]);
    assert!(line.trim_end().ends_with(" t"), "import prints the tag ID and its name: {line:?}");

    let (meta, cs, commit) = tree_of(&app, &store, "t");
    for rel in files() {
        assert!(content_at(&meta, &cs, &rel) == std::fs::read(src.join(&rel)).unwrap(), "{rel} reads back with the bytes of the source");
    }
    assert_eq!(content_at(&meta, &cs, "e/sym"), b"../a/big.bin", "the symlink keeps its target");
    assert_eq!(meta_at(&meta, "e/sym").mode & 0o170_000, 0o120_000, "e/sym is a symlink");
    assert_eq!(ino_at(&meta, "hello.txt"), ino_at(&meta, "e/hello-link"), "the hard link names the same inode");
    assert_eq!(meta_at(&meta, "hello.txt").nlinks, 2, "the file has two names");

    let view = commit.view.expect("the commit links a view");
    assert_eq!(view.kind, VIEW_TAR_V1);
    let stored = view_bytes(&cs, &view);
    assert!(stored == input, "the view ({} bytes) is the input ({} bytes)", stored.len(), input.len());
    assert!(root_tar(&store, "t") == input, "root tar gives the input bytes");

    // The view names every chunk of big.bin by its ID: no second copy.
    let in_view: BTreeSet<(ObjectId, u64)> = entries(&cs, to_id(&view.root)).into_iter().collect();
    let big = meta.get_manifest(ino_at(&meta, "a/big.bin").unwrap()).unwrap()[0];
    let of_big = entries(&cs, to_id(&big));
    assert!(of_big.len() >= 3, "big.bin has {} chunks", of_big.len());
    for e in &of_big {
        assert!(in_view.contains(e), "the chunk {:?} of big.bin is in the view by ID", e.0);
    }
}

/// Without `--tar-view` the commit object has no view and stays version 1;
/// `root tar` streams the canonical tar of the imported tree.
#[test]
fn an_import_without_tar_view_streams_the_canonical_tar() {
    let _dog = common::watchdog("an_import_without_tar_view_streams_the_canonical_tar", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let file = dir.path().join("in.tar");
    system_tar(&src, &file);
    let store = dir.path().join("store");

    import_ok(&store, &file, &["--name", "plain"]);
    let (io, key, commit) = head_of(&app, &store, "plain");
    assert!(commit.view.is_none(), "no view");
    assert_eq!(get_object(io.store(), &key).unwrap()[18], 1, "the commit object is version 1");
    let (meta, cs, _) = tree_of(&app, &store, "plain");
    for rel in files() {
        assert!(content_at(&meta, &cs, &rel) == std::fs::read(src.join(&rel)).unwrap(), "{rel} reads back");
    }
    assert!(root_tar(&store, "plain") == stream_of(&meta, &cs), "root tar is the canonical stream of the tree");
}
