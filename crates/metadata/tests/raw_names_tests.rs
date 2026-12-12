//! Names as raw bytes in the metadata store (plan 49-05, D-4 of
//! 49-OWNER-DECISIONS): a name that is not UTF-8 is stored, listed and
//! looked up with its exact bytes, and a reload keeps them.

use std::ops::ControlFlow;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::{Blake3_256, ChunkStore, ObjectHasher, Options};
use metadata::rehash::{rehash_roots, Mode, RehashOptions, RootSet};
use metadata::store::DictMetadataStore;
use metadata::store_io::{get_value, put_value, StoreIo};
use storage::mem_shared::MemShared;
use slicefs_traits::metadata::{InodeMeta, MetaError, MetadataStore};
use tempfile::TempDir;

fn make_store() -> (TempDir, Arc<Mutex<StoreIo>>, DictMetadataStore) {
    let dir = TempDir::new().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let store = DictMetadataStore::new(Arc::clone(&io));
    (dir, io, store)
}

fn dir_meta() -> InodeMeta {
    InodeMeta::new_directory(0, 0, 0, 0o40755)
}

fn file(store: &DictMetadataStore) -> u64 {
    store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap()
}

fn commit_reload(io: &Arc<Mutex<StoreIo>>, store: &DictMetadataStore) -> DictMetadataStore {
    let root = store.commit().unwrap();
    DictMetadataStore::load_from_root(Arc::clone(io), &root).unwrap()
}

/// The entries of the small directory `dir` (name bytes and child) in
/// listing order, from the byte listing.
fn entries(store: &DictMetadataStore, dir: u64) -> Vec<(Vec<u8>, u64)> {
    let mut out = Vec::new();
    store
        .for_each_dir_entry_after_name(dir, None, &mut |name, ino, _| {
            out.push((name.to_vec(), ino));
            ControlFlow::Continue(())
        })
        .unwrap();
    out
}

const RAW_DIR: &[u8] = b"d\xffir";
const RAW_FILE: &[u8] = b"f\xfe.bin";

/// A directory and a file with names that are not UTF-8, in the root of a
/// new store; returns the store parts, the directory and the file.
fn raw_store() -> (TempDir, Arc<Mutex<StoreIo>>, DictMetadataStore, u64, u64) {
    let (dir, io, store) = make_store();
    let d = store.create_directory_name(1, RAW_DIR, &dir_meta()).unwrap();
    let f = file(&store);
    store.link_name(1, RAW_FILE, f).unwrap();
    (dir, io, store, d, f)
}

/// The names come back with their exact bytes, in byte order, after a
/// commit and a reload; a lookup by the raw bytes finds each one.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_non_utf8_name_round_trips() {
    let (_dir, io, store, d, f) = raw_store();
    let store = commit_reload(&io, &store);
    let want = vec![(b".".to_vec(), 1), (b"..".to_vec(), 1), (RAW_DIR.to_vec(), d), (RAW_FILE.to_vec(), f)];
    assert_eq!(entries(&store, 1), want, "exact bytes in name byte order");
    assert_eq!(store.lookup_name(1, RAW_FILE).unwrap(), f);
    assert_eq!(store.lookup_name(1, RAW_DIR).unwrap(), d);
    assert_eq!(entries(&store, d), vec![(b".".to_vec(), d), (b"..".to_vec(), 1)]);
}

/// The `&str` listing cannot give a raw name: it gives `InvalidName` (the
/// name is valid, the API is wrong), never `Corrupted`. A check that only
/// asks if a directory is empty still works.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_str_listing_of_a_raw_name_is_invalid_name() {
    let (_dir, io, store, _, _) = raw_store();
    let store = commit_reload(&io, &store);
    let got = store.for_each_dir_entry_after(1, None, &mut |_, _, _| ControlFlow::Continue(()));
    assert!(matches!(got, Err(MetaError::InvalidName(_))), "{got:?}");
    assert!(matches!(store.list_directory(1), Err(MetaError::InvalidName(_))));
    assert!(!store.dir_is_empty(1).unwrap());
}

fn invalid<T: std::fmt::Debug>(got: Result<T, MetaError>, what: &str) {
    assert!(matches!(got, Err(MetaError::InvalidName(_))), "{what}: {got:?}");
}

/// One byte rule for every new name, through the byte API and the `&str`
/// API, for a directory and for a link: 1 to 255 bytes, no 0 byte, no `/`,
/// not `.` or `..`.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn the_byte_name_rule() {
    let (_dir, _io, store) = make_store();
    let f = file(&store);
    let mut longest = vec![0xffu8; 255];
    store.create_directory_name(1, &longest, &dir_meta()).unwrap();
    longest[0] = b'l';
    store.link_name(1, &longest, f).unwrap();
    store.create_directory(1, &"d".repeat(255), &dir_meta()).unwrap();
    store.link(1, &"l".repeat(255), f).unwrap();
    assert!(matches!(store.create_directory_name(1, &[0xfe; 256], &dir_meta()), Err(MetaError::NameTooLong(256))));
    assert!(matches!(store.link_name(1, &[0xfe; 256], f), Err(MetaError::NameTooLong(256))));
    assert!(matches!(store.create_directory(1, &"d".repeat(256), &dir_meta()), Err(MetaError::NameTooLong(256))));
    assert!(matches!(store.link(1, &"l".repeat(256), f), Err(MetaError::NameTooLong(256))));
    for bad in ["", "a\0b", "\0", "a/b", "/", ".", ".."] {
        invalid(store.create_directory_name(1, bad.as_bytes(), &dir_meta()), &format!("dir bytes {bad:?}"));
        invalid(store.link_name(1, bad.as_bytes(), f), &format!("link bytes {bad:?}"));
        invalid(store.create_directory(1, bad, &dir_meta()), &format!("dir str {bad:?}"));
        invalid(store.link(1, bad, f), &format!("link str {bad:?}"));
    }
    for bad in [&b"\xff\0"[..], b"\xff/"] {
        invalid(store.link_name(1, bad, f), &format!("link bytes {bad:?}"));
    }
}

/// Names that differ only after a 0xff byte sort in byte order, and a
/// listing resumes just after the exact name it is given.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_listing_resumes_after_a_raw_name() {
    let (_dir, io, store) = make_store();
    let f = file(&store);
    let names: [&[u8]; 5] = [b"b", b"a\xff\xff", b"a\xfe", b"a\xffb", b"a\xff"];
    for n in names {
        store.link_name(1, n, f).unwrap();
    }
    let store = commit_reload(&io, &store);
    let all: Vec<Vec<u8>> = entries(&store, 1).into_iter().map(|e| e.0).collect();
    let want: [&[u8]; 7] = [b".", b"..", b"a\xfe", b"a\xff", b"a\xffb", b"a\xff\xff", b"b"];
    assert_eq!(all, want.map(<[u8]>::to_vec), "name byte order");
    let mut after = Vec::new();
    store
        .for_each_dir_entry_after_name(1, Some(b"a\xff"), &mut |name, _, _| {
            after.push(name.to_vec());
            ControlFlow::Continue(())
        })
        .unwrap();
    assert_eq!(after, [&b"a\xffb"[..], b"a\xff\xff", b"b"].map(<[u8]>::to_vec));
}

/// `unlink_name` removes a raw name; `link_name` of a second raw name to the
/// same inode is a hard link (the link count is the caller's, as for
/// `link`).
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn unlink_and_hard_link_of_raw_names() {
    let (_dir, io, store) = make_store();
    let f = file(&store);
    store.link_name(1, b"one\x80", f).unwrap();
    store.link_name(1, b"two\x81", f).unwrap();
    store.modify_inode(f, |m| m.nlinks += 1).unwrap();
    assert!(matches!(store.link_name(1, b"two\x81", f), Err(MetaError::AlreadyExists(_))));
    let store = commit_reload(&io, &store);
    assert_eq!(store.lookup_name(1, b"one\x80").unwrap(), f);
    assert_eq!(store.lookup_name(1, b"two\x81").unwrap(), f);
    assert_eq!(store.get_inode(f).unwrap().nlinks, 2);
    store.unlink_name(1, b"one\x80").unwrap();
    assert!(matches!(store.lookup_name(1, b"one\x80"), Err(MetaError::NotFound(0))));
    assert!(matches!(store.unlink_name(1, b"one\x80"), Err(MetaError::NotFound(0))));
    let store = commit_reload(&io, &store);
    assert_eq!(entries(&store, 1), vec![(b".".to_vec(), 1), (b"..".to_vec(), 1), (b"two\x81".to_vec(), f)]);
}

/// A directory of 100,000 raw names is listed by a callback that counts and
/// keeps only the previous name (to check the byte order): the listing
/// gives one name at a time and builds no list. This checks the shape of
/// the API, not a heap peak (a counting allocator needs a binary of one
/// test).
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_large_raw_directory_streams() {
    const N: usize = 100_000;
    let (_dir, io, store) = make_store();
    let d = store.create_directory_name(1, b"big\xff", &dir_meta()).unwrap();
    let f = file(&store);
    for i in 0..N {
        let mut name = format!("n{i}").into_bytes();
        name.push(0xff);
        store.link_name(d, &name, f).unwrap();
    }
    let store = commit_reload(&io, &store);
    let mut count = 0usize;
    let mut prev: Vec<u8> = Vec::new();
    store
        .for_each_dir_entry_after_name(d, None, &mut |name, _, _| {
            assert!(count == 0 || name > prev.as_slice(), "byte order");
            prev.clear();
            prev.extend_from_slice(name);
            count += 1;
            ControlFlow::Continue(())
        })
        .unwrap();
    assert_eq!(count, N + 2, "every name and the dot entries");
}

/// A store on `mem` that writes with `hasher` (`read_only`: no writes).
fn mem_store(mem: &Arc<MemShared>, hasher: &'static dyn ObjectHasher, read_only: bool) -> Arc<ChunkStore> {
    let opts = Options { hasher, read_only, ..metadata::refs::options() };
    Arc::new(ChunkStore::on_mem(Arc::clone(mem), opts).unwrap())
}

fn mem_io(cs: &Arc<ChunkStore>) -> Arc<Mutex<StoreIo>> {
    Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(cs))))
}

/// The metadata rehash copies a BLAKE3-256 store with a raw directory name
/// and a raw file name into a SHA-256 store: the copy lists the same name
/// bytes, a lookup by the raw bytes finds each one, and the file reads
/// back.
#[test]
fn rehash_keeps_raw_names() {
    const CONTENT: &[u8] = b"the bytes of a file with a raw name";
    let sha256 = chunk_store::hasher_by_name("sha256").unwrap();
    let src = Arc::new(MemShared::new());
    let (root, d, f) = {
        let cs = mem_store(&src, &Blake3_256, false);
        let m = DictMetadataStore::new(mem_io(&cs));
        let d = m.create_directory_name(1, RAW_DIR, &dir_meta()).unwrap();
        let f = file(&m);
        m.link_name(d, RAW_FILE, f).unwrap();
        m.set_manifest(f, &[put_value(&cs, CONTENT).unwrap()]).unwrap();
        (m.commit().unwrap(), d, f)
    };
    let dst = Arc::new(MemShared::new());
    let cs = mem_store(&dst, sha256, false);
    let map = TempDir::new().unwrap();
    let opts = RehashOptions {
        target: sha256,
        mode: Mode::Rewrite { map_dir: map.path().join("rehash-tmp") },
        progress_every: Duration::from_secs(3600),
        progress: None,
        stop_after_values: None,
        tree_salt: None,
    };
    let src_cs = mem_store(&src, &Blake3_256, true);
    let (roots, _) = rehash_roots(&src_cs, &cs, &RootSet { roots: vec![root] }, opts).unwrap();
    assert_ne!(roots.roots[0], root, "a root of the other hash");
    let m = DictMetadataStore::load_from_root(mem_io(&cs), &roots.roots[0]).unwrap();
    assert_eq!(entries(&m, 1), vec![(b".".to_vec(), 1), (b"..".to_vec(), 1), (RAW_DIR.to_vec(), d)]);
    assert_eq!(entries(&m, d), vec![(b".".to_vec(), d), (b"..".to_vec(), 1), (RAW_FILE.to_vec(), f)]);
    assert_eq!(m.lookup_name(1, RAW_DIR).unwrap(), d);
    assert_eq!(m.lookup_name(d, RAW_FILE).unwrap(), f);
    let mut back = Vec::new();
    for k in m.get_manifest(f).unwrap() {
        assert_eq!(k.tag(), sha256.tag(), "content of the new hash");
        back.extend(get_value(&cs, &k).unwrap());
    }
    assert_eq!(back, CONTENT);
}
