//! Forced interleavings of ref changes and a GC start (GC-02, protocol C). No sleeps.
//! The tests that ran a whole mark and sweep are gone with the old GC (phase 41).
//!
//! A ref made from a raw commit hash while a GC runs is refused with
//! `GcRunning` (the GC took its roots before the ref, so a sweep may delete
//! part of the commit's state). A ref whose target is the head or is named by
//! a ref already is made as always. Any other raw hash is verified first (the
//! closure of its state), then published only if no GC began or ran meanwhile.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::store::{DictMetadataStore, RefChangeError, RefsInit};
use metadata::store_io::{put_value, StoreIo};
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
