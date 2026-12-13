//! The seed keeps the facts of the source tree (D-4 of 49-OWNER-DECISIONS):
//! it never follows a symlink below the source root, it stores hard links
//! as links, directory mtimes, raw (non-UTF-8) names, FIFOs and devices, and
//! it skips sockets with a note. The walk holds bounded RAM: a huge
//! directory is sorted in scratch files, and the hard-link map spills.

mod common;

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

/// The tree of the branch of this host in `store`, and the root key of the
/// tree (equal trees have equal root keys).
fn stored(app: &slicefs::App, store: &Path) -> (DictMetadataStore, slicefs_cli::content::Content, ObjectKey) {
    let (io, commit) = slicefs_cli::open::store_io_read_branch(app, store, &common::branch()).expect("the branch opens");
    let cs = Arc::clone(io.store());
    let head = metadata::commit::read_head(&cs, &commit.expect("the seed made a commit")).expect("the head commit reads");
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &head.root).expect("the tree loads");
    (meta, cs, head.root)
}

/// Seed `src` into the new store `store` (the branch of this host).
fn seed_new(app: &slicefs::App, store: &Path, src: &Path) {
    seed::run_seed(app, store, src, None).expect("the seed works");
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
