//! `SliceRefs` and the kinds of SliceFS objects (plan 41-14).
//!
//! - A file and the metadata trees, written as typed engine nodes, survive an
//!   engine collection that follows `SliceRefs`.
//! - `SliceRefs` is total, and an object under a wrong kind is `Ok` or
//!   `Corrupt`.
//! - The kind numbers are persisted, so a test fixes them.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkStore, ObjectId, Options};
use metadata::kinds::*;
use metadata::refs::SliceRefs;
use metadata::store::DictMetadataStore;
use metadata::store_io::{get_object, to_id, to_key, StoreIo};
use proptest::prelude::*;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use storage::mem_shared::MemShared;
use storage_engine::{collect, CollectOptions, Refs, Store};
use tempfile::TempDir;

/// A seeded xorshift stream.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n + 8);
        while v.len() < n {
            v.extend_from_slice(&self.next().to_le_bytes());
        }
        v.truncate(n);
        v
    }
}

/// The options of a front that records links with `SliceRefs`.
fn typed() -> Options {
    Options { refs: Some(Arc::new(SliceRefs)), ..Options::default() }
}

/// Every object is dead that is in no tag: the collector acts at once.
fn collect_all(store: &Store) {
    let o = CollectOptions { grace: Duration::ZERO, dead_one_of: u64::MAX, ..CollectOptions::default() };
    collect(store, &SliceRefs, &o).unwrap();
}

/// A store in RAM, a front on it with `SliceRefs`, and a directory for the
/// temporary files of both.
struct Fixture {
    store: Store,
    _scratch: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let mem = Arc::new(MemShared::new());
        let scratch = TempDir::new().unwrap();
        let store = Store::new(mem.clone(), mem.clone(), scratch.path().to_path_buf());
        Fixture { store, _scratch: scratch }
    }

    fn front(&self) -> ChunkStore {
        ChunkStore::new(self.store.clone(), typed()).unwrap()
    }

    /// A front that only reads, on the same packs.
    fn reader(&self) -> ChunkStore {
        ChunkStore::new(self.store.clone(), Options { read_only: true, ..typed() }).unwrap()
    }
}

/// The content of the file `key`, read in whole in 1 MiB steps and compared
/// with `want`.
fn same_content(cs: &ChunkStore, key: ObjectId, want: &[u8]) -> bool {
    let mut r = FileReader::open(cs, key).unwrap();
    if r.len() != want.len() as u64 {
        return false;
    }
    let step = 1 << 20;
    (0..want.len()).step_by(step).all(|at| {
        let n = step.min(want.len() - at);
        r.read(cs, at as u64, n).unwrap() == want[at..at + n]
    })
}

#[test]
fn a_file_keeps_every_chunk_through_collect() {
    let fx = Fixture::new();
    let front = fx.front();
    let data = Rng(0x9e37_79b9_7f4a_7c15).bytes(20 << 20);

    let mut w = FileWriter::new();
    w.write(&front, &data).unwrap();
    let root = w.finish(&front).unwrap();
    front.sync().unwrap();
    front.publish_tag("t", root, K_SFM).unwrap();

    // Objects that no root names.
    let mut rng = Rng(7);
    let unrelated: Vec<ObjectId> = (0..100).map(|_| front.put(&rng.bytes(5000)).unwrap()).collect();
    front.sync().unwrap();
    // The packs of a live writer are not collected.
    front.close().unwrap();

    collect_all(&fx.store);

    let after = fx.reader();
    assert!(same_content(&after, root, &data), "the file reads back whole");
    assert!(unrelated.iter().all(|id| !after.contains(id)), "the unrelated chunks are gone");
    // The file has several levels, so the test covers links of SFM1 nodes too.
    let files = chunk_store::file::file_objects(&after, root).unwrap();
    assert!(files.len() > 1_500, "a 20 MiB file has thousands of chunks: {}", files.len());
}

#[test]
fn the_kind_numbers_are_fixed() {
    assert_eq!(
        [K_CHUNK, K_SFM, K_COMMIT, K_ROOT, K_MAP_MANIFEST, K_MAP_XATTR, K_MAP_INODE, K_MAP_DIR, K_MANIFEST_PAGE, K_FORMAT, K_HEAD],
        [0, 1, 2, 3, 4, 6, 7, 8, 9, 10, 11]
    );
    // `chunk-store` cannot name the kinds of this crate.
    assert_eq!(chunk_store::file::K_CHUNK, K_CHUNK);
    assert_eq!(chunk_store::file::K_SFM, K_SFM);
}

// ── The metadata trees ───────────────────────────────────────────────────────

/// A store of 2,000 files in nested directories, on a typed front.
struct Tree {
    front: Arc<ChunkStore>,
    io: Arc<Mutex<StoreIo>>,
    store: DictMetadataStore,
    /// The inode, and the bytes of its content.
    files: Vec<(u64, Vec<u8>)>,
    /// The inode of a file with a spilled xattr, and the value.
    spilled: Vec<(u64, Vec<u8>)>,
}

fn tree_on(front: Arc<ChunkStore>) -> Tree {
    let io = Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&front))));
    let store = DictMetadataStore::new(Arc::clone(&io));
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let (mut files, mut spilled) = (Vec::new(), Vec::new());
    for i in 0..10 {
        let top = store.create_directory(1, &format!("d{i}"), &InodeMeta::new_directory(0, 0, 0, 0o755)).unwrap();
        for j in 0..4 {
            let sub = store.create_directory(top, &format!("s{j}"), &InodeMeta::new_directory(0, 0, 0, 0o755)).unwrap();
            for k in 0..50 {
                let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
                store.link(sub, &format!("f{k}"), ino).unwrap();
                let n = (i * 200 + j * 50 + k) as usize;
                let data = rng.bytes(500 + (n % 7) * 5_000);
                let mut w = FileWriter::new();
                w.write(&front, &data).unwrap();
                let key = to_key(w.finish(&front).unwrap());
                store.set_manifest(ino, &[key]).unwrap();
                if n.is_multiple_of(10) {
                    store.set_xattr(ino, "user.small", b"inline").unwrap();
                }
                if n.is_multiple_of(50) {
                    let value = rng.bytes(3_000);
                    store.set_xattr(ino, "user.big", &value).unwrap();
                    spilled.push((ino, value));
                }
                files.push((ino, data));
            }
        }
    }
    Tree { front, io, store, files, spilled }
}

#[test]
fn a_metadata_tree_keeps_every_node_through_collect() {
    let fx = Fixture::new();
    let t = tree_on(Arc::new(fx.front()));
    let root = t.store.commit().unwrap();
    // One tag on the root record keeps the four maps, the manifest lists and
    // every file.
    t.front.publish_tag("root", to_id(&root), K_ROOT).unwrap();
    let mut rng = Rng(11);
    let unrelated: Vec<ObjectId> = (0..100).map(|_| t.front.put(&rng.bytes(5000)).unwrap()).collect();
    t.front.sync().unwrap();
    t.front.close().unwrap();

    collect_all(&fx.store);

    let after = Arc::new(fx.reader());
    assert!(unrelated.iter().all(|id| !after.contains(id)), "the unrelated chunks are gone");
    let io = Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&after))));
    let loaded = DictMetadataStore::load_from_root(io, &root).unwrap();
    for (ino, data) in &t.files {
        let key = loaded.get_manifest(*ino).unwrap()[0];
        assert!(same_content(&after, to_id(&key), data), "the content of inode {ino}");
    }
    for (ino, value) in &t.spilled {
        assert_eq!(&loaded.get_xattr(*ino, "user.big").unwrap(), value, "the spilled xattr of inode {ino}");
    }
    assert_eq!(loaded.list_directory(1).unwrap().len(), 12, "the root: ., .. and ten directories");
    assert!(t.io.lock().is_ok());
}

/// One small file value: the key of its SFM1 root.
fn small_value(front: &ChunkStore, i: u32) -> ObjectKey {
    metadata::store_io::put_value(front, &Rng(u64::from(i) + 1).bytes(300 + (i as usize % 5) * 100)).unwrap()
}

/// Research blocker B3: a manifest list of 10,000 keys is 6 pages of level 0
/// and a page of level 1. Every key is a link that the collector follows
/// (before this plan the keys lay inside FastCDC chunks, and a collect with
/// one tag on the manifest map lost every file of the list).
#[test]
fn a_long_manifest_keeps_every_content_key_through_collect() {
    let fx = Fixture::new();
    let front = Arc::new(fx.front());
    let io = Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&front))));
    let store = DictMetadataStore::new(Arc::clone(&io));
    let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
    store.link(1, "long", ino).unwrap();
    let keys: Vec<ObjectKey> = (0..10_000).map(|i| small_value(&front, i)).collect();
    assert_eq!(keys.iter().collect::<std::collections::BTreeSet<_>>().len(), 10_000, "distinct blocks");
    store.set_manifest(ino, &keys).unwrap();
    let root = store.commit().unwrap();
    // The manifest map (flushed by the commit): only its root has a tag.
    let rec = get_object(&front, &root).unwrap();
    let manifest_map = ObjectId(rec[82..82 + 33].try_into().unwrap());
    front.publish_tag("manifests", manifest_map, K_MAP_MANIFEST).unwrap();
    front.sync().unwrap();
    front.close().unwrap();

    collect_all(&fx.store);

    let after = fx.reader();
    let (leaf_key, _) = prolly::iter(&after, &manifest_map).unwrap().next().unwrap().map(|(k, v)| (v, k)).unwrap();
    let list = ObjectKey(leaf_key.try_into().unwrap());
    let mut seen = Vec::new();
    metadata::manifest_pages::for_each_page_key(&after, &list, &mut |k| {
        seen.push(k);
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, keys, "the list is whole and in order");
    for (i, k) in keys.iter().enumerate() {
        let want = Rng(i as u64 + 1).bytes(300 + (i % 5) * 100);
        assert!(same_content(&after, to_id(k), &want), "block {i}");
    }
}

/// A page has whole keys only: its count fits its length, it has at most 64
/// KiB, and a level over the limit is refused. A key at level 0 is a link of
/// kind SFM1 and a key at a higher level a link of kind page; ZERO (a put that
/// failed) is no link.
#[test]
fn pages_never_split_a_key() {
    use metadata::manifest_pages::{encode_page, MAX_LEVEL, MAX_PAGE_BYTES, MAX_PAGE_KEYS};
    let k = |n: u8| ObjectKey::new(0x1e, [n; 32]);
    let page = |level: u8, keys: &[ObjectKey]| encode_page(level, keys);
    // The links of a page.
    assert_eq!(
        SliceRefs.refs(K_MANIFEST_PAGE, &page(0, &[k(1), k(2)])).unwrap(),
        vec![(ObjectId(k(1).0), K_SFM), (ObjectId(k(2).0), K_SFM)]
    );
    assert_eq!(SliceRefs.refs(K_MANIFEST_PAGE, &page(2, &[k(3)])).unwrap(), vec![(ObjectId(k(3).0), K_MANIFEST_PAGE)]);
    assert_eq!(SliceRefs.refs(K_MANIFEST_PAGE, &page(0, &[])).unwrap(), vec![], "the empty list");
    assert_eq!(SliceRefs.refs(K_MANIFEST_PAGE, &page(0, &[ObjectKey::ZERO, k(4)])).unwrap().len(), 1, "ZERO is no link");
    // The fullest page fits in 64 KiB, and one more key does not.
    let full: Vec<ObjectKey> = (0..MAX_PAGE_KEYS).map(|i| k(i as u8)).collect();
    let bytes = page(0, &full);
    assert!(bytes.len() <= MAX_PAGE_BYTES && bytes.len() + 33 > MAX_PAGE_BYTES);
    assert_eq!(SliceRefs.refs(K_MANIFEST_PAGE, &bytes).unwrap().len(), MAX_PAGE_KEYS);
    let over: Vec<ObjectKey> = (0..=MAX_PAGE_KEYS).map(|i| k(i as u8)).collect();
    let corrupt = |b: &[u8]| matches!(SliceRefs.refs(K_MANIFEST_PAGE, b), Err(storage_engine::Error::Corrupt(_)));
    let mut big = vec![0u8];
    big.extend_from_slice(&(over.len() as u32).to_le_bytes());
    big.extend(over.iter().flat_map(|k| k.0));
    assert!(corrupt(&big), "a page over 64 KiB");
    // Every cut of a page, and a count that does not match the bytes.
    let two = page(0, &[k(1), k(2)]);
    for n in 0..two.len() {
        assert!(corrupt(&two[..n]), "cut at {n}");
    }
    for count in [0u32, 1, 3, u32::MAX] {
        let mut b = two.clone();
        b[1..5].copy_from_slice(&count.to_le_bytes());
        assert!(corrupt(&b), "count {count}");
    }
    let mut extra = two.clone();
    extra.push(0);
    assert!(corrupt(&extra), "an extra byte");
    assert!(corrupt(&page(MAX_LEVEL + 1, &[k(1)])), "a level over the limit");
    SliceRefs.refs(K_MANIFEST_PAGE, &page(MAX_LEVEL, &[k(1)])).unwrap();
}

/// A tree of `kind` over a typed front, with `n` entries of the form that the
/// map holds, and the objects that the leaves link to.
fn map_of(front: &ChunkStore, kind: u8, n: u64) -> (ObjectId, Vec<ObjectId>) {
    let mut linked = Vec::new();
    let mut b = prolly::Builder::new(front, prolly::Config::SMALL).with_kind(kind);
    for i in 0..n {
        let target = front.put_kind(K_SFM, &chunk_store_node(front, i)).unwrap();
        let (key, value) = match kind {
            K_MAP_MANIFEST => {
                // The leaf value is the root page of a manifest list.
                let page = front
                    .put_kind(K_MANIFEST_PAGE, &metadata::manifest_pages::encode_page(0, &[ObjectKey(target.0)]))
                    .unwrap();
                linked.push(page);
                (i.to_be_bytes().to_vec(), page.0.to_vec())
            }
            K_MAP_XATTR => {
                let mut key = i.to_be_bytes().to_vec();
                key.extend_from_slice(b"user.big");
                let mut v = vec![1u8];
                v.extend_from_slice(&target.0);
                linked.push(target);
                (key, v)
            }
            _ => (i.to_be_bytes().to_vec(), vec![9u8; 20]),
        };
        b.push(&key, &value).unwrap();
    }
    (b.finish().unwrap().0, linked)
}

/// The bytes of an SFM1 node of level 0 with one chunk (that the front puts first).
fn chunk_store_node(front: &ChunkStore, i: u64) -> Vec<u8> {
    let chunk = front.put(&i.to_le_bytes().repeat(8)).unwrap();
    let mut node = b"SFM1".to_vec();
    node.push(0);
    node.extend_from_slice(&1u32.to_le_bytes());
    node.extend_from_slice(&chunk.0);
    node.extend_from_slice(&64u64.to_le_bytes());
    node
}

#[test]
fn internal_nodes_give_children_of_their_own_kind_and_leaves_the_kinds_of_the_table() {
    let fx = Fixture::new();
    let front = fx.front();
    for kind in [K_MAP_MANIFEST, K_MAP_XATTR, K_MAP_INODE, K_MAP_DIR] {
        let (root, linked) = map_of(&front, kind, 400);
        let mut leaves = Vec::new();
        let mut nodes = 0;
        let mut todo = vec![root];
        while let Some(id) = todo.pop() {
            nodes += 1;
            let refs = SliceRefs.refs(kind, &front.read(&id).unwrap()).unwrap();
            match prolly::parse(&front.read(&id).unwrap()).unwrap() {
                prolly::Parsed::Internal { children, .. } => {
                    let want: Vec<_> = children.iter().map(|c| (*c, kind)).collect();
                    assert_eq!(refs, want, "an internal node of kind {kind} links its children of kind {kind}");
                    todo.extend(children);
                }
                prolly::Parsed::Leaf(_) => leaves.extend(refs),
            }
        }
        assert!(nodes > 3, "kind {kind}: the tree has levels ({nodes} nodes)");
        let leaf_kind = if kind == K_MAP_MANIFEST { K_MANIFEST_PAGE } else { K_SFM };
        let mut got: Vec<_> = leaves.into_iter().inspect(|(_, k)| assert_eq!(*k, leaf_kind, "kind {kind}")).map(|(id, _)| id).collect();
        let mut want = linked;
        got.sort();
        want.sort();
        assert_eq!(got, want, "the leaves of kind {kind} link what the table says");
    }
}

#[test]
fn the_empty_leaf_has_no_refs_under_every_map_kind() {
    let fx = Fixture::new();
    let front = fx.front();
    let empty = prolly::empty_root(&front).unwrap();
    let bytes = front.read(&empty).unwrap();
    for kind in [K_MAP_MANIFEST, K_MAP_XATTR, K_MAP_INODE, K_MAP_DIR] {
        assert_eq!(SliceRefs.refs(kind, &bytes).unwrap(), vec![], "kind {kind}");
        // Written under each kind: the same object, put with no links.
        assert_eq!(prolly::Builder::new(&front, prolly::Config::SMALL).with_kind(kind).finish().unwrap().0, empty);
    }
}

#[test]
fn a_failed_put_leaves_no_link_to_pin() {
    // `NodeWriter::put_node` gives `ObjectKey::ZERO` for a put that failed,
    // and keeps the error. A leaf with it is not a missing link.
    let leaf = |value: &[u8]| {
        let mut b = Vec::new();
        b.extend_from_slice(b"SPT1");
        b.extend_from_slice(&[prolly::RULE_VERSION, 0]);
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&8u16.to_le_bytes());
        b.extend_from_slice(&(value.len() as u16).to_le_bytes());
        b.extend_from_slice(&7u64.to_be_bytes());
        b.extend_from_slice(value);
        b
    };
    assert_eq!(SliceRefs.refs(K_MAP_MANIFEST, &leaf(&ObjectKey::ZERO.0)).unwrap(), vec![]);
    assert_eq!(SliceRefs.refs(K_MAP_MANIFEST, &leaf(&[7u8; 33])).unwrap().len(), 1);
    assert!(matches!(SliceRefs.refs(K_MAP_MANIFEST, &leaf(&[7u8; 20])), Err(storage_engine::Error::Corrupt(_))));
}

// ── Totality and kind confusion ──────────────────────────────────────────────

/// One real node of each kind that a plan writes now, with its kind. Level 0
/// and level 1 nodes of SFM1, and a leaf and an internal node of each map.
fn real_nodes(front: &ChunkStore) -> Vec<(u8, Vec<u8>)> {
    let mut out = vec![(K_CHUNK, front.put(&[5u8; 100]).map(|id| front.read(&id).unwrap()).unwrap()), (K_FORMAT, b"slicefs-format 10\n".to_vec())];
    let mut w = FileWriter::new();
    w.write(front, &Rng(3).bytes(20 << 20)).unwrap();
    let sfm_root = w.finish(front).unwrap();
    let mut todo = vec![sfm_root];
    while let Some(id) = todo.pop() {
        let bytes = front.read(&id).unwrap();
        if bytes.starts_with(b"SFM1") {
            if bytes[4] > 0 {
                todo.extend(chunk_store::file::sfm_refs(&bytes).unwrap().into_iter().map(|(id, _)| id));
            }
            out.push((K_SFM, bytes));
        }
    }
    // A page of a manifest list of each level, a commit and a root record.
    let content: Vec<ObjectKey> = (0..3).map(|i| to_key(front.put_kind(K_SFM, &chunk_store_node(front, 100 + i)).unwrap())).collect();
    let page0 = metadata::manifest_pages::encode_page(0, &content);
    let leaf = to_key(front.put_kind(K_MANIFEST_PAGE, &page0).unwrap());
    out.push((K_MANIFEST_PAGE, page0));
    out.push((K_MANIFEST_PAGE, metadata::manifest_pages::encode_page(1, &[leaf])));
    out.push((
        K_COMMIT,
        metadata::commit::Commit { tree: content[0], parents: vec![content[1]], time: 5, node: [1; 16], message: Some("m".into()), view: None }.encode(),
    ));
    // A commit with a view (version 2, D-2 of Phase 49).
    let view = Some(metadata::commit::View { kind: metadata::commit::VIEW_TAR_V1, root: content[2] });
    out.push((K_COMMIT, metadata::commit::Commit { tree: content[0], parents: vec![], time: 6, node: [1; 16], message: None, view }.encode()));
    let mut record = vec![0u8; 164];
    for (i, b) in record.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    out.push((K_ROOT, record));
    for kind in [K_MAP_MANIFEST, K_MAP_XATTR, K_MAP_INODE, K_MAP_DIR] {
        let (root, _) = map_of(front, kind, 400);
        let mut todo = vec![root];
        let (mut leaf, mut internal) = (false, false);
        while let Some(id) = todo.pop() {
            let bytes = front.read(&id).unwrap();
            match prolly::parse(&bytes).unwrap() {
                prolly::Parsed::Internal { children, .. } if !internal => {
                    internal = true;
                    todo.extend(children);
                    out.push((kind, bytes));
                }
                prolly::Parsed::Internal { children, .. } => todo.extend(children),
                prolly::Parsed::Leaf(_) if !leaf => {
                    leaf = true;
                    out.push((kind, bytes));
                }
                prolly::Parsed::Leaf(_) => {}
            }
        }
    }
    out
}

fn ok_or_corrupt(r: storage_engine::Result<Vec<(ObjectId, u8)>>) -> bool {
    matches!(r, Ok(_) | Err(storage_engine::Error::Corrupt(_)))
}

#[test]
fn a_real_node_under_a_wrong_kind_is_ok_or_corrupt() {
    let fx = Fixture::new();
    let front = fx.front();
    let nodes = real_nodes(&front);
    assert!(nodes.len() >= 16, "a node of each kind: {}", nodes.len());
    assert!(nodes.iter().any(|(k, b)| *k == K_SFM && b[4] > 0), "an SFM1 node above level 0");
    assert!(nodes.iter().any(|(k, b)| *k == K_SFM && b[4] == 0), "an SFM1 leaf");
    for (own, bytes) in &nodes {
        for kind in 0..=u8::MAX {
            let r = SliceRefs.refs(kind, bytes);
            assert!(ok_or_corrupt(r), "a node of kind {own} under kind {kind}");
        }
        // Under its own kind it is understood.
        SliceRefs.refs(*own, bytes).unwrap();
    }
}

/// An independently built leaf with a valid first entry and a malformed
/// later one: no speculative callback may escape before the later error.
#[test]
fn streamed_links_validate_the_whole_leaf_before_visiting() {
    let fx = Fixture::new();
    let front = fx.front();
    for kind in [K_MAP_MANIFEST, K_MAP_XATTR] {
        let good_key = if kind == K_MAP_MANIFEST { vec![1; 8] } else { vec![1; 9] };
        let bad_key = if kind == K_MAP_MANIFEST { vec![2; 8] } else { vec![2; 9] };
        let good_value = if kind == K_MAP_MANIFEST { vec![3; 33] } else {
            [vec![metadata::xattr::TAG_SPILLED], vec![3; 33]].concat()
        };
        let (id, _) = prolly::build(&front, prolly::Config::DEFAULT,
            [(good_key, good_value), (bad_key, vec![255])]).unwrap();
        let data = front.read(&id).unwrap();
        assert_eq!(prolly::parse_view(&data).unwrap().level(), 0);
        assert!(matches!(SliceRefs.visit_refs(kind, &data,
            &mut |_, _| panic!("a corrupt leaf emitted a link")), Err(storage_engine::Error::Corrupt(_))));
    }
}

#[test]
fn streamed_refs_match_owned_sequences_and_propagate_callback_errors() {
    let fx = Fixture::new();
    let front = fx.front();
    let nodes = real_nodes(&front);
    for (kind, data) in nodes {
        let expected = SliceRefs.refs(kind, &data).unwrap();
        let mut collected = Vec::new();
        SliceRefs.visit_refs(kind, &data, &mut |id, k| {
            collected.push((id, k));
            Ok(())
        }).unwrap();
        assert_eq!(collected, expected);
        if !expected.is_empty() {
            let mut calls = 0;
            let err = SliceRefs.visit_refs(kind, &data, &mut |_, _| {
                calls += 1;
                Err(storage_engine::Error::Corrupt("visitor".into()))
            });
            assert!(matches!(err, Err(storage_engine::Error::Corrupt(msg)) if msg == "visitor"));
            assert_eq!(calls, 1);
        }
    }
}

#[test]
fn an_unknown_kind_is_corrupt() {
    // 5 was the kind of the reference-count map (#165): it is not used again.
    for kind in std::iter::once(5).chain(12..=u8::MAX) {
        for data in [&b""[..], b"SFM1", &[0u8; 100]] {
            assert!(matches!(SliceRefs.refs(kind, data), Err(storage_engine::Error::Corrupt(_))), "kind {kind}");
        }
    }
}

/// Bytes that look like a node: a real node with a few changes, cut or
/// extended, or noise with a node header.
fn node_like(base: Vec<Vec<u8>>) -> impl Strategy<Value = Vec<u8>> {
    let n = base.len();
    prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..=70_000),
        (0..n, proptest::collection::vec((any::<u16>(), any::<u8>()), 0..8), any::<u16>(), proptest::collection::vec(any::<u8>(), 0..40)).prop_map(
            move |(i, flips, cut, tail)| {
                let mut b = base[i].clone();
                for (at, v) in flips {
                    let at = at as usize % b.len().max(1);
                    if let Some(x) = b.get_mut(at) {
                        *x = v;
                    }
                }
                b.truncate(b.len().saturating_sub(cut as usize % 8));
                b.extend(tail);
                b
            }
        ),
        (proptest::sample::select(vec![&b"SFM1"[..], b"SPT1"]), proptest::collection::vec(any::<u8>(), 0..300)).prop_map(|(magic, rest)| [magic, &rest].concat()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 1_000, failure_persistence: None, ..ProptestConfig::default() })]

    /// 1,000 byte strings, each under every kind of the table (0 to 12) and
    /// kind 255: 1,000 cases for each kind.
    #[test]
    fn refs_never_panics_on_random_bytes(data in node_like(BASE.with(|b| b.clone()))) {
        for kind in (0u8..=12).chain([255]) {
            let owned = SliceRefs.refs(kind, &data);
            let mut streamed = Vec::new();
            let result = SliceRefs.visit_refs(kind, &data, &mut |id, k| {
                streamed.push((id, k));
                Ok(())
            });
            match owned {
                Ok(v) => {
                    prop_assert!(result.is_ok(), "kind {}", kind);
                    prop_assert_eq!(streamed, v, "kind {}", kind);
                }
                Err(storage_engine::Error::Corrupt(_)) => {
                    prop_assert!(matches!(result, Err(storage_engine::Error::Corrupt(_))), "kind {}", kind);
                    prop_assert!(streamed.is_empty(), "a bad object emitted links (kind {})", kind);
                }
                Err(e) => prop_assert!(false, "unexpected error for kind {}: {}", kind, e),
            }
        }
    }
}

thread_local! {
    /// Real nodes for the generator of the property test.
    static BASE: Vec<Vec<u8>> = {
        let fx = Fixture::new();
        real_nodes(&fx.front()).into_iter().map(|(_, b)| b).collect()
    };
}

// ── The write side of the kinds ──────────────────────────────────────────────

/// `SliceRefs`, and a note of each kind that the front asks it about. The front
/// asks for each put of a kind other than 0, so the notes are the kinds that
/// the writers of SliceFS wrote with.
struct Noting(Arc<Mutex<std::collections::BTreeSet<u8>>>);

impl Refs for Noting {
    fn refs(&self, kind: u8, data: &[u8]) -> storage_engine::Result<Vec<(ObjectId, u8)>> {
        self.0.lock().unwrap().insert(kind);
        SliceRefs.refs(kind, data)
    }
}

#[test]
fn the_writers_of_the_maps_files_lists_roots_and_commits_write_their_kinds() {
    let fx = Fixture::new();
    let seen = Arc::new(Mutex::new(std::collections::BTreeSet::new()));
    let opts = Options { refs: Some(Arc::new(Noting(Arc::clone(&seen)))), ..Options::default() };
    let front = Arc::new(ChunkStore::new(fx.store.clone(), opts).unwrap());
    let t = tree_on(Arc::clone(&front));
    t.store.commit().unwrap();
    let kinds: Vec<u8> = seen.lock().unwrap().iter().copied().collect();
    assert_eq!(
        kinds,
        [K_SFM, K_COMMIT, K_ROOT, K_MAP_MANIFEST, K_MAP_XATTR, K_MAP_INODE, K_MAP_DIR, K_MANIFEST_PAGE],
        "an object of each map that changes, of each file, of each manifest list, the root record and the commit is put with the kind of its table row"
    );
}
