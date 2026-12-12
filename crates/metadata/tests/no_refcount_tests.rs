//! #165 (plan 48-17): the metadata store has no count API. Liveness comes
//! from the tree walk only: shared content and an unlinked file commit,
//! reopen and scrub clean, and no test step changes or reads a count.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkStore, Options};
use metadata::kinds::K_ROOT;
use metadata::refs::SliceRefs;
use metadata::scrub_walk::scrub_commit;
use metadata::store::DictMetadataStore;
use metadata::store_io::{StoreIo, to_id, to_key};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use storage::mem_shared::MemShared;
use storage_engine::{collect, CollectOptions, Reader, Store};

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
