//! Tests for the GC mark and the roots of the registry.

use slicefs_traits::key::ObjectKey;

use metadata::gc::live_objects_exact;

// ─── live_objects_exact ───────────────────────────────────────────────────────
// The full mark-and-sweep is tested end to end in slicefs-cli/tests/gc_sweep_tests.rs.

/// A root that is not in the store gives an error, not an empty or partial
/// live set: a sweep after a partial mark would delete live objects.
#[test]
fn live_objects_exact_fails_on_a_missing_root() {
    use metadata::store_io::StoreIo;
    use std::sync::atomic::AtomicBool;
    use tempfile::TempDir;
    let dir = TempDir::new().unwrap();
    let io = StoreIo::open(dir.path()).unwrap();
    let stop = AtomicBool::new(false);
    assert!(live_objects_exact(io.store(), &[ObjectKey::example(1)], &[], &stop).is_err());
    assert!(live_objects_exact(io.store(), &[], &[ObjectKey::example(1)], &stop).is_err(), "a missing file root too");
    assert_eq!(live_objects_exact(io.store(), &[], &[], &stop).unwrap().unwrap().inserted(), 0);
}

// ─── Tag-aware GC roots ──────────────────────────────────────────────────────

use std::sync::{Arc, Mutex};

use chunk_store::ChunkStore;
use metadata::registry::{RefEntry, RefId, RefKind};
use metadata::store::DictMetadataStore;
use metadata::store_io::{put_value, StoreIo};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use std::sync::atomic::AtomicBool;

fn new_store(dir: &tempfile::TempDir) -> (Arc<ChunkStore>, DictMetadataStore) {
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let cs = Arc::clone(io.lock().unwrap().store());
    let mut store = DictMetadataStore::new(io);
    // A ref change needs a write log.
    std::fs::create_dir_all(dir.path().join("segments")).unwrap();
    store.set_wal(metadata::wal::create_wal(metadata::wal::WalConfig::PerOp, dir.path(), 1).unwrap());
    (cs, store)
}

fn ref_at(store: &DictMetadataStore, kind: RefKind, commit: ObjectKey, n: u8) -> RefId {
    let id = RefId::new_v7(1_700_000_000_000 + u64::from(n), [n; 10]);
    store
        .put_ref(RefEntry {
            id,
            kind,
            target: commit,
            created_at: 1_700_000_000,
            parent: None,
            props: [("name".to_owned(), format!("r{n}"))].into(),
        })
        .unwrap();
    id
}

fn gc_with_registry_roots(cs: &Arc<ChunkStore>, store: &DictMetadataStore) {
    let roots = store.gc_roots().unwrap();
    let boundary = cs.gc_begin_full().unwrap();
    let stop = AtomicBool::new(false);
    let live = live_objects_exact(cs, &roots.meta_roots, &roots.file_roots, &stop).unwrap().unwrap();
    cs.gc_finish_full(live, boundary).unwrap();
}

/// The content of a file that only a tag reaches survives a GC; when the tag
/// is deleted the next GC frees it.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn test_gc_preserves_tag_blocks() {
    let dir = tempfile::TempDir::new().unwrap();
    let (cs, store) = new_store(&dir);
    let content = put_value(&cs, b"only the tag reaches this content").unwrap();
    let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    store.link(1, "data.txt", ino).unwrap();
    store.set_manifest(ino, &[content]).unwrap();
    let commit = store.commit_head().unwrap();
    let tag = ref_at(&store, RefKind::Tag, commit, 1);

    // The head moves on without the file.
    store.unlink(1, "data.txt").unwrap();
    store.delete_inode(ino).unwrap();
    let head = store.commit_head().unwrap();
    assert_ne!(head, commit);

    gc_with_registry_roots(&cs, &store);
    cs.read(&metadata::store_io::to_id(&content)).expect("a tag keeps the content of its tree");

    assert!(store.del_ref(&tag).unwrap());
    gc_with_registry_roots(&cs, &store);
    assert!(
        matches!(cs.read(&metadata::store_io::to_id(&content)), Err(chunk_store::Error::Missing(_))),
        "without the tag nothing reaches the content"
    );
}

/// `gc_roots` lists the target commit and the tree of a branch, a tag, a pin
/// and a temp ref, and the head.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn test_gc_roots_includes_every_ref_kind() {
    let dir = tempfile::TempDir::new().unwrap();
    let (_cs, store) = new_store(&dir);
    let mut commits = Vec::new();
    for (i, kind) in [RefKind::Branch, RefKind::Tag, RefKind::Pin, RefKind::Temp].into_iter().enumerate() {
        let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
        store.link(1, &format!("f{i}"), ino).unwrap();
        let commit = store.commit_head().unwrap();
        let tree = store.current_root().unwrap();
        ref_at(&store, kind, commit, i as u8);
        commits.push((commit, tree));
    }
    // A head that no ref names.
    let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    store.link(1, "head", ino).unwrap();
    let head = (store.commit_head().unwrap(), store.current_root().unwrap());
    commits.push(head);

    let roots = store.gc_roots().unwrap();
    for (commit, tree) in &commits {
        assert!(roots.file_roots.contains(commit), "the commit {commit:?} is a root");
        assert!(roots.meta_roots.contains(tree), "its tree {tree:?} is a root");
    }
    assert_eq!(roots.file_roots.len(), 5);
    assert_eq!(roots.meta_roots.len(), 5);
}
