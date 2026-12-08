//! The hash of a store (`--hash`): a new store records it, every object has its
//! tag, and a store has one hash for all its life (phase 41): another `--hash`
//! on an existing store is refused (`engine_layout_tests.rs`), and `slicefs
//! rehash` makes a copy with another hash. Directory lookups use name keys that
//! are always BLAKE3-256.
//! The second hash is `test-keyed-blake3` (the `test-hasher` feature of
//! `chunk-store`, on in the dev-dependencies).

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use common::load_store_from_segments;
use metadata::store::DictMetadataStore;
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::content::{self, FORMAT, FORMAT_FILE};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::header::{self, node_hex, ENGINE_FLAG, ENGINE_RELEASE, HASH_SHA256_FLAG, HASH_SHA256_RELEASE, REFS_FLAG, REFS_RELEASE};
use slicefs_cli::seed::run_seed;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

const TEST_HASH: &str = "test-keyed-blake3";

/// Open the store as a mount does: the chunk store with the recorded write
/// hash, the metadata from the last root.
fn open_fs(store: &Path) -> SliceFsFilesystem {
    let segs = store.join("segments");
    std::fs::create_dir_all(&segs).unwrap();
    let (io, log) = common::branch_io(store);
    let io = Arc::new(Mutex::new(io));
    let (root, _) = load_store_from_segments(&segs).unwrap();
    let mut meta = match root {
        Some(_) => common::load_attached_with(store, io.clone(), &log),
        None => DictMetadataStore::new(io.clone()),
    };
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()))
}

fn close_fs(fs: SliceFsFilesystem) {
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
}

fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}

fn read_file(fs: &SliceFsFilesystem, parent: u64, name: &str) -> Vec<u8> {
    let (ino, attr) = fs.test_lookup(parent, name).unwrap();
    fs.test_read(ino, 0, attr.size as u32).unwrap()
}

/// The tag of the content key of `ino`.
fn tag(fs: &SliceFsFilesystem, ino: u64) -> u8 {
    fs.meta().get_manifest(ino).unwrap()[0].tag()
}

fn marker(store: &Path) -> String {
    common::header_text(store)
}

/// The first line of the header, the node line and the `refs` flag of the
/// store `store` (what `FORMAT` starts with in a format 10 store).
fn head(store: &Path) -> String {
    format!("{FORMAT}node {}\nincompat {REFS_FLAG} {REFS_RELEASE}\nincompat {ENGINE_FLAG} {ENGINE_RELEASE}\n", node_hex(&node(store)))
}

/// The node ID that the header of `store` records.
fn node(store: &Path) -> [u8; 16] {
    header::parse(store, &marker(store)).unwrap().node().expect("a node line")
}

/// A header with the node, refs and engine lines of a format 10 store and no
/// hash line.
fn plain_header() -> String {
    format!("{FORMAT}node {}\nincompat {REFS_FLAG} {REFS_RELEASE}\nincompat {ENGINE_FLAG} {ENGINE_RELEASE}\n", node_hex(&[7u8; 16]))
}

/// WR-03: the header step of `seed --hash` (`check_write`) on a new store
/// gives no hash-change line and writes the chosen hash in the first
/// header; an unknown name makes no header. On an existing store another hash
/// is refused (one hash for all the life of a store) and the header stays.
#[test]
fn seed_hash_on_a_new_store_prints_no_change_line() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("new");
    assert_eq!(content::check_write(&app, &store, Some(TEST_HASH)).unwrap(), None, "no line for a new store");
    assert_eq!(marker(&store), format!("{}hash {TEST_HASH}\n", head(&store)));
    let before = marker(&store);
    let err = content::check_write(&app, &store, Some("blake3-256")).unwrap_err().to_string();
    assert!(err.contains("has the hash test-keyed-blake3") && err.contains("slicefs rehash --to blake3-256"), "{err}");
    assert_eq!(marker(&store), before, "a refusal does not change the header");
    assert_eq!(content::check_write(&app, &store, Some(TEST_HASH)).unwrap(), None, "the same hash is no change");
    let bad = dir.path().join("bad");
    assert!(content::check_write(&app, &bad, Some("md5")).is_err());
    assert!(!bad.exists(), "an unknown hash name makes no store");
}

/// `seed --hash`: a known name is recorded and used; an unknown one is
/// refused with the known names; no hash line means blake3-256.
#[test]
fn seed_hash_is_recorded_and_unknown_names_are_refused() {
    let app = common::app(None);
    let src = TempDir::new().unwrap();
    std::fs::write(src.path().join("a.txt"), b"hello").unwrap();

    let dir = TempDir::new().unwrap();
    run_seed(&app, dir.path(), src.path(), Some(TEST_HASH)).unwrap();
    assert_eq!(marker(dir.path()), format!("{}hash {TEST_HASH}\n", head(dir.path())));
    let fs = open_fs(dir.path());
    let (ino, _) = fs.test_lookup(1, "a.txt").unwrap();
    assert_eq!(tag(&fs, ino), 0xf0);
    assert_eq!(read_file(&fs, 1, "a.txt"), b"hello");
    drop(fs);

    let bad = TempDir::new().unwrap();
    let err = run_seed(&app, bad.path(), src.path(), Some("md5")).unwrap_err().to_string();
    assert!(err.contains("unknown hash \"md5\"") && err.contains("blake3-256"), "{err}");
    let err = content::select_hash(&app, dir.path(), Some("md5")).unwrap_err().to_string();
    assert!(err.contains("blake3-256"), "{err}");
    assert_eq!(marker(dir.path()), format!("{}hash {TEST_HASH}\n", head(dir.path())), "a refused name changes nothing");

    // A marker without a hash line: blake3-256.
    let plain = TempDir::new().unwrap();
    common::make_header(plain.path(), &plain_header());
    assert_eq!(content::write_hasher(&app, plain.path()).unwrap().name(), "blake3-256");
    slicefs_cli::header::check(&app, plain.path(), slicefs_cli::header::Want::Read).unwrap();

    // `--hash` on a store of an older format (a FORMAT file): refused, the file stays.
    let old = TempDir::new().unwrap();
    let five = "slicefs-store 5 (metadata and file content in packs)\n";
    std::fs::write(old.path().join(FORMAT_FILE), five).unwrap();
    let err = content::select_hash(&app, old.path(), Some(TEST_HASH)).unwrap_err().to_string();
    assert!(err.contains("store format 5 in a FORMAT file is not supported"), "{err}");
    assert_eq!(std::fs::read_to_string(old.path().join(FORMAT_FILE)).unwrap(), five);

    // A recorded hash this build does not know: refused at open. (Its id is
    // made with another hash, so the line and the id disagree.)
    let unknown = TempDir::new().unwrap();
    common::make_header(unknown.path(), &format!("{}hash sha3-1024\n", plain_header()));
    let err = slicefs_cli::open::open(&app, unknown.path()).err().expect("unknown recorded hash").to_string();
    assert!(err.contains("sha3-1024"), "{err}");
}

/// The `hash-sha256` flag line of this build.
fn sha256_flag() -> String {
    format!("incompat {HASH_SHA256_FLAG} {HASH_SHA256_RELEASE}\n")
}

/// Every object of the last root (metadata nodes and file content), with
/// the "no object" key left out.
fn all_objects(store: &Path) -> Vec<chunk_store::ObjectId> {
    let app = common::app(None);
    let (root, _) = load_store_from_segments(&store.join("segments")).unwrap();
    let root = root.expect("a root");
    let mut io = slicefs_cli::open::store_io(&app, store).unwrap();
    let mut keys = metadata::store::referenced_roots(&mut io, &root).unwrap();
    keys.extend(metadata::store::content_keys(&mut io, &root).unwrap());
    let cs = Arc::clone(io.store());
    let mut ids: Vec<chunk_store::ObjectId> = keys
        .iter()
        .filter(|k| **k != ObjectKey::ZERO)
        .flat_map(|k| chunk_store::file::file_objects(&cs, content::to_id(k)).unwrap())
        .collect();
    // A tree node is one object, not a file value.
    ids.extend(metadata::store::tree_nodes(&mut io, &root).unwrap().iter().map(content::to_id));
    cs.close().unwrap();
    ids
}

/// HASH-01 tracer: `seed --hash sha256` makes a store whose first header
/// has the hash line and the incompat flag, whose objects all have tag
/// 0x12, whose files read back, and which scrub accepts.
#[test]
fn sha256_seed_records_the_flag_and_tags_every_object() {
    let app = common::app(None);
    let src = TempDir::new().unwrap();
    let files: [(&str, Vec<u8>); 3] = [("big.bin", data(1, 300_000)), ("small.txt", b"ten bytes!".to_vec()), ("empty", Vec::new())];
    for (name, bytes) in &files {
        std::fs::write(src.path().join(name), bytes).unwrap();
    }
    let dir = TempDir::new().unwrap();
    let store = dir.path();
    run_seed(&app, store, src.path(), Some("sha256")).unwrap();
    assert_eq!(marker(store), format!("{}hash sha256\n{}", head(store), sha256_flag()));

    let ids = all_objects(store);
    assert!(ids.len() > 10, "{}", ids.len());
    assert!(ids.iter().all(|id| id.tag() == 0x12), "every object has tag 0x12");

    let fs = open_fs(store);
    for (name, bytes) in &files {
        assert_eq!(&read_file(&fs, 1, name), bytes, "{name}");
    }
    close_fs(fs);
    slicefs_cli::scrub::run_scrub(&app, store, false).unwrap();
    let st = slicefs_cli::stats::store_stats(&app, store).unwrap();
    let names: Vec<_> = st.flags.incompat.iter().map(|f| (f.name.as_str(), f.release.as_str(), f.known)).collect();
    assert_eq!(names, [(REFS_FLAG, REFS_RELEASE, true), (ENGINE_FLAG, ENGINE_RELEASE, true), (HASH_SHA256_FLAG, HASH_SHA256_RELEASE, true)]);
}

/// A BLAKE3-256 store from `seed` with one 100 KiB file `old.bin`.
fn blake3_store() -> TempDir {
    let app = common::app(None);
    let src = TempDir::new().unwrap();
    std::fs::write(src.path().join("old.bin"), data(1, 100_000)).unwrap();
    let dir = TempDir::new().unwrap();
    run_seed(&app, dir.path(), src.path(), None).unwrap();
    assert_eq!(marker(dir.path()), format!("{}hash blake3-256\n", head(dir.path())));
    dir
}

/// D-18 step 2: the flag that SHA-256 needs is in the header before the first
/// object of that hash. The header is a create-once tag and is never
/// rewritten, so `ensure_hash_flag` writes nothing: a SHA-256 store has the flag
/// from its first header (`false`: nothing to add), and a store without the flag
/// is refused, with its header unchanged. A hash with no flag needs none.
#[test]
fn sha256_ensure_hash_flag_writes_nothing_and_the_flag_is_there_from_the_start() {
    let app = common::app(None);
    let dir = blake3_store();
    let store = dir.path();
    let before = marker(store);
    let err = content::ensure_hash_flag(&app, store, &chunk_store::hash::Sha256).unwrap_err().to_string();
    assert!(err.contains("never rewritten") && err.contains("slicefs rehash --to sha256"), "{err}");
    assert_eq!(marker(store), before, "a refusal writes nothing");
    assert!(!content::ensure_hash_flag(&app, store, &chunk_store::Blake3_256).unwrap());
    assert_eq!(marker(store), before);

    // A SHA-256 store has the flag line from its first header.
    let src = TempDir::new().unwrap();
    std::fs::write(src.path().join("a.txt"), b"hello").unwrap();
    let sha = TempDir::new().unwrap();
    run_seed(&app, sha.path(), src.path(), Some("sha256")).unwrap();
    let text = marker(sha.path());
    assert!(text.ends_with(&sha256_flag()), "{text}");
    assert!(!content::ensure_hash_flag(&app, sha.path(), &chunk_store::hash::Sha256).unwrap());
    assert_eq!(marker(sha.path()), text, "nothing is written");
}

/// HASH-06: a copy of a store to the test keyed hash and back. Each copy
/// reads the same files; the keys of the first copy have the tag of the test
/// hash, those of the second the tag of BLAKE3-256 again; the source of each
/// copy is not changed.
#[test]
fn a_copy_to_the_test_hash_and_back() {
    let app = common::app(None);
    use slicefs_cli::rehash::{rehash_report_with, RehashArgs};
    let dir = blake3_store();
    let store = dir.path();
    let out = TempDir::new().unwrap();
    let keyed = out.path().join("keyed");
    let back = out.path().join("back");
    let files = |s: &Path| -> Vec<(u64, Vec<u8>)> {
        let io = Arc::new(Mutex::new(slicefs_cli::open::store_io_read_only(&app, s).unwrap()));
        let (root, _) = load_store_from_segments(&s.join("segments")).unwrap();
        let meta = DictMetadataStore::load_from_root(io.clone(), &root.unwrap()).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, None);
        let (ino, _) = fs.test_lookup(1, "old.bin").unwrap();
        vec![(ino, read_file(&fs, 1, "old.bin"))]
    };
    let tag_of = |s: &Path| {
        let (root, _) = load_store_from_segments(&s.join("segments")).unwrap();
        root.unwrap().tag()
    };
    let before = files(store);
    let src_files = marker(store);
    rehash_report_with(&app, &RehashArgs::new(store, Some(&keyed), Some(TEST_HASH), false), &mut |_| {}).unwrap();
    assert_eq!(files(&keyed), before);
    assert_eq!(tag_of(&keyed), 0xf0, "the test hash tags the keys of the copy");
    rehash_report_with(&app, &RehashArgs::new(&keyed, Some(&back), Some("blake3-256"), false), &mut |_| {}).unwrap();
    assert_eq!(files(&back), before);
    assert_eq!(tag_of(&back), 0x1e);
    assert_eq!(marker(store), src_files, "the source header is not changed");
}
