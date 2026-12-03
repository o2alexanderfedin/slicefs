//! Forced interleavings of ref changes and a GC (GC-02, protocol C). No sleeps.
//!
//! A ref made from a raw commit hash while a GC runs is refused with
//! `GcRunning` (the GC took its roots before the ref, so a sweep may delete
//! part of the commit's state). A ref whose target is the head or is named by
//! a ref already is made as always. Any other raw hash is verified first (the
//! closure of its state), then published only if no GC began or ran meanwhile.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use metadata::commit::read_commit;
use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::store::{content_keys, referenced_roots, tree_nodes, DictMetadataStore, RefChangeError, RefsInit};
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

/// True if the object `key` reads.
fn reads(cs: &chunk_store::ChunkStore, key: &ObjectKey) -> bool {
    cs.read(&to_id(key)).is_ok()
}

/// A manifest of file `i` at `version` whose content is 8 KiB, so that the
/// content value has a chunk of its own.
fn big_manifest(cs: &chunk_store::ChunkStore, i: u32, version: u32) -> Vec<ObjectKey> {
    let seed = i.wrapping_mul(7_919).wrapping_add(version.wrapping_mul(104_729));
    let bytes: Vec<u8> = (0..8_192u32).map(|j| (j.wrapping_mul(2_654_435_761).wrapping_add(seed) >> 13) as u8).collect();
    vec![put_value(cs, &bytes).unwrap()]
}

/// A GC of the whole store with the roots of the registry and the head. `spare`
/// runs after the roots are taken and reads (touches) the objects that must
/// survive although no root names them.
fn gc_sparing(cs: &Arc<chunk_store::ChunkStore>, store: &DictMetadataStore, spare: impl FnOnce()) {
    let boundary = cs.gc_begin_full().unwrap();
    let roots = store.gc_roots().unwrap();
    spare();
    let live = metadata::gc::live_objects_exact(cs, &roots.meta_roots, &roots.file_roots, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    cs.gc_finish_full(live, boundary).unwrap();
}

/// Read (touch) every object of the file value `key`.
fn touch_value(cs: &chunk_store::ChunkStore, key: &ObjectKey) {
    for id in chunk_store::file::file_objects(cs, to_id(key)).unwrap() {
        cs.read(&id).unwrap();
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_raw_hash_ref_to_a_whole_state_is_verified_and_kept() {
    let (_dir, cs, _spec, store, a, a_root) = head_moved_off_a();
    let nodes = node_set(&cs, &a_root);
    let content = content_keys(&mut NodeReader(Arc::clone(&cs)), &a_root).unwrap();
    assert!(!cs.gc_state().active);

    store.put_ref(tag_entry(a, 7)).expect("a raw hash of a whole state is made");
    assert_eq!(store.registry().get(&tag_entry(a, 7).id).map(|e| e.target), Some(a));

    full_gc_registry(&cs, &store);
    for k in &nodes {
        cs.read(&to_id(k)).unwrap_or_else(|e| panic!("node {k:?} after the GC: {e}"));
    }
    for k in &content {
        cs.read(&to_id(k)).unwrap_or_else(|e| panic!("content {k:?} after the GC: {e}"));
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_raw_hash_ref_to_a_partly_swept_state_is_refused() {
    let (dir, cs, _spec, store, a, a_root) = head_moved_off_a();
    let nodes = node_set(&cs, &a_root);
    // A GC that does not root A, but that touched the commit object of A.
    gc_sparing(&cs, &store, || touch_value(&cs, &a));
    assert!(read_commit(&mut NodeReader(Arc::clone(&cs)), &a).is_ok(), "the commit object of A is there");
    assert!(nodes.iter().any(|k| !reads(&cs, k)), "a node of A was swept");

    let (len, epoch, files) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));
    let entry = tag_entry(a, 7);
    let id = entry.id;
    let err = store.put_ref(entry).unwrap_err();
    assert!(matches!(err, RefChangeError::TargetUnresolved { .. }), "{err:?}");
    let text = err.to_string();
    assert!(text.contains(&id.to_string()) && text.contains("(t7)"), "the text names the ref: {text}");
    assert_eq!(store.registry().len(), len);
    assert_eq!(store.registry_epoch(), epoch);
    assert_eq!(segments_listing(dir.path()), files, "no segment file changed");
    full_gc_registry(&cs, &store);
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_state_whose_content_chunks_alone_are_gone_is_refused() {
    let (dir, cs, spec, store) = bulk_loaded(3_000);
    for i in 0..100 {
        store.set_manifest(spec.file_ino(i), &big_manifest(&cs, i as u32, 1)).unwrap();
    }
    let a = store.commit_head().unwrap();
    let a_root = store.current_root().unwrap();
    change_and_delete(&cs, &spec, &store, 2);
    store.commit().unwrap();

    let mut io = NodeReader(Arc::clone(&cs));
    let (tree, roots, content) = (
        tree_nodes(&mut io, &a_root).unwrap(),
        referenced_roots(&mut io, &a_root).unwrap(),
        content_keys(&mut io, &a_root).unwrap(),
    );
    // A GC that touches every node and metadata value of A (the walk reads
    // them), and the top node of each content value, but not its chunks.
    gc_sparing(&cs, &store, || {
        touch_value(&cs, &a);
        for k in &roots {
            touch_value(&cs, k);
        }
        for k in tree.iter().chain(&content) {
            cs.read(&to_id(k)).unwrap();
        }
    });
    for k in tree.iter().chain(&roots).chain(&content) {
        assert!(reads(&cs, k), "{k:?} reads after the sweep");
    }
    assert!(
        content.iter().any(|k| chunk_store::file::file_objects(&cs, to_id(k)).unwrap().iter().any(|id| !cs.contains(id))),
        "a chunk of the content of A was swept"
    );

    let (len, epoch, files) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));
    let err = store.put_ref(tag_entry(a, 7)).unwrap_err();
    assert!(matches!(err, RefChangeError::TargetUnresolved { .. }), "{err:?}");
    assert_eq!((store.registry().len(), store.registry_epoch(), segments_listing(dir.path())), (len, epoch, files));
}

/// The 36-04 crash fault: a GC frees a dead commit object one object at a
/// time, so the commit object of A can lose its chunk and keep its top node.
/// `root log` reads such a parent as pruned. No ref can name it: the raw-hash
/// ref is refused, and the registry and the segments do not change. So a
/// commit that a ref names is never freed in part (the GC marks every object
/// of each named commit).
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_raw_hash_ref_to_a_commit_freed_in_part_is_refused() {
    let (dir, cs, _spec, store, a, a_root) = head_moved_off_a();
    let parts = chunk_store::file::file_objects(&cs, to_id(&a)).unwrap();
    assert_eq!(parts.len(), 2, "the commit object is one node and one chunk: {parts:?}");
    let mut io = NodeReader(Arc::clone(&cs));
    let (tree, roots, content) = (
        tree_nodes(&mut io, &a_root).unwrap(),
        referenced_roots(&mut io, &a_root).unwrap(),
        content_keys(&mut io, &a_root).unwrap(),
    );
    // A GC that spares the whole state of A and the top node of its commit
    // object, but not the chunk of the commit object.
    gc_sparing(&cs, &store, || {
        cs.read(&parts[0]).unwrap();
        for k in &tree {
            cs.read(&to_id(k)).unwrap();
        }
        for k in roots.iter().chain(&content) {
            touch_value(&cs, k);
        }
    });
    assert!(cs.contains(&to_id(&a)), "the top node of the commit object stays");
    assert!(!cs.contains(&parts[1]), "the chunk of the commit object is gone");
    assert!(read_commit(&mut NodeReader(Arc::clone(&cs)), &a).is_err());

    let (len, epoch, files) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));
    let err = store.put_ref(tag_entry(a, 7)).unwrap_err();
    assert!(matches!(err, RefChangeError::NotACommit { .. }), "{err:?}");
    assert!(err.to_string().contains("(t7)"), "{err}");
    assert_eq!((store.registry().len(), store.registry_epoch(), segments_listing(dir.path())), (len, epoch, files));
}

#[test]
fn not_a_commit_names_the_ref() {
    let (_dir, _cs, _spec, store) = bulk_loaded(10);
    let err = store.put_ref(tag_entry(ObjectKey::example(5), 5)).unwrap_err();
    assert!(matches!(err, RefChangeError::NotACommit { .. }), "{err:?}");
    assert!(err.to_string().contains("(t5)"), "{err}");
}

/// Set the verify hook of `store` to run `f` on its first call only; the
/// counter of the calls is returned.
fn hook_once(store: &Arc<DictMetadataStore>, f: impl Fn() + Send + Sync + 'static) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    store.test_set_ref_verify_hook(Some(Arc::new(move || {
        if seen.fetch_add(1, Ordering::SeqCst) == 0 {
            f();
        }
    })));
    calls
}

/// A store whose head moved off A, in an `Arc` (a hook holds the store).
#[allow(clippy::type_complexity, reason = "a test fixture tuple")]
fn shared_head_moved_off_a() -> (tempfile::TempDir, Arc<chunk_store::ChunkStore>, Arc<DictMetadataStore>, ObjectKey) {
    let (dir, cs, _spec, store, a, _a_root) = head_moved_off_a();
    (dir, cs, Arc::new(store), a)
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_whole_gc_between_verify_and_publish_refuses_the_ref() {
    let (dir, cs, store, a) = shared_head_moved_off_a();
    let (len, epoch, files_before) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));
    // The whole GC runs after the verify passed: it sweeps A, which no root names.
    let (hcs, hstore) = (Arc::clone(&cs), Arc::clone(&store));
    let calls = hook_once(&store, move || full_gc_registry(&hcs, &hstore));

    let entry = tag_entry(a, 8);
    let id = entry.id;
    let err = store.put_ref(entry).expect_err("a GC between the verify and the publish refuses the ref");
    store.test_set_ref_verify_hook(None);
    let text = err.to_string();
    assert!(text.contains(&id.to_string()) && text.contains("(t8)"), "the error names the ref: {text}");
    assert!(matches!(err, RefChangeError::TargetUnresolved { .. }), "{err:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the second verify failed before the hook of a second round");
    assert_eq!((store.registry().len(), store.registry_epoch()), (len, epoch), "the registry is unchanged");
    assert_eq!(segments_listing(dir.path()), files_before, "no segment file changed");
    full_gc_registry(&cs, &store);
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_gc_that_begins_between_verify_and_publish_refuses_the_ref() {
    let (dir, cs, store, a) = shared_head_moved_off_a();
    let (len, epoch, files) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));
    let hcs = Arc::clone(&cs);
    hook_once(&store, move || {
        hcs.gc_begin_full().unwrap();
    });

    let entry = tag_entry(a, 8);
    let id = entry.id;
    let err = store.put_ref(entry).unwrap_err();
    store.test_set_ref_verify_hook(None);
    assert!(matches!(&err, RefChangeError::GcRunning { id: got, .. } if *got == id), "{err:?}");
    assert!(err.to_string().contains("(t8)"), "{err}");
    cs.gc_abort();
    assert_eq!((store.registry().len(), store.registry_epoch(), segments_listing(dir.path())), (len, epoch, files));
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_gc_that_began_and_ended_during_the_verify_makes_put_ref_verify_again() {
    let (_dir, cs, store, a) = shared_head_moved_off_a();
    let hcs = Arc::clone(&cs);
    let calls = hook_once(&store, move || {
        hcs.gc_begin_full().unwrap();
        hcs.gc_abort();
    });

    store.put_ref(tag_entry(a, 8)).expect("a GC that swept nothing does not refuse the ref");
    store.test_set_ref_verify_hook(None);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "the closure was verified twice");
    assert_eq!(store.registry().get(&tag_entry(a, 8).id).map(|e| e.target), Some(a));
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn the_free_path_never_walks() {
    let (_dir, _cs, store, a) = shared_head_moved_off_a();
    store.put_ref(tag_entry(a, 1)).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    store.test_set_ref_verify_hook(Some(Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    })));

    store.put_ref(tag_entry(store.head_commit().unwrap(), 2)).expect("a ref at the head");
    store.put_ref(tag_entry(a, 3)).expect("a ref at a named target");
    assert_eq!(calls.load(Ordering::SeqCst), 0, "the free path ran no verify");
}

/// Set the verify hook of `store` to run `f` with the number of the call (0
/// first) on every call.
fn hook_each(store: &Arc<DictMetadataStore>, f: impl Fn(usize) + Send + Sync + 'static) {
    let calls = Arc::new(AtomicUsize::new(0));
    store.test_set_ref_verify_hook(Some(Arc::new(move || f(calls.fetch_add(1, Ordering::SeqCst)))));
}

/// Review WR-03: a GC that begins and ends during each of the two verifies
/// refuses the ref at the retry limit. No GC runs then, so the error says
/// that the GC state changed before the write of the ref (retry later), not
/// that a GC is running; it still names the ref.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_gc_during_each_verify_refuses_the_ref_with_a_changed_state_error() {
    let (dir, cs, store, a) = shared_head_moved_off_a();
    let (len, epoch, files) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));
    let hcs = Arc::clone(&cs);
    hook_each(&store, move |_| {
        hcs.gc_begin_full().unwrap();
        hcs.gc_abort();
    });

    let entry = tag_entry(a, 8);
    let id = entry.id;
    let err = store.put_ref(entry).unwrap_err();
    store.test_set_ref_verify_hook(None);
    assert!(!cs.gc_state().active, "no GC runs");
    assert!(matches!(&err, RefChangeError::GcChangedDuringVerify { id: got, .. } if *got == id), "{err:?}");
    let text = err.to_string();
    assert!(text.contains(&id.to_string()) && text.contains("(t8)"), "the error names the ref: {text}");
    assert!(!text.contains("is running"), "no GC runs, the text must not say one does: {text}");
    assert!(text.contains("the GC state changed before the write of the ref") && text.contains("retry"), "{text}");
    assert_eq!((store.registry().len(), store.registry_epoch(), segments_listing(dir.path())), (len, epoch, files));
}

/// At the retry limit a GC that is still running gives `GcRunning`.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_gc_still_running_at_the_retry_limit_is_gc_running() {
    let (_dir, cs, store, a) = shared_head_moved_off_a();
    let hcs = Arc::clone(&cs);
    hook_each(&store, move |n| {
        hcs.gc_begin_full().unwrap();
        if n == 0 {
            hcs.gc_abort();
        }
    });

    let err = store.put_ref(tag_entry(a, 8)).unwrap_err();
    store.test_set_ref_verify_hook(None);
    assert!(cs.gc_state().active);
    assert!(matches!(err, RefChangeError::GcRunning { .. }), "{err:?}");
    cs.gc_abort();
}

/// F12 (35-05): `update_ref` applies its change to the entry of the registry
/// at the write. A copy taken before a commit moved the owner ref gives
/// `OwnerRef` with `put_ref`; `update_ref` of the same change works and keeps
/// the new target. An ID that is not in the registry is an error that writes
/// no record.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn update_ref_applies_to_the_entry_of_now() {
    let (dir, cs, spec, store) = bulk_loaded(10);
    let a = RefId::new_v7(5_000, [7; 10]);
    store.attach_refs(RefsInit { owner: a, node_id: [0; 16], head: None, registry: Registry::new() });
    store.commit().unwrap();
    let copy = store.registry().get(&a).cloned().expect("the commit made the owner ref");
    assert_eq!(Some(copy.target), store.head_commit());

    store.set_manifest(spec.file_ino(0), &manifest(&cs, 0, 1)).unwrap();
    store.commit().unwrap();
    let head = store.head_commit().unwrap();
    assert_ne!(head, copy.target, "the commit moved the owner ref");

    let mut stale = copy.clone();
    stale.props.insert("name".to_owned(), "x".to_owned());
    assert!(matches!(store.put_ref(stale), Err(RefChangeError::OwnerRef(id)) if id == a), "the race of F12");

    let entry = store
        .update_ref(&a, |e| {
            e.props.insert("name".to_owned(), "x".to_owned());
            Ok(())
        })
        .expect("the change applies to the entry of now");
    assert_eq!((entry.target, entry.props.get("name").map(String::as_str)), (head, Some("x")));
    assert_eq!(store.registry().get(&a), Some(&entry), "the registry has the new entry");

    let (epoch, files) = (store.registry_epoch(), segments_listing(dir.path()));
    let missing = RefId::new_v7(6_000, [8; 10]);
    let err = store.update_ref(&missing, |_| Ok(())).unwrap_err();
    assert_eq!(err.to_string(), format!("registry change refused: no ref {missing}"));
    let err = store.update_ref(&a, |_| Err("no".to_owned())).unwrap_err();
    assert_eq!(err.to_string(), "no", "the text of the change goes back unchanged");
    let old = copy.target;
    let err = store
        .update_ref(&a, move |e| {
            e.target = old;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.to_string(), format!("registry change refused: ref {a}: update_ref does not change the target of a ref"));
    assert_eq!((store.registry_epoch(), segments_listing(dir.path())), (epoch, files), "a refused change writes no record");
}

// ── Fresh targets (research F1, phase 35) ─────────────────────────────────────

/// The objects of a commit: the tree nodes (one object each), and the
/// values (the commit object, the root record and the values it refers to).
#[derive(Default)]
struct Objects {
    nodes: BTreeSet<ObjectKey>,
    values: BTreeSet<ObjectKey>,
}

/// A commit of an empty tree, made now on a scratch store with its own
/// `StoreIo` over `cs` and the commit time `clock` (the work of `root
/// create`). Returns the commit and every object of it.
fn scratch_commit(dir: &std::path::Path, cs: &Arc<chunk_store::ChunkStore>, clock: u64) -> (ObjectKey, Objects) {
    let io = Arc::new(Mutex::new(StoreIo::new(dir, Arc::clone(cs))));
    let scratch = DictMetadataStore::new(io);
    scratch.test_set_clock(clock);
    scratch.attach_refs(RefsInit { owner: RefId::NIL, node_id: [0; 16], head: None, registry: Registry::new() });
    scratch.commit().unwrap();
    let commit = scratch.head_commit().unwrap();
    let tree = read_commit(&mut NodeReader(Arc::clone(cs)), &commit).unwrap().tree;
    let mut values: BTreeSet<ObjectKey> = referenced_roots(&mut NodeReader(Arc::clone(cs)), &tree).unwrap().into_iter().collect();
    values.extend([commit, tree]);
    (commit, Objects { nodes: node_set(cs, &tree), values })
}

/// A branch named `b{n}` at `commit`, with a fixed ID.
fn branch_entry(commit: ObjectKey, n: u8) -> RefEntry {
    RefEntry { kind: RefKind::Branch, props: [("name".to_owned(), format!("b{n}"))].into(), ..tag_entry(commit, n) }
}

/// True if `commit` reads as a commit, every node of `objects` reads, and
/// every value of it reads whole.
fn whole(cs: &Arc<chunk_store::ChunkStore>, commit: &ObjectKey, objects: &Objects) -> bool {
    read_commit(&mut NodeReader(Arc::clone(cs)), commit).is_ok()
        && objects.nodes.iter().all(|k| reads(cs, k))
        && objects.values.iter().all(|k| metadata::store_io::get_value(cs, k).is_ok())
}

/// F1, branch A: during a GC, a commit whose objects were all put after the
/// state `s0` was read is published with `put_ref_fresh(entry, s0)`; `put_ref`
/// refuses it with `GcRunning`. The GC, with roots taken before the ref,
/// keeps every object of the new commit, and so does the next GC. This holds
/// for new objects (above the boundary of the GC) and for dedup hits on
/// objects in the packs that the GC sweeps (the garbage commit `g`, made
/// before the GC and put again): the touched set of the GC keeps them. A
/// garbage commit that is not put again (`h`) is swept, so the sweep
/// reaches those packs.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_fresh_target_during_a_gc() {
    let (dir, cs, _spec, store, _a, _a_root) = head_moved_off_a();
    let (g, g_objects) = scratch_commit(dir.path(), &cs, 1_700_000_001);
    let (h, _) = scratch_commit(dir.path(), &cs, 1_700_000_002);
    assert_ne!(g, h);

    let roots = store.gc_roots().unwrap();
    let boundary = cs.gc_begin_full().unwrap();
    let s0 = cs.gc_state();
    assert!(s0.active);
    let (f, f_objects) = scratch_commit(dir.path(), &cs, 1_700_000_003);
    // The objects of `g` again: each put is a dedup hit, so it is touched.
    for k in &g_objects.nodes {
        let bytes = cs.read(&to_id(k)).unwrap();
        assert_eq!(cs.put(&bytes).unwrap(), to_id(k), "a dedup hit");
    }
    for k in &g_objects.values {
        let bytes = metadata::store_io::get_value(&cs, k).unwrap();
        assert_eq!(put_value(&cs, &bytes).unwrap(), *k, "a dedup hit");
    }

    let (len, epoch, files) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));
    let err = store.put_ref(branch_entry(f, 1)).unwrap_err();
    assert!(matches!(err, RefChangeError::GcRunning { .. }), "protocol C refuses a new target during a GC: {err:?}");
    assert_eq!((store.registry().len(), store.registry_epoch(), segments_listing(dir.path())), (len, epoch, files), "the refusal wrote nothing");

    store.put_ref_fresh(branch_entry(f, 1), s0).expect("a fresh target is made during the GC");
    store.put_ref_fresh(branch_entry(g, 2), s0).expect("a fresh target of dedup hits is made during the GC");
    let live = metadata::gc::live_objects_exact(&cs, &roots.meta_roots, &roots.file_roots, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    cs.gc_finish_full(live, boundary).unwrap();
    assert!(whole(&cs, &f, &f_objects), "the new commit is whole after the GC");
    assert!(whole(&cs, &g, &g_objects), "the commit of dedup hits is whole after the GC");
    assert!(!reads(&cs, &h), "the GC swept the garbage commit that was not put again");

    full_gc_registry(&cs, &store);
    assert!(whole(&cs, &f, &f_objects), "the new commit is whole after the next GC");
    assert!(whole(&cs, &g, &g_objects), "the commit of dedup hits is whole after the next GC");
}

/// F1: a whole GC between the puts of a fresh commit and its publish sweeps
/// the commit (no root names it, and its puts came before the GC), so
/// `put_ref_fresh` refuses it: the state is not `s0`. Nothing is written. A
/// second try with new puts and a new `s0` is made, and it survives a GC.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_gc_between_the_fresh_puts_and_the_publish_refuses_the_ref() {
    let (dir, cs, store, _a) = shared_head_moved_off_a();
    let (hcs, hstore) = (Arc::clone(&cs), Arc::clone(&store));
    let calls = hook_once(&store, move || full_gc_registry(&hcs, &hstore));

    let s0 = cs.gc_state();
    let (f, _) = scratch_commit(dir.path(), &cs, 1_700_000_001);
    let (len, epoch, files) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));
    let err = store.put_ref_fresh(branch_entry(f, 1), s0).unwrap_err();
    assert!(matches!(err, RefChangeError::GcChangedDuringVerify { .. }), "{err:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!reads(&cs, &f), "the GC swept the commit that no root named");
    assert_eq!((store.registry().len(), store.registry_epoch(), segments_listing(dir.path())), (len, epoch, files), "the refusal wrote nothing");

    let s1 = cs.gc_state();
    let (f2, f2_objects) = scratch_commit(dir.path(), &cs, 1_700_000_002);
    store.put_ref_fresh(branch_entry(f2, 2), s1).expect("the second try is made");
    store.test_set_ref_verify_hook(None);
    full_gc_registry(&cs, &store);
    assert!(whole(&cs, &f2, &f2_objects), "the second try is whole after a GC");
}

/// F1: a GC that begins between the puts and the publish, and still runs,
/// gives `GcRunning`. A second try during that GC is made (its puts come
/// after the start, so the GC keeps them), and it is whole after the GC.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_gc_that_begins_between_the_fresh_puts_and_the_publish_gives_gc_running() {
    let (dir, cs, store, _a) = shared_head_moved_off_a();
    let begun = Arc::new(Mutex::new(None));
    let (hcs, hbegun) = (Arc::clone(&cs), Arc::clone(&begun));
    hook_once(&store, move || *hbegun.lock().unwrap() = Some(hcs.gc_begin_full().unwrap()));

    let s0 = cs.gc_state();
    let (f, _) = scratch_commit(dir.path(), &cs, 1_700_000_001);
    let (len, epoch, files) = (store.registry().len(), store.registry_epoch(), segments_listing(dir.path()));
    let err = store.put_ref_fresh(branch_entry(f, 1), s0).unwrap_err();
    assert!(matches!(err, RefChangeError::GcRunning { .. }), "{err:?}");
    assert_eq!((store.registry().len(), store.registry_epoch(), segments_listing(dir.path())), (len, epoch, files), "the refusal wrote nothing");

    // The roots of the GC that runs, taken before the second try.
    let roots = store.gc_roots().unwrap();
    let s1 = cs.gc_state();
    assert!(s1.active);
    let (f2, f2_objects) = scratch_commit(dir.path(), &cs, 1_700_000_002);
    store.put_ref_fresh(branch_entry(f2, 2), s1).expect("the second try is made during the GC");
    store.test_set_ref_verify_hook(None);
    let boundary = begun.lock().unwrap().take().expect("the hook began a GC");
    let live = metadata::gc::live_objects_exact(&cs, &roots.meta_roots, &roots.file_roots, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    cs.gc_finish_full(live, boundary).unwrap();
    assert!(whole(&cs, &f2, &f2_objects), "the second try is whole after the GC");
    full_gc_registry(&cs, &store);
    assert!(whole(&cs, &f2, &f2_objects), "the second try is whole after the next GC");
}
