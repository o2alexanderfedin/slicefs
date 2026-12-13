//! `slicefs seed` into a store with data (OBJ-04, R-1 of Phase 49): the seed
//! writes a new root. A lean writer puts the tree and publishes one tag with a
//! snapshot object; no branch is made, and the old roots stay readable.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use metadata::names::{RefInfo, RefKind};
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::seed;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(300);

/// A source directory `dir/<name>` with `files` (path relative to the root,
/// content). Directories on the way are made.
fn source(dir: &Path, name: &str, files: &[(&str, Vec<u8>)]) -> PathBuf {
    let root = dir.join(name);
    std::fs::create_dir_all(&root).unwrap();
    for (path, data) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
    root
}

/// The files of the tree A.
fn tree_a() -> Vec<(&'static str, Vec<u8>)> {
    vec![("a.txt", b"the first tree".to_vec()), ("sub/big.bin", (0..200_000u32).map(|n| (n % 251) as u8).collect())]
}

/// The files of the tree B (another content).
fn tree_b() -> Vec<(&'static str, Vec<u8>)> {
    vec![("b.txt", b"the second tree".to_vec()), ("deep/er/c.bin", (0..90_000u32).map(|n| (n % 241) as u8).collect())]
}

/// The refs of the store.
fn refs(app: &slicefs::App, store: &Path) -> Vec<RefInfo> {
    slicefs_cli::open::ref_map(app, store).unwrap().list_all().unwrap()
}

fn of_kind(all: &[RefInfo], kind: RefKind) -> Vec<RefInfo> {
    all.iter().filter(|r| r.kind == kind).cloned().collect()
}

/// The content of the file at `path` (relative) in the tree of `io` at `commit`.
fn read_file(io: StoreIo, commit: &storage_engine::Commit, path: &str) -> Vec<u8> {
    let cs = Arc::clone(io.store());
    let head = metadata::commit::read_head(&cs, commit).expect("the head commit reads");
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &head.root).expect("the tree loads");
    let mut ino = 1;
    for part in path.split('/') {
        ino = meta.lookup(ino, part).unwrap_or_else(|e| panic!("{path}: {part}: {e}"));
    }
    let manifest = meta.get_manifest(ino).unwrap();
    slicefs_cli::content::get_all(&cs, &manifest[0]).expect("the content reads")
}

/// Every file of `files` reads back through the tag `tag`.
fn assert_tag_has(app: &slicefs::App, store: &Path, tag: &str, files: &[(&str, Vec<u8>)]) {
    for (path, data) in files {
        let (io, commit) = slicefs_cli::open::store_io_read_tag(app, store, tag, false).unwrap();
        assert!(read_file(io, &commit, path) == *data, "{path} through the tag {tag}");
    }
}

/// Every file of `files` reads back through the branch of this host.
fn assert_branch_has(app: &slicefs::App, store: &Path, files: &[(&str, Vec<u8>)]) {
    for (path, data) in files {
        let (io, commit) = slicefs_cli::open::store_io_read_branch(app, store, &common::branch()).unwrap();
        assert!(read_file(io, &commit.unwrap(), path) == *data, "{path} through the branch");
    }
}

#[test]
fn a_seed_into_a_store_with_data_makes_a_new_tag() {
    let _dog = common::watchdog("a_seed_into_a_store_with_data_makes_a_new_tag", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    seed::run_seed(&app, &store, &source(dir.path(), "a", &tree_a()), None).unwrap();
    let before = refs(&app, &store);
    assert_eq!(of_kind(&before, RefKind::Branch).len(), 1, "the first seed makes the branch of this host");
    assert!(of_kind(&before, RefKind::Tag).is_empty());

    seed::run_seed(&app, &store, &source(dir.path(), "b", &tree_b()), None).expect("a seed into a store with data works");

    let after = refs(&app, &store);
    let branches = of_kind(&after, RefKind::Branch);
    assert_eq!(branches.len(), 1, "no new branch");
    assert_eq!(branches[0].id, of_kind(&before, RefKind::Branch)[0].id);
    let tags = of_kind(&after, RefKind::Tag);
    assert_eq!(tags.len(), 1, "one new tag");
    let tag = &tags[0];
    assert_eq!(tag.engine_name, tag.id.to_string(), "a tag with no name is named by the text of its ID");
    assert_eq!(tag.props.parent, None, "a new root has no parent");
    assert_eq!(tag.props.name, None);

    let es = chunk_store::engine::dir_store(&store).unwrap();
    assert!(es.tag(&tag.engine_name).unwrap().snap.is_some(), "the commit of the tag has a snapshot object");

    assert_tag_has(&app, &store, &tag.engine_name, &tree_b());
    assert_branch_has(&app, &store, &tree_a());
}

#[test]
fn a_store_with_only_tags_is_a_store_with_data() {
    let _dog = common::watchdog("a_store_with_only_tags_is_a_store_with_data", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let opts = seed::SeedOptions { name: Some("first".into()), ..seed::SeedOptions::default() };
    seed::run_seed_opts(&app, &store, &source(dir.path(), "a", &tree_a()), &opts).unwrap();
    let all = refs(&app, &store);
    assert!(of_kind(&all, RefKind::Branch).is_empty(), "--name into a new store makes no branch");
    assert_eq!(of_kind(&all, RefKind::Tag).len(), 1);

    seed::run_seed(&app, &store, &source(dir.path(), "b", &tree_b()), None).unwrap();
    let all = refs(&app, &store);
    assert!(of_kind(&all, RefKind::Branch).is_empty(), "a store whose refs are tags has data: no branch of this host");
    let tags = of_kind(&all, RefKind::Tag);
    assert_eq!(tags.len(), 2, "a second tag");
    let second = tags.iter().find(|t| t.engine_name != "first").unwrap();
    assert_tag_has(&app, &store, "first", &tree_a());
    assert_tag_has(&app, &store, &second.engine_name, &tree_b());
}

#[test]
fn a_store_with_a_header_and_no_ref_gets_the_branch_of_this_host() {
    let _dog = common::watchdog("a_store_with_a_header_and_no_ref_gets_the_branch_of_this_host", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    slicefs_cli::header::create(&app, &store).unwrap();
    seed::run_seed(&app, &store, &source(dir.path(), "a", &tree_a()), None).unwrap();
    let all = refs(&app, &store);
    assert_eq!(of_kind(&all, RefKind::Branch).len(), 1, "a seed that a crash stopped goes on as a new store");
    assert!(of_kind(&all, RefKind::Tag).is_empty());
    assert_branch_has(&app, &store, &tree_a());
}
