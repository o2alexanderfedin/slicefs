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

const S_IFLNK: u32 = 0o120_000;
const S_IFIFO: u32 = 0o010_000;
const S_IFSOCK: u32 = 0o140_000;

/// One entry of a tar stream as a reader sees it: the path, the typeflag,
/// the link target (pax values applied) and the mode bits.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    path: Vec<u8>,
    typeflag: u8,
    link: Vec<u8>,
    mode: u32,
    devmajor: u32,
    devminor: u32,
}

/// The value of the octal field `f` (digits up to the first NUL).
fn octal(f: &[u8]) -> u64 {
    f.iter().take_while(|&&b| b != 0 && b != b' ').fold(0, |v, &b| v * 8 + u64::from(b - b'0'))
}

/// The bytes of a NUL-padded name field.
fn field(f: &[u8]) -> Vec<u8> {
    f[..f.iter().position(|&b| b == 0).unwrap_or(f.len())].to_vec()
}

/// The entries of a tar stream; a small reader of ustar headers and pax
/// `path` and `linkpath` records, independent of the writer.
fn read_entries(bytes: &[u8]) -> Vec<Seen> {
    let mut out = Vec::new();
    let mut at = 0;
    let (mut pax_path, mut pax_link) = (None, None);
    loop {
        let h = &bytes[at..at + 512];
        if h.iter().all(|&b| b == 0) {
            assert!(bytes[at..].iter().all(|&b| b == 0) && bytes.len() - at == 1024, "two end blocks");
            return out;
        }
        let size = octal(&h[124..136]) as usize;
        let data = &bytes[at + 512..at + 512 + size];
        at += 512 + size.div_ceil(512) * 512;
        if h[156] == b'x' {
            let mut rest = data;
            while !rest.is_empty() {
                let sp = rest.iter().position(|&b| b == b' ').unwrap();
                let len: usize = std::str::from_utf8(&rest[..sp]).unwrap().parse().unwrap();
                let rec = &rest[sp + 1..len - 1];
                let eq = rec.iter().position(|&b| b == b'=').unwrap();
                match &rec[..eq] {
                    b"path" => pax_path = Some(rec[eq + 1..].to_vec()),
                    b"linkpath" => pax_link = Some(rec[eq + 1..].to_vec()),
                    _ => {}
                }
                rest = &rest[len..];
            }
            continue;
        }
        out.push(Seen {
            path: pax_path.take().unwrap_or_else(|| field(&h[0..100])),
            typeflag: h[156],
            link: pax_link.take().unwrap_or_else(|| field(&h[157..257])),
            mode: octal(&h[100..108]) as u32,
            devmajor: octal(&h[329..337]) as u32,
            devminor: octal(&h[337..345]) as u32,
        });
    }
}

impl Tree {
    /// A link `name` in `parent` of the inode `ino`, and its link count one
    /// more (the metadata API leaves the count to the caller).
    fn link(&self, parent: u64, name: &[u8], ino: u64) {
        self.meta.link_name(parent, name, ino).unwrap();
        let mut m = self.meta.get_inode(ino).unwrap();
        m.nlinks += 1;
        self.meta.update_inode(&m).unwrap();
    }

    /// A symlink `name` in `parent` to `target` (the target bytes are its
    /// content, as the file system stores them).
    fn symlink(&self, parent: u64, name: &[u8], target: &[u8]) -> u64 {
        let ino = self.inode(S_IFLNK | 0o777, T, target);
        self.meta.link_name(parent, name, ino).unwrap();
        ino
    }

    /// An inode of `mode` with no content (a FIFO, a socket) in `parent`.
    fn special(&self, parent: u64, name: &[u8], mode: u32) -> u64 {
        let ino = self.inode(mode, T, b"");
        self.meta.link_name(parent, name, ino).unwrap();
        ino
    }
}

#[test]
fn hard_links_follow_tar_order() {
    let t = Tree::new();
    let z = t.dir(1, b"z", 0o755, T);
    let a = t.dir(1, b"a", 0o755, T);
    let m = t.dir(1, b"m", 0o755, T);
    let f = t.file(z, b"f", 0o640, T + 5, &data(9, 1_000));
    t.link(a, b"f", f);
    t.link(m, b"f", f);
    let t = t.stored();
    let (bytes, stats) = t.tar();
    assert_eq!((stats.files, stats.hard_links), (1, 2), "{stats:?}");

    let seen: Vec<(Vec<u8>, u8, Vec<u8>)> = read_entries(&bytes).into_iter().map(|e| (e.path, e.typeflag, e.link)).collect();
    let want: Vec<(Vec<u8>, u8, Vec<u8>)> = vec![
        (b"a/".to_vec(), b'5', vec![]),
        (b"a/f".to_vec(), b'0', vec![]),
        (b"m/".to_vec(), b'5', vec![]),
        (b"m/f".to_vec(), b'1', b"a/f".to_vec()),
        (b"z/".to_vec(), b'5', vec![]),
        (b"z/f".to_vec(), b'1', b"a/f".to_vec()),
    ];
    assert_eq!(seen, want);

    let tmp = TempDir::new().unwrap();
    let ar = archive(tmp.path(), "links.tar", &bytes);
    let out = tmp.path().join("x");
    std::fs::create_dir(&out).unwrap();
    system_tar(&["-xpf".as_ref(), ar.as_os_str()], &out);
    let first = std::fs::metadata(out.join("a/f")).unwrap();
    assert_eq!(first.nlink(), 3, "one inode with three links");
    for p in ["m/f", "z/f"] {
        assert_eq!(std::fs::metadata(out.join(p)).unwrap().ino(), first.ino(), "{p}");
    }
    assert!(std::fs::read(out.join("z/f")).unwrap() == data(9, 1_000));
}

#[test]
fn hard_links_past_the_budget() {
    let t = Tree::new();
    let a = t.dir(1, b"a", 0o755, T);
    let b = t.dir(1, b"b", 0o755, T);
    let n = 10_000;
    for i in 0..n {
        let name = format!("f{i:05}");
        let body = if i % 1_000 == 0 { data(i as u8, 600) } else { Vec::new() };
        let ino = t.file(a, name.as_bytes(), 0o644, T, &body);
        t.link(b, name.as_bytes(), ino);
    }
    let t = t.stored();
    let scratch = TempDir::new().unwrap();
    // About 40 records in RAM: the first paths come from spilled runs.
    let opts = WalkOptions { scratch: scratch.path().to_path_buf(), link_budget: 1 << 10 };
    let (bytes, stats) = t.tar_with(&opts);
    assert_eq!((stats.files, stats.hard_links), (n, n), "{stats:?}");
    assert!(stats.link_spills > 100, "{stats:?}");

    let seen = read_entries(&bytes);
    assert_eq!(seen.len() as u64, 2 + 2 * n);
    for (i, e) in seen[2 + n as usize..].iter().enumerate() {
        assert_eq!(e.path, format!("b/f{i:05}").into_bytes());
        assert_eq!((e.typeflag, &e.link[..]), (b'1', format!("a/f{i:05}").as_bytes()));
    }
    // A walk with the default budget gives the same bytes.
    assert!(t.tar().0 == bytes, "the bytes do not depend on the RAM budget");

    let tmp = TempDir::new().unwrap();
    let ar = archive(tmp.path(), "many.tar", &bytes);
    let listing = system_tar(&["-tf".as_ref(), ar.as_os_str()], tmp.path());
    assert_eq!(listing.lines().count() as u64, 2 + 2 * n);
    // Some pairs only: an extract of 20,000 files is slow on some file systems.
    let out = tmp.path().join("x");
    std::fs::create_dir(&out).unwrap();
    let picks = [0, 1, 4_999, 9_000, 9_999];
    let members: Vec<String> = picks.iter().flat_map(|i| [format!("a/f{i:05}"), format!("b/f{i:05}")]).collect();
    let mut args: Vec<&OsStr> = vec!["-xpf".as_ref(), ar.as_os_str()];
    args.extend(members.iter().map(OsStr::new));
    system_tar(&args, &out);
    for i in picks {
        let x = std::fs::metadata(out.join(format!("a/f{i:05}"))).unwrap();
        let y = std::fs::metadata(out.join(format!("b/f{i:05}"))).unwrap();
        assert_eq!((x.ino(), x.nlink()), (y.ino(), 2), "f{i:05}");
    }
}

#[test]
fn symlinks_fifos_and_sockets() {
    let t = Tree::new();
    let d = t.dir(1, b"d", 0o755, T);
    t.file(d, b"f", 0o644, T, b"data");
    let long: Vec<u8> = [&b"d/"[..], &[b'x'; 150]].concat();
    t.symlink(1, b"long", &long);
    t.symlink(1, b"s", b"d/f");
    t.special(1, b"p", S_IFIFO | 0o640);
    t.special(1, b"sock", S_IFSOCK | 0o755);
    let t = t.stored();
    let (bytes, stats) = t.tar();
    assert_eq!((stats.symlinks, stats.fifos, stats.sockets_skipped), (2, 1, 1), "{stats:?}");

    let seen: Vec<(Vec<u8>, u8, Vec<u8>, u32)> =
        read_entries(&bytes).into_iter().map(|e| (e.path, e.typeflag, e.link, e.mode)).collect();
    let want: Vec<(Vec<u8>, u8, Vec<u8>, u32)> = vec![
        (b"d/".to_vec(), b'5', vec![], 0o755),
        (b"d/f".to_vec(), b'0', vec![], 0o644),
        (b"long".to_vec(), b'2', long.clone(), 0o777),
        (b"p".to_vec(), b'6', vec![], 0o640),
        (b"s".to_vec(), b'2', b"d/f".to_vec(), 0o777),
    ];
    assert_eq!(seen, want, "no entry for the socket");

    let tmp = TempDir::new().unwrap();
    let ar = archive(tmp.path(), "special.tar", &bytes);
    let out = tmp.path().join("x");
    std::fs::create_dir(&out).unwrap();
    system_tar(&["-xpf".as_ref(), ar.as_os_str()], &out);
    assert_eq!(std::fs::read_link(out.join("s")).unwrap().as_os_str().as_bytes(), b"d/f");
    assert_eq!(std::fs::read_link(out.join("long")).unwrap().as_os_str().as_bytes(), &long[..]);
    use std::os::unix::fs::FileTypeExt;
    assert!(std::fs::symlink_metadata(out.join("p")).unwrap().file_type().is_fifo());
    assert!(!out.join("sock").exists());
}

#[test]
fn raw_names_are_bytes() {
    let t = Tree::new();
    t.file(1, b"r\xff.bin", 0o644, T, b"raw");
    t.symlink(1, b"l\xfe", b"t\xfd");
    let t = t.stored();
    let (bytes, _) = t.tar();
    let seen: Vec<(Vec<u8>, u8, Vec<u8>)> = read_entries(&bytes).into_iter().map(|e| (e.path, e.typeflag, e.link)).collect();
    assert_eq!(seen, vec![(b"l\xfe".to_vec(), b'2', b"t\xfd".to_vec()), (b"r\xff.bin".to_vec(), b'0', vec![])]);

    let tmp = TempDir::new().unwrap();
    let ar = archive(tmp.path(), "raw.tar", &bytes);
    let listing = system_tar(&["-tf".as_ref(), ar.as_os_str()], tmp.path());
    assert_eq!(listing.lines().count(), 2);
    if cfg!(target_os = "macos") {
        // APFS refuses a name that is not UTF-8 (EILSEQ): the macOS check is
        // the listing; Linux extracts the names.
        return;
    }
    let out = tmp.path().join("x");
    std::fs::create_dir(&out).unwrap();
    system_tar(&["-xpf".as_ref(), ar.as_os_str()], &out);
    assert_eq!(std::fs::read(out.join(OsStr::from_bytes(b"r\xff.bin"))).unwrap(), b"raw");
    assert_eq!(std::fs::read_link(out.join(OsStr::from_bytes(b"l\xfe"))).unwrap().as_os_str().as_bytes(), b"t\xfd");
}

const S_IFCHR: u32 = 0o020_000;
const S_IFBLK: u32 = 0o060_000;

/// The stored form of a device number (Linux `new_encode_dev`, Q-49-2).
fn encode_dev(major: u32, minor: u32) -> u32 {
    (minor & 0xff) | (major << 8) | ((minor & !0xff) << 12)
}

#[test]
fn devices_follow_the_rdev_rule() {
    use slicefs::tar::canon::{header_bytes, EntryKind, TarEntry};
    let t = Tree::new();
    // Owner 0 and mtime T, as the device entries of links.tar.
    let device = |name: &[u8], mode: u32, major: u32, minor: u32| {
        let mut m = InodeMeta::new_file(0, 0, 0, mode);
        m.mtime_sec = T;
        m.rdev = encode_dev(major, minor);
        let ino = t.meta.create_inode(&m).unwrap();
        t.meta.link_name(1, name, ino).unwrap();
    };
    // The largest major number, and the largest minor number of the
    // stored form (20 bits).
    device(b"dev-big", S_IFBLK | 0o660, 0xfff, 0);
    device(b"dev-block", S_IFBLK | 0o660, 8, 0xf_ffff);
    device(b"dev-char", S_IFCHR | 0o666, 1, 3);
    let t = t.stored();
    let (bytes, stats) = t.tar();
    assert_eq!(stats.devices, 3, "{stats:?}");

    let seen: Vec<(Vec<u8>, u8, u32, u32)> =
        read_entries(&bytes).into_iter().map(|e| (e.path, e.typeflag, e.devmajor, e.devminor)).collect();
    assert_eq!(
        seen,
        vec![
            (b"dev-big".to_vec(), b'4', 0xfff, 0),
            (b"dev-block".to_vec(), b'4', 8, 0xf_ffff),
            (b"dev-char".to_vec(), b'3', 1, 3),
        ]
    );
    // dev-char: the same bytes as the char device header of links.tar (at
    // 1,536: after the file "a" and its data block, and dev-block).
    let golden = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tar-v1/links.tar")).unwrap();
    let fixture = &golden[1536..2048];
    assert_eq!(&fixture[..9], b"dev-char\0");
    assert!(&bytes[1024..1536] == fixture, "the dev-char header of links.tar");
    // The block device of links.tar has a minor number of 21 bits, which no
    // stored rdev gives; the block headers equal the writer's for the same
    // numbers.
    let block = |path: &[u8], major, minor| {
        header_bytes(&TarEntry { path: path.to_vec(), kind: EntryKind::Block { major, minor }, mode: 0o60660, uid: 0, gid: 0, mtime: T }).unwrap()
    };
    assert!(bytes[..512] == block(b"dev-big", 0xfff, 0)[..]);
    assert!(bytes[512..1024] == block(b"dev-block", 8, 0xf_ffff)[..]);

    let tmp = TempDir::new().unwrap();
    let ar = archive(tmp.path(), "dev.tar", &bytes);
    let listing = system_tar(&["-tvf".as_ref(), ar.as_os_str()], tmp.path());
    let lines: Vec<&str> = listing.lines().collect();
    assert_eq!(lines.len(), 3, "{listing}");
    assert!(lines[0].starts_with('b') && lines[0].contains("4095,0"), "{listing}");
    assert!(lines[1].starts_with('b') && lines[1].contains("8,1048575"), "{listing}");
    assert!(lines[2].starts_with('c') && lines[2].contains("1,3"), "{listing}");
}

#[test]
fn a_size_that_differs_from_the_content_is_an_error() {
    use slicefs::tar::canon::TarError;
    use slicefs::tar::tree::WalkError;
    for (stored, content) in [(10u64, 5usize), (3, 5)] {
        let t = Tree::new();
        let ino = t.file(1, b"f", 0o644, T, &data(2, content));
        let mut m = t.meta.get_inode(ino).unwrap();
        m.size = stored;
        t.meta.update_inode(&m).unwrap();
        let t = t.stored();
        let cs = t.cs();
        let mut sink = StreamSink::new(Vec::new(), &cs);
        let err = walk_tree(&t.meta, &cs, &mut sink).unwrap_err();
        match err {
            WalkError::Tar(TarError::ShortData { expected, got }) => assert_eq!((expected, got), (10, 5)),
            WalkError::Tar(TarError::LongData { expected }) => assert_eq!(expected, 3),
            e => panic!("size {stored}, content {content}: {e:?}"),
        }
        // The header only: no data byte after it.
        assert_eq!(sink.into_inner().unwrap().len(), 512, "size {stored}, content {content}");
        // A view of the tree is refused too: no chunk goes in by ID.
        match slicefs::tar::view::build_view(&t.meta, &cs, &WalkOptions::default()).unwrap_err() {
            WalkError::Tar(TarError::ShortData { expected, got }) => assert_eq!((expected, got), (10, 5)),
            WalkError::Tar(TarError::LongData { expected }) => assert_eq!(expected, 3),
            e => panic!("view: size {stored}, content {content}: {e:?}"),
        }
    }
}
