//! #165 (plan 48-17): the metadata store has no count API. Liveness comes
//! from the tree walk only: shared content and an unlinked file commit,
//! reopen and scrub clean, and no test step changes or reads a count.
//! #165 (plan 48-18): the count map and its slot are gone, so the root record
//! has four map roots and 164 bytes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkStore, Options};
use metadata::kinds::{K_MAP_DIR, K_MAP_INODE, K_MAP_MANIFEST, K_MAP_XATTR, K_ROOT};
use metadata::refs::SliceRefs;
use metadata::scrub_walk::scrub_commit;
use metadata::store::DictMetadataStore;
use metadata::store_io::{get_object, StoreIo, to_id, to_key};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use storage::mem_shared::MemShared;
use storage_engine::{collect, CollectOptions, Reader, Refs, Store};

/// A file `name` in the root with `bytes` as its content: its inode and its
/// content key.
fn file(meta: &DictMetadataStore, front: &ChunkStore, name: &str, bytes: &[u8]) -> (u64, ObjectKey) {
    let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    meta.link(1, name, ino).unwrap();
    let mut w = FileWriter::new();
    w.write(front, bytes).unwrap();
    let key = to_key(w.finish(front).unwrap());
    meta.set_manifest(ino, &[key]).unwrap();
    (ino, key)
}

/// Files A and B have the same content, file C has other content. A commit,
/// then B and C are unlinked and a second commit follows. After a collection,
/// a new store at the second commit reads A back, the content of C is gone,
/// and a scrub of the second commit finds no damage.
#[test]
fn a_commit_needs_no_count() {
    let mem = Arc::new(MemShared::new());
    let scratch = tempfile::tempdir().unwrap();
    let engine = Store::new(mem.clone(), mem.clone(), scratch.path().join("engine"));
    let opts = || Options { refs: Some(Arc::new(SliceRefs)), ..Options::default() };
    let front = Arc::new(ChunkStore::new(engine.clone(), opts()).unwrap());
    let meta = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&front)))));

    let shared = vec![7u8; 40_000];
    let (_, key_a) = file(&meta, &front, "a", &shared);
    let (b, key_b) = file(&meta, &front, "b", &shared);
    let (c, key_c) = file(&meta, &front, "c", &[9u8; 30_000]);
    assert_eq!(key_a, key_b, "the same content gives the same key");
    assert_ne!(key_a, key_c);
    meta.commit().unwrap();

    for (name, ino) in [("b", b), ("c", c)] {
        meta.unlink(1, name).unwrap();
        meta.delete_inode(ino).unwrap();
    }
    let root = meta.commit().unwrap();
    front.publish_tag("t", to_id(&root), K_ROOT).unwrap();
    front.sync().unwrap();
    front.close().unwrap();
    drop(meta);

    let o = CollectOptions { grace: Duration::ZERO, dead_one_of: u64::MAX, ..CollectOptions::default() };
    collect(&engine, &SliceRefs, &o).unwrap();

    // A new store at the second commit reads A back; B and C are gone.
    let after = Arc::new(ChunkStore::new(engine.clone(), Options { read_only: true, ..opts() }).unwrap());
    let loaded = DictMetadataStore::load_from_root(Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&after)))), &root).unwrap();
    let a = loaded.lookup(1, "a").unwrap();
    assert_eq!(loaded.get_manifest(a).unwrap(), vec![key_a]);
    let mut r = FileReader::open(&after, to_id(&key_a)).unwrap();
    assert_eq!(r.read(&after, 0, shared.len()).unwrap(), shared, "the shared content stays for A");
    assert!(loaded.lookup(1, "b").is_err() && loaded.lookup(1, "c").is_err());
    assert!(!after.contains(&to_id(&key_c)), "the content that only C held is collected");
    drop(loaded);
    after.close().unwrap();

    // A scrub of the second commit finds no damage.
    let reader = Reader::open_tag(&engine, "t", true).unwrap();
    let mut found = Vec::new();
    let counts = scrub_commit(&reader, &SliceRefs, &scratch.path().join("scrub"), &mut |f| found.push(f)).unwrap();
    reader.close().unwrap();
    assert!(found.is_empty(), "{found:?}");
    assert!(counts.chunks > 0, "the walk reads the content of A");
}

/// A commit writes a root record of 164 bytes (two numbers, four map roots,
/// two numbers). Its links are the roots of the inode, dir, manifest and xattr
/// maps, each with the kind of its map, and no other. A new store at that
/// commit reads the file back.
#[test]
fn the_root_record_has_four_maps() {
    let mem = Arc::new(MemShared::new());
    let scratch = tempfile::tempdir().unwrap();
    let engine = Store::new(mem.clone(), mem.clone(), scratch.path().join("engine"));
    let opts = || Options { refs: Some(Arc::new(SliceRefs)), ..Options::default() };
    let front = Arc::new(ChunkStore::new(engine.clone(), opts()).unwrap());
    let meta = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&front)))));

    let bytes = vec![5u8; 20_000];
    let (_, key) = file(&meta, &front, "f", &bytes);
    let root = meta.commit().unwrap();

    let rec = get_object(&front, &root).unwrap();
    assert_eq!(rec.len(), 164, "8 + 8 + 4 x 33 + 8 + 8 bytes");
    let at = |o: usize| chunk_store::ObjectId(rec[o..o + 33].try_into().unwrap());
    let want = vec![(at(16), K_MAP_INODE), (at(49), K_MAP_DIR), (at(82), K_MAP_MANIFEST), (at(115), K_MAP_XATTR)];
    assert_eq!(SliceRefs.refs(K_ROOT, &rec).unwrap(), want, "four map roots and no other link");
    // A record of the old size (with the count slot) is corrupt, not misread.
    let mut old = rec.clone();
    old.extend_from_slice(&[0u8; 33]);
    assert_eq!(old.len(), 164 + 33);
    assert!(SliceRefs.refs(K_ROOT, &old).is_err(), "a record with the count slot is corrupt");
    front.sync().unwrap();
    front.close().unwrap();
    drop(meta);

    let again = Arc::new(ChunkStore::new(engine.clone(), Options { read_only: true, ..opts() }).unwrap());
    let loaded = DictMetadataStore::load_from_root(Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&again)))), &root).unwrap();
    let ino = loaded.lookup(1, "f").unwrap();
    assert_eq!(loaded.get_manifest(ino).unwrap(), vec![key]);
    let mut r = FileReader::open(&again, to_id(&key)).unwrap();
    assert_eq!(r.read(&again, 0, bytes.len()).unwrap(), bytes, "the file reads back");
    drop(loaded);
    again.close().unwrap();
}
