//! Names as raw bytes in the metadata store (plan 49-05, D-4 of
//! 49-OWNER-DECISIONS): a name that is not UTF-8 is stored, listed and
//! looked up with its exact bytes, and a reload keeps them.

use std::ops::ControlFlow;
use std::sync::{Arc, Mutex};

use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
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
