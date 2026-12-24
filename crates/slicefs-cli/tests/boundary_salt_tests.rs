//! The boundary salt of a store (Phase 25, D-10, D-11): a new store records
//! it in its header when `store create --boundary-salt` makes it, and
//! `store create` refuses any other salt on an existing store with no change.
//! A seed into an existing store keeps the salt of the store.

pub mod common;

use std::path::{Path, PathBuf};

use chunk_store::{ChunkStore, DEFAULT_HASHER, ObjectId, Options};
use common::head_root;
use metadata::store_io::get_object;
use slicefs_cli::open::{store_io, store_io_read_only};
use slicefs_cli::rehash::{rehash_report_with, RehashArgs};
use slicefs_traits::key::KEY_BYTES;
use slicefs_traits::metadata::MetadataStore;
use slicefs_cli::content::SaltOpt;
use slicefs_cli::header::{self, BOUNDARY_SALT_FLAG, BOUNDARY_SALT_RELEASE};
use slicefs_cli::mount::{start, StartArgs};
use slicefs_cli::store_create::{self, msg_settings_differ, Outcome, Request};
use slicefs_cli::test_flow::create_seed_clone_with_salt;
use tempfile::TempDir;

const HEX_A: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const HEX_B: &str = "ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100";

fn value(hex: &str) -> SaltOpt {
    slicefs_cli::content::parse_boundary_salt(hex).unwrap()
}

/// A source directory with one small file.
fn source(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("f"), b"ten bytes!").unwrap();
    src
}

fn format(store: &Path) -> String {
    common::header_text(store)
}

fn parsed(store: &Path) -> header::Header {
    header::parse(store, &format(store)).unwrap()
}

fn salt_lines(text: &str) -> Vec<&str> {
    text.lines().filter(|l| l.starts_with("boundary-salt ")).collect()
}

fn flag_line() -> String {
    format!("ro_compat {BOUNDARY_SALT_FLAG} {BOUNDARY_SALT_RELEASE}")
}

#[test]
fn seed_with_a_random_salt_writes_the_line_and_flag() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let mut salts = Vec::new();
    for name in ["one", "two"] {
        let store = dir.path().join(name);
        create_seed_clone_with_salt(&app, &store, &src, "base", None, None, Some(SaltOpt::Random)).unwrap();
        let text = format(&store);
        let lines = salt_lines(&text);
        assert_eq!(lines.len(), 1, "{text}");
        let hex = lines[0].strip_prefix("boundary-salt ").unwrap();
        assert!(hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{hex}");
        assert_eq!(text.lines().filter(|l| *l == flag_line()).count(), 1, "{text}");
        let salt = parsed(&store).boundary_salt().expect("the parser returns the salt");
        assert_eq!(header::salt_hex(&salt), hex);
        salts.push(salt);
    }
    assert_ne!(salts[0], salts[1], "two random salts differ");
}

#[test]
fn seed_with_a_hex_salt_round_trips() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone_with_salt(&app, &store, &source(dir.path()), "base", None, None, Some(value(HEX_A))).unwrap();
    let text = format(&store);
    let h = parsed(&store);
    assert_eq!(header::salt_hex(&h.boundary_salt().unwrap()), HEX_A);
    assert!(text.lines().any(|l| l == format!("boundary-salt {HEX_A}")), "{text}");
    assert_eq!(h.to_text(), text);
    assert_eq!(text, header::marker_with_salt(DEFAULT_HASHER, chunk_store::ChunkProfile::DEFAULT, h.boundary_salt(), h.node().unwrap()));
}

#[test]
fn a_new_store_without_the_option_has_no_salt_line() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone_with_salt(&app, &store, &source(dir.path()), "base", None, None, None).unwrap();
    assert_eq!(format(&store), header::marker(DEFAULT_HASHER, parsed(&store).node().unwrap()));
    assert_eq!(parsed(&store).boundary_salt(), None);
}

/// The names of the tags of `store`, sorted.
fn tags(store: &Path) -> Vec<String> {
    let app = common::app(None);
    let list = slicefs_cli::open::ref_map(&app, store).unwrap().list(&[metadata::names::RefKind::Tag]).unwrap();
    let mut names: Vec<String> = list.into_iter().map(|r| r.engine_name).collect();
    names.sort();
    names
}

/// The refusal of `store create` for a store whose salt `have` is not the
/// request `want` (both in the words of `--boundary-salt`).
fn salt_differs(store: &Path, have: &str, want: &str) -> String {
    msg_settings_differ(store, &[format!("boundary salt: the store has {have}, the command asks for {want}")])
}

#[test]
fn an_existing_store_refuses_another_salt() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    create_seed_clone_with_salt(&app, &store, &src, "one", None, None, Some(value(HEX_A))).unwrap();
    let before = format(&store);

    // The same salt again: `store create` finds the store, and the seed of
    // a new name makes a new tag. The header is byte for byte the same.
    create_seed_clone_with_salt(&app, &store, &src, "two", None, None, Some(value(HEX_A))).expect("the same salt seeds a new tag");
    assert_eq!(format(&store), before);

    // Another value: `store create` refuses it, and nothing is written.
    let err = create_seed_clone_with_salt(&app, &store, &src, "three", None, None, Some(value(HEX_B))).expect_err(HEX_B).to_string();
    assert_eq!(err, salt_differs(&store, HEX_A, HEX_B));
    assert!(err.contains("the store exists with other settings") && err.contains("fixed when the store is made"), "{err}");
    assert_eq!(format(&store), before);
    assert_eq!(tags(&store), ["one", "two"], "a refused create makes no tag");

    // `random` asks for a salt, and the store has one: the same setting.
    create_seed_clone_with_salt(&app, &store, &src, "three", None, None, Some(SaltOpt::Random)).expect("random on a salted store");
    assert_eq!(format(&store), before);

    // No option on an existing store: no check, a new tag, and the salt is kept.
    create_seed_clone_with_salt(&app, &store, &src, "four", None, None, None).expect("no option seeds a new tag");
    assert_eq!(format(&store), before);
    assert_eq!(header::salt_hex(&parsed(&store).boundary_salt().unwrap()), HEX_A);
    assert_eq!(tags(&store), ["four", "one", "three", "two"]);
}

#[test]
fn an_unsalted_store_refuses_a_salt() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    create_seed_clone_with_salt(&app, &store, &src, "base", None, None, None).unwrap();
    let before = format(&store);
    for (want, text) in [(value(HEX_A), HEX_A), (SaltOpt::Random, "random")] {
        let err = create_seed_clone_with_salt(&app, &store, &src, "other", None, None, Some(want)).expect_err(text).to_string();
        assert_eq!(err, salt_differs(&store, "none", text));
        assert!(err.contains("the store exists with other settings"), "{err}");
        assert_eq!(format(&store), before, "{text}");
        assert_eq!(tags(&store), ["base"], "{text}: a refused create makes no tag");
    }
}

/// Two creates of one new store with `random` at the same time: one makes
/// the store with its salt, the other finds that salted store. The header
/// has one salt line and one flag line.
#[test]
fn two_parallel_salted_creates_make_one_salt() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let barrier = std::sync::Barrier::new(2);
    let results: Vec<std::io::Result<Outcome>> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..2)
            .map(|_| {
                s.spawn(|| {
                    barrier.wait();
                    store_create::create(&app, &store, &Request { salt: Some(SaltOpt::Random), ..Request::default() })
                })
            })
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| matches!(r, Ok(Outcome::Created(_)))).count(), 1, "{results:?}");
    assert_eq!(results.iter().filter(|r| matches!(r, Ok(Outcome::Exists(_)))).count(), 1, "{results:?}");
    let text = format(&store);
    assert_eq!(salt_lines(&text).len(), 1, "{text}");
    assert_eq!(text.lines().filter(|l| *l == flag_line()).count(), 1, "{text}");
    let salt = parsed(&store).boundary_salt();
    for r in &results {
        let (Ok(Outcome::Created(s)) | Ok(Outcome::Exists(s))) = r else { unreachable!() };
        assert_eq!(s.salt, salt, "both results name the salt of the header");
    }
}

#[test]
fn stats_lists_the_boundary_salt_flag() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone_with_salt(&app, &store, &source(dir.path()), "base", None, None, Some(value(HEX_A))).unwrap();
    let stats = slicefs_cli::stats::store_stats(&app, &store).unwrap();
    assert_eq!(stats.access, "read-write");
    let flags = &stats.flags.ro_compat;
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert_eq!((flags[0].name.as_str(), flags[0].release.as_str(), flags[0].known), (BOUNDARY_SALT_FLAG, BOUNDARY_SALT_RELEASE, true));
    let v = serde_json::to_value(&stats).unwrap();
    assert_eq!(v["flags"]["ro_compat"][0]["name"], BOUNDARY_SALT_FLAG);
}

/// Offset of the manifest tree root in the root record (pinned by the
/// `root_record_layout` unit test of `metadata`): root dir ino, next ino,
/// then the inode and directory maps.
const MANIFEST_DATA: usize = 8 + 8 + 2 * KEY_BYTES;

/// A source directory with enough files that the manifest tree has several
/// leaves (one 41-byte entry per file, a leaf is about 8 KiB).
fn big_source(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    for i in 0..1_500u32 {
        std::fs::write(src.join(format!("f{i:04}")), format!("file {i}")).unwrap();
    }
    src
}

/// The (key, value) entries of a tree, in key order.
type Entries = Vec<(Vec<u8>, Vec<u8>)>;

/// The manifest tree of the current root of `store`: its root and its
/// entries in key order.
fn manifest_tree(store: &Path) -> (ObjectId, Entries) {
    let app = common::app(None);
    let root = head_root(store).unwrap();
    let cs = slicefs_cli::open::open_read_only(&app, store).unwrap();
    let rec = get_object(&cs, &root.unwrap()).unwrap();
    let tree = ObjectId(rec[MANIFEST_DATA..MANIFEST_DATA + KEY_BYTES].try_into().unwrap());
    let entries = prolly::iter(&cs, &tree).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert!(prolly::height(&prolly::Ctx::uncached(&cs), &tree).unwrap() >= 2, "a tree of several nodes");
    (tree, entries)
}

/// The root of `entries` built with `salt`, with the write hash `hash`, in
/// a scratch store.
fn built_root(entries: &[(Vec<u8>, Vec<u8>)], salt: Option<[u8; 32]>, hash: &str) -> ObjectId {
    let dir = TempDir::new().unwrap();
    let hasher = chunk_store::hash::hasher_by_name(hash).unwrap();
    let cs = ChunkStore::open(dir.path(), Options { hasher, ..metadata::refs::options() }).unwrap();
    let cfg = prolly::Config::DEFAULT.with_salt(salt);
    prolly::build(&cs, cfg, entries.iter().map(|(k, v)| (k, v))).unwrap().0
}

fn salt_a() -> [u8; 32] {
    header::parse_salt_hex(HEX_A).unwrap()
}

/// A salted store writes salted trees: the manifest tree is the one that
/// `prolly::build` makes for its entries with the salt, and not the one
/// with no salt.
#[test]
fn a_salted_store_writes_salted_trees() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone_with_salt(&app, &store, &big_source(dir.path()), "base", None, None, Some(value(HEX_A))).unwrap();
    let (root, entries) = manifest_tree(&store);
    assert!(entries.len() >= 1_500, "{}", entries.len());
    assert_eq!(root, built_root(&entries, Some(salt_a()), "blake3-256"));
    assert_ne!(root, built_root(&entries, None, "blake3-256"));
}

/// A store with no salt writes the unsalted trees.
#[test]
fn an_unsalted_store_writes_unsalted_trees() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone_with_salt(&app, &store, &big_source(dir.path()), "base", None, None, None).unwrap();
    let (root, entries) = manifest_tree(&store);
    assert_eq!(root, built_root(&entries, None, "blake3-256"));
    assert_ne!(root, built_root(&entries, Some(salt_a()), "blake3-256"));
}

/// Both ways to open the node store of a store give it the salt of the
/// header (every writer of a tree opens it this way).
#[test]
fn the_node_store_has_the_salt_of_the_header() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let (salted, plain) = (dir.path().join("salted"), dir.path().join("plain"));
    create_seed_clone_with_salt(&app, &salted, &source(dir.path()), "base", None, None, Some(value(HEX_A))).unwrap();
    create_seed_clone_with_salt(&app, &plain, &source(dir.path()), "base", None, None, None).unwrap();
    assert_eq!(store_io(&app, &salted).unwrap().tree_config().salt(), Some(&salt_a()));
    assert_eq!(store_io_read_only(&app, &salted).unwrap().tree_config().salt(), Some(&salt_a()));
    assert_eq!(store_io(&app, &plain).unwrap().tree_config().salt(), None);
    assert_eq!(store_io_read_only(&app, &plain).unwrap().tree_config().salt(), None);
}

/// A rehash copy of a salted store rebuilds its manifest tree with the salt:
/// the new tree is the salted build of its own entries.
#[test]
fn a_rehash_keeps_salted_trees() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone_with_salt(&app, &store, &big_source(dir.path()), "base", None, None, Some(value(HEX_A))).unwrap();
    let (before, _) = manifest_tree(&store);
    let dst = dir.path().join("copy");
    rehash_report_with(&app, &RehashArgs::new(&store, Some(&dst), Some("sha256"), false), &mut |_| {}).unwrap();
    let (root, entries) = manifest_tree(&dst);
    assert_ne!(root, before);
    assert_eq!(root.tag(), 0x12, "a tree of the target hash");
    assert_eq!(root, built_root(&entries, Some(salt_a()), "sha256"));
    assert_ne!(root, built_root(&entries, None, "sha256"));
}

/// The salt is read from the header (the tag `sys/format`) before any tree is
/// written or read: `seed` writes the salted tree of a store that has no
/// FORMAT file, and a mount on the same store (in process, no FUSE) reads the
/// first tree back and cuts its next commit with the same salt.
#[test]
fn the_salt_is_read_before_any_tree() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone_with_salt(&app, &store, &big_source(dir.path()), "base", None, None, Some(value(HEX_A))).unwrap();
    assert!(!store.join(header::FORMAT_FILE).exists(), "the header is in the tag, not in a file");
    let (seeded, entries) = manifest_tree(&store);
    assert_eq!(seeded, built_root(&entries, Some(salt_a()), "blake3-256"), "seed cut the tree with the salt");

    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    let (old, attr) = started.fs.test_lookup(1, "f0001").unwrap();
    assert_eq!(started.fs.test_read(old, 0, attr.size as u32).unwrap(), b"file 1", "the first tree reads back");
    let (new, fh) = started.fs.test_create(1, "new-file", 0o644, 0, 0, 0).unwrap();
    started.fs.test_write(fh, 0, b"after the mount").unwrap();
    started.fs.test_release(new, fh).unwrap();
    started.fs.meta().commit().unwrap();
    started.stop();

    let (root, entries) = manifest_tree(&store);
    assert_ne!(root, seeded, "the mount made a new tree");
    assert!(entries.len() > 1_500, "{}", entries.len());
    assert_eq!(root, built_root(&entries, Some(salt_a()), "blake3-256"), "the mount cut its tree with the salt of the header");
    assert_ne!(root, built_root(&entries, None, "blake3-256"));
}
