//! The parent chain through seed and a non-FUSE load (CMT-01): the commit
//! of a loaded store names the seed's commit as its parent. The store at the
//! command level (REG-03): the test flow (`store create`, `seed --name base`,
//! `root clone` of the tag to the branch of this host) gives a store with a
//! random node ID, one tag, one branch and a first commit with no parent;
//! every commit object of the store carries the node ID of its header; a
//! second seed makes a tag and keeps the header, and other store settings
//! are refused by `store create` and change nothing.

pub mod common;

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};

use metadata::commit::read_commit;
use metadata::names::RefKind;
use common::{scan_store, Scan as StoreState};
use metadata::store_io::NodeReader;
use metadata::wal::WalConfig;
use slicefs_cli::content::SaltOpt;
use slicefs_cli::header::{self, REFS_FLAG, REFS_RELEASE};
use slicefs_cli::store_create::msg_settings_differ;
use slicefs_cli::mount::load_store;
use slicefs_cli::mount;
use slicefs_cli::test_flow::{create_seed_clone, create_seed_clone_with, create_seed_clone_with_salt};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use tempfile::TempDir;

/// Names, sizes and blake3 hashes of all files and directories under `root`.
fn tree(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    let mut buf = vec![0u8; 64 << 10];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(root).unwrap().display().to_string();
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                out.insert(format!("{rel}/"), String::new());
                todo.push(p);
                continue;
            }
            let mut f = std::fs::File::open(&p).unwrap();
            let mut h = blake3::Hasher::new();
            loop {
                let n = f.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            out.insert(rel, format!("{} {}", m.len(), h.finalize().to_hex()));
        }
    }
    out
}

/// A source with one small file at `<dir>/src`.
fn source(dir: &Path) -> std::path::PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    src
}

/// The node ID in the header of `store`.
fn node(store: &Path) -> [u8; 16] {
    let text = common::header_text(store);
    header::parse(store, &text).unwrap().node().expect("a node line")
}

fn state(store: &Path) -> StoreState {
    scan_store(store)
}

/// The commit object `key` of the store whose objects `io` reads.
fn commit_node(io: &Arc<Mutex<metadata::store_io::StoreIo>>, key: &slicefs_traits::key::ObjectKey) -> metadata::commit::Commit {
    let reader = NodeReader(Arc::clone(io.lock().unwrap().store()));
    read_commit(&mut { reader }, key).unwrap()
}

/// The one branch of `store` (the test flow also leaves the tag `base`).
fn the_branch(app: &slicefs::App, store: &Path) -> metadata::names::RefInfo {
    let infos = slicefs_cli::open::ref_map(app, store).unwrap().list_all().unwrap();
    let mut branches: Vec<_> = infos.into_iter().filter(|r| r.kind == RefKind::Branch).collect();
    assert_eq!(branches.len(), 1, "one branch");
    branches.remove(0)
}

/// The refs of `store` must be the tag `base` of the test flow and one
/// Branch, the branch of this host, the target of which is the head commit,
/// with the property `name` = the name of the host branch. Returns its ID.
fn assert_one_branch(store: &Path, state: &StoreState) -> metadata::names::RefId {
    let app = common::app(None);
    let head = state.head.as_ref().expect("a head");
    let infos = slicefs_cli::open::ref_map(&app, store).unwrap().list_all().unwrap();
    let mut kinds: Vec<_> = infos.iter().map(|r| (r.kind == RefKind::Branch, r.engine_name.clone())).collect();
    kinds.sort();
    assert_eq!(kinds, [(false, "base".to_owned()), (true, common::branch())], "the tag base and the branch of this host, no other ref");
    let entry = &the_branch(&app, store);
    assert_eq!(entry.kind, RefKind::Branch);
    assert!(entry.damaged.is_none(), "{:?}", entry.damaged);
    assert_eq!(entry.commit_key(), head.commit, "the branch targets the head commit");
    assert_eq!(entry.props.name.as_deref(), Some(common::branch().as_str()));
    assert_eq!(entry.id.as_bytes()[6] >> 4, 7, "the ID is a UUIDv7");
    entry.id
}

#[test]
fn seed_makes_a_node_and_one_branch() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &source(dir.path()), "base", None).unwrap();

    // The header: format 11, a node line of 32 lowercase hex digits and the flag.
    let text = common::header_text(&store);
    assert!(text.starts_with("slicefs-store 11 "), "{text}");
    let node_lines: Vec<&str> = text.lines().filter(|l| l.starts_with("node ")).collect();
    assert_eq!(node_lines.len(), 1, "{text}");
    let hex = node_lines[0].strip_prefix("node ").unwrap();
    assert!(hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{hex}");
    assert!(text.lines().any(|l| l == format!("incompat {REFS_FLAG} {REFS_RELEASE}")), "{text}");
    assert_ne!(node(&store), [0u8; 16], "the node ID is random");

    // The refs: the tag base, and one Branch, the branch of this host, at the
    // first commit.
    let state = state(&store);
    assert_one_branch(&store, &state);
    let tags: Vec<_> = slicefs_cli::open::ref_map(&app, &store).unwrap().list(&[RefKind::Tag]).unwrap().into_iter().map(|r| r.engine_name).collect();
    assert_eq!(tags, ["base"]);
    let head = state.head.as_ref().unwrap();

    // The first commit: no parent, the imported tree, the node of the header.
    let io = Arc::new(Mutex::new(slicefs_cli::open::store_io(&app, &store).unwrap()));
    let c = commit_node(&io, &head.commit);
    assert!(c.parents.is_empty());
    assert_eq!(c.tree, head.root);
    assert_eq!(c.node, node(&store));
}

#[test]
fn two_new_stores_have_two_node_ids() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    create_seed_clone(&app, &a, &src, "base", None).unwrap();
    create_seed_clone(&app, &b, &src, "base", None).unwrap();
    assert_ne!(node(&a), node(&b));
    let id = |s: &Path| the_branch(&app, s).id;
    assert_ne!(id(&a), id(&b), "each store has its own branch ID");
}

#[test]
fn a_commit_after_a_mount_load_carries_the_node_and_moves_the_branch() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &source(dir.path()), "base", None).unwrap();
    let first = state(&store).head.unwrap();

    let (meta, io, _locks) = load_store(&app, &store, WalConfig::PerOp, None).unwrap();
    let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    meta.link(1, "b.txt", ino).unwrap();
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();

    let after = state(&store);
    let head = after.head.as_ref().unwrap();
    assert_ne!(head.commit, first.commit, "the commit changed the head");
    let id = assert_one_branch(&store, &after);
    assert_eq!(the_branch(&app, &store).id, id);
    let c = commit_node(&io, &head.commit);
    assert_eq!(c.parents, [first.commit], "the parent is the seed commit");
    assert_eq!(c.node, node(&store));
}

/// A second seed of another tree into a store with data makes a new root
/// (OBJ-04): one new tag, no new branch, and the header bytes stay. Another
/// salt or profile is refused by `store create` (M18, M16), with the text of
/// other settings, and changes nothing.
#[test]
fn a_second_seed_makes_a_tag_and_keeps_the_header() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &src, "base", None).unwrap();
    let header_before = common::header_text(&store);

    std::fs::write(src.join("more.txt"), b"another tree").unwrap();
    create_seed_clone(&app, &store, &src, "second", None).expect("a seed into a store with data makes a new root");
    assert_eq!(common::header_text(&store), header_before, "the header bytes do not change");
    let all = slicefs_cli::open::ref_map(&app, &store).unwrap().list_all().unwrap();
    assert_eq!(all.iter().filter(|r| r.kind == RefKind::Branch).count(), 1, "no new branch");
    assert_eq!(all.iter().filter(|r| r.kind == RefKind::Tag).count(), 2, "the tag base and one new tag");
    let before = tree(&store);

    // The salt and profile checks of `store create` come before any write.
    std::fs::write(src.join("third.txt"), b"a third tree").unwrap();
    let err = create_seed_clone_with_salt(&app, &store, &src, "third", None, None, Some(SaltOpt::Random)).unwrap_err().to_string();
    assert_eq!(err, msg_settings_differ(&store, &["boundary salt: the store has none, the command asks for random".to_owned()]));
    let other = chunk_store::ChunkProfile::new(16384, 65536, 262144).unwrap();
    let err = create_seed_clone_with(&app, &store, &src, "third", None, Some(other)).unwrap_err().to_string();
    assert_eq!(err, msg_settings_differ(&store, &["chunk profile: the store has 4/8/32, the command asks for 16/64/256".to_owned()]));
    assert_eq!(tree(&store), before, "a refused seed changes nothing");
}

#[test]
fn a_store_opened_with_load_attached_keeps_the_note_of_its_branch() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, &source(dir.path()), "base", None).unwrap();
    let first = state(&store).head.unwrap();

    let (io, log) = common::branch_io(&store);
    let io = Arc::new(Mutex::new(io));
    let mut meta = common::load_attached_with(&store, io, &log);
    meta.set_wal(metadata::wal::create_wal(WalConfig::PerOp, log).unwrap());
    let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    meta.link(1, "c.txt", ino).unwrap();
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();

    let after = state(&store);
    assert_ne!(after.head.as_ref().unwrap().commit, first.commit);
    assert_one_branch(&store, &after);
}

#[test]
fn a_commit_after_seed_and_load_names_the_seed_commit_as_parent() {
    let app = common::app(None);
    let store = TempDir::new().unwrap();
    let source = TempDir::new().unwrap();
    std::fs::write(source.path().join("a.txt"), b"alpha").unwrap();
    std::fs::write(source.path().join("b.txt"), b"beta").unwrap();
    create_seed_clone(&app, store.path(), source.path(), "base", None).unwrap();

    let seeded = scan_store(store.path()).head.expect("seed wrote a head");
    let seed_commit = {
        let io = metadata::store_io::StoreIo::open(store.path()).unwrap();
        let mut r = NodeReader(Arc::clone(io.store()));
        let c = read_commit(&mut r, &seeded.commit).unwrap();
        assert_eq!(c.tree, seeded.root);
        assert!(c.parents.is_empty(), "the first commit has no parent");
        seeded.commit
    };

    {
        let (meta, _io, _locks) = mount::load_store(&app, store.path(), WalConfig::PerOp, None).unwrap();
        assert_eq!(meta.head_commit(), Some(seed_commit));
        let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
        meta.link(1, "c.txt", ino).unwrap();
        meta.commit().unwrap();
        meta.shutdown_wal().unwrap();
    }

    let head = scan_store(store.path()).head.unwrap();
    assert_ne!(head.commit, seed_commit);
    assert_ne!(head.root, seeded.root);
    let io = metadata::store_io::StoreIo::open(store.path()).unwrap();
    let c = read_commit(&mut NodeReader(Arc::clone(io.store())), &head.commit).unwrap();
    assert_eq!(c.parents, vec![seed_commit]);
    assert_eq!(c.tree, head.root);
}

#[test]
fn a_head_record_of_an_older_release_refuses_the_load() {
    let app = common::app(None);
    let store = TempDir::new().unwrap();
    let source = TempDir::new().unwrap();
    std::fs::write(source.path().join("a.txt"), b"alpha").unwrap();
    create_seed_clone(&app, store.path(), source.path(), "base", None).unwrap();
    let head = scan_store(store.path()).head.unwrap();

    // A new engine commit of the branch whose root is a head record (kind 11,
    // retired). A front whose `Refs` finds no reference writes it (the front
    // of SliceFS refuses to put it).
    struct NoRefs;
    impl storage_engine::Refs for NoRefs {
        fn refs(&self, _: u8, _: &[u8]) -> storage_engine::Result<Vec<(chunk_store::ObjectId, u8)>> {
            Ok(Vec::new())
        }
    }
    {
        let opts = chunk_store::Options { refs: Some(Arc::new(NoRefs)), ..chunk_store::Options::default() };
        let es = chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(store.path()).unwrap(), &opts).unwrap();
        let (writer, log) = common::open_log(&es, &common::branch(), &store.path().join("local"));
        let cs = chunk_store::ChunkStore::on_branch(es, writer, opts).unwrap();
        let mut old = vec![1u8];
        old.extend_from_slice(&[0; 16]);
        old.extend_from_slice(&head.commit.0);
        let id = cs.put_kind(metadata::kinds::K_HEAD, &old).unwrap();
        cs.commit_branch(&log, id, metadata::kinds::K_HEAD, &[], None).unwrap();
        drop(log);
        cs.close().unwrap();
    }

    let listing = |dir: &std::path::Path| {
        let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        v.sort();
        v
    };
    let before = (listing(&store.path().join("pack")), listing(&store.path().join("branch")), listing(&store.path().join("name")));
    let err = match mount::load_store(&app, store.path(), WalConfig::PerOp, None) {
        Ok(_) => panic!("a head record of an older release must refuse the load"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("the head of the branch cannot be read") && err.contains("kind 11"), "{err}");
    let after = (listing(&store.path().join("pack")), listing(&store.path().join("branch")), listing(&store.path().join("name")));
    assert_eq!(after, before, "the refused load wrote no pack, branch or tag");
}
