//! `slicefs import STORE TARFILE|-` (OBJ-07, plan 49-18).
//!
//! - D-5 (49-OWNER-DECISIONS): with `--tar-view` the import view keeps every
//!   byte of the input; `root tar` of the tag gives the input bytes back. The
//!   file data of the view is the chunks of the files (no second copy).
//! - Without `--tar-view` the commit object has no view (version 1) and
//!   `root tar` streams the canonical tar of the imported tree.

pub mod common;

use std::collections::{BTreeMap, BTreeSet};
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

/// `slicefs store create DIR/store`; the command must work. The path of the
/// store.
fn new_store(dir: &Path) -> PathBuf {
    let store = dir.join("store");
    let out = slicefs(&[OsStr::new("store"), OsStr::new("create"), store.as_os_str()]);
    assert!(out.status.success(), "store create: {}", String::from_utf8_lossy(&out.stderr));
    store
}

/// `slicefs import STORE INPUT` with the further `args`. The store must be
/// there (`store create` makes it before the first import).
fn import(store: &Path, input: &Path, args: &[&str]) -> Output {
    assert!(store.is_dir(), "{} is made with store create first", store.display());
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
    let store = new_store(dir.path());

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
    let store = new_store(dir.path());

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

// ── The D-5 tree rules ───────────────────────────────────────────────────────

use slicefs_cli::tar::canon::{EntryKind, TarEntry, TarWriter};

/// One member of a test archive: the entry and the data of a file.
struct Member {
    entry: TarEntry,
    data: Vec<u8>,
}

/// A file member `path` with `data`, mode `mode` and mtime `mtime`.
fn file(path: &str, data: &[u8], mode: u32, mtime: i64) -> Member {
    let entry = TarEntry { path: path.into(), kind: EntryKind::File { size: data.len() as u64 }, mode, uid: 0, gid: 0, mtime };
    Member { entry, data: data.to_vec() }
}

/// A member of the kind `kind` at `path` with no data.
fn other(path: &str, kind: EntryKind, mode: u32, mtime: i64) -> Member {
    Member { entry: TarEntry { path: path.into(), kind, mode, uid: 0, gid: 0, mtime }, data: Vec::new() }
}

/// A directory member.
fn dir_member(path: &str, mode: u32, mtime: i64) -> Member {
    other(path, EntryKind::Dir, mode, mtime)
}

/// The tar of `members` (the canonical writer of plan 49-02).
fn archive(members: &[Member]) -> Vec<u8> {
    let mut w = TarWriter::new(Vec::new());
    for m in members {
        let mut data: &[u8] = &m.data;
        let src: Option<&mut dyn std::io::Read> = matches!(m.entry.kind, EntryKind::File { size } if size > 0).then_some(&mut data);
        w.entry(&m.entry, src).expect("the test archive writes");
    }
    w.finish().unwrap()
}

/// Writes `bytes` to the file `name` in `dir`; its path.
fn put_file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

/// The type bits of a mode.
const S_IFMT: u32 = 0o170_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;

/// D-5: the last member of a path wins: file over file, file over a
/// directory (its subtree goes, a hard link into it keeps its inode), a
/// directory over a file. A directory member over a directory sets its mode
/// and mtime and keeps its entries; the mtime of a directory member stays
/// when later members add names to it. The view still keeps every byte.
#[test]
fn the_last_member_wins() {
    let _dog = common::watchdog("the_last_member_wins", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let input = archive(&[
        file("a", b"one", 0o644, 10),
        file("a", b"two", 0o600, 20),
        file("d/x", b"x", 0o644, 1),
        file("d", b"file-d", 0o644, 2),
        file("f", b"f", 0o644, 3),
        dir_member("f/", 0o750, 30),
        file("g/y", b"y", 0o644, 4),
        dir_member("g", 0o711, 12_345),
        dir_member("h", 0o755, 777),
        file("h/z", b"z", 0o644, 5),
        file("h/w", b"w", 0o644, 6),
        file("k/n", b"n", 0o644, 7),
        other("m", EntryKind::HardLink { target: b"k/n".to_vec() }, 0o644, 7),
        file("k", b"kfile", 0o644, 8),
    ]);
    let tar = put_file(dir.path(), "wins.tar", &input);
    let store = new_store(dir.path());
    import_ok(&store, &tar, &["--tar-view", "--name", "w"]);

    let (meta, cs, _) = tree_of(&app, &store, "w");
    let a = meta_at(&meta, "a");
    assert_eq!((content_at(&meta, &cs, "a"), a.mode, a.mtime_sec), (b"two".to_vec(), S_IFREG | 0o600, 20), "a: the second file wins");
    assert_eq!(content_at(&meta, &cs, "d"), b"file-d", "d: the file wins over the directory");
    assert!(ino_at(&meta, "d/x").is_none(), "d/x went with the directory");
    let f = meta_at(&meta, "f");
    assert_eq!((f.mode, f.mtime_sec), (S_IFDIR | 0o750, 30), "f: the directory wins over the file");
    let g = meta_at(&meta, "g");
    assert_eq!((g.mode, g.mtime_sec, g.uid, g.gid), (S_IFDIR | 0o711, 12_345, 0, 0), "g: the member sets the implied directory");
    assert_eq!(content_at(&meta, &cs, "g/y"), b"y", "g keeps its entries");
    assert_eq!(meta_at(&meta, "h").mtime_sec, 777, "h keeps the mtime of its member after later names");
    assert_eq!(content_at(&meta, &cs, "k"), b"kfile", "k: the file wins over the directory");
    let m = meta_at(&meta, "m");
    assert_eq!((content_at(&meta, &cs, "m"), m.nlinks), (b"n".to_vec(), 1), "m keeps the inode of k/n with one link");
    assert!(root_tar(&store, "w") == input, "the view keeps every byte");
}

/// D-5: the parents that no member names (and the root) get mode 0755, uid
/// 0, gid 0 and mtime 0.
#[test]
fn implied_parents_get_fixed_metadata() {
    let _dog = common::watchdog("implied_parents_get_fixed_metadata", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let mut r = file("p/q/r", b"r", 0o640, 99);
    (r.entry.uid, r.entry.gid) = (5, 6);
    let tar = put_file(dir.path(), "implied.tar", &archive(&[r]));
    let store = new_store(dir.path());
    import_ok(&store, &tar, &["--name", "i"]);

    let (meta, _, _) = tree_of(&app, &store, "i");
    for path in ["", "p", "p/q"] {
        let m = meta_at(&meta, path);
        assert_eq!((m.mode, m.uid, m.gid, m.mtime_sec, m.mtime_nsec), (S_IFDIR | 0o755, 0, 0, 0, 0), "{path:?} has the fixed metadata");
    }
    let r = meta_at(&meta, "p/q/r");
    assert_eq!((r.mode, r.uid, r.gid, r.mtime_sec), (S_IFREG | 0o640, 5, 6, 99), "the member keeps its own metadata");
}

/// A parent that is not a directory (a file, a symlink) is replaced by an
/// implied directory: the later member wins, and no symlink is followed.
#[test]
fn a_parent_that_is_no_directory_is_replaced() {
    let _dog = common::watchdog("a_parent_that_is_no_directory_is_replaced", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let tar = put_file(
        dir.path(),
        "parents.tar",
        &archive(&[
            file("s", b"s", 0o644, 1),
            file("s/t", b"t", 0o644, 2),
            dir_member("real", 0o755, 3),
            other("ln", EntryKind::Symlink { target: b"real".to_vec() }, 0o777, 4),
            file("ln/u", b"u", 0o644, 5),
        ]),
    );
    let store = new_store(dir.path());
    import_ok(&store, &tar, &["--name", "p"]);

    let (meta, cs, _) = tree_of(&app, &store, "p");
    assert_eq!(meta_at(&meta, "s").mode, S_IFDIR | 0o755, "s is now an implied directory");
    assert_eq!(content_at(&meta, &cs, "s/t"), b"t");
    assert_eq!(meta_at(&meta, "ln").mode & S_IFMT, S_IFDIR, "ln is now a directory: the symlink was not followed");
    assert_eq!(content_at(&meta, &cs, "ln/u"), b"u");
    assert!(ino_at(&meta, "real/u").is_none(), "nothing went into the symlink target");
}

/// The tags of the store that are not names of the system (`root list`).
fn tags(store: &Path) -> String {
    let out = slicefs(&[OsStr::new("root"), OsStr::new("list"), store.as_os_str()]);
    assert!(out.status.success(), "root list: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().lines().filter(|l| !l.contains("sys/")).collect::<Vec<_>>().join("\n")
}

/// Sets the path field of the first header block at `at` to `path` (at most
/// 100 bytes) and writes its checksum again.
fn patch_path(tar: &mut [u8], at: usize, path: &[u8]) {
    let block = &mut tar[at..at + 512];
    block[..100].fill(0);
    block[..path.len()].copy_from_slice(path);
    block[148..156].fill(b' ');
    let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
    block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}

/// D-5: an absolute path, a `..` part and a hard link to a path that is not
/// in the tree each fail the import; the text names the byte offset of the
/// member and its path; the store has no new tag.
#[test]
fn unsafe_members_fail_the_import() {
    let _dog = common::watchdog("unsafe_members_fail_the_import", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    let good = put_file(dir.path(), "good.tar", &archive(&[file("ok.txt", b"ok", 0o644, 1)]));
    import_ok(&store, &good, &["--name", "base"]);
    let before = tags(&store);
    assert!(before.contains("base"), "the store has the tag base: {before}");

    // Each bad member comes after one good member: its header is at 1024.
    let mut absolute = archive(&[file("ok.txt", b"ok", 0o644, 1), file("Xetc/x", b"x", 0o644, 1)]);
    patch_path(&mut absolute, 1024, b"/etc/x");
    let dotdot = archive(&[file("ok.txt", b"ok", 0o644, 1), file("a/../b", b"b", 0o644, 1)]);
    let missing = archive(&[file("ok.txt", b"ok", 0o644, 1), other("l", EntryKind::HardLink { target: b"missing".to_vec() }, 0o644, 1)]);
    for (name, bytes, path, why) in [("absolute", absolute, "/etc/x", "absolute"), ("dotdot", dotdot, "a/../b", "'..'"), ("missing", missing, "(l)", "missing")] {
        let tar = put_file(dir.path(), &format!("{name}.tar"), &bytes);
        for view in [false, true] {
            let mut args = vec!["--name", name];
            if view {
                args.push("--tar-view");
            }
            let out = import(&store, &tar, &args);
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{name}: the import fails: {err}");
            assert!(err.contains("byte 1024"), "{name}: the text names the offset: {err}");
            assert!(err.contains(path), "{name}: the text names the path: {err}");
            assert!(err.contains(why), "{name}: the text names the cause: {err}");
            assert!(out.stdout.is_empty(), "{name}: no tag line");
            assert_eq!(tags(&store), before, "{name}: the store has no new tag");
        }
    }
}

/// The fixture archive `name` of the scanner tests (plan 49-12).
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../slicefs/tests/fixtures/tar-import").join(name)
}

/// D-5: the bytes after the end blocks (trailer.tar: 1,000 bytes that are
/// not zero) stay in the view; so do the pax global records, the GNU long
/// records and the ustar prefix of the other fixtures. A uid past 32 bits
/// (base256.tar) fails the import.
#[test]
fn the_trailer_is_kept() {
    let _dog = common::watchdog("the_trailer_is_kept", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    for (i, name) in ["trailer.tar", "gnu-long.tar", "pax-global.tar", "ustar-prefix.tar"].into_iter().enumerate() {
        let input = std::fs::read(fixture(name)).unwrap();
        let tag = format!("t{i}");
        import_ok(&store, &fixture(name), &["--tar-view", "--name", &tag]);
        assert!(root_tar(&store, &tag) == input, "{name}: root tar gives the input bytes");
    }
    let out = import(&store, &fixture("base256.tar"), &["--name", "big"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "a uid past 32 bits fails: {err}");
    assert!(err.contains("uid") && err.contains("byte 0"), "the text names the uid and the offset: {err}");
}

// ── stdin, names and the canonical fixed point ───────────────────────────────

/// `slicefs import STORE -` with the tar on stdin gives the same tree and the
/// same view as the file form.
#[test]
fn import_reads_stdin() {
    let _dog = common::watchdog("import_reads_stdin", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let file = dir.path().join("in.tar");
    let input = system_tar(&src, &file);
    let store = new_store(dir.path());
    import_ok(&store, &file, &["--tar-view", "--name", "from-file"]);
    let args = [OsStr::new("import"), store.as_os_str(), OsStr::new("-"), OsStr::new("--tar-view"), OsStr::new("--name"), OsStr::new("from-stdin")];
    let out = slicefs_in(&args, Some(&input));
    assert!(out.status.success(), "import -: {}", String::from_utf8_lossy(&out.stderr));

    let (_, _, a) = head_of(&app, &store, "from-file");
    let (_, _, b) = head_of(&app, &store, "from-stdin");
    assert_eq!(a.tree, b.tree, "the same tree");
    assert_eq!(a.view.map(|v| v.root), b.view.map(|v| v.root), "the same view");
    assert!(root_tar(&store, "from-stdin") == input, "root tar gives the input bytes");
}

// ── The #623 rules of --name ────────────────────────────────────────────────

/// The size of each file of a store, and the bytes of the files of the
/// names, the leases and the collector (as in `seed_repeat_tests.rs`).
#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    sizes: BTreeMap<PathBuf, u64>,
    bytes: BTreeMap<PathBuf, Vec<u8>>,
}

fn snapshot(store: &Path) -> Snapshot {
    let mut snap = Snapshot { sizes: BTreeMap::new(), bytes: BTreeMap::new() };
    let mut todo = vec![store.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let e = e.unwrap();
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            let rel = e.path().strip_prefix(store).unwrap().to_path_buf();
            if m.is_dir() {
                todo.push(e.path());
                continue;
            }
            snap.sizes.insert(rel.clone(), m.len());
            if ["name", "lease", "gc"].iter().any(|top| rel.starts_with(top)) {
                snap.bytes.insert(rel, std::fs::read(e.path()).unwrap());
            }
        }
    }
    snap
}

/// The stdout and the stderr of a command, as text.
fn texts(out: &Output) -> (String, String) {
    (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// An import that must be refused with exit 1 and must change no file of
/// the store; its stderr.
fn import_refused(store: &Path, input: &Path, args: &[&str]) -> String {
    let before = snapshot(store);
    let out = import(store, input, args);
    let (stdout, stderr) = texts(&out);
    assert_eq!(out.status.code(), Some(1), "import {args:?}: {stderr}");
    assert!(stdout.is_empty(), "import {args:?}: no tag line: {stdout:?}");
    assert!(snapshot(store) == before, "the refused import {args:?} changed the store");
    stderr
}

/// CLI-04 for import: the same import of the same archive, 3 more times,
/// exits 0, writes no file of the store and prints the same text each time
/// (the ID line of the tag and the same-tree note). With and without
/// `--tar-view`.
#[test]
fn a_repeat_of_the_same_import_writes_nothing() {
    let _dog = common::watchdog("a_repeat_of_the_same_import_writes_nothing", LIMIT);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let tar = dir.path().join("in.tar");
    system_tar(&src, &tar);
    for (name, args) in [("base", &["--name", "base"][..]), ("viewed", &["--tar-view", "--name", "viewed"][..])] {
        let store = new_store(&dir.path().join(name));
        let first = import(&store, &tar, args);
        let (stdout, stderr) = texts(&first);
        assert!(first.status.success(), "{name}: run 1: {stderr}");
        assert!(stdout.trim_end().ends_with(&format!(" {name}")), "{name}: the tag line: {stdout:?}");
        assert_eq!(stderr, "", "{name}: run 1 prints no note");
        let after = snapshot(&store);
        let mut runs = Vec::new();
        for run in 2..=4 {
            let out = import(&store, &tar, args);
            assert!(out.status.success(), "{name}: run {run}: {}", texts(&out).1);
            assert!(snapshot(&store) == after, "{name}: run {run} changed the store");
            runs.push(texts(&out));
        }
        let note = format!("note: tag {name} exists with the same tree; nothing was made\n");
        for (i, (o, e)) in runs.iter().enumerate() {
            assert_eq!(o, &stdout, "{name}: run {}: the same tag line as run 1", i + 2);
            assert_eq!(e, &note, "{name}: run {}: the same-tree note only", i + 2);
        }
    }
}

/// A repeat on stdin (`-`) of an archive that a file import made: the input
/// is read once (by the hash-only pass), and the result is the same as for
/// the file. With `--tar-view`, so the view of stdin is compared too.
#[test]
fn a_repeat_on_stdin_reads_the_input_once() {
    let _dog = common::watchdog("a_repeat_on_stdin_reads_the_input_once", LIMIT);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let file = dir.path().join("in.tar");
    let input = system_tar(&src, &file);
    let store = new_store(dir.path());
    let first = import_ok(&store, &file, &["--tar-view", "--name", "base"]);
    let after = snapshot(&store);
    let args = [OsStr::new("import"), store.as_os_str(), OsStr::new("-"), OsStr::new("--tar-view"), OsStr::new("--name"), OsStr::new("base")];
    let out = slicefs_in(&args, Some(&input));
    let (stdout, stderr) = texts(&out);
    assert!(out.status.success(), "import -: {stderr}");
    assert_eq!(stdout, first, "the tag line of the file import");
    assert_eq!(stderr, "note: tag base exists with the same tree; nothing was made\n");
    assert!(snapshot(&store) == after, "the repeat on stdin changed the store");
}

/// The same name with an archive of another tree is refused with exit 1 and
/// the #623 text, and writes nothing.
#[test]
fn same_name_other_tree_is_refused() {
    let _dog = common::watchdog("same_name_other_tree_is_refused", LIMIT);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let tar = dir.path().join("in.tar");
    system_tar(&src, &tar);
    let other = put_file(dir.path(), "other.tar", &archive(&[file("x", b"x", 0o644, 1)]));
    let store = new_store(dir.path());
    import_ok(&store, &tar, &["--name", "base"]);
    for args in [&["--name", "base"][..], &["--tar-view", "--name", "base"][..]] {
        let err = import_refused(&store, &other, args);
        assert_eq!(err, "slicefs import error: tag base is taken by another tree\n", "{args:?}");
    }
}

/// `--tar-view` with the name of a tag of the same tree: a tag with no view
/// is refused, and so is a tag whose view has other bytes of the same tree
/// (bytes after the end blocks). Nothing is written. With no `--tar-view`
/// the view is not compared.
#[test]
fn same_tree_other_view_is_refused() {
    let _dog = common::watchdog("same_tree_other_view_is_refused", LIMIT);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let one = dir.path().join("one.tar");
    let input = system_tar(&src, &one);
    let mut longer = input.clone();
    longer.extend_from_slice(&[0u8; 512]);
    let longer = put_file(dir.path(), "longer.tar", &longer);
    let store = new_store(dir.path());

    import_ok(&store, &one, &["--name", "plain"]);
    let err = import_refused(&store, &one, &["--tar-view", "--name", "plain"]);
    assert_eq!(err, "slicefs import error: the tag plain exists with the same tree but has no tar view; use another name\n");

    import_ok(&store, &one, &["--tar-view", "--name", "base"]);
    let err = import_refused(&store, &longer, &["--tar-view", "--name", "base"]);
    assert_eq!(err, "slicefs import error: the tag base exists with the same tree but has another tar view; use another name\n");
    assert!(root_tar(&store, "base") == input, "base did not change");
    let out = import(&store, &longer, &["--name", "base"]);
    assert!(out.status.success(), "no --tar-view: the trees are compared only: {}", texts(&out).1);
}

/// Another name of the same tree makes the new tag, and a note names the
/// tag that has the tree.
#[test]
fn other_name_same_tree_makes_a_tag_and_a_note() {
    let _dog = common::watchdog("other_name_same_tree_makes_a_tag_and_a_note", LIMIT);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let tar = dir.path().join("in.tar");
    system_tar(&src, &tar);
    let store = new_store(dir.path());
    let first = import_ok(&store, &tar, &["--name", "base"]);
    let out = import(&store, &tar, &["--name", "second"]);
    let (stdout, stderr) = texts(&out);
    assert!(out.status.success(), "{stderr}");
    let (id, name) = stdout.trim_end().split_once(' ').unwrap_or_else(|| panic!("ID NAME: {stdout:?}"));
    assert_eq!(name, "second", "{stdout:?}");
    assert!(!first.starts_with(id), "a new tag: {stdout:?} {first:?}");
    assert_eq!(stderr, "note: the tree is the same as tag base\n");
    assert!(tags(&store).contains("second"), "the tag second is made");
}

/// `import` with no `--name` is a usage error (exit 2) that names the flag.
#[test]
fn import_needs_a_name() {
    let _dog = common::watchdog("import_needs_a_name", LIMIT);
    let dir = TempDir::new().unwrap();
    let tar = put_file(dir.path(), "in.tar", &archive(&[file("x", b"x", 0o644, 1)]));
    let store = new_store(dir.path());
    let before = snapshot(&store);
    let out = import(&store, &tar, &[]);
    assert_eq!(out.status.code(), Some(2), "{}", texts(&out).1);
    assert!(texts(&out).1.contains("--name <NAME>"), "{}", texts(&out).1);
    assert!(snapshot(&store) == before, "a usage error writes nothing");
}

/// The canonical tar is a fixed point: `root tar` of a seeded tree, imported
/// with `--tar-view`, gives a view equal to the input, and the canonical walk
/// of the imported tree gives the same bytes again.
#[test]
fn a_canonical_tar_is_a_fixed_point() {
    let _dog = common::watchdog("a_canonical_tar_is_a_fixed_point", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let seeded = new_store(&dir.path().join("seeded"));
    let out = slicefs(&[OsStr::new("seed"), seeded.as_os_str(), src.as_os_str(), OsStr::new("--name"), OsStr::new("s")]);
    assert!(out.status.success(), "seed: {}", String::from_utf8_lossy(&out.stderr));
    let canonical = root_tar(&seeded, "s");
    let file = put_file(dir.path(), "canonical.tar", &canonical);

    let store = new_store(dir.path());
    import_ok(&store, &file, &["--tar-view", "--name", "i"]);
    let (meta, cs, commit) = tree_of(&app, &store, "i");
    assert!(view_bytes(&cs, &commit.view.expect("a view")) == canonical, "the view is the input");
    assert!(stream_of(&meta, &cs) == canonical, "the canonical walk of the imported tree gives the same bytes");
}

// ── The counts of --dedup-from ───────────────────────────────────────────────

/// The numbers of the `dedup-from:` line of `stderr`: found, reads, unread.
fn base_counts_line(stderr: &str) -> Option<(u64, u64, u64)> {
    let line = stderr.lines().find(|l| l.starts_with("dedup-from: "))?;
    let nums: Vec<u64> = line.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect();
    assert_eq!(nums.len(), 3, "three counts in {line:?}");
    Some((nums[0], nums[1], nums[2]))
}

/// With `--dedup-from`, `seed` and `import` print the counts of the base
/// lookup (plan 49-16, `ChunkStore::base_counts`) as one line on stderr;
/// stdout keeps the tag line only. With no `--dedup-from`, no such line.
#[test]
fn dedup_from_prints_the_base_counts() {
    let _dog = common::watchdog("dedup_from_prints_the_base_counts", LIMIT);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let file = dir.path().join("in.tar");
    system_tar(&src, &file);
    let store = new_store(dir.path());

    let plain = import(&store, &file, &["--name", "a"]);
    assert!(plain.status.success(), "import a: {}", String::from_utf8_lossy(&plain.stderr));
    assert_eq!(base_counts_line(&String::from_utf8_lossy(&plain.stderr)), None, "no --dedup-from: no counts");

    let imported = import(&store, &file, &["--name", "b", "--dedup-from", "a"]);
    let seeded = slicefs(&[OsStr::new("seed"), store.as_os_str(), src.as_os_str(), OsStr::new("--name"), OsStr::new("c"), OsStr::new("--dedup-from"), OsStr::new("a")]);
    for (what, out, tag) in [("import", imported, "b"), ("seed", seeded, "c")] {
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{what}: {err}");
        let (_, reads, unread) = base_counts_line(&err).unwrap_or_else(|| panic!("{what}: the counts line is on stderr: {err}"));
        assert!(reads >= 1, "{what}: the base was read ({reads} reads)");
        assert_eq!(unread, 0, "{what}: the base is there");
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(stdout.lines().count(), 1, "{what}: stdout is the tag line: {stdout:?}");
        assert!(stdout.trim_end().ends_with(&format!(" {tag}")), "{what}: the tag line: {stdout:?}");
    }
}

/// A directory keeps the mtime of its member: the member comes first, then
/// 300 files, an implied subdirectory with a file, a file over a file, and a
/// file over that subdirectory (its subtree goes) are added under it. No
/// later name changes the mtime (the import sets it when the member comes).
#[test]
fn a_directory_keeps_the_mtime_of_its_member() {
    let _dog = common::watchdog("a_directory_keeps_the_mtime_of_its_member", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let mut members = vec![dir_member("big", 0o750, 4_242)];
    members.extend((0..300).map(|i| file(&format!("big/f{i}"), format!("{i}").as_bytes(), 0o644, 1_000 + i)));
    members.push(file("big/sub/x", b"x", 0o644, 9));
    members.push(file("big/f0", b"again", 0o644, 10));
    members.push(file("big/sub", b"file-sub", 0o644, 11));
    let tar = put_file(dir.path(), "mtime.tar", &archive(&members));
    let store = new_store(dir.path());
    import_ok(&store, &tar, &["--name", "m"]);

    let (meta, cs, _) = tree_of(&app, &store, "m");
    let big = meta_at(&meta, "big");
    assert_eq!((big.mode, big.mtime_sec, big.mtime_nsec), (S_IFDIR | 0o750, 4_242, 0), "big keeps the mtime of its member");
    assert_eq!(content_at(&meta, &cs, "big/f299"), b"299", "the names are there");
    assert_eq!(content_at(&meta, &cs, "big/f0"), b"again");
    assert_eq!(content_at(&meta, &cs, "big/sub"), b"file-sub");
}

// ── Special members, hard links and the refusals of the tree ─────────────────

const S_IFIFO: u32 = 0o010_000;
const S_IFCHR: u32 = 0o020_000;
const S_IFBLK: u32 = 0o060_000;

/// A FIFO, a char device and a block device member are stored with their
/// mode, mtime and device numbers (Q-49-2: the stored form), and have no
/// content. With no view, `root tar` gives the canonical tar of the tree,
/// which scans back to the same three members.
#[test]
fn special_members_are_imported() {
    let _dog = common::watchdog("special_members_are_imported", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let input = archive(&[
        other("dev/null", EntryKind::Char { major: 1, minor: 3 }, 0o666, 41),
        other("dev/sda", EntryKind::Block { major: 8, minor: 0x1_2345 }, 0o660, 42),
        other("pipe", EntryKind::Fifo, 0o640, 43),
    ]);
    let tar = put_file(dir.path(), "special.tar", &input);
    let store = new_store(dir.path());
    import_ok(&store, &tar, &["--name", "s"]);

    let (meta, _, _) = tree_of(&app, &store, "s");
    let null = meta_at(&meta, "dev/null");
    assert_eq!((null.mode, null.mtime_sec), (S_IFCHR | 0o666, 41));
    assert_eq!(slicefs_cli::tar::tree::rdev_numbers(null.rdev), (1, 3), "the char device keeps its numbers");
    let sda = meta_at(&meta, "dev/sda");
    assert_eq!((sda.mode, sda.mtime_sec), (S_IFBLK | 0o660, 42));
    assert_eq!(slicefs_cli::tar::tree::rdev_numbers(sda.rdev), (8, 0x1_2345), "the block device keeps its numbers");
    let pipe = meta_at(&meta, "pipe");
    assert_eq!((pipe.mode, pipe.mtime_sec, pipe.size), (S_IFIFO | 0o640, 43, 0));
    for path in ["dev/null", "dev/sda", "pipe"] {
        let ino = ino_at(&meta, path).unwrap();
        assert!(meta.get_manifest(ino).map_or(true, |m| m.is_empty()), "{path} has no content");
    }

    let mut kinds = Vec::new();
    let out = root_tar(&store, "s");
    let mut scan = slicefs_cli::tar::scan::Scanner::new(out.as_slice());
    while let Some(slicefs_cli::tar::scan::ScanEvent::Member { entry, .. }) = scan.next_event().expect("root tar scans") {
        kinds.push((String::from_utf8(entry.path).unwrap(), entry.kind));
    }
    assert!(kinds.contains(&("dev/null".into(), EntryKind::Char { major: 1, minor: 3 })), "{kinds:?}");
    assert!(kinds.contains(&("dev/sda".into(), EntryKind::Block { major: 8, minor: 0x1_2345 })), "{kinds:?}");
    assert!(kinds.contains(&("pipe".into(), EntryKind::Fifo)), "{kinds:?}");
}

/// Hard links: a second link of the same name to the same inode changes
/// nothing; a link over another file replaces it (the old inode goes); a
/// file over a directory with a nested subtree removes the whole subtree.
#[test]
fn hard_links_and_nested_replacements() {
    let _dog = common::watchdog("hard_links_and_nested_replacements", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let link = |path: &str, target: &str| other(path, EntryKind::HardLink { target: target.as_bytes().to_vec() }, 0o644, 1);
    let input = archive(&[
        file("a", b"data-a", 0o644, 1),
        link("b", "a"),
        link("b", "a"),
        file("c", b"data-c", 0o644, 2),
        link("c", "a"),
        file("t/u/v/w", b"deep", 0o644, 3),
        file("t/u/x", b"x", 0o644, 4),
        file("t", b"file-t", 0o644, 5),
    ]);
    let tar = put_file(dir.path(), "links.tar", &input);
    let store = new_store(dir.path());
    import_ok(&store, &tar, &["--name", "l"]);

    let (meta, cs, _) = tree_of(&app, &store, "l");
    let a = ino_at(&meta, "a").unwrap();
    assert_eq!(ino_at(&meta, "b"), Some(a), "b is a link of a");
    assert_eq!(ino_at(&meta, "c"), Some(a), "the link replaced the file c");
    assert_eq!(meta_at(&meta, "a").nlinks, 3, "a, b and c: the repeated link of b counts once");
    assert_eq!(content_at(&meta, &cs, "c"), b"data-a");
    assert_eq!(content_at(&meta, &cs, "t"), b"file-t", "the file wins over the directory");
    assert!(ino_at(&meta, "t/u").is_none(), "the subtree of t went");
    assert!(root_tar(&store, "l") == stream_of(&meta, &cs), "root tar streams the tree");
}

/// The members that the tree cannot hold fail the import with the offset of
/// the member, its path and the cause, and the store gets no new tag: a gid
/// past 32 bits, device numbers past the stored form, a root member that is
/// not a directory, a hard link to a directory and a hard link through a
/// file.
#[test]
fn members_that_the_tree_cannot_hold_fail_the_import() {
    let _dog = common::watchdog("members_that_the_tree_cannot_hold_fail_the_import", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    let good = put_file(dir.path(), "good.tar", &archive(&[file("ok.txt", b"ok", 0o644, 1)]));
    import_ok(&store, &good, &["--name", "base"]);
    let before = tags(&store);

    let mut big_uid = file("u", b"u", 0o644, 1);
    big_uid.entry.uid = 1 << 32;
    let mut big_gid = file("g", b"g", 0o644, 1);
    big_gid.entry.gid = u64::from(u32::MAX) + 1;
    let link = |path: &str, target: &str| other(path, EntryKind::HardLink { target: target.as_bytes().to_vec() }, 0o644, 1);
    // Each bad member comes after the member `ok.txt` (header and one data
    // block) and the directory `d/`: its header is at byte 1536.
    let cases: Vec<(&str, Member, &str, &str)> = vec![
        ("uid", big_uid, "(u)", "the uid 4294967296 is too large"),
        ("gid", big_gid, "(g)", "the gid 4294967296 is too large"),
        ("major", other("dev", EntryKind::Char { major: 4096, minor: 0 }, 0o600, 1), "(dev)", "do not fit the stored form"),
        ("minor", other("dev", EntryKind::Block { major: 0, minor: 0x10_0000 }, 0o600, 1), "(dev)", "do not fit the stored form"),
        ("root", file(".", b"", 0o644, 1), "(.)", "the root of the archive must be a directory"),
        ("to-dir", link("l", "d"), "(l)", "a hard link to d, a directory"),
        ("through-file", link("l", "ok.txt/x"), "(l)", "a hard link to ok.txt/x, a path that is not in the tree"),
    ];
    for (name, bad, path, why) in cases {
        let bytes = archive(&[file("ok.txt", b"ok", 0o644, 1), dir_member("d/", 0o755, 1), bad]);
        let tar = put_file(dir.path(), &format!("{name}.tar"), &bytes);
        let out = import(&store, &tar, &["--name", name]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{name}: the import fails: {err}");
        assert!(err.contains("byte 1536"), "{name}: the text names the offset: {err}");
        assert!(err.contains(path), "{name}: the text names the path: {err}");
        assert!(err.contains(why), "{name}: the text names the cause: {err}");
        assert!(out.stdout.is_empty(), "{name}: no tag line");
        assert_eq!(tags(&store), before, "{name}: the store has no new tag");
    }
}

// ── root tar: a closed stdout and the output file on an error ────────────────

/// An imported tag with one file of 2 MiB (more than the output buffer and a
/// pipe buffer together), with a view. The store, the tag name and the file
/// data.
fn big_tag(dir: &Path) -> (PathBuf, Vec<u8>) {
    let data = bytes(77, 2 << 20);
    let tar = put_file(dir, "big.tar", &archive(&[file("big.bin", &data, 0o644, 1)]));
    let store = new_store(dir);
    import_ok(&store, &tar, &["--tar-view", "--name", "big"]);
    (store, data)
}

/// `slicefs root tar STORE REF | head -c 512`: the reader closes the pipe
/// after the first header; the command ends with exit code 0 and no message.
#[test]
fn root_tar_to_a_closed_pipe_exits_0() {
    use std::io::Read;
    let _dog = common::watchdog("root_tar_to_a_closed_pipe_exits_0", LIMIT);
    let dir = TempDir::new().unwrap();
    let (store, _) = big_tag(dir.path());
    let mut child = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args([OsStr::new("root"), OsStr::new("tar"), store.as_os_str(), OsStr::new("big")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run slicefs");
    let mut head = [0u8; 512];
    child.stdout.take().unwrap().read_exact(&mut head).expect("the first header comes");
    assert_eq!(&head[..7], b"big.bin", "the first header names the file");
    // The stdout pipe is closed here: the next write of the child fails.
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "a closed stdout is no error: {:?} {}", out.status, String::from_utf8_lossy(&out.stderr));
    assert!(out.stderr.is_empty(), "no message: {}", String::from_utf8_lossy(&out.stderr));
}

/// `root tar -o FILE`: a ref that does not resolve leaves a file of that name
/// as it was; a view that does not read (a damaged chunk) fails with exit
/// code 1 and removes the part of the archive that it wrote.
#[test]
fn root_tar_output_file_on_an_error() {
    use chunk_store::ObjectHasher;
    let _dog = common::watchdog("root_tar_output_file_on_an_error", LIMIT);
    let dir = TempDir::new().unwrap();
    let (store, data) = big_tag(dir.path());
    let out_file = dir.path().join("out.tar");
    let to_file = |sel: &str| slicefs(&[OsStr::new("root"), OsStr::new("tar"), store.as_os_str(), OsStr::new(sel), OsStr::new("-o"), out_file.as_os_str()]);

    std::fs::write(&out_file, b"keep me").unwrap();
    let out = to_file("no-such-ref");
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read(&out_file).unwrap(), b"keep me", "a ref that does not resolve leaves the file");

    let out = to_file("big");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read(&out_file).unwrap().len(), 512 + data.len() + 1024, "the whole archive");
    std::fs::remove_file(&out_file).unwrap();

    // The last chunk: the bytes before it fill the output buffer, so the
    // file is made before the read fails.
    let last = chunk_store::chunk_ranges(&data).into_iter().last().unwrap();
    assert!(last.start > 128 << 10, "{last:?}");
    common::damage_object(&store, &chunk_store::Blake3_256.id(&data[last]));
    let out = to_file("big");
    assert_eq!(out.status.code(), Some(1), "a damaged view fails: {}", String::from_utf8_lossy(&out.stderr));
    assert!(!out_file.exists(), "the part of the archive is removed");
}
