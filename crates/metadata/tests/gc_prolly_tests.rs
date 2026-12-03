//! The manifest map as a prolly tree, end to end: set, commit, reload,
//! change and delete, commit, full GC (frees the nodes no root reaches,
//! keeps the others), reload (#215, plan 26-04).

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::store::{tree_nodes, DictMetadataStore, RefsInit};
use metadata::store_io::{get_value, put_value, to_id, NodeReader, StoreIo};
use metadata::wal::{create_wal, WalConfig};
use slicefs_traits::key::{ObjectKey, KEY_BYTES};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};

/// Offset of the manifest tree root in the root record (pinned by the
/// `root_record_layout` unit test): root dir ino, next ino, inode and dir maps.
const MANIFEST_DATA: usize = 8 + 8 + 2 * KEY_BYTES;
/// Offset of the xattr tree root: after the manifest field.
const XATTR_DATA: usize = MANIFEST_DATA + KEY_BYTES;
/// Offset of the refcount tree root: after the manifest and xattr fields.
const REFCOUNTS: usize = MANIFEST_DATA + 2 * KEY_BYTES;
/// Offset of the inode tree root: after the root dir ino and next ino.
const INODE_DATA: usize = 8 + 8;
/// The offset of the `DIR_DATA` field of a root record.
const DIR_DATA: usize = INODE_DATA + KEY_BYTES;

fn manifest_tree(cs: &chunk_store::ChunkStore, root: &ObjectKey) -> chunk_store::ObjectId {
    let rec = get_value(cs, root).unwrap();
    chunk_store::ObjectId(rec[MANIFEST_DATA..MANIFEST_DATA + KEY_BYTES].try_into().unwrap())
}

/// The node IDs of a tree, with `prolly::visit`.
fn nodes_of(cs: &chunk_store::ChunkStore, tree: &chunk_store::ObjectId) -> BTreeSet<chunk_store::ObjectId> {
    let mut out = BTreeSet::new();
    assert!(prolly::visit(&prolly::Ctx::uncached(cs), tree, &mut |v| {
        out.insert(v.id);
        true
    }).unwrap());
    out
}

fn full_gc(cs: &Arc<chunk_store::ChunkStore>, roots: &[ObjectKey]) {
    let boundary = cs.gc_begin_full().unwrap();
    let stop = AtomicBool::new(false);
    let live = metadata::gc::live_objects_exact(cs, roots, &[], &stop).unwrap().unwrap();
    cs.gc_finish_full(live, boundary).unwrap();
}

/// The manifest of file `i` at `version`: one real content object (the
/// GC mark reads every content key).
fn manifest(cs: &chunk_store::ChunkStore, i: u32, version: u32) -> Vec<ObjectKey> {
    vec![put_value(cs, format!("file {i} version {version}").as_bytes()).unwrap()]
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn manifest_tree_end_to_end() {
    let dir = tempfile::TempDir::new().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let cs = Arc::clone(io.lock().unwrap().store());
    let store = DictMetadataStore::new(Arc::clone(&io));
    let r = store.root_ino();
    let files: Vec<u64> = (0..3_000u32)
        .map(|i| {
            let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
            store.link(r, &format!("f{i}"), ino).unwrap();
            store.set_manifest(ino, &manifest(&cs, i, 0)).unwrap();
            ino
        })
        .collect();
    let a = store.commit().unwrap();
    let tree_a = manifest_tree(&cs, &a);
    assert!(prolly::height(&prolly::Ctx::uncached(&cs), &tree_a).unwrap() >= 2, "a tree of more than one level");
    assert_eq!(prolly::count(&prolly::Ctx::uncached(&cs), &tree_a).unwrap(), files.len() as u64);

    let store = DictMetadataStore::load_from_root(Arc::clone(&io), &a).unwrap();
    for (i, f) in files.iter().enumerate() {
        assert_eq!(store.get_manifest(*f).unwrap(), manifest(&cs, i as u32, 0));
    }

    // Change 100 manifests, delete 50 files: root B.
    for (i, f) in files.iter().enumerate().take(100) {
        store.set_manifest(*f, &manifest(&cs, i as u32, 1)).unwrap();
    }
    for (i, f) in files.iter().enumerate().skip(1_000).take(50) {
        store.unlink(r, &format!("f{i}")).unwrap();
        store.delete_inode(*f).unwrap();
    }
    let b = store.commit().unwrap();
    let tree_b = manifest_tree(&cs, &b);
    let (nodes_a, nodes_b) = (nodes_of(&cs, &tree_a), nodes_of(&cs, &tree_b));
    let mut io_r = NodeReader(Arc::clone(&cs));
    let listed: BTreeSet<_> = tree_nodes(&mut io_r, &b).unwrap().iter().map(to_id).collect();
    // The refcount tree (plan 26-07), the xattr tree (26-15), the inode
    // tree (26-08) and the directory tree (26-09) are in the list too.
    let rec = get_value(&cs, &b).unwrap();
    let field = |o: usize| chunk_store::ObjectId(rec[o..o + KEY_BYTES].try_into().unwrap());
    let mut want: BTreeSet<_> = nodes_b.union(&nodes_of(&cs, &field(REFCOUNTS))).copied().collect();
    want.extend(nodes_of(&cs, &field(XATTR_DATA)));
    want.extend(nodes_of(&cs, &field(INODE_DATA)));
    want.extend(nodes_of(&cs, &field(DIR_DATA)));
    assert_eq!(listed, want, "tree_nodes lists the nodes of the trees");
    let old: Vec<_> = nodes_a.difference(&nodes_b).copied().collect();
    assert!(!old.is_empty(), "B rewrote nodes of A");

    full_gc(&cs, &[b]);
    assert!(
        old.iter().any(|id| matches!(cs.read(id), Err(chunk_store::Error::Missing(_)))),
        "a node only A reached is freed"
    );
    for id in &nodes_b {
        cs.read(id).unwrap_or_else(|e| panic!("node {id:?} of B: {e}"));
    }

    let store = DictMetadataStore::load_from_root(Arc::clone(&io), &b).unwrap();
    for (i, f) in files.iter().enumerate() {
        let got = store.get_manifest(*f);
        match i {
            0..100 => assert_eq!(got.unwrap(), manifest(&cs, i as u32, 1)),
            1_000..1_050 => assert!(got.is_err(), "file {i} is deleted"),
            _ => assert_eq!(got.unwrap(), manifest(&cs, i as u32, 0)),
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn an_empty_store_keeps_its_trees() {
    let dir = tempfile::TempDir::new().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let cs = Arc::clone(io.lock().unwrap().store());
    let store = DictMetadataStore::new(Arc::clone(&io));
    let root = store.commit().unwrap();
    let tree = manifest_tree(&cs, &root);
    assert_eq!(prolly::count(&prolly::Ctx::uncached(&cs), &tree).unwrap(), 0);
    full_gc(&cs, &[root]);
    cs.read(&tree).expect("the empty manifest tree is kept");
    cs.read(&to_id(&root)).expect("the root record is kept");
    let store = DictMetadataStore::load_from_root(Arc::clone(&io), &root).unwrap();
    assert!(store.get_manifest(1).is_err());
    store.commit().unwrap();
}

/// PMAP-06 ordering: with the online GC order (`gc_begin`, then a commit,
/// then the mark from the new root), nodes that a hot-path flush wrote after
/// `gc_begin` survive the sweep. (Integration tests have a flush limit of
/// 16,384 dirty entries, so the writes go past it.)
#[test]
#[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
fn nodes_of_a_flush_after_gc_begin_survive_the_sweep() {
    const FILES: u64 = 20_000;
    let dir = tempfile::TempDir::new().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let cs = Arc::clone(io.lock().unwrap().store());
    let store = DictMetadataStore::new(Arc::clone(&io));
    let inos: Vec<u64> = (0..FILES).map(|_| store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap()).collect();
    // One real manifest (the mark reads its content key), shared by all files.
    let digest = store.prepare_manifest(&manifest(&cs, 0, 0)).unwrap();
    store.commit().unwrap();

    let boundary = cs.gc_begin_full().unwrap();
    let before = cs.stats().objects;
    for ino in &inos {
        store.set_manifest_digest(*ino, digest).unwrap();
    }
    assert!(cs.stats().objects > before, "a flush wrote tree nodes after gc_begin");
    let b = store.commit().unwrap();

    let stop = AtomicBool::new(false);
    let live = metadata::gc::live_objects_exact(&cs, &[b], &[], &stop).unwrap().unwrap();
    cs.gc_finish_full(live, boundary).unwrap();

    let tree_b = manifest_tree(&cs, &b);
    let nodes_b = nodes_of(&cs, &tree_b);
    assert!(nodes_b.len() > 100, "a tree of many nodes");
    for id in &nodes_b {
        cs.read(id).unwrap_or_else(|e| panic!("node {id:?} of the new root: {e}"));
    }
    let store = DictMetadataStore::load_from_root(Arc::clone(&io), &b).unwrap();
    for ino in &inos {
        assert_eq!(store.manifest_digest(*ino), Some(digest), "inode {ino}");
    }
}

/// A spilled xattr value is a metadata value of the xattr tree: a full GC
/// keeps it while an entry refers to it, and frees it after the entry is
/// replaced, or after its inode is deleted (T-26-20).
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_spilled_xattr_value_lives_while_referenced() {
    let dir = tempfile::TempDir::new().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let cs = Arc::clone(io.lock().unwrap().store());
    let store = DictMetadataStore::new(Arc::clone(&io));
    let r = store.root_ino();
    let file = |name: &str| {
        let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
        store.link(r, name, ino).unwrap();
        ino
    };
    let (a, b, c) = (file("a"), file("b"), file("c"));
    let big = |seed: u32| -> Vec<u8> { (0..200u32 << 10).map(|i| (i.wrapping_mul(seed).wrapping_add(i >> 7) >> 3) as u8).collect() };
    let (big_a, big_c) = (big(2_654_435_761), big(40_503));
    store.set_xattr(a, "user.big", &big_a).unwrap();
    store.set_xattr(b, "user.small", &[5u8; 50]).unwrap();
    store.set_xattr(c, "user.big", &big_c).unwrap();
    // The root object of a spilled value: put_value of the same bytes
    // (a spilled value is stored like file content) gives the same key.
    let key_a = put_value(&cs, &big_a).unwrap();
    let key_c = put_value(&cs, &big_c).unwrap();
    let root = store.commit().unwrap();
    full_gc(&cs, &[root]);
    assert_eq!(store.get_xattr(a, "user.big").unwrap(), big_a, "kept while referenced");
    assert_eq!(store.get_xattr(c, "user.big").unwrap(), big_c);
    assert_eq!(store.get_xattr(b, "user.small").unwrap(), [5u8; 50]);

    // Replaced by a short value: the old value is freed.
    store.set_xattr(a, "user.big", &[1u8; 50]).unwrap();
    // The inode of c is deleted: its value is freed.
    store.unlink(r, "c").unwrap();
    store.delete_inode(c).unwrap();
    let root = store.commit().unwrap();
    full_gc(&cs, &[root]);
    assert!(matches!(cs.read(&to_id(&key_a)), Err(chunk_store::Error::Missing(_))), "the replaced value is freed");
    assert!(matches!(cs.read(&to_id(&key_c)), Err(chunk_store::Error::Missing(_))), "the value of a deleted inode is freed");
    assert_eq!(store.get_xattr(a, "user.big").unwrap(), [1u8; 50]);
    assert_eq!(store.get_xattr(b, "user.small").unwrap(), [5u8; 50]);
    let store = DictMetadataStore::load_from_root(Arc::clone(&io), &root).unwrap();
    assert_eq!(store.get_xattr(a, "user.big").unwrap(), [1u8; 50]);
    assert!(store.list_xattrs(c).unwrap().is_empty());
}

// ─── Tags and the online GC on bulk stores (plan 26-11) ─────────────────

use metadata::testkit::{self, BulkSpec};

/// A bulk store of `files` files in 30 directories, loaded: the directory,
/// the chunk store, the spec and the store.
fn bulk_loaded(files: u64) -> (tempfile::TempDir, Arc<chunk_store::ChunkStore>, BulkSpec, DictMetadataStore) {
    let dir = tempfile::TempDir::new().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let spec = BulkSpec { files, dirs: 30, xattr_every: 10, refcounts_per_file: 1 };
    let root = testkit::bulk_store(&io, &spec).unwrap();
    let cs = Arc::clone(io.lock().unwrap().store());
    let mut store = DictMetadataStore::load_from_root(io, &root).unwrap();
    // A ref change needs a write log and an attached registry.
    store.attach_refs(RefsInit { owner: RefId::NIL, node_id: [0; 16], head: None, registry: Registry::new() });
    std::fs::create_dir_all(dir.path().join("segments")).unwrap();
    store.set_wal(create_wal(WalConfig::PerOp, dir.path(), 1).unwrap());
    (dir, cs, spec, store)
}

/// The tree nodes of the root record `root`, each once (the walk of the mark).
fn node_set(cs: &Arc<chunk_store::ChunkStore>, root: &ObjectKey) -> BTreeSet<ObjectKey> {
    tree_nodes(&mut NodeReader(Arc::clone(cs)), root).unwrap().into_iter().collect()
}

fn is_missing(cs: &chunk_store::ChunkStore, k: &ObjectKey) -> bool {
    matches!(cs.read(&to_id(k)), Err(chunk_store::Error::Missing(_)))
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

/// A tag named `name` at `commit`, with a fixed ID.
fn tag_at(store: &DictMetadataStore, commit: ObjectKey, n: u8) {
    store
        .put_ref(RefEntry {
            id: RefId::new_v7(1_700_000_000_000 + u64::from(n), [n; 10]),
            kind: RefKind::Tag,
            target: commit,
            created_at: 1_700_000_000,
            parent: None,
            props: [("name".to_owned(), format!("t{n}"))].into(),
        })
        .unwrap();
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

/// PMAP-06, T-26-32: a GC with the roots of the head and of a tag keeps the
/// nodes of both (also the nodes they share, which the head alone still
/// reaches, and the nodes only the tag reaches); after the tag is deleted a
/// GC frees the tag-only nodes and keeps every live one.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn a_node_shared_with_a_tag_survives_gc() {
    let (dir, cs, spec, store) = bulk_loaded(3_000);
    let a_commit = store.commit_head().unwrap();
    let a_root = store.current_root().unwrap();
    tag_at(&store, a_commit, 1);
    change_and_delete(&cs, &spec, &store, 1);
    let live = store.commit().unwrap();
    let (live_nodes, tag_nodes) = (node_set(&cs, &live), node_set(&cs, &a_root));
    let shared: Vec<_> = live_nodes.intersection(&tag_nodes).copied().collect();
    let tag_only: Vec<_> = tag_nodes.difference(&live_nodes).copied().collect();
    assert!(!shared.is_empty() && !tag_only.is_empty(), "{} shared, {} tag-only", shared.len(), tag_only.len());

    full_gc_registry(&cs, &store);
    for k in live_nodes.iter().chain(&tag_nodes) {
        cs.read(&to_id(k)).unwrap_or_else(|e| panic!("node {k:?}: {e}"));
    }
    let old = DictMetadataStore::load_from_root(Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::clone(&cs)))), &a_root).unwrap();
    let content = put_value(&cs, &testkit::content(1)).unwrap();
    assert_eq!(old.get_manifest(spec.file_ino(1_010)).unwrap(), [content], "a file deleted after the tag");

    let tag = store.registry().iter().next().unwrap().id;
    assert!(store.del_ref(&tag).unwrap());
    full_gc_registry(&cs, &store);
    assert!(tag_only.iter().any(|k| is_missing(&cs, k)), "a tag-only node is freed");
    for k in &live_nodes {
        cs.read(&to_id(k)).unwrap_or_else(|e| panic!("live node {k:?}: {e}"));
    }
    for i in 0..100 {
        assert_eq!(store.get_manifest(spec.file_ino(i)).unwrap(), manifest(&cs, i as u32, 1));
    }
}

/// The online GC order on the trees (`gc_begin_full`, a commit, the mark
/// of `OnlineGc` from its root, `gc_finish_full`): the nodes of an older
/// root that no root reaches are freed; the live tree reads.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn online_gc_frees_unreached_tree_nodes() {
    let (_dir, cs, spec, store) = bulk_loaded(3_000);
    let first = store.current_root().unwrap();
    change_and_delete(&cs, &spec, &store, 1);
    let second = store.commit().unwrap();
    let old: BTreeSet<_> = node_set(&cs, &first).union(&node_set(&cs, &second)).copied().collect();

    let boundary = cs.gc_begin_full().unwrap();
    store.set_manifest(spec.file_ino(2_000), &manifest(&cs, 2_000, 2)).unwrap();
    let live = store.commit().unwrap();
    let gc = metadata::gc::OnlineGc::new(Arc::clone(&cs), vec![live], vec![]);
    let marked = gc.live_exact(&AtomicBool::new(false)).unwrap().unwrap();
    let st = cs.gc_finish_full(marked, boundary).unwrap();
    assert!(st.removed_objects > 0, "{st:?}");

    let live_nodes = node_set(&cs, &live);
    let unreached: Vec<_> = old.difference(&live_nodes).collect();
    assert!(!unreached.is_empty());
    assert!(unreached.iter().any(|k| is_missing(&cs, k)), "a node of an older root is freed");
    for k in &live_nodes {
        cs.read(&to_id(k)).unwrap_or_else(|e| panic!("live node {k:?}: {e}"));
    }
    assert_eq!(store.get_manifest(spec.file_ino(2_000)).unwrap(), manifest(&cs, 2_000, 2));
    assert_eq!(store.get_manifest(spec.file_ino(5)).unwrap(), manifest(&cs, 5, 1));
}

/// Many refs on one commit are one root, and two roots that share a state
/// cost one walk plus the changed path, not two walks (GC-03): the mark keeps
/// a visited set of prolly nodes and skips a node of the second root that the
/// first root's walk has loaded already. 50 tags on one commit and a head on
/// a later commit (one manifest edited) give two roots that share all nodes
/// but a path of the manifest tree. The mark itself is measured
/// (`ExactMark::inserted`); the old one-walk-per-root mark gives about twice
/// as many inserts.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
fn tag_roots_share_walked_subtrees() {
    let (_dir, cs, spec, store) = bulk_loaded(100_000);
    let a_commit = store.commit_head().unwrap();
    let a_root = store.current_root().unwrap();
    // A level-1 node has leaves: the changed path is a path of three nodes or more.
    let height = prolly::height(&prolly::Ctx::uncached(&cs), &manifest_tree(&cs, &a_root)).unwrap();
    assert!(height >= 3, "a manifest tree of height {height}");
    for n in 0..50u8 {
        tag_at(&store, a_commit, n);
    }
    let roots = store.gc_roots().unwrap();
    assert_eq!((roots.meta_roots.clone(), roots.file_roots.clone()), (vec![a_root], vec![a_commit]), "50 tags, one tree and one commit");

    store.set_manifest(spec.file_ino(0), &manifest(&cs, 0, 3)).unwrap();
    let live = store.commit().unwrap();
    let roots = store.gc_roots().unwrap();
    assert_eq!(roots.meta_roots.len(), 2);
    assert!(roots.meta_roots.contains(&a_root) && roots.meta_roots.contains(&live));

    let stop = AtomicBool::new(false);
    let marked = |meta: &[ObjectKey]| {
        metadata::gc::live_objects_exact(&cs, meta, &[], &stop).unwrap().unwrap().inserted()
    };
    let one = marked(&[a_root]);
    let two = marked(&roots.meta_roots);
    let extra = two - one;
    let changed = nodes_of(&cs, &manifest_tree(&cs, &live)).difference(&nodes_of(&cs, &manifest_tree(&cs, &a_root))).count() as u64;
    println!("GC mark of 100,000 files: 1 root {one} inserts; 2 roots {two} inserts; extra {extra}; changed manifest nodes {changed}; height {height}");
    assert!((1..=u64::from(height) + 2).contains(&changed), "{changed} changed nodes, height {height}");
    // The changed path, and the new manifest and content objects of the edited file.
    assert!(extra <= changed + 10, "the second root cost {extra} inserts for {changed} changed nodes");

    // After a full GC every node and content key of both roots reads.
    full_gc_registry(&cs, &store);
    let mut io = NodeReader(Arc::clone(&cs));
    for root in &roots.meta_roots {
        for k in node_set(&cs, root) {
            cs.read(&to_id(&k)).unwrap_or_else(|e| panic!("node {k:?} of {root:?}: {e}"));
        }
        for k in metadata::store::content_keys(&mut io, root).unwrap() {
            cs.read(&to_id(&k)).unwrap_or_else(|e| panic!("content {k:?} of {root:?}: {e}"));
        }
    }
}

/// CMT-03: a GC marks commits and never walks to their parents. A chain of
/// commits with one tag in the middle leaves two commit objects after a GC:
/// the head and the tag target. The store is in memory, so no commit syncs.
#[test]
#[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
fn commit_chain_gc_keeps_only_ref_commits() {
    const COMMITS: usize = 1_000;
    let started = std::time::Instant::now();
    let mem = chunk_store::mem::MemIo::new();
    // The mark spills to sorted temp files, which are real files.
    let tmp = tempfile::TempDir::new().unwrap();
    let opts = chunk_store::Options { gc_tmp_dir: Some(tmp.path().join("gc-tmp")), ..chunk_store::Options::default() };
    let cs = Arc::new(chunk_store::ChunkStore::open_with(Arc::new(mem), opts).unwrap());
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&cs))));
    let mut store = DictMetadataStore::new(io);
    // A ref change needs a write log; this one keeps nothing (the store is in memory).
    store.set_wal(Box::new(metadata::wal::NoWal));
    let root = store.root_ino();
    let mut commits = Vec::with_capacity(COMMITS);
    for i in 0..COMMITS {
        let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
        store.link(root, &format!("f{i}"), ino).unwrap();
        let c = store.commit_head().unwrap();
        if i == COMMITS / 2 {
            tag_at(&store, c, 1);
        }
        commits.push(c);
    }
    assert_eq!(commits.iter().collect::<BTreeSet<_>>().len(), COMMITS, "every commit is a new object");
    assert!(commits.iter().all(|c| !is_missing(&cs, c)), "before the GC every commit reads");

    let roots = store.gc_roots().unwrap();
    assert_eq!(roots.file_roots.len(), 2, "the tag target and the head");
    full_gc_registry(&cs, &store);
    let kept: Vec<usize> = (0..COMMITS).filter(|&i| !is_missing(&cs, &commits[i])).collect();
    assert_eq!(kept, vec![COMMITS / 2, COMMITS - 1], "exactly the tag target and the head remain");
    let elapsed = started.elapsed();
    println!("{COMMITS} commits and a GC in {elapsed:?}");
    assert!(elapsed < std::time::Duration::from_secs(10), "{elapsed:?}");
}
