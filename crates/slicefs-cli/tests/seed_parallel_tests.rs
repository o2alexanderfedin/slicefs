//! Parallel chunking in the seed (OBJ-04): `seed --jobs N` chunks and
//! stores the content of N files at the same time. One walk thread lists the
//! tree in order and one apply thread makes every metadata change in walk
//! order, so the root ID does not depend on N.

mod common;

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use metadata::store::DictMetadataStore;
use slicefs_cli::seed;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeId, MetadataStore};
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(300);

const S_IFMT: u32 = 0o170_000;
const S_IFLNK: u32 = 0o120_000;

/// The files of the tracer tree.
const FILES: usize = 2_000;

/// The tree of the branch of this host in `store`, and the root key of the
/// tree (equal trees have equal root keys).
fn stored(app: &slicefs::App, store: &Path) -> (DictMetadataStore, slicefs_cli::content::Content, ObjectKey) {
    let (io, commit) = slicefs_cli::open::store_io_read_branch(app, store, &common::branch()).expect("the branch opens");
    let cs = Arc::clone(io.store());
    let head = metadata::commit::read_head(&cs, &commit.expect("the seed made a commit")).expect("the head commit reads");
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &head.root).expect("the tree loads");
    (meta, cs, head.root)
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

/// The size of file `i` of the tracer tree: 0 to 300 KiB. Most files are
/// small; every 50th file is large (up to 300 KiB), so the debug test stays
/// short.
fn size_of(i: usize) -> usize {
    if i % 13 == 0 {
        0
    } else if i % 50 == 7 {
        (300 << 10) * ((i / 50) % 8 + 1) / 8
    } else {
        (i * 7_919) % 6_000
    }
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

/// The tracer tree in `dir/src`: [`FILES`] files of pseudo-random bytes in
/// nested directories, two further names (hard links) of one file, a symlink
/// and a raw name (where the volume takes one).
fn tracer_tree(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    for i in 0..FILES {
        let sub = src.join(format!("d{}/s{}", i % 10, (i / 10) % 4));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(format!("f{i:04}.bin")), bytes(i as u64, size_of(i))).unwrap();
    }
    let first = src.join("d1/s0/f0001.bin");
    std::fs::hard_link(&first, src.join("d2/link-a")).unwrap();
    std::fs::hard_link(&first, src.join("d3/s1/link-b")).unwrap();
    std::os::unix::fs::symlink("../d1/s0/f0001.bin", src.join("d4/sym")).unwrap();
    make_raw_name(&src, b"raw-\xff", b"a raw name");
    src
}

/// Seed `src` into the new store `store` with `jobs` workers.
fn seed_jobs(app: &slicefs::App, dir: &Path, store: &Path, src: &Path, jobs: usize) -> seed::SeedStats {
    let opts = seed::SeedOptions { jobs: Some(jobs), scratch: Some(dir.join("scratch")), ..seed::SeedOptions::default() };
    seed::run_seed_opts(app, store, src, &opts).expect("the seed works")
}

/// Every name below `src` (relative name bytes and the `lstat` facts), in
/// walk order of a recursive listing.
fn source_names(src: &Path, rel: &[u8], out: &mut Vec<(Vec<u8>, std::fs::Metadata)>) {
    for entry in std::fs::read_dir(src.join(OsStr::from_bytes(rel))).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let path = if rel.is_empty() { name.as_bytes().to_vec() } else { [rel, b"/", name.as_bytes()].concat() };
        let meta = std::fs::symlink_metadata(entry.path()).unwrap();
        if meta.is_dir() {
            source_names(src, &path, out);
        }
        out.push((path, meta));
    }
}

#[test]
fn the_root_id_does_not_depend_on_jobs() {
    let _dog = common::watchdog("the_root_id_does_not_depend_on_jobs", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = tracer_tree(dir.path());

    let one = seed_jobs(&app, dir.path(), &dir.path().join("one"), &src, 1);
    let eight = seed_jobs(&app, dir.path(), &dir.path().join("eight"), &src, 8);
    assert_eq!((one.workers, eight.workers), (1, 8), "the seed ran 1 and 8 workers");
    assert_eq!(one.files, eight.files, "the same files");
    assert_eq!(eight.hard_links, 2, "two further names of one file");
    assert!(eight.jobs_in_flight_high_water <= 16, "at most 2 * 8 files in flight: {eight:?}");
    assert!(eight.reorder_high_water <= 16, "the reorder buffer holds at most 2 * 8 results: {eight:?}");
    let (_, _, root_one) = stored(&app, &dir.path().join("one"));
    let (meta, cs, root_eight) = stored(&app, &dir.path().join("eight"));
    assert_eq!(root_one, root_eight, "one root ID at 1 and 8 jobs");

    // Every name of the source reads back from the store of 8 jobs.
    let mut names = Vec::new();
    source_names(&src, b"", &mut names);
    let mut files = 0;
    for (rel, fs_meta) in &names {
        let ino = ino_at(&meta, rel);
        let path = src.join(OsStr::from_bytes(rel));
        if fs_meta.file_type().is_file() {
            assert_eq!(content_of(&meta, &cs, ino), std::fs::read(&path).unwrap(), "{}", path.display());
            files += 1;
        } else if fs_meta.file_type().is_symlink() {
            assert_eq!(meta.get_inode(ino).unwrap().mode & S_IFMT, S_IFLNK);
            assert_eq!(content_of(&meta, &cs, ino), std::fs::read_link(&path).unwrap().as_os_str().as_bytes());
        }
    }
    assert!(files >= FILES + 2, "every file name was read back: {files}");
    let first = ino_at(&meta, b"d1/s0/f0001.bin");
    assert_eq!((ino_at(&meta, b"d2/link-a"), ino_at(&meta, b"d3/s1/link-b")), (first, first), "one inode for the three names");
    assert_eq!(meta.get_inode(first).unwrap().nlinks, 3);
}
