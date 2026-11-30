//! Forced interleavings of ref changes and a GC (GC-02, protocol C). No sleeps.
//!
//! A ref made from a raw commit hash while a GC runs is refused with
//! `GcRunning` (the GC took its roots before the ref, so a sweep may delete
//! part of the commit's state). A ref whose target is the head or is named by
//! a ref already is made as always.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::store::{tree_nodes, DictMetadataStore, RefChangeError, RefsInit};
use metadata::store_io::{put_value, to_id, NodeReader, StoreIo};
use metadata::testkit::{self, BulkSpec};
use metadata::wal::{create_wal, WalConfig};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;

/// A bulk store of `files` files in 30 directories, loaded: the directory,
/// the chunk store, the spec and the store (with a write log and an empty
/// attached registry).
fn bulk_loaded(files: u64) -> (tempfile::TempDir, Arc<chunk_store::ChunkStore>, BulkSpec, DictMetadataStore) {
    let dir = tempfile::TempDir::new().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let spec = BulkSpec { files, dirs: 30, xattr_every: 10, refcounts_per_file: 1 };
    let root = testkit::bulk_store(&io, &spec).unwrap();
    let cs = Arc::clone(io.lock().unwrap().store());
    let mut store = DictMetadataStore::load_from_root(io, &root).unwrap();
    store.attach_refs(RefsInit { owner: RefId::NIL, node_id: [0; 16], head: None, registry: Registry::new() });
    std::fs::create_dir_all(dir.path().join("segments")).unwrap();
    store.set_wal(create_wal(WalConfig::PerOp, dir.path(), 1).unwrap());
    (dir, cs, spec, store)
}

/// The manifest of file `i` at `version`: one real content object.
fn manifest(cs: &chunk_store::ChunkStore, i: u32, version: u32) -> Vec<ObjectKey> {
    vec![put_value(cs, format!("file {i} version {version}").as_bytes()).unwrap()]
}

/// Change the manifests of files `0..100` (version `v`) and delete the 50
/// files from 1,000 of the bulk store.
fn change_and_delete(cs: &chunk_store::ChunkStore, spec: &BulkSpec, store: &DictMetadataStore, v: u32) {
    for i in 0..100 {
        store.set_manifest(spec.file_ino(i), &manifest(cs, i as u32, v)).unwrap();
    }
    for i in 1_000..1_050 {
        store.unlink(spec.parent_of(i), &testkit::file_name(i)).unwrap();
        store.delete_inode(spec.file_ino(i)).unwrap();
    }
}

/// A tag named `t{n}` at `commit`, with a fixed ID.
fn tag_entry(commit: ObjectKey, n: u8) -> RefEntry {
    RefEntry {
        id: RefId::new_v7(1_700_000_000_000 + u64::from(n), [n; 10]),
        kind: RefKind::Tag,
        target: commit,
        created_at: 1_700_000_000,
        parent: None,
        props: [("name".to_owned(), format!("t{n}"))].into(),
    }
}

/// The tree nodes of the root record `root`, each once.
fn node_set(cs: &Arc<chunk_store::ChunkStore>, root: &ObjectKey) -> BTreeSet<ObjectKey> {
    tree_nodes(&mut NodeReader(Arc::clone(cs)), root).unwrap().into_iter().collect()
}

/// File name -> size of `<dir>/segments`.
fn segments_listing(dir: &std::path::Path) -> BTreeMap<String, u64> {
    std::fs::read_dir(dir.join("segments"))
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (e.file_name().to_string_lossy().into_owned(), e.metadata().unwrap().len())
        })
        .collect()
}

/// A full GC with the roots of the registry and the head of `store`.
fn full_gc_registry(cs: &Arc<chunk_store::ChunkStore>, store: &DictMetadataStore) {
    let roots = store.gc_roots().unwrap();
    let boundary = cs.gc_begin_full().unwrap();
    let live = metadata::gc::live_objects_exact(cs, &roots.meta_roots, &roots.file_roots, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    cs.gc_finish_full(live, boundary).unwrap();
}

/// A store whose head moved off the commit `a`: (dir, chunk store, spec,
/// store, `a`, the root record of `a`).
fn head_moved_off_a() -> (tempfile::TempDir, Arc<chunk_store::ChunkStore>, BulkSpec, DictMetadataStore, ObjectKey, ObjectKey) {
    let (dir, cs, spec, store) = bulk_loaded(3_000);
    let a = store.commit_head().unwrap();
    let a_root = store.current_root().unwrap();
    change_and_delete(&cs, &spec, &store, 1);
    store.commit().unwrap();
    assert_ne!(store.head_commit(), Some(a), "the head moved off A");
    (dir, cs, spec, store, a, a_root)
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_raw_hash_ref_during_a_gc_is_refused_and_names_the_ref() {
    let (dir, cs, _spec, store, a, _a_root) = head_moved_off_a();
    let (len, epoch, files) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));

    cs.gc_begin_full().unwrap();
    let entry = tag_entry(a, 7);
    let id = entry.id;
    let err = store.put_ref(entry).unwrap_err();
    match &err {
        RefChangeError::GcRunning { id: got, name, target } => {
            assert_eq!(*got, id);
            assert_eq!(name.as_deref(), Some("t7"));
            assert_eq!(*target, a);
        }
        other => panic!("expected GcRunning, got {other:?}"),
    }
    let text = err.to_string();
    assert!(text.contains(&id.to_string()), "the text names the ref id: {text}");
    assert!(text.contains("(t7)"), "the text names the ref name: {text}");
    assert_eq!(store.registry().len(), len, "the registry is unchanged");
    assert_eq!(store.registry_epoch(), epoch, "the registry epoch is unchanged");
    assert_eq!(segments_listing(dir.path()), files, "no segment file changed");
    cs.gc_abort();
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_raw_hash_ref_after_the_gc_is_made() {
    let (_dir, cs, _spec, store, a, _a_root) = head_moved_off_a();
    cs.gc_begin_full().unwrap();
    assert!(matches!(store.put_ref(tag_entry(a, 7)), Err(RefChangeError::GcRunning { .. })));
    cs.gc_abort();
    assert!(!cs.gc_state().active);

    store.put_ref(tag_entry(a, 7)).expect("the same ref is made once the GC ended");
    assert_eq!(store.registry().get(&tag_entry(a, 7).id).map(|e| e.target), Some(a));
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_ref_to_the_head_or_a_named_target_during_a_gc_is_made_and_kept() {
    let (_dir, cs, _spec, store, a, a_root) = head_moved_off_a();
    // A named target: a tag at A, made before the GC.
    store.put_ref(tag_entry(a, 1)).unwrap();
    let head = store.head_commit().unwrap();
    let head_root = store.current_root().unwrap();

    // The roots of the GC are taken before the puts below.
    let boundary = cs.gc_begin_full().unwrap();
    let roots = store.gc_roots().unwrap();
    assert!(cs.gc_state().active);

    store.put_ref(tag_entry(head, 2)).expect("a ref to the head commit is made during a GC");
    store.put_ref(tag_entry(a, 3)).expect("a ref to the target of a ref is made during a GC");
    store.put_ref(tag_entry(head, 4)).expect("a ref to the target of a ref made during the GC");

    let live = metadata::gc::live_objects_exact(&cs, &roots.meta_roots, &roots.file_roots, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    cs.gc_finish_full(live, boundary).unwrap();
    assert!(!cs.gc_state().active);

    for k in node_set(&cs, &head_root).union(&node_set(&cs, &a_root)) {
        cs.read(&to_id(k)).unwrap_or_else(|e| panic!("node {k:?}: {e}"));
    }
    assert_eq!(store.registry().len(), 4);
    full_gc_registry(&cs, &store);
    for k in node_set(&cs, &head_root).union(&node_set(&cs, &a_root)) {
        cs.read(&to_id(k)).unwrap_or_else(|e| panic!("node {k:?} after a second GC: {e}"));
    }
}
