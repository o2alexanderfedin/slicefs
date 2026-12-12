//! The canonical tar of a stored tree (plan 49-08, OBJ-07; D-3 and D-4 of
//! 49-OWNER-DECISIONS): trees made through the metadata API stream with
//! `walk_tree` into a `StreamSink`, and the system tar reads the result.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use chunk_store::ChunkStore;
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs::tar::tree::{walk_tree, walk_tree_with, StreamSink, WalkOptions, WalkStats};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use tempfile::TempDir;

const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;

/// The mtime of the entries of the tests.
const T: i64 = 1_700_000_000;

/// A store made through the metadata API.
struct Tree {
    _dir: TempDir,
    io: Arc<Mutex<StoreIo>>,
    meta: DictMetadataStore,
}

impl Tree {
    fn new() -> Tree {
        let dir = TempDir::new().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let meta = DictMetadataStore::new(Arc::clone(&io));
        Tree { _dir: dir, io, meta }
    }

    fn cs(&self) -> Arc<ChunkStore> {
        Arc::clone(self.io.lock().unwrap().store())
    }

    /// A directory `name` in `parent`.
    fn dir(&self, parent: u64, name: &[u8], mode: u32, mtime: i64) -> u64 {
        let mut m = InodeMeta::new_directory(0, 1000, 1000, S_IFDIR | mode);
        m.mtime_sec = mtime;
        m.mtime_nsec = 999_999_999;
        self.meta.create_directory_name(parent, name, &m).unwrap()
    }

    /// An inode of `mode` (type bits included) with the content `data`, not
    /// linked yet.
    fn inode(&self, mode: u32, mtime: i64, data: &[u8]) -> u64 {
        let mut m = InodeMeta::new_file(0, 1000, 1000, mode);
        m.size = data.len() as u64;
        m.mtime_sec = mtime;
        m.mtime_nsec = 123;
        let ino = self.meta.create_inode(&m).unwrap();
        if !data.is_empty() {
            let key = slicefs::content::put_all(&self.cs(), data).unwrap();
            self.meta.set_manifest(ino, &[key]).unwrap();
        }
        ino
    }

    /// A regular file `name` in `parent` with the content `data`.
    fn file(&self, parent: u64, name: &[u8], mode: u32, mtime: i64, data: &[u8]) -> u64 {
        let ino = self.inode(S_IFREG | mode, mtime, data);
        self.meta.link_name(parent, name, ino).unwrap();
        ino
    }

    /// Commits the tree and loads it again from its root: the walk reads a
    /// stored tree.
    fn stored(self) -> Tree {
        let root = self.meta.commit().unwrap();
        let meta = DictMetadataStore::load_from_root(Arc::clone(&self.io), &root).unwrap();
        Tree { _dir: self._dir, io: self.io, meta }
    }

    /// The canonical tar of the tree and the counts of the walk.
    fn tar(&self) -> (Vec<u8>, WalkStats) {
        let cs = self.cs();
        let mut sink = StreamSink::new(Vec::new(), &cs);
        let stats = walk_tree(&self.meta, &cs, &mut sink).unwrap();
        (sink.into_inner().unwrap(), stats)
    }

    /// The canonical tar with `opts`.
    fn tar_with(&self, opts: &WalkOptions) -> (Vec<u8>, WalkStats) {
        let cs = self.cs();
        let mut sink = StreamSink::new(Vec::new(), &cs);
        let stats = walk_tree_with(&self.meta, &cs, &mut sink, opts).unwrap();
        (sink.into_inner().unwrap(), stats)
    }
}

/// `size` bytes that differ from file to file.
fn data(seed: u8, size: usize) -> Vec<u8> {
    (0..size).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

/// Runs the system tar with `args` in `cwd`; gives its stdout.
fn system_tar(args: &[&OsStr], cwd: &Path) -> String {
    let out = Command::new("tar").args(args).current_dir(cwd).output().expect("tar runs");
    assert!(out.status.success(), "tar {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Writes `bytes` to `<tmp>/<name>` and gives the path.
fn archive(tmp: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = tmp.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

/// What the test expects at a path.
#[derive(Debug)]
enum Want {
    Dir { mode: u32, mtime: i64 },
    File { mode: u32, mtime: i64, data: Vec<u8> },
}

/// The entries below `root`, by path bytes.
fn extracted(root: &Path) -> BTreeMap<Vec<u8>, std::fs::Metadata> {
    fn walk(root: &Path, at: &Path, out: &mut BTreeMap<Vec<u8>, std::fs::Metadata>) {
        for d in std::fs::read_dir(at).unwrap() {
            let p = d.unwrap().path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            out.insert(p.strip_prefix(root).unwrap().as_os_str().as_bytes().to_vec(), m.clone());
            if m.is_dir() {
                walk(root, &p, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Checks that the tree below `root` is `want`: names, types, sizes,
/// permission bits, mtimes (whole seconds) and file bytes.
fn check_tree(root: &Path, want: &BTreeMap<Vec<u8>, Want>) {
    let got = extracted(root);
    assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>(), "the extracted names");
    for (path, w) in want {
        let m = &got[path];
        let what = String::from_utf8_lossy(path).into_owned();
        let p = root.join(OsStr::from_bytes(path));
        match w {
            Want::Dir { mode, mtime } => {
                assert!(m.is_dir(), "{what}: a directory");
                assert_eq!(m.permissions().mode() & 0o7777, *mode, "{what}: permission bits");
                assert_eq!(m.mtime(), *mtime, "{what}: mtime");
            }
            Want::File { mode, mtime, data } => {
                assert!(m.is_file(), "{what}: a file");
                assert_eq!(m.len(), data.len() as u64, "{what}: size");
                assert_eq!(m.permissions().mode() & 0o7777, *mode, "{what}: permission bits");
                assert_eq!(m.mtime(), *mtime, "{what}: mtime");
                assert!(std::fs::read(&p).unwrap() == *data, "{what}: data");
            }
        }
    }
}

#[test]
fn a_stored_tree_streams_as_canonical_tar() {
    let t = Tree::new();
    let big = 3 * 64 * 1024 + 7;
    // Made out of byte order: the walk gives the order of the store.
    let ab = t.dir(1, b"a b", 0o750, T + 10);
    let c = t.dir(ab, b"c", 0o755, T + 11);
    t.file(c, b"big", 0o755, T + 12, &data(4, big));
    t.file(1, b"a", 0o600, T + 3, &data(3, 513));
    let b = t.dir(1, b"B", 0o755, T);
    t.file(b, b"f1", 0o644, T + 2, &data(1, 1));
    t.file(b, b"f0", 0o644, T + 1, b"");
    let t = t.stored();

    let (bytes, stats) = t.tar();
    assert_eq!(stats.dirs, 3);
    assert_eq!(stats.files, 4);
    assert_eq!(bytes.len() % 512, 0, "whole blocks");

    let tmp = TempDir::new().unwrap();
    let a = archive(tmp.path(), "t.tar", &bytes);
    // Depth first, byte order of names, a directory before its children.
    let listing = system_tar(&["-tf".as_ref(), a.as_os_str()], tmp.path());
    assert_eq!(listing.lines().collect::<Vec<_>>(), ["B/", "B/f0", "B/f1", "a", "a b/", "a b/c/", "a b/c/big"]);

    let out = tmp.path().join("x");
    std::fs::create_dir(&out).unwrap();
    system_tar(&["-xpf".as_ref(), a.as_os_str()], &out);
    let want = BTreeMap::from([
        (b"B".to_vec(), Want::Dir { mode: 0o755, mtime: T }),
        (b"B/f0".to_vec(), Want::File { mode: 0o644, mtime: T + 1, data: Vec::new() }),
        (b"B/f1".to_vec(), Want::File { mode: 0o644, mtime: T + 2, data: data(1, 1) }),
        (b"a".to_vec(), Want::File { mode: 0o600, mtime: T + 3, data: data(3, 513) }),
        (b"a b".to_vec(), Want::Dir { mode: 0o750, mtime: T + 10 }),
        (b"a b/c".to_vec(), Want::Dir { mode: 0o755, mtime: T + 11 }),
        (b"a b/c/big".to_vec(), Want::File { mode: 0o755, mtime: T + 12, data: data(4, big) }),
    ]);
    check_tree(&out, &want);
}

#[test]
fn two_streams_of_one_tree_are_equal() {
    let t = Tree::new();
    let d = t.dir(1, b"d", 0o755, T);
    t.file(d, b"x", 0o644, T, &data(7, 70_000));
    t.file(1, b"y", 0o644, T, &data(8, 10));
    let t = t.stored();
    let (one, _) = t.tar();
    let (two, _) = t.tar();
    assert!(one.len() > 70_000);
    assert!(one == two, "two walks of one stored tree give the same bytes");
}

#[test]
fn a_deep_tree_holds_one_level_per_depth() {
    let t = Tree::new();
    // 200 directories, each in the one before.
    let mut parent = 1;
    for _ in 0..200 {
        parent = t.dir(parent, b"d", 0o755, T);
    }
    // 5,000 files in one directory, made in reverse name order.
    let wide = t.dir(1, b"w", 0o755, T);
    for i in (0..5_000).rev() {
        t.file(wide, format!("f{i:05}").as_bytes(), 0o644, T, b"");
    }
    let t = t.stored();

    let (bytes, stats) = t.tar();
    assert_eq!(stats.max_depth, 200, "one level for each directory on the deepest path");
    // The resume names of the held levels and one visited name; never a
    // list of the 5,000 names.
    assert!(stats.max_names_held <= 202, "{stats:?}");
    assert_eq!(stats.files, 5_000);
    assert_eq!(stats.dirs, 201);

    let tmp = TempDir::new().unwrap();
    let a = archive(tmp.path(), "deep.tar", &bytes);
    let listing = system_tar(&["-tf".as_ref(), a.as_os_str()], tmp.path());
    let lines: Vec<&str> = listing.lines().collect();
    assert_eq!(lines.len(), 200 + 1 + 5_000);
    assert_eq!(lines[199].len(), 200 * 2, "the deepest path: d/ 200 times (a pax path)");
    let names: Vec<String> = (0..5_000).map(|i| format!("w/f{i:05}")).collect();
    assert_eq!(&lines[201..], &names[..], "the wide directory in byte order");
}
