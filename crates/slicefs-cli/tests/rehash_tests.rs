//! The `slicefs rehash` command: it writes a copy of a store with another
//! hash and/or chunk profile. Every live object of the copy has the target
//! tag, the files, the head and the refs are the same, the source store is
//! not changed (except the recovery of a write log that a mount start would
//! make first), and a copy that is not done is refused at open until the same
//! command finishes it.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::file::file_objects;
use chunk_store::{ChunkProfile, ObjectId};
use common::{head_root, scan_store};
use metadata::names::{Fresh, RefId, RefInfo, RefKind};
use metadata::store::{content_keys, referenced_roots, tree_nodes, DictMetadataStore};
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::content::{self, FORMAT, REHASH_TMP_DIR};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::header::{self, HASH_SHA256_FLAG, HASH_SHA256_RELEASE};
use slicefs_cli::rehash::{rehash_report_with, run_rehash, RehashArgs, Step};
use slicefs_cli::rehash::holder_branch;
use slicefs_cli::test_flow::create_seed_clone_with;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use storage_engine::{Clock, ManualClock};
use tempfile::TempDir;

/// The seed of `src` into the new store `store` with the store settings
/// `hash` and `profile`, as the tests of this file need it: the branch of this
/// host is the only ref. The test flow makes the tag `base` and clones it to
/// the branch; the tag is then deleted, so the seed commit is live only
/// through the branch (a later head leaves it to the refs that a test makes).
fn seed_branch(app: &slicefs::App, store: &Path, src: &Path, hash: Option<&str>, profile: Option<ChunkProfile>) -> Result<(), Box<dyn std::error::Error>> {
    create_seed_clone_with(app, store, src, "base", hash, profile)?;
    slicefs_cli::roots::delete(app, store, "base", false, false)
}

fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}

/// Open the store as a mount does, with a write log per operation.
fn open_fs(store: &Path) -> SliceFsFilesystem {
    let (io, log) = common::branch_io(store);
    let io = Arc::new(Mutex::new(io));
    let mut meta = common::load_attached_with(store, io.clone(), &log);
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()))
}

fn close_fs(fs: SliceFsFilesystem) {
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
}

fn write_file(fs: &SliceFsFilesystem, parent: u64, name: &str, bytes: &[u8]) {
    let (ino, fh) = fs.test_create(parent, name, 0o644, 0, 0, 0).unwrap();
    fs.test_write(fh, 0, bytes).unwrap();
    fs.test_release(ino, fh).unwrap();
}

/// Create `name` in the root, write `bytes` and release it through the
/// handlers of a mount, so each request goes to the write log.
fn write_logged(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    use slicefs_cli::handlers::{self as h, CreateResult, EmptyResult, WriteResult};
    let CreateResult::Ok(ino, fh, _) = h::handle_create(fs, 1, name, 0o100_644, 0o022, 0, 0, libc::O_RDWR) else { panic!("create {name}") };
    assert!(matches!(h::handle_write(fs, fh, 0, bytes), WriteResult::Ok(_)), "write {name}");
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok), "release {name}");
}

fn marker(store: &Path) -> String {
    common::header_text(store)
}

/// True when the copy `dst` is done: the create-once tag `sys/rehash-done`.
fn is_done(dst: &Path) -> bool {
    let app = common::app(None);
    header::rehash_done(&app, dst).unwrap()
}

/// The first line of the header, the node line and the `refs` flag of the
/// store `store` (what `FORMAT` starts with in a format 11 store).
fn head(store: &Path) -> String {
    format!(
        "{FORMAT}node {}\nincompat {} {}\nincompat {} {}\n",
        header::node_hex(&node(store)),
        header::REFS_FLAG,
        header::REFS_RELEASE,
        header::ENGINE_FLAG,
        header::ENGINE_RELEASE
    )
}

/// The node ID that the header of `store` records.
fn node(store: &Path) -> [u8; 16] {
    header::parse(store, &marker(store)).unwrap().node().expect("a node line")
}

/// Names, sizes and BLAKE3 sums of every file of the store tree.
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

/// A BLAKE3-256 store at `<dir>/store` seeded from a few files (one with a
/// zero run), then one more file written by a mount.
fn seeded_store() -> TempDir {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), data(1, 300 << 10)).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    std::fs::write(src.join("empty"), b"").unwrap();
    let mut sparse = data(3, 256 << 10);
    sparse.extend(std::iter::repeat_n(0u8, 512 << 10));
    sparse.extend(data(4, 256 << 10));
    std::fs::write(src.join("sparse.bin"), sparse).unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, None, None).unwrap();
    let fs = open_fs(&store);
    write_file(&fs, 1, "new.bin", &data(5, 100 << 10));
    close_fs(fs);
    dir
}
/// The tree under `root`, read through a read-only node store.
fn dump_root(store: &Path, root: &ObjectKey) -> BTreeMap<String, String> {
    let app = common::app(None);
    let io = Arc::new(Mutex::new(slicefs_cli::open::store_io_read_only(&app, store).unwrap()));
    let meta = DictMetadataStore::load_from_root(io.clone(), root).unwrap();
    let fs = SliceFsFilesystem::new(meta, io, None);
    common::dump(&fs)
}

/// The kept refs of the store (branches, tags, pins and temporary branches;
/// not the holder branch of a run of rehash), in the order of their IDs.
fn kept(store: &Path) -> Vec<RefInfo> {
    let app = common::app(None);
    let all = slicefs_cli::open::ref_map(&app, store).unwrap().list(&[RefKind::Branch, RefKind::Tag, RefKind::Pin, RefKind::Temp]).unwrap();
    let holder = holder_branch(node(store));
    all.into_iter().filter(|i| i.engine_name != holder).collect()
}

/// The commit objects that the store keeps: the head commit first (a store
/// with no branch of this host has none), then the commit of every kept ref,
/// each once.
fn commit_keys(store: &Path) -> Vec<ObjectKey> {
    let mut keys: Vec<ObjectKey> = scan_store(store).head.map(|h| h.commit).into_iter().collect();
    for info in kept(store) {
        if !keys.contains(&info.commit_key()) {
            keys.push(info.commit_key());
        }
    }
    keys
}

/// The tree roots of the store: the head root first (when there is a head),
/// then the tree of every other kept ref.
fn loader_roots(store: &Path) -> Vec<ObjectKey> {
    let mut roots: Vec<ObjectKey> = scan_store(store).head.map(|h| h.root).into_iter().collect();
    for key in commit_keys(store) {
        let tree = commit_of(store, &key).tree;
        if !roots.contains(&tree) {
            roots.push(tree);
        }
    }
    roots
}

/// Every object of every root: the commit objects, the root records, the
/// metadata nodes, the manifest pages, the file contents, and their manifest
/// trees and chunks.
fn live_ids(store: &Path) -> BTreeSet<ObjectId> {
    let app = common::app(None);
    let mut io = slicefs_cli::open::store_io_read_only(&app, store).unwrap();
    let cs = Arc::clone(io.store());
    let mut ids = BTreeSet::new();
    // A commit is one object.
    for c in commit_keys(store) {
        assert!(cs.contains(&content::to_id(&c)), "the commit object is in the store");
        ids.insert(content::to_id(&c));
    }
    for r in loader_roots(store) {
        let mut keys = referenced_roots(&mut io, &r).unwrap();
        keys.extend(content_keys(&mut io, &r).unwrap());
        for k in keys.iter().filter(|k| **k != ObjectKey::ZERO) {
            ids.extend(file_objects(&cs, content::to_id(k)).unwrap());
        }
        // The root record, a tree node and a manifest page are each one object,
        // not a file value.
        ids.extend(tree_nodes(&mut io, &r).unwrap().iter().map(content::to_id));
    }
    ids
}

/// The tags of every object of the head and of every ref target.
fn live_tags(store: &Path) -> BTreeSet<u8> {
    live_ids(store).iter().map(ObjectId::tag).collect()
}

fn all_tags(store: &Path) -> BTreeSet<u8> {
    live_tags(store)
}

/// The path of the copy of `store`: next to it, named `<store>-copy`.
fn copy_path(store: &Path) -> PathBuf {
    store.with_file_name(format!("{}-copy", store.file_name().unwrap().to_string_lossy()))
}

/// The arguments of a copy of `store` to `copy_path(store)`.
fn args<'a>(store: &'a Path, dst: &'a Path, to: &'a str, dry_run: bool) -> RehashArgs<'a> {
    RehashArgs::new(store, Some(dst), Some(to), dry_run)
}

/// Copy `store` to `copy_path(store)` with the hash `to` (or, with
/// `dry_run`, read it only); the report.
fn rehash(store: &Path, to: &str, dry_run: bool) -> String {
    let app = common::app(None);
    let dst = copy_path(store);
    rehash_report_with(&app, &args(store, &dst, to, dry_run), &mut |_| {}).unwrap()
}

/// The copy of `store` with the hash `to`: its path.
fn copy(store: &Path, to: &str) -> PathBuf {
    rehash(store, to, false);
    copy_path(store)
}

/// The number after `prefix` on the report line that starts with it.
fn number_after(report: &str, prefix: &str) -> u64 {
    let line = report.lines().find(|l| l.starts_with(prefix)).unwrap_or_else(|| panic!("no {prefix:?} line in:\n{report}"));
    let digits: String = line[prefix.len()..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or_else(|_| panic!("no number in {line:?}"))
}
/// The text of the error of a run that must fail.
fn err_text<T, E: std::fmt::Display>(r: Result<T, E>) -> String {
    match r {
        Ok(_) => panic!("the run is refused, but it ran"),
        Err(e) => e.to_string(),
    }
}

/// The refusal text of every open of a copy that is not done.
const NOT_DONE: &str = "is not done: run the same slicefs rehash command again";

/// Every way to open `dst` is refused with the not-done text, and `dst` has
/// no done marker.
fn assert_refused_at_open(dst: &Path) {
    let app = common::app(None);
    assert!(!is_done(dst), "no done tag");
    let all = [
        err_text(slicefs_cli::open::open(&app, dst)),
        err_text(slicefs_cli::open::open_read_only(&app, dst)),
        err_text(slicefs_cli::scrub::run_scrub(&app, dst, false)),
        err_text(slicefs_cli::mount::load_store(&app, dst, WalConfig::PerOp, None)),
        err_text(header::check(&app, dst, header::Want::Read)),
    ];
    for e in all {
        assert!(e.contains(NOT_DONE) && e.contains(&dst.display().to_string()), "{e}");
    }
}

/// A store with files, xattrs, a commit made by a mount and refs: the seed, a
/// tag on the seed commit, then a mount that drops `big.bin`, adds `new.bin`
/// and sets an xattr.
fn tracer_store() -> TempDir {
    let dir = seeded_with_tag();
    let store = dir.path().join("store");
    let fs = open_fs(&store);
    let (new, _) = fs.test_lookup(1, "new.bin").unwrap();
    fs.test_setxattr(new, "user.note", b"copies keep me").unwrap();
    close_fs(fs);
    dir
}

/// HASH-02 tracer: `rehash --to sha256 SRC DST` writes a copy of a seeded
/// BLAKE3-256 store: the same files, head and refs, every live id with the
/// SHA-256 tag, and the source does not change by one byte. The dry-run
/// before it changes no file and makes no DST.
#[test]
fn a_blake3_store_copies_to_sha256() {
    let app = common::app(None);
    let dir = tracer_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let root = head_root(&store).unwrap();
    let root = root.unwrap();
    let cur_dump = dump_root(&store, &root);
    assert!(cur_dump.contains_key("/new.bin"));
    assert_eq!(all_tags(&store), BTreeSet::from([0x1e]));
    let refs = ref_dumps(&store);
    assert_eq!(refs.len(), 2, "the branch of this host and a tag");
    let before = record(&store);

    let files = tree(&store);
    let dry = rehash(&store, "sha256", true);
    assert!(dry.contains("dry run"), "{dry}");
    assert_eq!(tree(&store), files, "the dry-run changes no file");
    assert!(!dst.exists(), "the dry-run makes no new store");

    let report = rehash(&store, "sha256", false);
    assert!(report.contains("copied into") && report.contains("source store was not changed"), "{report}");
    assert_eq!(tree(&store), files, "the source is the same, byte for byte");
    let node_text = header::node_hex(&node(&store));
    assert_eq!(marker(&dst), format!("{}hash sha256\nincompat {HASH_SHA256_FLAG} {HASH_SHA256_RELEASE}\nrehash-of {node_text}\n", head(&dst)));
    assert!(is_done(&dst));
    assert!(!dst.join(REHASH_TMP_DIR).exists());
    assert_eq!(live_tags(&dst), BTreeSet::from([0x12]), "every live id has the SHA-256 tag");
    let new_root = head_root(&dst).unwrap();
    let new_root = new_root.unwrap();
    assert_ne!(new_root, root);
    assert_eq!(dump_root(&dst, &new_root), cur_dump, "the same files");
    same_store(&before, &dst);
    let after = ref_dumps(&dst);
    assert_eq!(after.keys().collect::<Vec<_>>(), refs.keys().collect::<Vec<_>>(), "the same refs");
    for (id, old) in &refs {
        let new = &after[id];
        assert_same_ref(id, old, new);
        assert_eq!(new.commit.tree.tag(), 0x12);
    }
    let new_head = scan_store(&dst).head.unwrap();
    let old_head = scan_store(&store).head.unwrap();
    assert_eq!(commit_of(&dst, &new_head.commit).message, commit_of(&store, &old_head.commit).message, "the same head commit");
    slicefs_cli::scrub::run_scrub(&app, &dst, false).unwrap();
}

/// D-16, R-02: a writable open removes a `rehash-tmp` that a crash left; a
/// read-only open leaves it.
#[test]
fn a_writable_open_removes_a_stale_rehash_tmp() {
    let app = common::app(None);
    let dir = seeded_store();
    let store = dir.path().join("store");
    let tmp = store.join(REHASH_TMP_DIR);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("x"), b"left by a crash").unwrap();
    drop(slicefs_cli::open::open_read_only(&app, &store).unwrap());
    assert!(tmp.join("x").exists(), "a read-only open writes nothing");
    slicefs_cli::open::open(&app, &store).unwrap().close().unwrap();
    assert!(!tmp.exists());
}

/// A BLAKE3-256 store at `<dir>/store` with one small file.
fn seeded_small() -> TempDir {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(7, 20 << 10)).unwrap();
    seed_branch(&app, &dir.path().join("store"), &src, None, None).unwrap();
    dir
}
/// The error text of a run that must fail.
fn refused(store: &Path, to: &str, dry_run: bool) -> String {
    let app = common::app(None);
    let dst = copy_path(store);
    err_text(rehash_report_with(&app, &args(store, &dst, to, dry_run), &mut |_| {}))
}

/// Assert that `f` gives an error with every part of `parts`, that the
/// store tree does not change and that no new store is made.
fn assert_refused_and_unchanged(store: &Path, parts: &[&str], f: impl FnOnce() -> String) {
    let files = tree(store);
    let e = f();
    assert!(parts.iter().all(|p| e.contains(p)), "{e}");
    assert_eq!(tree(store), files, "a refusal changes no file");
    assert!(!copy_path(store).exists(), "a refusal makes no new store");
}

/// D-02: a live writer holds a branch of the source (a writer of this
/// process has its lease and its journal lock, as a mount has): the source is
/// in use. The run is refused with the text of a held branch and changes no
/// file. A dry-run names the lease and changes no file. After the writer
/// ends, the copy runs.
#[test]
fn refuse_while_a_live_writer_holds_a_branch() {
    let dir = seeded_small();
    let store = dir.path().join("store");
    let writer = common::branch_io(&store);
    assert!(common::writer_of(&store, &common::branch()).is_some(), "the writer holds the lease");
    let parts = ["is in use: branch", "is held by a live writer", "stop that mount"];
    assert_refused_and_unchanged(&store, &parts, || refused(&store, "sha256", false));
    let files = tree(&store);
    let report = rehash(&store, "sha256", true);
    assert!(report.contains("has a lease: a real run refuses if its writer (a mount) is live"), "{report}");
    assert_eq!(tree(&store), files, "the dry-run changes no file");
    assert!(!copy_path(&store).exists());
    drop(writer);
    let dst = copy(&store, "sha256");
    assert!(is_done(&dst), "the copy runs after the writer ended");
}

/// WR-03 of the Phase 53 review: a live writer of a branch with no commit (a
/// writable mount before its first commit) has a lease and no head, so no
/// listing of refs has the branch. The run is still refused, for the branch
/// of this host and for another branch, and changes no file. After the
/// writer ends, the copy runs.
#[test]
fn refuse_while_a_live_writer_holds_a_branch_with_no_commit() {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    for branch in [common::branch(), "fresh".to_owned()] {
        let writer = slicefs_cli::open::store_io_on_branch(&app, &store, &branch, None, None).unwrap();
        let refs = slicefs_cli::open::ref_map(&app, &store).unwrap();
        assert!(refs.branch_leased(&branch).unwrap(), "the writer holds the lease of {branch}");
        assert!(refs.list(&[RefKind::Branch, RefKind::Temp]).unwrap().is_empty(), "the branch {branch} has no commit, so no listing has it");
        let parts = ["is in use: branch", "is held by a live writer", "stop that mount"];
        assert_refused_and_unchanged(&store, &parts, || refused(&store, "sha256", false));
        let report = rehash(&store, "sha256", true);
        assert!(report.contains(&format!("The branch {branch} has a lease")), "{report}");
        drop(writer);
    }
    let dst = copy(&store, "sha256");
    assert!(is_done(&dst), "the copy runs after the writers ended");
}

/// A read-only mount holds the store lock shared: a copy only reads the
/// source, so it runs, and the source does not change.
#[test]
fn a_read_only_mount_does_not_stop_a_copy() {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let lock = header::lock_read_mount(&app, &store).unwrap();
    let files = tree(&store);
    let dst = copy(&store, "sha256");
    assert_eq!(tree(&store), files);
    assert!(is_done(&dst));
    drop(lock);
}

/// The bytes of the file `logged.bin` that only the write log of
/// [`store_with_log_records`] has.
fn logged_bytes() -> Vec<u8> {
    data(31, 40 << 10)
}

/// Write-log records after the last root, and the store open with no
/// commit: the store as a crashed mount leaves it. The records make the
/// directory `not-in-a-root` and the file `logged.bin`.
fn store_with_log_records() -> TempDir {
    let dir = seeded_small();
    add_log_records(&dir.path().join("store"));
    dir
}

/// Write-log records after the last root of the branch of this host of
/// `store`, with no commit (see [`store_with_log_records`]).
fn add_log_records(store: &Path) {
    let fs = open_fs(store);
    // Logged requests, as a mount runs them.
    let r = slicefs_cli::handlers::handle_mkdir(&fs, 1, "not-in-a-root", 0o040_755, 0o022, 0, 0);
    assert!(matches!(r, slicefs_cli::handlers::EntryResult::Ok(..)));
    write_logged(&fs, "logged.bin", &logged_bytes());
    fs.meta().flush_wal().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
    drop(fs);
    let log = scan_store(store).log;
    assert!(!log.is_empty(), "the write log has requests");
}
/// The branch of this host in `store`.
fn host_ref(store: &Path) -> RefInfo {
    kept(store).into_iter().find(|i| i.engine_name == common::branch()).expect("the branch of this host")
}

/// D-17: write-log records of the branch of this host after its last commit
/// (a mount that did not end cleanly). The run first replays them and
/// commits, as a mount start does, then copies. The source has the recovery
/// commit and an empty log, and the copy has the logged writes, byte for
/// byte.
#[test]
fn write_log_records_after_the_last_root_are_replayed_first() {
    let app = common::app(None);
    let dir = store_with_log_records();
    let store = dir.path().join("store");
    let before = host_ref(&store).commit_key();
    let dst = copy_path(&store);
    let mut lines = Vec::new();
    let report = rehash_report_with(&app, &args(&store, &dst, "sha256", false), &mut |l| lines.push(l.to_owned())).unwrap();
    assert!(lines.iter().any(|l| l.starts_with("Replayed ") && l.contains("from the write log of the branch")), "{lines:?}");
    assert!(report.contains("The source store got the recovery commit of 1 branch(es) first"), "{report}");
    assert!(scan_store(&store).log.is_empty(), "the recovery emptied the log");
    let after = host_ref(&store);
    assert_ne!(after.commit_key(), before, "the source has the recovery commit");
    assert_eq!(ref_file_bytes(&store, &after, "logged.bin"), logged_bytes());
    assert!(is_done(&dst));
    assert_eq!(ref_file_bytes(&dst, &host_ref(&dst), "logged.bin"), logged_bytes(), "the copy has the logged write");
    assert_eq!(ref_files(&dst, &host_ref(&dst)), ref_files(&store, &after), "the copy has the tree of the recovery commit");
}

/// WR-02 of the Phase 53 review: `<dst>` is looked at before the recovery
/// of the source. With a write log to replay, a `<dst>` that is not a copy
/// of the source refuses the run, and a done copy is reported as done: in
/// both cases the source keeps its log and its head, and no file of it
/// changes.
#[test]
fn a_refused_or_done_dst_leaves_a_pending_log_of_the_source() {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let done = copy(&store, "sha256");
    add_log_records(&store);
    let pending = scan_store(&store).log.pending;
    let head = host_ref(&store).commit_key();
    let unchanged = |files: &BTreeMap<String, String>, what: &str| {
        assert_eq!(&tree(&store), files, "{what}: no file of the source changes");
        assert_eq!(scan_store(&store).log.pending, pending, "{what}: the log stays");
        assert_eq!(host_ref(&store).commit_key(), head, "{what}: no recovery commit");
    };

    // A directory of other files.
    let other = dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("keep.txt"), b"mine").unwrap();
    let files = tree(&store);
    let e = err_text(run_rehash(&app, &store, Some(&other), Some("sha256"), None, false));
    assert!(e.contains("exists and is not a copy of"), "{e}");
    unchanged(&files, "not a copy");

    // The done copy of this source.
    let report = rehash_report_with(&app, &args(&store, &done, "sha256", false), &mut |_| {}).unwrap();
    assert!(report.contains("is done already"), "{report}");
    unchanged(&files, "a done copy");
}

/// D-23: an unknown target.
#[test]
fn refuse_an_unknown_target() {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    assert_refused_and_unchanged(&store, &["unknown hash \"md5\""], || err_text(run_rehash(&app, &store, Some(&dst), Some("md5"), None, false)));
}

/// WR-01: a header write hash that this build does not know is refused in
/// the checks, before any write; the dry-run refuses with the same text. (A
/// header is never rewritten, so the source is a store whose header names the
/// hash `foo` under an id of BLAKE3-256: the line and the id disagree.)
#[test]
fn refuse_an_unknown_header_hash() {
    let dir = seeded_small();
    let m = marker(&dir.path().join("store"));
    assert!(m.contains("hash blake3-256\n"), "{m}");
    let store = dir.path().join("foo-store");
    common::make_header(&store, &m.replace("hash blake3-256\n", "hash foo\n"));
    let parts = ["hash foo", "blake3-256"];
    assert_refused_and_unchanged(&store, &parts, || refused(&store, "sha256", false));
    assert_eq!(refused(&store, "sha256", true), refused(&store, "sha256", false));
}

/// A missing path and an empty directory are no store; nothing is made.
#[test]
fn refuse_a_path_with_no_store() {
    let dir = TempDir::new().unwrap();
    let (missing, empty) = (dir.path().join("missing"), dir.path().join("empty"));
    std::fs::create_dir_all(&empty).unwrap();
    for store in [&missing, &empty] {
        let e = refused(store, "sha256", false);
        assert!(e.contains("store not found"), "{e}");
        assert!(!copy_path(store).exists(), "no new store is made");
    }
    assert!(!missing.exists(), "no directory is made");
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0, "nothing is made");
}

/// A real run needs the path of the new store; the dry-run does not.
#[test]
fn a_real_run_needs_a_new_store_path() {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let files = tree(&store);
    let e = err_text(run_rehash(&app, &store, None, Some("sha256"), None, false));
    assert!(e.contains("give the path of the new store"), "{e}");
    assert_eq!(tree(&store), files);
    run_rehash(&app, &store, None, Some("sha256"), None, true).unwrap();
}

/// The same hash and the same profile as the source: nothing to copy, and
/// no new store.
#[test]
fn refuse_the_same_hash_and_profile() {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let both_default = ["already has the hash blake3-256", "give --to or --chunk-profile with another value"];
    assert_refused_and_unchanged(&store, &both_default, || err_text(run_rehash(&app, &store, Some(&dst), Some("blake3-256"), None, false)));
    assert_refused_and_unchanged(&store, &both_default, || err_text(run_rehash(&app, &store, Some(&dst), None, None, false)));
    let same_profile = Some(ChunkProfile::DEFAULT);
    assert_refused_and_unchanged(&store, &both_default, || err_text(run_rehash(&app, &store, Some(&dst), None, same_profile, false)));
}

/// The new store is not the source.
#[test]
fn refuse_a_new_store_that_is_the_source() {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let files = tree(&store);
    let e = err_text(run_rehash(&app, &store, Some(&store), Some("sha256"), None, false));
    assert!(e.contains("is the source store"), "{e}");
    assert_eq!(tree(&store), files);
    // Other paths of the same directory: a symlink and a `..` path.
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&store, &link).unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    for same in [link, dir.path().join("sub").join("..").join("store")] {
        let e = err_text(run_rehash(&app, &store, Some(&same), Some("sha256"), None, false));
        assert!(e.contains("is the source store"), "{}: {e}", same.display());
    }
    assert_eq!(tree(&store), files);
}

/// A copy into a new path whose parent directories are not there: the open
/// of the copy makes them, and the copy is done and opens.
#[test]
fn a_copy_into_a_path_with_a_missing_parent_is_made() {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let dst = dir.path().join("a").join("b").join("copy");
    rehash_report_with(&app, &args(&store, &dst, "sha256", false), &mut |_| {}).unwrap();
    assert!(is_done(&dst), "the copy is done");
    assert_eq!(slicefs_cli::open::open_read_only(&app, &dst).unwrap().hasher().name(), "sha256");
    assert_eq!(live_tags(&dst), BTreeSet::from([0x12]), "every live id has the SHA-256 tag");
}

/// A path that exists and is not a copy of this source is refused and not
/// touched: a directory with a file, a real store, and the copy of another
/// source.
#[test]
fn refuse_a_new_store_that_is_not_a_copy_of_the_source() {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let part = "exists and is not a copy of";

    std::fs::create_dir_all(&dst).unwrap();
    std::fs::write(dst.join("keep.txt"), b"mine").unwrap();
    let files = tree(&dst);
    let e = err_text(run_rehash(&app, &store, Some(&dst), Some("sha256"), None, false));
    assert!(e.contains(part), "{e}");
    assert_eq!(tree(&dst), files, "the directory is not touched");
    std::fs::remove_dir_all(&dst).unwrap();

    // A real store of its own.
    let other = seeded_small();
    let other_store = other.path().join("store");
    let files = tree(&other_store);
    let e = err_text(run_rehash(&app, &store, Some(&other_store), Some("sha256"), None, false));
    assert!(e.contains(part), "{e}");
    assert_eq!(tree(&other_store), files);

    // The done copy of another source (another node ID).
    let copied = copy(&other_store, "sha256");
    let files = tree(&copied);
    let e = err_text(run_rehash(&app, &store, Some(&copied), Some("sha256"), None, false));
    assert!(e.contains(part), "{e}");
    assert_eq!(tree(&copied), files);
}

/// D-22: the dry-run writes no file and reports an estimate.
#[test]
fn dry_run_changes_nothing_and_reports_an_estimate() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let files = tree(&store);
    let report = rehash(&store, "sha256", true);
    assert_eq!(tree(&store), files, "the dry-run changes no file");
    assert!(!copy_path(&store).exists());
    assert!(!store.join(REHASH_TMP_DIR).exists());
    assert!(!marker(&store).contains(HASH_SHA256_FLAG), "no flag");
    assert!(report.starts_with("Rehash to sha256, chunk profile 4/8/32 KiB (dry run, nothing written)"), "{report}");
    assert!(number_after(&report, "Objects of another hash: ") > 0, "{report}");
    assert!(report.contains("estimate"), "{report}");
}

/// The values and bytes of the read line of a report (`Read: ` in a real
/// run, `Read and verified: ` in a dry-run).
fn read_counts(report: &str) -> (u64, u64) {
    let line = report.lines().find(|l| l.starts_with("Read")).unwrap_or_else(|| panic!("no read line in:\n{report}"));
    let n: Vec<u64> = line.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect();
    (n[0], n[1])
}

/// WR-02: with many values and one content in several files, the dry-run
/// reads and counts each value once, as the real run does.
#[test]
fn dry_run_counts_equal_the_real_run() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    for i in 0..300u64 {
        std::fs::write(src.join(format!("f{i}")), data(100 + i, 600)).unwrap();
    }
    for i in 0..4 {
        std::fs::write(src.join(format!("same{i}")), data(99, 40 << 10)).unwrap();
    }
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, None, None).unwrap();
    let dry = read_counts(&rehash(&store, "sha256", true));
    let real = read_counts(&rehash(&store, "sha256", false));
    assert_eq!(dry, real);
}

/// D-22: a dry-run on a source with write-log records changes nothing: it
/// names the branch and its count of requests, the log stays, and no copy is
/// made. A real run then replays them.
#[test]
fn dry_run_with_log_records_changes_nothing() {
    let dir = store_with_log_records();
    let store = dir.path().join("store");
    let pending = scan_store(&store).log.pending;
    let files = tree(&store);
    let report = rehash(&store, "sha256", true);
    assert!(report.contains(&format!("has {pending} request(s) that no commit has: a real run replays them and commits first")), "{report}");
    assert_eq!(tree(&store), files, "the dry-run changes no file");
    assert!(!copy_path(&store).exists());
    assert_eq!(scan_store(&store).log.pending, pending, "the log stays");
    let dst = copy(&store, "sha256");
    assert_eq!(ref_file_bytes(&dst, &host_ref(&dst), "logged.bin"), logged_bytes());
}

/// D-21: the report of a real run.
#[test]
fn report_has_the_counts() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let report = rehash(&store, "sha256", false);
    for prefix in ["Rehash to sha256, chunk profile 4/8/32 KiB:", "Read:", "Written:", "The source store was not changed.", "store disk usage: source"] {
        assert!(report.lines().any(|l| l.starts_with(prefix)), "no {prefix:?} line in:\n{report}");
    }
}

/// D-21: a progress line at each step, in order.
#[test]
fn progress_lines_come_at_each_step() {
    let app = common::app(None);
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let mut lines = Vec::new();
    let args = RehashArgs { progress_every: Duration::ZERO, ..args(&store, &dst, "sha256", false) };
    rehash_report_with(&app, &args, &mut |l| lines.push(l.to_string())).unwrap();
    let at = |part: &str| lines.iter().position(|l| l.contains(part)).unwrap_or_else(|| panic!("no {part:?} line in {lines:#?}"));
    at("copy: root 1 of 1");
    let order = [at("checks passed"), at("header of the new store"), at("copy: "), at("rehash: synced"), at("rehash: switch"), at("rehash: refs: "), at("rehash: copy done")];
    assert!(order.is_sorted(), "{order:?} {lines:#?}");
}

/// R-08: the same command on a copy that is done does nothing: the copy may
/// have been mounted and written since.
#[test]
fn a_second_run_on_a_done_copy_changes_nothing() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy(&store, "sha256");
    let files = tree(&dst);
    let report = rehash(&store, "sha256", false);
    assert!(report.contains("is done already") && report.contains("not changed"), "{report}");
    assert_eq!(tree(&dst), files, "the done copy is as it was");
    // A mount writes the copy; the same command still leaves it alone.
    let fs = open_fs(&dst);
    write_file(&fs, 1, "later.bin", &data(77, 10 << 10));
    close_fs(fs);
    let files = tree(&dst);
    rehash(&store, "sha256", false);
    assert_eq!(tree(&dst), files);
}

/// Write `bytes` at `off` into the existing file `name` of `parent`: a
/// spliced file, whose old chunks around the range stay.
fn overwrite(fs: &SliceFsFilesystem, parent: u64, name: &str, off: u64, bytes: &[u8]) {
    let (ino, _) = fs.test_lookup(parent, name).unwrap();
    let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    fs.test_write(fh, off, bytes).unwrap();
    fs.test_release(ino, fh).unwrap();
}
/// A store at `<dir>/store` with write hash `hash` and chunk profile
/// `profile`. Seeded: a 400 KiB random file, a 10-byte file, an empty file,
/// a 3 MiB sparse file with 64 KiB of data at 1 MiB, and a subdirectory with
/// two files of equal content. Then by mounts: an xattr, a spliced edit of
/// the 400 KiB file and a new file; a new file and an edit; one more edit.
fn rich_store(hash: Option<&str>, profile: Option<ChunkProfile>) -> TempDir {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("big.bin"), data(11, 400 << 10)).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    std::fs::write(src.join("empty"), b"").unwrap();
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = std::fs::File::create(src.join("sparse.bin")).unwrap();
        f.set_len(3 << 20).unwrap();
        f.seek(SeekFrom::Start(1 << 20)).unwrap();
        f.write_all(&data(12, 64 << 10)).unwrap();
    }
    std::fs::write(src.join("sub/a.bin"), data(13, 30 << 10)).unwrap();
    std::fs::write(src.join("sub/b.bin"), data(13, 30 << 10)).unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, hash, profile).unwrap();

    let fs = open_fs(&store);
    let (big, _) = fs.test_lookup(1, "big.bin").unwrap();
    fs.test_setxattr(big, "user.note", b"rehash keeps me").unwrap();
    overwrite(&fs, 1, "big.bin", 150 << 10, &data(14, 8 << 10));
    write_file(&fs, 1, "new1.bin", &data(15, 40 << 10));
    close_fs(fs);

    let fs = open_fs(&store);
    write_file(&fs, 1, "new2.bin", &data(16, 20 << 10));
    overwrite(&fs, 1, "small.txt", 0, b"TEN");
    close_fs(fs);

    let fs = open_fs(&store);
    overwrite(&fs, 1, "big.bin", 300 << 10, &data(17, 4 << 10));
    close_fs(fs);
    dir
}

/// The dumps of the current tree.
#[derive(Debug, PartialEq)]
struct Recorded {
    dumps: Vec<BTreeMap<String, String>>,
}

fn record(store: &Path) -> Recorded {
    let dumps = loader_roots(store).iter().map(|r| dump_root(store, r)).collect();
    Recorded { dumps }
}

/// The user-visible files are as recorded, independently of advisory index
/// diagnostics.
fn same_files(before: &Recorded, store: &Path) {
    let now = record(store);
    assert_eq!(now.dumps.len(), before.dumps.len());
    for (i, (a, b)) in before.dumps.iter().zip(&now.dumps).enumerate() {
        assert!(a == b, "root {i}: {:#?}", common::first_differences(a, b, 5));
    }
}

/// The files are as recorded, and scrub passes.
fn same_store(before: &Recorded, store: &Path) {
    same_files(before, store);
    let app = common::app(None);
    slicefs_cli::scrub::run_scrub(&app, store, false).unwrap();
}

/// D-05, HASH-02: the key of each file content of each root is the key of
/// a fresh write of its bytes in the store opened as a mount opens it (the
/// write hash and the chunk profile of the header).
fn assert_fresh_write_keys(store: &Path) {
    let app = common::app(None);
    let keys: BTreeSet<ObjectKey> = {
        let mut io = slicefs_cli::open::store_io_read_only(&app, store).unwrap();
        loader_roots(store).iter().flat_map(|r| content_keys(&mut io, r).unwrap()).filter(|k| *k != ObjectKey::ZERO).collect()
    };
    assert!(keys.len() > 3, "{} keys", keys.len());
    let cs = slicefs_cli::open::open(&app, store).unwrap();
    for k in &keys {
        let bytes = content::get_all(&cs, k).unwrap();
        assert_eq!(content::put_all(&cs, &bytes).unwrap(), *k, "a fresh write of {} bytes", bytes.len());
    }
    cs.close().unwrap();
}

/// Copy `store` to `copy_path(store)` with the hash `to` (tag `tag`), then
/// check the copy: every live object has the tag; files and scrub are as
/// before; the keys are fresh-write keys; the source did not change. Returns
/// the copy.
fn rehash_and_check(store: &Path, to: &str, tag: u8) -> PathBuf {
    let before = record(store);
    let files = tree(store);
    let report = rehash(store, to, false);
    let dst = copy_path(store);
    assert_eq!(tree(store), files, "the source is not changed");
    assert_eq!(live_tags(&dst), BTreeSet::from([tag]), "{report}");
    same_store(&before, &dst);
    assert_fresh_write_keys(&dst);
    assert!(marker(&dst).contains(&format!("hash {to}\n")), "{}", marker(&dst));
    assert!(!dst.join(REHASH_TMP_DIR).exists());
    dst
}

/// HASH-06: BLAKE3-256 to SHA-256 and back. The flag of SHA-256 is in the
/// SHA-256 copy only: the copy that goes back has no SHA-256 object.
#[test]
fn round_trip_blake3_to_sha256_and_back() {
    let dir = rich_store(None, None);
    let store = dir.path().join("store");
    assert_eq!(live_tags(&store), BTreeSet::from([0x1e]));
    let sha = rehash_and_check(&store, "sha256", 0x12);
    let flag = format!("incompat {HASH_SHA256_FLAG} {HASH_SHA256_RELEASE}\n");
    assert!(marker(&sha).contains(&flag), "{}", marker(&sha));
    let back = rehash_and_check(&sha, "blake3-256", 0x1e);
    assert!(!marker(&back).contains(HASH_SHA256_FLAG), "{}", marker(&back));
}

/// HASH-06: SHA-256 to BLAKE3-256 and back.
#[test]
fn round_trip_sha256_to_blake3_and_back() {
    let dir = rich_store(Some("sha256"), None);
    let store = dir.path().join("store");
    assert_eq!(live_tags(&store), BTreeSet::from([0x12]));
    let blake = rehash_and_check(&store, "blake3-256", 0x1e);
    rehash_and_check(&blake, "sha256", 0x12);
}

/// The second hash of the tests (`test-hasher` feature, tag 0xf0).
const TEST_HASH: &str = "test-keyed-blake3";

/// HASH-02, D-05: with the 16/64/256 KiB profile, the copied keys are the
/// keys of fresh writes under that profile, and the copy keeps the profile.
#[test]
fn round_trip_large_profile_keys_equal_fresh_writes() {
    let app = common::app(None);
    let large = ChunkProfile::new(16384, 65536, 262144).unwrap();
    let dir = rich_store(None, Some(large));
    let store = dir.path().join("store");
    assert_eq!(slicefs_cli::open::open_read_only(&app, &store).unwrap().profile(), large);
    let dst = rehash_and_check(&store, "sha256", 0x12);
    assert_eq!(slicefs_cli::open::open_read_only(&app, &dst).unwrap().profile(), large, "the copy keeps the profile of the source");
}

/// The size of the largest object of the live tree of `store`.
fn max_object_len(store: &Path) -> usize {
    let app = common::app(None);
    let cs = slicefs_cli::open::open_read_only(&app, store).unwrap();
    live_ids(store).iter().map(|id| cs.read(id).unwrap().len()).max().unwrap()
}

/// A copy with another chunk profile cuts the bytes again: with 64/256/1024
/// KiB the chunks of a big file are larger than the 32 KiB maximum of the
/// default profile; the files are the same, the keys are the keys of fresh
/// writes under the new profile, and the hash stays.
#[test]
fn a_copy_with_another_profile_rechunks() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), data(61, 8 << 20)).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    std::fs::write(src.join("mid.bin"), data(62, 300 << 10)).unwrap();
    std::fs::write(src.join("mid2.bin"), data(63, 200 << 10)).unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, None, None).unwrap();
    assert!(max_object_len(&store) <= 32 << 10, "the default profile cuts at 32 KiB");
    let before = record(&store);
    let files = tree(&store);
    let big = ChunkProfile::new(64 << 10, 256 << 10, 1 << 20).unwrap();
    let dst = copy_path(&store);
    let a = RehashArgs { profile: Some(big), ..RehashArgs::new(&store, Some(&dst), None, false) };
    let report = rehash_report_with(&app, &a, &mut |_| {}).unwrap();
    assert!(report.contains("chunk profile 64/256/1024 KiB"), "{report}");
    assert_eq!(tree(&store), files, "the source is not changed");
    assert_eq!(slicefs_cli::open::open_read_only(&app, &dst).unwrap().profile(), big);
    assert!(marker(&dst).contains(&format!("chunks {} {} {}\n", 64 << 10, 256 << 10, 1 << 20)), "{}", marker(&dst));
    assert!(max_object_len(&dst) > 32 << 10, "the chunks follow the new profile");
    assert!(marker(&dst).contains("hash blake3-256\n"), "the hash stays: {}", marker(&dst));
    same_store(&before, &dst);
    assert_fresh_write_keys(&dst);
}

/// A copy to the biggest profile (owner order 2026-12-04): with 1/4/16 MiB the
/// chunks of a 40 MiB file are larger than 1 MiB, the destination reads the
/// same bytes, the keys are the keys of fresh writes under the new profile,
/// and the source and the hash stay.
#[test]
fn a_copy_to_a_16mib_profile_rechunks() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), data(71, 40 << 20)).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    std::fs::write(src.join("mid.bin"), data(72, 3 << 20)).unwrap();
    std::fs::write(src.join("mid2.bin"), data(73, 2 << 20)).unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, None, None).unwrap();
    let before = record(&store);
    let files = tree(&store);
    let huge = ChunkProfile::new(1 << 20, 4 << 20, 16 << 20).unwrap();
    let dst = copy_path(&store);
    let a = RehashArgs { profile: Some(huge), ..RehashArgs::new(&store, Some(&dst), None, false) };
    let report = rehash_report_with(&app, &a, &mut |_| {}).unwrap();
    assert!(report.contains("chunk profile 1024/4096/16384 KiB"), "{report}");
    assert_eq!(tree(&store), files, "the source is not changed");
    assert_eq!(slicefs_cli::open::open_read_only(&app, &dst).unwrap().profile(), huge);
    assert!(marker(&dst).contains(&format!("chunks {} {} {}\n", 1 << 20, 4 << 20, 16 << 20)), "{}", marker(&dst));
    assert!(max_object_len(&dst) > 1 << 20, "a 40 MiB file has chunks above 1 MiB");
    assert!(marker(&dst).contains("hash blake3-256\n"), "the hash stays: {}", marker(&dst));
    same_store(&before, &dst);
    assert_fresh_write_keys(&dst);
}

/// Every step that a hook can stop a run after, in the order of the run.
const ALL_STEPS: [Step; 7] = [Step::Checked, Step::Created, Step::Copied, Step::Synced, Step::Switched, Step::Refs, Step::Done];

/// A run to SHA-256 that a hook stops; the error text.
fn stopped_run(store: &Path, stop_after: Option<Step>) -> String {
    let app = common::app(None);
    let dst = copy_path(store);
    let a = RehashArgs { stop_after, ..args(store, &dst, "sha256", false) };
    err_text(rehash_report_with(&app, &a, &mut |_| {}))
}

/// After the rerun: one tag, the same files, the header line and the flag,
/// the done marker, no temp files.
fn assert_finished(dst: &Path, before: &Recorded) {
    assert_eq!(live_tags(dst), BTreeSet::from([0x12]));
    same_store(before, dst);
    let m = marker(dst);
    assert!(m.contains("hash sha256\n") && m.contains(&format!("incompat {HASH_SHA256_FLAG} ")), "{m}");
    assert!(m.contains("rehash-of "), "{m}");
    assert!(is_done(dst));
    assert!(!dst.join(REHASH_TMP_DIR).exists());
}

/// HASH-04, D-06, D-18, T-41-58: after a crash at each step the copy is not
/// done and every open of it is refused (before the first write there is no
/// copy; after the last one it is done); the source is never changed; the
/// same command again finishes the job.
#[test]
fn crash_after_each_step_then_rerun() {
    for step in ALL_STEPS {
        let dir = seeded_store();
        let store = dir.path().join("store");
        let dst = copy_path(&store);
        let before = record(&store);
        let files = tree(&store);
        let e = stopped_run(&store, Some(step));
        assert!(e.contains("test hook"), "{step:?}: {e}");
        assert_eq!(tree(&store), files, "{step:?}: the source is not changed");
        match step {
            Step::Checked => assert!(!dst.exists(), "nothing is written before the first step"),
            Step::Done => assert!(is_done(&dst)),
            _ => {
                let m = marker(&dst);
                assert!(m.contains("hash sha256\n") && m.contains("rehash-of "), "{step:?}: {m}");
                assert_refused_at_open(&dst);
            }
        }
        let report = rehash(&store, "sha256", false);
        assert_eq!(report.contains("is done already"), step == Step::Done, "{step:?}: {report}");
        assert_finished(&dst, &before);
        assert_eq!(tree(&store), files, "{step:?}: the source is not changed");
    }
}

/// D-16, D-18: a crash inside the copy leaves `rehash-tmp` and a copy that is
/// not done; a rerun finishes.
#[test]
fn crash_inside_the_copy_then_rerun() {
    let app = common::app(None);
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let before = record(&store);
    let files = tree(&store);
    let a = RehashArgs { stop_after_values: Some(3), ..args(&store, &dst, "sha256", false) };
    let e = err_text(rehash_report_with(&app, &a, &mut |_| {}));
    assert!(e.contains("stopped after 3 rewritten values") && e.contains("run the same slicefs rehash command again"), "{e}");
    assert!(dst.join(REHASH_TMP_DIR).exists());
    assert_refused_at_open(&dst);
    assert_eq!(tree(&store), files);
    rehash(&store, "sha256", false);
    assert_finished(&dst, &before);
}

/// R-06: a head commit that a crash left on the branch of the copy before the
/// marker is replaced by the commit of the rerun (IN-02): the copy is refused
/// until the marker, and then it has one head.
#[test]
fn crash_after_the_switch_then_rerun_keeps_one_head() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let before = record(&store);
    stopped_run(&store, Some(Step::Switched));
    assert!(dst.join("branch").join(common::branch()).is_file(), "the commit of the switch is on the branch");
    assert_refused_at_open(&dst);
    rehash(&store, "sha256", false);
    assert_finished(&dst, &before);
    assert!(scan_store(&dst).head.is_some(), "the head is there after the rerun");
}

/// Two runs of rehash into one `<dst>`: the second finds the branch lease of
/// the first and stops with `BranchBusy`, before it touches the temp files of
/// the first run. After the first run ends, the second one goes on.
#[test]
fn a_second_run_into_the_same_copy_is_refused_and_leaves_the_first_alone() {
    let app = common::app(None);
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    stopped_run(&store, Some(Step::Created));
    let (cs, log) = slicefs_cli::open::open_copy_target(&app, &dst, &common::branch(), None).unwrap();
    let tmp = dst.join(REHASH_TMP_DIR);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("running"), b"x").unwrap();
    let e = err_text(run_rehash(&app, &store, Some(&dst), Some("sha256"), None, false));
    assert!(e.contains("held by a live writer"), "{e}");
    assert!(tmp.join("running").exists(), "the second run did not remove the temp files of the first");
    drop((cs, log));
    rehash(&store, "sha256", false);
    assert!(is_done(&dst), "the run goes on after the first one ended");
}

/// An unfinished copy is finished only with the same options: another hash
/// or profile is refused, and nothing in it changes.
#[test]
fn an_unfinished_copy_with_other_options_is_refused() {
    let app = common::app(None);
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    stopped_run(&store, Some(Step::Created));
    let files = tree(&dst);
    let part = "unfinished copy with another hash or chunk profile";
    let e = err_text(run_rehash(&app, &store, Some(&dst), Some(TEST_HASH), None, false));
    assert!(e.contains(part), "{e}");
    let big = ChunkProfile::new(64 << 10, 256 << 10, 1 << 20).unwrap();
    let e = err_text(run_rehash(&app, &store, Some(&dst), Some("sha256"), Some(big), false));
    assert!(e.contains(part), "{e}");
    assert_eq!(tree(&dst), files);
}

/// The verify error of a direct read of `id`, which must be `Corrupt`.
fn corrupt_cause(store: &Path, id: &ObjectId) -> String {
    let app = common::app(None);
    let cs = slicefs_cli::open::open_read_only(&app, store).unwrap();
    match cs.read(id) {
        Err(e @ chunk_store::Error::Corrupt(_)) => e.to_string(),
        other => panic!("a read of the damaged object gives {other:?}, not Corrupt"),
    }
}

/// D-15, HASH-04, T-41-58: a damaged object in the source stops the copy
/// with the node kind and the verify error of that object. The copy is not
/// done (every open of it is refused) and the source is not written; the
/// dry-run stops with the same error. When the object is as it was, the same
/// command finishes the copy.
#[test]
fn a_read_error_in_the_source_fails_and_leaves_dst_not_done() {
    let app = common::app(None);
    use chunk_store::ObjectHasher;
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let bytes = data(31, 256 << 10);
    std::fs::write(src.join("data"), &bytes).unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, None, None).unwrap();
    let before = record(&store);

    // The largest chunk, in the pack file that has it.
    let r = chunk_store::chunk_ranges(&bytes).into_iter().max_by_key(|r| r.len()).unwrap();
    assert!(r.len() >= 4096, "{r:?}");
    let id = chunk_store::Blake3_256.id(&bytes[r]);
    let (pack, good) = common::damage_object(&store, &id);
    let cause = corrupt_cause(&store, &id);
    assert!(cause.starts_with("damaged data:"), "{cause}");
    let has_cause = |e: &str| e.contains(&cause);

    let files = tree(&store);
    let dst = copy_path(&store);
    let e = refused(&store, "sha256", false);
    assert!(e.contains("rehash stopped before the switch") && e.contains("file content") && has_cause(&e), "{e}");
    assert!(e.contains("is not done") && e.contains("run the same slicefs rehash command again"), "{e}");
    assert!(!dst.join(REHASH_TMP_DIR).exists(), "the error removes rehash-tmp");
    assert_refused_at_open(&dst);
    assert_eq!(tree(&store), files, "the source is not written");
    assert_eq!(corrupt_cause(&store, &id), cause, "the run did not repair or drop the object");

    let e = refused(&store, "sha256", true);
    assert!(e.contains("file content") && has_cause(&e), "{e}");
    assert_eq!(tree(&store), files);

    std::fs::write(&pack, &good).unwrap();
    rehash(&store, "sha256", false);
    assert_finished(&dst, &before);
}

/// A ref that names the head commit names the new head commit after a copy,
/// with its ID, its name and its kind (REG-02).
#[test]
fn a_rehash_moves_a_ref_to_the_new_head_commit() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(1, 50 << 10)).unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, None, None).unwrap();

    // A tag on the head commit.
    let head = scan_store(&store).head.unwrap();
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let host = refs.resolve(&common::branch(), |_| true).unwrap();
    let tag = refs.clone_ref(&host, RefKind::Tag, Some("v1"), fresh(1_700_000_000_000, 3)).unwrap();
    drop(refs);
    assert_eq!(tag.commit_key(), head.commit);

    let dst = copy(&store, "sha256");
    let new_head = scan_store(&dst).head.unwrap();
    assert_ne!(new_head.commit, head.commit);
    let after = kept(&dst);
    assert_eq!(after.len(), 2, "the branch and the tag");
    let moved = after.iter().find(|e| e.id == tag.id).expect("the tag is in the copy");
    assert_eq!((moved.kind, moved.engine_name.as_str(), &moved.props), (RefKind::Tag, "v1", &tag.props));
    assert_eq!(moved.commit_key(), new_head.commit, "the tag names the new head commit");
}

/// GC-01, CMT-03: the head commit of the copy has the head root as its
/// tree, it carries the node of the header, and a mount passes the head
/// check. Its parent (the seed commit) is not live: no ref names it, so it
/// keeps its old hash, is not in the copy, reads as pruned, and is no scrub
/// finding.
#[test]
fn a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it() {
    let app = common::app(None);
    use metadata::commit::read_commit;
    use metadata::store_io::NodeReader;

    let dir = seeded_store();
    let store = dir.path().join("store");
    let old = scan_store(&store).head.unwrap();
    let old_parents = commit_of(&store, &old.commit).parents;
    assert_eq!(old_parents.len(), 1, "the mount commit follows the seed commit");
    let dst = copy(&store, "sha256");
    let head = scan_store(&dst).head.unwrap();
    assert_ne!(head.commit, old.commit);

    let io = slicefs_cli::open::store_io_read_only(&app, &dst).unwrap();
    let mut reader = NodeReader(Arc::clone(io.store()));
    let commit = read_commit(&mut reader, &head.commit).expect("the head commit is in the copy");
    assert_eq!(commit.tree, head.root);
    assert_eq!(commit.node, node(&dst));
    assert_eq!(commit.parents, old_parents, "a parent that is not live keeps its old hash");
    assert!(read_commit(&mut reader, &old_parents[0]).is_err(), "the parent is not in the copy");
    drop(reader);
    drop(io);
    let report = slicefs_cli::scrub::scrub(&app, &dst, false).unwrap();
    assert!(report.is_clean(), "a pruned parent is no scrub finding: {:?}", report.errors);

    let (_meta, _io, _locks) = slicefs_cli::mount::load_store(&app, &dst, WalConfig::PerOp, None).expect("mount passes the head check");
}

/// The ID and the time of a ref that a test makes: the same text gives the
/// same ID.
fn fresh(ms: u64, n: u8) -> Fresh {
    Fresh { ms, rand: [n; 10] }
}

/// The ID of the tag of `seeded_with_tag`.
fn v1_id() -> RefId {
    RefId::new_v7(1_700_000_000_000, [5; 10])
}

/// A BLAKE3-256 store: the seed, a tag `v1` on the seed commit, then a mount
/// that drops `big.bin` and adds `new.bin`. The branch of this host and the tag
/// name two different trees.
fn seeded_with_tag() -> TempDir {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), data(1, 300 << 10)).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    std::fs::write(src.join("empty"), b"").unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, None, None).unwrap();
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let host = refs.resolve(&common::branch(), |_| true).unwrap();
    refs.clone_ref(&host, RefKind::Tag, Some("v1"), fresh(1_700_000_000_000, 5)).unwrap();
    drop(refs);
    let fs = open_fs(&store);
    fs.simulate_unlink(1, "big.bin").unwrap();
    write_file(&fs, 1, "new.bin", &data(5, 100 << 10));
    close_fs(fs);
    dir
}

/// The paths below `pack/` and `snap/` of the store tree `root` (relative to
/// the store).
fn object_names(root: &Path) -> BTreeSet<String> {
    tree(root).into_keys().filter(|k| (k.starts_with("pack/") || k.starts_with("snap/")) && !k.ends_with('/')).collect()
}

/// D-06: `slicefs rehash` copies a snapshot tag as a snapshot tag. A SHA-256
/// store with a small file has a tag (`RefMap::tag`: a snapshot object), a pin
/// and a second branch. In the BLAKE3-256 copy the tag has a new snapshot
/// object whose key has the BLAKE3 tag byte; the pin and the branch have
/// none; no `pack/` or `snap/` name of the source is in the copy; the small
/// file reads back through the tag.
#[test]
fn rehash_writes_new_snapshot_objects() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, Some("sha256"), None).unwrap();
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let host = refs.resolve(&common::branch(), |_| true).unwrap();
    let tag = refs.tag(Some("snap1"), host.commit_key(), &host, fresh(1_700_000_000_000, 7)).unwrap();
    let pin = refs.pin(host.commit_key(), &host, Some("p1"), None, fresh(1_700_000_000_001, 8)).unwrap();
    let branch = refs.clone_ref(&host, RefKind::Branch, Some("b2"), fresh(1_700_000_000_002, 9)).unwrap();
    drop(refs);
    let old_snap = kept(&store).into_iter().find(|i| i.id == tag.id).unwrap().head.snap.expect("the source tag has a snapshot object");
    assert_eq!(old_snap.key.0[0], 0x12, "the source object has the SHA-256 tag byte");
    let old_files = ref_files(&store, &kept(&store).into_iter().find(|i| i.id == tag.id).unwrap());
    assert!(old_files.contains_key("/small.txt"), "{old_files:?}");
    let old_names = object_names(&store);
    assert!(old_names.iter().any(|n| n.starts_with("snap/")), "the source has a snapshot object: {old_names:?}");

    let dst = copy(&store, "blake3-256");
    let copied = kept(&dst);
    let by_id = |id: RefId| copied.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("the copy has the ref {id}"));
    let new_snap = by_id(tag.id).head.snap.expect("the copied tag has a snapshot object");
    assert_eq!(new_snap.key.0[0], 0x1e, "the new object has the BLAKE3 tag byte");
    assert_ne!(new_snap, old_snap);
    assert_eq!(by_id(pin.id).head.snap, None, "a copied pin has no snapshot object");
    assert_eq!(by_id(branch.id).head.snap, None, "a copied branch has no snapshot object");
    let new_names = object_names(&dst);
    assert!(new_names.iter().any(|n| n.starts_with("snap/") && n.ends_with(&new_snap.to_string())), "the object is in snap/: {new_names:?}");
    let shared: Vec<&String> = old_names.intersection(&new_names).collect();
    assert!(shared.is_empty(), "the copy keeps no name of the source: {shared:?}");
    assert_eq!(ref_files(&dst, by_id(tag.id)), old_files, "the small file reads back through the tag");
}

/// One kept ref of a store as a test compares it: the ref, its commit, and the
/// files that the ref reads through its own engine commit.
struct RefDump {
    info: RefInfo,
    commit: metadata::commit::Commit,
    files: BTreeMap<String, String>,
}

/// The files of the tree of `info`, read through the engine commit of the ref
/// (`RefMap::open_front`): only the packs that the ref itself names are read, so
/// a ref that did not take the packs of its objects fails here.
fn ref_files(store: &Path, info: &RefInfo) -> BTreeMap<String, String> {
    let app = common::app(None);
    let refs = slicefs_cli::open::ref_map(&app, store).unwrap();
    let cs = refs.open_front(info).unwrap();
    let commit = metadata::commit::read_commit(&mut metadata::store_io::NodeReader(Arc::clone(&cs)), &info.commit_key()).unwrap();
    let io = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(&cs))));
    let meta = DictMetadataStore::load_from_root(io.clone(), &commit.tree).unwrap();
    let files = common::dump(&SliceFsFilesystem::new(meta, io, None));
    cs.close().unwrap();
    files
}

/// Each kept ref of the store by ID.
fn ref_dumps(store: &Path) -> BTreeMap<RefId, RefDump> {
    kept(store)
        .into_iter()
        .map(|info| {
            let commit = commit_of(store, &info.commit_key());
            let files = ref_files(store, &info);
            (info.id, RefDump { info, commit, files })
        })
        .collect()
}

/// The commit of each kept ref of the store.
fn ref_targets(store: &Path) -> BTreeMap<RefId, ObjectKey> {
    kept(store).iter().map(|e| (e.id, e.commit_key())).collect()
}

/// The ref `new` (in a copy) is the ref `old` (in its source): the same ID,
/// kind, engine name and properties, the same files, and a commit with the same
/// time, node and message.
fn assert_same_ref(id: &RefId, old: &RefDump, new: &RefDump) {
    assert_eq!((new.info.kind, &new.info.engine_name), (old.info.kind, &old.info.engine_name), "ref {id}");
    assert_eq!(new.info.props, old.info.props, "ref {id} keeps its properties");
    assert_eq!(new.info.damaged, None, "ref {id}");
    assert_eq!(new.files, old.files, "ref {id} reads the same files");
    assert_eq!((new.commit.time, new.commit.node, &new.commit.message), (old.commit.time, old.commit.node, &old.commit.message), "ref {id}");
}

/// GC-01, CMT-03: a copy has the tree and the commit of every ref; the tag
/// keeps its files, each commit keeps time, node and message. The parent of
/// the commit of the branch is the commit of the tag, a live commit: the new
/// commit of the branch names the new commit of the tag (parents first).
#[test]
fn a_store_with_a_tag_copies_every_ref_to_sha256() {
    let app = common::app(None);
    let dir = seeded_with_tag();
    let store = dir.path().join("store");
    assert_eq!(all_tags(&store), BTreeSet::from([0x1e]));
    let before = ref_dumps(&store);
    assert_eq!(before.len(), 2, "the branch of this host and the tag");
    let trees: BTreeSet<_> = before.values().map(|d| d.commit.tree).collect();
    assert_eq!(trees.len(), 2, "two different trees");
    let dumps: Vec<Vec<String>> = before.values().map(|d| d.files.keys().cloned().collect()).collect();
    assert!(dumps.iter().any(|d| d.contains(&"/big.bin".to_owned())), "the tag holds big.bin");
    assert!(dumps.iter().any(|d| d.contains(&"/new.bin".to_owned())), "the branch holds new.bin");

    let files = tree(&store);
    let dry = rehash(&store, "sha256", true);
    assert!(dry.contains("2 roots (2 refs)"), "the dry run counts the tree of every ref:\n{dry}");
    assert_eq!(tree(&store), files, "the dry run changes no file");

    let report = rehash(&store, "sha256", false);
    let dst = copy_path(&store);
    assert!(report.contains("2 roots (2 refs)"), "{report}");
    assert_eq!(tree(&store), files, "the source is not changed");
    assert_eq!(all_tags(&dst), BTreeSet::from([0x12]), "every live object has the target hash");
    let after = ref_dumps(&dst);
    assert_eq!(after.keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>(), "every ref is still there");
    for (id, old) in &before {
        assert_same_ref(id, old, &after[id]);
        assert_ne!(after[id].commit.tree, old.commit.tree);
    }
    // The tag is on the seed commit (no parents); the commit of the branch has
    // the seed commit as its one parent. In the copy, its parent is the new
    // commit of the tag: it reads, and its tree is the new tree of the tag.
    let tag = v1_id();
    let main = *before.keys().find(|id| **id != tag).unwrap();
    let targets = ref_targets(&dst);
    assert_eq!(before[&main].commit.parents.len(), 1);
    assert_eq!(after[&tag].commit.parents, Vec::<ObjectKey>::new(), "the commit of the tag keeps its parents (none)");
    assert_eq!(after[&main].commit.parents, vec![targets[&tag]], "the branch names the new commit of the tag");
    let parent = commit_of(&dst, &after[&main].commit.parents[0]);
    assert_eq!(parent.tree, after[&tag].commit.tree);
    let report = slicefs_cli::scrub::scrub(&app, &dst, false).unwrap();
    assert!(report.is_clean(), "{:?}", report.errors);
    drop(slicefs_cli::mount::load_store(&app, &dst, WalConfig::PerOp, None).expect("a mount accepts the store"));

    // A second run finds a done copy and moves no ref.
    let again = rehash(&store, "sha256", false);
    assert!(again.contains("is done already"), "{again}");
    assert_eq!(ref_targets(&dst), targets, "a second run moves no ref");
}

/// T-31-28: a ref whose commit is damaged refuses the run before any write.
#[test]
fn rehash_refuses_a_ref_whose_commit_is_damaged() {
    let dir = seeded_with_tag();
    let store = dir.path().join("store");
    let tag = kept(&store).into_iter().find(|e| e.id == v1_id()).unwrap();
    assert_ne!(tag.commit_key(), scan_store(&store).head.unwrap().commit, "the tag is not the head");
    common::damage_object(&store, &content::to_id(&tag.commit_key()));

    let id = tag.id.to_string();
    assert_refused_and_unchanged(&store, &["rehash refused", &id], || refused(&store, "sha256", false));
    assert_refused_and_unchanged(&store, &["rehash refused", &id], || refused(&store, "sha256", true));
}

/// The refs of the chain fixture, by ID.
struct Chain {
    main: RefId,
    v1: RefId,
    v2: RefId,
    p1: RefId,
}

/// A BLAKE3-256 store with a chain of three commits: the seed (C0) with the
/// tag `v1`, a write and a commit (C1) with the tag `v2` and the pin `p1`,
/// a write and a commit (C2, the branch of this host). The IDs of the tags put
/// the branch before `v2` and `v2` before `v1` in the listing, so a rewrite in
/// listing order sees each child before its parent.
fn chain_store() -> (TempDir, Chain) {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(41, 60 << 10)).unwrap();
    std::fs::write(src.join("a.txt"), b"first").unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, None, None).unwrap();
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let host = refs.resolve(&common::branch(), |_| true).unwrap();
    // UUIDv7 IDs with a time after the seed's: they sort after the branch; v2
    // sorts before v1.
    let v1 = refs.clone_ref(&host, RefKind::Tag, Some("v1"), fresh(0xFFFF_FFFF_FFFF, 1)).unwrap().id;
    let fs = open_fs(&store);
    write_file(&fs, 1, "b.bin", &data(42, 50 << 10));
    fs.meta().commit().unwrap();
    let c1 = fs.meta().head_commit().unwrap();
    let host = refs.resolve(&common::branch(), |_| true).unwrap();
    assert_eq!(host.commit_key(), c1, "the branch names the commit of the mount");
    let v2 = refs.clone_ref(&host, RefKind::Tag, Some("v2"), fresh(0xFFFF_FFFF_FF00, 2)).unwrap().id;
    let p1 = refs.pin(c1, &host, Some("p1"), None, fresh(1_700_000_000_000, 3)).unwrap().id;
    write_file(&fs, 1, "c.bin", &data(43, 40 << 10));
    close_fs(fs);
    drop(refs);
    (dir, Chain { main: host.id, v1, v2, p1 })
}

/// The commit `key` of the store.
fn commit_of(store: &Path, key: &ObjectKey) -> metadata::commit::Commit {
    let app = common::app(None);
    let io = slicefs_cli::open::store_io_read_only(&app, store).unwrap();
    metadata::commit::read_commit(&mut metadata::store_io::NodeReader(Arc::clone(io.store())), key).unwrap()
}

/// The parent links of the chain: main -> v2 -> v1, p1 on the commit of v2,
/// and the commit of v1 has no parent. Each link names the current target.
fn assert_chain_links(store: &Path, chain: &Chain) {
    let t = ref_targets(store);
    assert_eq!(commit_of(store, &t[&chain.main]).parents, vec![t[&chain.v2]], "main follows v2");
    assert_eq!(commit_of(store, &t[&chain.v2]).parents, vec![t[&chain.v1]], "v2 follows v1");
    assert_eq!(commit_of(store, &t[&chain.v1]).parents, Vec::<ObjectKey>::new(), "v1 is the first commit");
    assert_eq!(t[&chain.p1], t[&chain.v2], "p1 names the commit of v2");
}

/// SC1, OPS-01, CMT-03: a chain of three commits, its refs in the listing in
/// the order child before parent, is copied parents first: each new commit
/// names the new commit of its parent. Every ref reads the same files through
/// its own engine commit, scrub is clean, and the branch mounts.
#[test]
fn a_three_level_chain_is_copied_parents_first() {
    let app = common::app(None);
    let (dir, chain) = chain_store();
    let store = dir.path().join("store");
    let order: Vec<_> = kept(&store).iter().map(|e| e.id).collect();
    let at = |id| order.iter().position(|x| *x == id).unwrap();
    assert!(at(chain.main) < at(chain.v2) && at(chain.v2) < at(chain.v1), "listing order: main, v2, v1");
    assert_chain_links(&store, &chain);
    assert_eq!(all_tags(&store), BTreeSet::from([0x1e]));
    let before = ref_dumps(&store);
    assert_eq!(before.len(), 4);

    let dst = copy(&store, "sha256");
    assert_eq!(all_tags(&dst), BTreeSet::from([0x12]));
    assert_chain_links(&dst, &chain);
    let after = ref_dumps(&dst);
    assert_eq!(after.keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>());
    for (id, old) in &before {
        assert_same_ref(id, old, &after[id]);
    }
    let report = slicefs_cli::scrub::scrub(&app, &dst, false).unwrap();
    assert!(report.is_clean(), "{:?}", report.errors);

    // The branch mounts, writable; the tags and the pin read in `ref_dumps`
    // through their own commits (a tag mount comes with plan 41-20).
    let started = slicefs_cli::mount::start(&app, &dst, &slicefs_cli::mount::StartArgs::default(), None).unwrap_or_else(|e| panic!("start: {e}"));
    assert!(!started.fs.is_read_only());
    assert_eq!(common::dump(&started.fs), after[&chain.main].files, "the branch reads its files through the mount");
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

/// HASH-04, D-18 over the chain: after a stop at each step, a run again
/// gives the parent links, and the run after that changes nothing.
#[test]
fn a_chain_after_a_stop_at_each_step_then_rerun() {
    for step in ALL_STEPS {
        let (dir, chain) = chain_store();
        let store = dir.path().join("store");
        let dst = copy_path(&store);
        let e = stopped_run(&store, Some(step));
        assert!(e.contains("test hook"), "{step:?}: {e}");
        rehash(&store, "sha256", false);
        assert_eq!(all_tags(&dst), BTreeSet::from([0x12]), "{step:?}");
        assert_chain_links(&dst, &chain);
        assert_refs_copied(&store, &dst);
        let targets = ref_targets(&dst);
        let again = rehash(&store, "sha256", false);
        assert!(again.contains("is done already"), "{step:?}: {again}");
        assert_eq!(ref_targets(&dst), targets, "{step:?}: the run after that moves no ref");
    }
}

/// The JSON row of the ref `name` in `slicefs --json root list <store>`.
fn listed(store: &Path, name: &str) -> serde_json::Value {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(["--json".as_ref(), "root".as_ref(), "list".as_ref(), store.as_os_str()])
        .output()
        .unwrap();
    assert!(out.status.success(), "root list: {}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v["refs"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap_or_else(|| panic!("no ref {name}: {v}")).clone()
}

/// A ref made by `root clone` has its source ref as its parent. A ref ID does
/// not hold a hash, so in the copy `root list` shows the same ID, name and
/// parent, and the new hash of the commit as the target.
#[test]
fn root_list_shows_the_same_ref_with_a_new_target_in_the_copy() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(51, 40 << 10)).unwrap();
    let store = dir.path().join("store");
    seed_branch(&app, &store, &src, None, None).unwrap();
    let host = common::branch();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(["root".as_ref(), "clone".as_ref(), store.as_os_str(), host.as_ref(), "--name".as_ref(), "dev".as_ref()])
        .output()
        .unwrap();
    assert!(out.status.success(), "root clone: {}", String::from_utf8_lossy(&out.stderr));
    // The host branch moves on; the clone keeps the seed commit.
    let fs = open_fs(&store);
    write_file(&fs, 1, "b.bin", &data(52, 30 << 10));
    close_fs(fs);
    let before = listed(&store, "dev");
    assert_eq!(before["parent"], listed(&store, &host)["id"], "the parent is the source ref");
    assert!(before["target"].as_str().unwrap().starts_with("1e"), "{before}");

    let dst = copy(&store, "sha256");
    let after = listed(&dst, "dev");
    for field in ["id", "kind", "name", "engine_name", "parent", "created_at", "props"] {
        assert_eq!(after[field], before[field], "{field}");
    }
    assert_ne!(after["target"], before["target"]);
    assert!(after["target"].as_str().unwrap().starts_with("12"), "{after}");
    assert_eq!(listed(&store, "dev"), before, "the source still lists the old hash");
}

/// The copy is not done until the create-once tag `sys/rehash-done` exists, and
/// the tag is the last thing that the command makes: after the switch segment
/// the copy is still refused at every open; after the tag it opens and is
/// complete. A rerun of a done copy changes nothing.
#[test]
fn a_rehash_copy_is_refused_until_sys_rehash_done() {
    let app = common::app(None);
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let before = record(&store);
    let e = stopped_run(&store, Some(Step::Switched));
    assert!(e.contains("test hook"), "{e}");
    // The header is there, with the rehash-of line; the commit of the switch is
    // on the branch; the tag is not.
    assert!(marker(&dst).contains("rehash-of "), "{}", marker(&dst));
    assert!(dst.join("branch").join(common::branch()).is_file(), "the commit of the switch is written");
    assert!(!is_done(&dst));
    assert_refused_at_open(&dst);
    // The tag is made last.
    let e = stopped_run(&store, Some(Step::Done));
    assert!(e.contains("test hook"), "{e}");
    assert!(is_done(&dst));
    let tag = chunk_store::engine::dir_store(&dst).unwrap().tag(header::REHASH_DONE_TAG).unwrap();
    assert_eq!(tag.kind, metadata::kinds::K_CHUNK, "the tag names a plain object");
    same_store(&before, &dst);
    slicefs_cli::open::open_read_only(&app, &dst).unwrap();
    // Run again: the copy is done, so nothing changes.
    let files = tree(&dst);
    let report = rehash(&store, "sha256", false);
    assert!(report.contains("is done already") && report.contains(header::REHASH_DONE_TAG), "{report}");
    assert_eq!(tree(&dst), files);
}

/// A crash between the first write of the header of the copy and its publish
/// leaves engine directories and maybe a pack, but no tag, no branch and no
/// segment: the copy is new, and the same command makes it.
#[test]
fn a_copy_with_engine_directories_and_no_header_is_new() {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    std::fs::create_dir_all(dst.join("pack")).unwrap();
    std::fs::write(dst.join("pack").join("orphan"), b"x").unwrap();
    drop(chunk_store::engine::dir_store(&dst).unwrap());
    assert!(header::read(&app, &dst).unwrap().is_none());
    let report = rehash(&store, "sha256", false);
    assert!(report.contains("copied into"), "{report}");
    assert!(is_done(&dst));
    assert!(marker(&dst).contains("rehash-of "));
}

/// A BLAKE3-256 store with every kind of kept ref, and a temporary branch: the
/// seed commit C0; the branches `feature` (a clone at C0) and `side` (an empty
/// tree, with a free property); the tag `v1` at C0; a temporary branch; then a
/// mount commit C1 on the branch of this host; then a pin of the older commit
/// C0 (it ends in 2096). Five kept refs, six refs in all.
fn many_refs_store() -> TempDir {
    let app = common::app(None);
    let dir = seeded_small();
    let store = dir.path().join("store");
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let host = refs.resolve(&common::branch(), |_| true).unwrap();
    let c0 = host.commit_key();
    let ms = 1_700_000_000_000;
    refs.clone_ref(&host, RefKind::Branch, Some("feature"), fresh(ms, 1)).unwrap();
    refs.clone_ref(&host, RefKind::Tag, Some("v1"), fresh(ms, 2)).unwrap();
    let owner = BTreeMap::from([("owner".to_owned(), "ann".to_owned())]);
    refs.create_branch(Some("side"), owner, None, fresh(ms, 3)).unwrap();
    refs.create_temp(Some(4_000_000_000), fresh(ms, 4)).unwrap();
    let fs = open_fs(&store);
    write_file(&fs, 1, "new.bin", &data(9, 30 << 10));
    close_fs(fs);
    let host = refs.resolve(&common::branch(), |_| true).unwrap();
    assert_ne!(host.commit_key(), c0, "the branch of this host moved on");
    refs.pin(c0, &host, None, Some(4_000_000_000), fresh(ms, 5)).unwrap();
    assert_eq!(refs.list_all().unwrap().len(), 6);
    dir
}

/// Every kept ref of `store` is in `copy`, with its engine name, kind, ID and
/// properties, and reads the same files through its own commit.
fn assert_refs_copied(store: &Path, copy: &Path) {
    let (before, after) = (ref_dumps(store), ref_dumps(copy));
    assert_eq!(after.keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>(), "the same refs");
    for (id, old) in &before {
        assert_same_ref(id, old, &after[id]);
    }
}

/// INT-05, owner order 2026-12-04: a copy makes every branch, tag and pin of the
/// source as an engine name, with the same name and properties, each on its copied
/// commit; `sys/rehash-done` is there. Phase 53 ("rehash must work always", no
/// data loss): a temporary branch is copied too, with its end time.
#[test]
fn a_copy_keeps_every_ref_as_an_engine_name() {
    let app = common::app(None);
    let dir = many_refs_store();
    let store = dir.path().join("store");
    let before = ref_dumps(&store);
    assert_eq!(before.len(), 6);
    let files = tree(&store);

    let report = rehash(&store, "sha256", false);
    let dst = copy_path(&store);
    assert!(report.contains("(6 refs)"), "{report}");
    assert_eq!(tree(&store), files, "the source is not changed");
    assert!(is_done(&dst));
    assert_refs_copied(&store, &dst);

    let all = slicefs_cli::open::ref_map(&app, &dst).unwrap().list_all().unwrap();
    assert_eq!(all.len(), 6, "the temporary branch too, and no holder branch: {:?}", all.iter().map(|e| &e.engine_name).collect::<Vec<_>>());
    let mut names: Vec<(&str, &str)> = all.iter().map(|e| (e.kind.name(), e.engine_name.as_str())).collect();
    names.sort_unstable();
    let host = common::branch();
    let pin = all.iter().find(|e| e.kind == RefKind::Pin).expect("a pin");
    assert!(pin.engine_name.starts_with("pin/") && pin.engine_name.ends_with(&pin.id.to_string()), "{}", pin.engine_name);
    let temp = all.iter().find(|e| e.kind == RefKind::Temp).expect("the temporary branch");
    assert_eq!(temp.props.expires, Some(4_000_000_000), "the end time of a temporary branch is copied");
    let mut want = vec![("branch", "feature"), ("branch", host.as_str()), ("branch", "side"), ("pin", pin.engine_name.as_str()), ("tag", "v1"), ("temp", temp.engine_name.as_str())];
    want.sort_unstable();
    assert_eq!(names, want);
    let side = all.iter().find(|e| e.engine_name == "side").unwrap();
    assert_eq!(side.props.user["owner"], "ann", "a free property is copied");
    assert_eq!(pin.props.expires, Some(4_000_000_000), "the end time of a pin is copied");
    assert_eq!(pin.props.parent, before.values().find(|d| d.info.engine_name == host).map(|d| d.info.id), "the parent ref ID stays");
    let report = slicefs_cli::scrub::scrub(&app, &dst, false).unwrap();
    assert!(report.is_clean(), "{:?}", report.errors);
}

/// T-41-60: a copy that stops after two of the refs is not done and is refused at
/// open; the same command makes the other refs and the done tag.
#[test]
fn a_crash_in_the_ref_step_is_finished_by_a_rerun() {
    let app = common::app(None);
    let dir = many_refs_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let before = record(&store);
    let files = tree(&store);
    let a = RehashArgs { stop_after_refs: Some(2), ..args(&store, &dst, "sha256", false) };
    let e = err_text(rehash_report_with(&app, &a, &mut |_| {}));
    assert!(e.contains("test hook") && e.contains("2 refs"), "{e}");
    assert_refused_at_open(&dst);
    let made = slicefs_cli::open::copy_ref_map(&app, &dst).unwrap().list(&[RefKind::Branch, RefKind::Tag, RefKind::Pin]).unwrap();
    assert_eq!(made.len(), 3, "the branch of the switch, and two more refs: {:?}", made.iter().map(|e| &e.engine_name).collect::<Vec<_>>());
    assert_eq!(tree(&store), files, "the source is not changed");

    let report = rehash(&store, "sha256", false);
    assert!(!report.contains("is done already"), "{report}");
    assert_finished(&dst, &before);
    assert_refs_copied(&store, &dst);
    let again = rehash(&store, "sha256", false);
    assert!(again.contains("is done already"), "{again}");
}

/// The nightly crash test, run 47735520841: the lease of a killed process made
/// the next `slicefs gc` wait `expire`. A rehash holds a commit of the copy
/// while it copies the refs (`RefMap::copier`). Here that hold is left as a
/// killed run leaves it (dropped with no close: the record stays, the flock
/// goes); the rerun finishes the copy, and gc of the copy (with `expire` 60 s)
/// ends the dead hold at once by the proof of its lock file.
#[test]
fn gc_of_a_copy_does_not_wait_for_the_hold_of_a_killed_rehash() {
    let app = common::app(None);
    let dir = many_refs_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let a = RehashArgs { stop_after_refs: Some(2), ..args(&store, &dst, "sha256", false) };
    assert!(err_text(rehash_report_with(&app, &a, &mut |_| {})).contains("test hook"));
    let map = slicefs_cli::open::copy_ref_map(&app, &dst).unwrap();
    drop(map.copier(&common::branch()).unwrap());
    drop(map);
    rehash(&store, "sha256", false);
    assert!(is_done(&dst), "the rerun finishes the copy");

    // The gc runs on a ManualClock: the drive moves it one `poll` each time gc
    // waits on it, and fails at `expire`. The virtual time shows that gc did
    // not wait for the hold to expire.
    let tuning = common::short_lease(Duration::from_millis(200), Duration::from_millis(50), Duration::from_secs(60));
    let (poll, expire) = (tuning.poll, tuning.expire);
    let clock = ManualClock::new();
    let slow = common::builder(slicefs::Config::default()).tuning(tuning).clock(Arc::clone(&clock) as Arc<dyn Clock>).build().unwrap();
    let opts = slicefs_cli::gc::GcOptions::default();
    let start = clock.now();
    let report = clock.drive(poll, expire, || slicefs_cli::gc::gc_report(&slow, &dst, &opts)).unwrap();
    let used = clock.now() - start;
    assert!(used < expire, "gc of the copy waited {used:?} of the clock for a dead hold:\n{report}");
    assert!(report.contains("expired 1;"), "the dead hold of the copy ends:\n{report}");
}

/// T-41-60: a name in the copy that holds another commit than the copy of its
/// ref is an error that names it, and no done tag is made.
#[test]
fn a_name_with_another_commit_is_an_error() {
    let app = common::app(None);
    let dir = many_refs_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    stopped_run(&store, Some(Step::Switched));
    // Another branch under the name `feature`, made before the rerun.
    slicefs_cli::open::copy_ref_map(&app, &dst).unwrap().create_branch(Some("feature"), BTreeMap::new(), None, fresh(1_700_000_000_000, 9)).unwrap();

    let e = refused(&store, "sha256", false);
    assert!(e.contains("rehash refused") && e.contains("branch feature") && e.contains("another commit"), "{e}");
    assert!(!is_done(&dst), "no done tag");
    assert_refused_at_open(&dst);
    assert!(!dst.join(REHASH_TMP_DIR).exists());
}

/// A ref command takes no store lock, so a ref can change in the source while a
/// copy runs. The copy has the refs of the start, so it is not made done; the
/// same command again takes the refs as they are then.
#[test]
fn a_ref_made_in_the_source_during_the_copy_is_refused() {
    let app = common::app(None);
    let dir = many_refs_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let (path, in_late) = (store.clone(), app.clone());
    let late = move |step: Step| {
        if step == Step::Refs {
            slicefs_cli::open::ref_map_for_write(&in_late, &path).unwrap().create_branch(Some("late"), BTreeMap::new(), None, fresh(1_700_000_000_000, 8)).unwrap();
        }
    };
    let a = RehashArgs { on_step: Some(&late), ..args(&store, &dst, "sha256", false) };
    let e = err_text(rehash_report_with(&app, &a, &mut |_| {}));
    assert!(e.contains("changed while the copy ran") && e.contains("late") && e.contains("is not done"), "{e}");
    assert!(!is_done(&dst));
    assert_refused_at_open(&dst);

    rehash(&store, "sha256", false);
    assert!(is_done(&dst));
    assert!(kept(&dst).iter().any(|e| e.engine_name == "late"), "the new ref is in the copy");
    assert_refs_copied(&store, &dst);
}

/// A ref that an unfinished copy made and that is then deleted in the source
/// would stay in the copy: the rerun refuses it, and no done tag is made.
#[test]
fn a_ref_deleted_in_the_source_after_a_stop_is_refused_by_the_rerun() {
    let app = common::app(None);
    let dir = many_refs_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    stopped_run(&store, Some(Step::Refs));
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    refs.delete(&refs.resolve("v1", |_| true).unwrap()).unwrap();
    drop(refs);

    let e = refused(&store, "sha256", false);
    assert!(e.contains("rehash refused") && e.contains("tag v1") && e.contains("not a copy of this source"), "{e}");
    assert!(!is_done(&dst), "no done tag");
    assert_refused_at_open(&dst);
}

/// One collector round with no grace, as `slicefs gc` runs it, or a collector
/// on another machine (it does not know the store lock of this host).
fn collect_now(store: &Path) -> storage_engine::Collected {
    let opts = chunk_store::Options { read_only: false, ..metadata::refs::options() };
    let es = chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(store).unwrap(), &opts).unwrap();
    let collect = storage_engine::CollectOptions { grace: Duration::ZERO, ..storage_engine::CollectOptions::default() };
    storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect).unwrap()
}

/// WR-02 (b) of the Phase 41 review: the source of a run is read through holds
/// of its live commits. After the checks, a mount makes a new head with no
/// `big.bin`, and a collector round with no grace runs. With no hold, the
/// round frees what only the old head has, and the copy cannot read it. With
/// the hold, the copy reads it all; the run then stops because the branch
/// moved (the refs are the refs of the start), and it never fails on a read.
#[test]
fn a_collector_round_during_the_copy_frees_nothing_that_the_run_reads() {
    let app = common::app(None);
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let path = store.clone();
    let ran = std::cell::Cell::new(false);
    let during = |step: Step| {
        if step == Step::Checked {
            let fs = open_fs(&path);
            assert!(matches!(slicefs_cli::handlers::handle_unlink(&fs, 1, "big.bin"), slicefs_cli::handlers::EmptyResult::Ok));
            close_fs(fs);
            collect_now(&path);
            ran.set(true);
        }
    };
    let a = RehashArgs { on_step: Some(&during), ..args(&store, &dst, "sha256", false) };
    let e = err_text(rehash_report_with(&app, &a, &mut |_| {}));
    assert!(ran.get());
    assert!(e.contains("changed while the copy ran") && e.contains("is not done"), "the run read all of the old head: {e}");
    // The holds are gone with the run: a round now frees what only the old head had.
    let done = collect_now(&store);
    assert!(done.packs >= 1, "a round after the run frees the old head: {done:?}");
}

/// The chunks of the content `key`, in order.
fn entries_of(cs: &chunk_store::ChunkStore, key: ObjectId) -> Vec<ObjectId> {
    let mut out = Vec::new();
    chunk_store::file::for_each_entry(cs, key, |id, _| out.push(id)).unwrap();
    out
}

/// The content key of `/sub/a.bin` in the tree `root` of `cs`.
fn sub_a(store: &Path, cs: &Arc<chunk_store::ChunkStore>, root: &ObjectKey) -> ObjectKey {
    let io = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(cs))));
    let meta = DictMetadataStore::load_from_root(io, root).unwrap();
    let sub = meta.lookup(1, "sub").unwrap();
    let ino = meta.lookup(sub, "a.bin").unwrap();
    let keys = meta.get_manifest(ino).unwrap();
    assert_eq!(keys.len(), 1);
    keys[0]
}

/// A commit on the branch of `store` with the tree of its head and a tar
/// view: literal bytes, the chunks of `/sub/a.bin`, literal bytes. Returns
/// the bytes of the view.
fn commit_with_a_view(store: &Path) -> Vec<u8> {
    use metadata::commit::{Commit, View, VIEW_TAR_V1};
    let (io, log) = common::branch_io(store);
    let cs = Arc::clone(io.store());
    let engine = cs.branch_head().unwrap();
    let head = metadata::commit::read_head(&cs, &engine).unwrap();
    let file = sub_a(store, &cs, &head.root);
    let (lead, tail) = (data(21, 1536), data(22, 700));
    let mut w = chunk_store::file::FileWriter::new();
    w.write(&cs, &lead).unwrap();
    chunk_store::file::for_each_entry(&cs, content::to_id(&file), |id, len| w.push_chunk(&cs, id, len).unwrap()).unwrap();
    w.write(&cs, &tail).unwrap();
    let root = w.finish(&cs).unwrap();
    let view = Some(View { kind: VIEW_TAR_V1, root: ObjectKey(root.0) });
    let c = Commit { tree: head.root, parents: vec![head.commit], time: 1_765_500_000, node: node(store), message: None, view };
    let key = metadata::store_io::put_object(&cs, metadata::kinds::K_COMMIT, &c.encode()).unwrap();
    cs.commit_branch(&log, content::to_id(&key), metadata::kinds::K_COMMIT, &engine.note, None).unwrap();
    drop((io, log));
    cs.close().unwrap();
    [lead.as_slice(), &data(13, 30 << 10), &tail].concat()
}

/// D-2 of Phase 49: rehash copies the tar view of a commit under the new
/// hash with the same bytes. The copied view has the BLAKE3 tag, no object
/// of the source hash, and names the same chunk objects as the copied file
/// (same profile and salt: no second copy of the file data).
#[test]
fn rehash_copies_the_tar_view() {
    let app = common::app(None);
    let dir = rich_store(Some("sha256"), None);
    let store = dir.path().join("store");
    let bytes = commit_with_a_view(&store);
    let src_head = scan_store(&store).head.unwrap();
    let src_view = commit_of(&store, &src_head.commit).view.expect("the source commit has a view");
    assert_eq!(src_view.root.tag(), 0x12);

    let dst = rehash_and_check(&store, "blake3-256", 0x1e);
    let head = scan_store(&dst).head.unwrap();
    let view = commit_of(&dst, &head.commit).view.expect("the copy keeps the view");
    assert_eq!(view.kind, metadata::commit::VIEW_TAR_V1);
    assert_eq!(view.root.tag(), 0x1e);
    let io = slicefs_cli::open::store_io_read_only(&app, &dst).unwrap();
    let cs = Arc::clone(io.store());
    let ids = file_objects(&cs, content::to_id(&view.root)).unwrap();
    assert!(ids.iter().all(|id| id.tag() == 0x1e), "no object of the source hash in the copied view");
    let mut r = chunk_store::file::FileReader::open(&cs, content::to_id(&view.root)).unwrap();
    assert!(r.read(&cs, 0, bytes.len() + 1).unwrap() == bytes, "the copied view has the bytes of the source view");
    // The middle entries of the view are the chunks of the copied file.
    let file = entries_of(&cs, content::to_id(&sub_a(&dst, &cs, &head.root)));
    let entries = entries_of(&cs, content::to_id(&view.root));
    assert!(file.len() > 1, "{} chunks", file.len());
    assert_eq!(entries.len(), file.len() + 2);
    assert_eq!(&entries[1..=file.len()], &file[..], "the view and the file share their chunk objects");
}

/// The test files of a store with tags only, in the folder `src`.
fn tag_only_source(src: &Path) {
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("big.bin"), data(21, 300 << 10)).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    std::fs::write(src.join("empty"), b"").unwrap();
    std::fs::write(src.join("sub/a.bin"), data(22, 40 << 10)).unwrap();
}

/// A BLAKE3-256 store at `<dir>/store` made as a user makes one: `store
/// create`, then `seed --name T` of `<dir>/src`. The seed makes the tag `T`
/// and no branch, so the store has no branch of this host.
fn tag_only_store() -> TempDir {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    tag_only_source(&src);
    let store = dir.path().join("store");
    let req = slicefs_cli::store_create::Request { hash: None, profile: None, salt: None, lines: &[] };
    slicefs_cli::store_create::create(&app, &store, &req).unwrap();
    let opts = slicefs_cli::seed::SeedOptions { name: "T".to_owned(), ..slicefs_cli::seed::SeedOptions::default() };
    slicefs_cli::seed::run_seed_opts(&app, &store, &src, &opts).unwrap();
    dir
}

/// The bytes of the file `path` (below the root, `/` between names) of the
/// tree of the ref `info`, read through the packs of the ref only.
fn ref_file_bytes(store: &Path, info: &RefInfo, path: &str) -> Vec<u8> {
    let app = common::app(None);
    let refs = slicefs_cli::open::ref_map(&app, store).unwrap();
    let cs = refs.open_front(info).unwrap();
    let commit = metadata::commit::read_commit(&mut metadata::store_io::NodeReader(Arc::clone(&cs)), &info.commit_key()).unwrap();
    let io = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(&cs))));
    let meta = DictMetadataStore::load_from_root(io.clone(), &commit.tree).unwrap();
    let fs = SliceFsFilesystem::new(meta, io, None);
    let ino = path.split('/').fold(1u64, |dir, name| fs.test_lookup(dir, name).unwrap().0);
    let mut out = Vec::new();
    loop {
        let piece = fs.test_read(ino, out.len() as u64, 64 << 10).unwrap();
        if piece.is_empty() {
            break;
        }
        out.extend_from_slice(&piece);
    }
    drop(fs);
    cs.close().unwrap();
    out
}

/// Every ref of the store, temporary branches too: (kind, engine name).
fn all_refs(store: &Path) -> Vec<(RefKind, String)> {
    let app = common::app(None);
    slicefs_cli::open::ref_map(&app, store).unwrap().list_all().unwrap().into_iter().map(|i| (i.kind, i.engine_name)).collect()
}

/// Phase 53: `store create` + `seed --name T` leaves a store with the tag `T`
/// and no branch. `rehash --dry-run` and `rehash` work on it: the copy has the
/// tag `T` only (no branch, no temporary branch), its files read the same
/// bytes from the packs of the tag, every live id has the SHA-256 tag, and the
/// source does not change.
#[test]
fn a_store_with_tags_only_copies_to_sha256() {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    assert!(scan_store(&store).head.is_none(), "the seed makes no branch");
    let refs = ref_dumps(&store);
    assert_eq!(refs.len(), 1, "the tag T only");
    assert_eq!(all_refs(&store), vec![(RefKind::Tag, "T".to_owned())]);

    let files = tree(&store);
    let dry = rehash(&store, "sha256", true);
    assert!(dry.contains("dry run") && dry.contains("1 roots (1 refs)"), "{dry}");
    assert_eq!(tree(&store), files, "the dry-run changes no file");
    assert!(!dst.exists(), "the dry-run makes no new store");

    let report = rehash(&store, "sha256", false);
    assert!(report.contains("copied into") && report.contains("source store was not changed"), "{report}");
    assert_eq!(tree(&store), files, "the source is the same, byte for byte");
    assert!(is_done(&dst));
    assert!(!dst.join(REHASH_TMP_DIR).exists());
    assert!(scan_store(&dst).head.is_none(), "the copy has no branch either");
    assert_eq!(all_refs(&dst), vec![(RefKind::Tag, "T".to_owned())], "the refs of the source only: no holder branch is left");
    assert_eq!(live_tags(&dst), BTreeSet::from([0x12]), "every live id has the SHA-256 tag");

    let after = ref_dumps(&dst);
    for (id, old) in &refs {
        let new = &after[id];
        assert_same_ref(id, old, new);
        assert_eq!(new.commit.tree.tag(), 0x12);
        assert_ne!(new.info.commit_key(), old.info.commit_key(), "the new hash");
        for path in ["big.bin", "small.txt", "empty", "sub/a.bin"] {
            let want = std::fs::read(dir.path().join("src").join(path)).unwrap();
            assert_eq!(ref_file_bytes(&store, &old.info, path), want, "{path} in the source");
            assert_eq!(ref_file_bytes(&dst, &new.info, path), want, "{path} in the copy");
        }
    }
    slicefs_cli::scrub::run_scrub(&app, &dst, false).unwrap();
}

/// A crash after the switch of a copy of a store with tags only leaves the
/// temporary holder and no tag; the same command again makes the tag, writes
/// the done tag and deletes the holder.
#[test]
fn a_store_with_tags_only_finishes_after_a_crash() {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let mut a = args(&store, &dst, "sha256", false);
    a.stop_after = Some(Step::Switched);
    let e = err_text(rehash_report_with(&app, &a, &mut |_| {}));
    assert!(e.contains("test hook"), "{e}");
    assert_refused_at_open(&dst);

    let report = rehash(&store, "sha256", false);
    assert!(report.contains("copied into"), "{report}");
    assert!(is_done(&dst));
    assert_eq!(all_refs(&dst), vec![(RefKind::Tag, "T".to_owned())]);
    let (old, new) = (ref_dumps(&store), ref_dumps(&dst));
    for (id, o) in &old {
        assert_same_ref(id, o, &new[id]);
    }
}

/// The paths of the files of `tag_only_source`.
const TAG_ONLY_FILES: [&str; 4] = ["big.bin", "small.txt", "empty", "sub/a.bin"];

/// A new store (`store create` only) at `<dir>/store`.
fn new_store(dir: &Path) -> PathBuf {
    let app = common::app(None);
    let store = dir.join("store");
    let req = slicefs_cli::store_create::Request { hash: None, profile: None, salt: None, lines: &[] };
    slicefs_cli::store_create::create(&app, &store, &req).unwrap();
    store
}

/// The tag `T` of a store of `tag_only_store`.
fn tag_t(store: &Path) -> RefInfo {
    kept(store).into_iter().find(|i| i.kind == RefKind::Tag && i.engine_name == "T").expect("the tag T")
}

/// The kept refs of the store: (kind, engine name), in the order of `kept`.
fn kept_names(store: &Path) -> Vec<(RefKind, String)> {
    kept(store).into_iter().map(|i| (i.kind, i.engine_name)).collect()
}

/// `rehash --dry-run` and then `rehash --to sha256` of `store` both work, and
/// the copy is right: it is done, it has the refs of the source (temporary
/// branches too) and not the holder branch of the run, every live id has the
/// SHA-256 tag, every ref keeps its
/// properties and its files, and `paths` of every ref read the same bytes,
/// each from the packs of its ref only. The source does not change. Gives
/// the copy.
fn copy_and_compare(store: &Path, paths: &[&str]) -> PathBuf {
    let app = common::app(None);
    let dst = copy_path(store);
    let files = tree(store);
    let dry = rehash(store, "sha256", true);
    assert!(dry.contains("dry run"), "{dry}");
    assert_eq!(tree(store), files, "the dry-run changes no file");
    assert!(!dst.exists(), "the dry-run makes no new store");

    let report = rehash(store, "sha256", false);
    assert!(report.contains("copied into") && report.contains("source store was not changed"), "{report}");
    assert_eq!(tree(store), files, "the source is the same, byte for byte");
    assert!(is_done(&dst));
    assert!(!dst.join(REHASH_TMP_DIR).exists());
    assert_eq!(kept_names(&dst), kept_names(store), "the same kept refs");
    assert!(!holder_left(&dst), "no holder branch: {:?}", all_refs(&dst));
    assert!(live_tags(&dst).iter().all(|t| *t == 0x12), "every live id has the SHA-256 tag");
    let (old, new) = (ref_dumps(store), ref_dumps(&dst));
    for (id, o) in &old {
        let n = &new[id];
        assert_same_ref(id, o, n);
        assert_eq!(n.commit.tree.tag(), 0x12);
        for path in paths {
            assert_eq!(ref_file_bytes(&dst, &n.info, path), ref_file_bytes(store, &o.info, path), "{path} of ref {id}");
        }
    }
    slicefs_cli::scrub::run_scrub(&app, &dst, false).unwrap();
    dst
}

/// A new store (`store create`, no ref at all) at `<dir>/store`.
fn new_empty_store() -> TempDir {
    let dir = TempDir::new().unwrap();
    new_store(dir.path());
    dir
}

/// A new store (`store create`, no ref at all): the dry-run and the real run
/// work. The copy is an empty store with the new hash: done, no ref, and
/// `root list`, `stats` and `scrub` read it.
#[test]
fn a_new_empty_store_copies_to_an_empty_store() {
    let app = common::app(None);
    let dir = new_empty_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let files = tree(&store);
    let dry = rehash(&store, "sha256", true);
    assert!(dry.contains("0 roots (0 refs)"), "{dry}");
    assert!(!dst.exists());
    let report = rehash(&store, "sha256", false);
    assert!(report.contains("0 roots (0 refs)") && report.contains("copied into"), "{report}");
    assert_eq!(tree(&store), files, "the source is the same, byte for byte");
    assert!(is_done(&dst));
    assert!(header::parse(&dst, &marker(&dst)).unwrap().hash() == Some("sha256"), "{}", marker(&dst));
    assert_eq!(all_refs(&dst), Vec::<(RefKind, String)>::new(), "no ref");
    assert!(!holder_left(&dst), "the holder (with no commit) is deleted");
    slicefs_cli::roots::list(&app, &dst, None, false).unwrap();
    slicefs_cli::stats::run_stats(&app, &dst, false).unwrap();
    slicefs_cli::scrub::run_scrub(&app, &dst, false).unwrap();
    // A second run on the done copy changes nothing.
    let again = rehash(&store, "sha256", false);
    assert!(again.contains("is done already"), "{again}");
}

/// A store of `tag_only_store` whose tag `T` is pinned, then deleted: a pin
/// only, and a deleted name in its grace time.
fn pins_only_store() -> TempDir {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let t = tag_t(&store);
    refs.pin(t.commit_key(), &t, None, None, fresh(1_700_000_000_000, 7)).unwrap();
    drop(refs);
    slicefs_cli::roots::delete(&app, &store, "T", false, false).unwrap();
    dir
}

/// Pins only, and a deleted name in its grace time: the tag `T` is pinned,
/// then deleted. The copy has the pin only.
#[test]
fn a_store_with_pins_only_copies() {
    let dir = pins_only_store();
    let store = dir.path().join("store");
    assert_eq!(kept(&store).iter().map(|i| i.kind).collect::<Vec<_>>(), vec![RefKind::Pin], "one pin, and T in its grace time");
    copy_and_compare(&store, &TAG_ONLY_FILES);
}

/// A store of `tag_only_store` with two branches of other hosts (clones of
/// `T`), and `T` deleted: no branch of this host.
fn other_hosts_store() -> TempDir {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let t = tag_t(&store);
    refs.clone_ref(&t, RefKind::Branch, Some("other-host-a"), fresh(1_700_000_000_000, 8)).unwrap();
    refs.clone_ref(&t, RefKind::Branch, Some("other-host-b"), fresh(1_700_000_000_000, 9)).unwrap();
    drop(refs);
    slicefs_cli::roots::delete(&app, &store, "T", false, false).unwrap();
    dir
}

/// Branches of another host only (no branch of this host): the copy has the
/// same branches, and no branch of this host.
#[test]
fn a_store_with_branches_of_other_hosts_only_copies() {
    let dir = other_hosts_store();
    let store = dir.path().join("store");
    assert_eq!(kept_names(&store).len(), 2);
    assert!(scan_store(&store).head.is_none(), "no branch of this host");
    let dst = copy_and_compare(&store, &TAG_ONLY_FILES);
    assert!(scan_store(&dst).head.is_none(), "the copy has no branch of this host");
}

/// Open the branch `branch` of `store` as a mount does, with a write log per
/// operation.
fn open_fs_on(store: &Path, branch: &str) -> SliceFsFilesystem {
    let app = common::app(None);
    let (io, log) = slicefs_cli::open::store_io_on_branch(&app, store, branch, None, None).unwrap();
    let cs = Arc::clone(io.store());
    let commit = cs.branch_head().expect("a committed head");
    let head = metadata::commit::read_head(&cs, &commit).unwrap();
    let io = Arc::new(Mutex::new(io));
    let mut meta = DictMetadataStore::load_from_root(io.clone(), &head.root).unwrap();
    meta.attach_refs(metadata::store::RefsInit { node_id: node(store), head: Some((head.commit, head.root)), note: commit.note.clone() });
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()))
}

/// A temporary branch of the tag `T` of `store` (it ends at `expires`), with
/// the file `temp.bin` that no other ref has (a write of a temporary mount).
fn temp_with_data(store: &Path, expires: Option<u64>, n: u8) -> RefInfo {
    let app = common::app(None);
    let refs = slicefs_cli::open::ref_map_for_write(&app, store).unwrap();
    let t = tag_t(store);
    let temp = refs.fork_temp(t.commit_key(), &t, expires, fresh(1_700_000_000_000, n)).unwrap();
    drop(refs);
    let fs = open_fs_on(store, &temp.engine_name);
    write_file(&fs, 1, "temp.bin", &data(24, 70 << 10));
    close_fs(fs);
    kept(store).into_iter().find(|i| i.engine_name == temp.engine_name).unwrap()
}

/// A store of `tag_only_store` with tags, a pin, a branch of another host, a
/// deleted name in its grace time, and two temporary branches with data that
/// no other ref has (one with no end time, one that is expired), with no
/// branch of this host. Gives the two temporary branches too.
fn mixed_no_host_store() -> (TempDir, RefInfo, RefInfo) {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let t = tag_t(&store);
    refs.clone_ref(&t, RefKind::Tag, Some("T2"), fresh(1_700_000_000_000, 10)).unwrap();
    refs.clone_ref(&t, RefKind::Tag, Some("gone"), fresh(1_700_000_000_000, 11)).unwrap();
    refs.pin(t.commit_key(), &t, None, None, fresh(1_700_000_000_000, 12)).unwrap();
    refs.clone_ref(&t, RefKind::Branch, Some("other-host"), fresh(1_700_000_000_000, 13)).unwrap();
    drop(refs);
    // The delete runs the expiry pass first: the expired branch comes after it.
    slicefs_cli::roots::delete(&app, &store, "gone", false, false).unwrap();
    let live = temp_with_data(&store, None, 14);
    let expired = temp_with_data(&store, Some(1), 18);
    (dir, live, expired)
}

/// Tags, pins, branches of other hosts, a deleted name in its grace time, and
/// two temporary branches with data that no other ref has (one with no end
/// time, one that is expired), with no branch of this host. Both temporary
/// branches are copied with their data: an expired one too, so the copy
/// loses nothing (the expiry pass of the copy removes it, as in the source).
#[test]
fn a_store_with_mixed_refs_and_no_host_branch_copies() {
    let (dir, live, expired) = mixed_no_host_store();
    let store = dir.path().join("store");
    assert_eq!(kept_names(&store).len(), 6, "T, T2, a pin, a branch and two temporary branches");
    let dst = copy_and_compare(&store, &TAG_ONLY_FILES);
    for temp in [&live, &expired] {
        let copied = kept(&dst).into_iter().find(|i| i.engine_name == temp.engine_name).expect("the temporary branch is copied");
        assert_eq!(copied.kind, RefKind::Temp);
        assert_eq!(copied.props.expires, temp.props.expires);
        assert_eq!(ref_file_bytes(&dst, &copied, "temp.bin"), ref_file_bytes(&store, temp, "temp.bin"), "the data of the temporary branch");
    }
}

/// A store of `tag_only_store` with a temporary branch with data that no
/// other ref has, kept with `root keep` as the branch `kept`.
fn kept_temp_store() -> TempDir {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    let temp = temp_with_data(&store, None, 19);
    slicefs_cli::roots::keep(&app, &store, &temp.id.to_string(), Some("kept"), false).unwrap();
    dir
}

/// A temporary branch with data that no other ref has, kept with `root keep`
/// (it is a branch now): the copy has the branch and its data.
#[test]
fn a_store_with_a_kept_temporary_branch_copies() {
    let dir = kept_temp_store();
    let store = dir.path().join("store");
    let kept_src = kept(&store).into_iter().find(|i| i.engine_name == "kept").expect("the kept branch");
    assert_eq!(kept_src.kind, RefKind::Branch);
    let dst = copy_and_compare(&store, &TAG_ONLY_FILES);
    let kept_dst = kept(&dst).into_iter().find(|i| i.engine_name == "kept").expect("the kept branch in the copy");
    assert_eq!(ref_file_bytes(&dst, &kept_dst, "temp.bin"), ref_file_bytes(&store, &kept_src, "temp.bin"));
}

/// A store of `tag_only_store` with the branch of this host (a clone of `T`
/// with the file `host.bin`), a branch of another host and a pin.
fn mixed_host_store() -> TempDir {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    let refs = slicefs_cli::open::ref_map_for_write(&app, &store).unwrap();
    let t = tag_t(&store);
    refs.clone_ref(&t, RefKind::Branch, Some(&common::branch()), fresh(1_700_000_000_000, 15)).unwrap();
    refs.clone_ref(&t, RefKind::Branch, Some("other-host"), fresh(1_700_000_000_000, 16)).unwrap();
    refs.pin(t.commit_key(), &t, None, None, fresh(1_700_000_000_000, 17)).unwrap();
    drop(refs);
    let fs = open_fs(&store);
    write_file(&fs, 1, "host.bin", &data(23, 50 << 10));
    close_fs(fs);
    dir
}

/// The branch of this host with another tree than the tag, beside other
/// branches, tags and pins: the old path (the switch on the branch of this
/// host) keeps working, and the head of the copy has the new head commit.
#[test]
fn a_store_with_mixed_refs_and_a_host_branch_copies() {
    let dir = mixed_host_store();
    let store = dir.path().join("store");
    let dst = copy_and_compare(&store, &TAG_ONLY_FILES);
    let old = scan_store(&store).head.expect("a head");
    let new = scan_store(&dst).head.expect("a head in the copy");
    assert_eq!(dump_root(&dst, &new.root), dump_root(&store, &old.root), "the head reads the same files");
    let host = kept(&dst).into_iter().find(|i| i.engine_name == common::branch()).unwrap();
    let host_src = kept(&store).into_iter().find(|i| i.engine_name == common::branch()).unwrap();
    assert_eq!(ref_file_bytes(&dst, &host, "host.bin"), ref_file_bytes(&store, &host_src, "host.bin"));
}

/// True when the copy `dst` has a live record of its holder branch
/// ([`holder_branch`]), also one with no commit (that no listing of refs
/// shows).
fn holder_left(dst: &Path) -> bool {
    let app = common::app(None);
    let refs = slicefs_cli::open::copy_ref_map(&app, dst).unwrap();
    refs.store().branch_leased(&holder_branch(node(dst))).is_ok()
}

/// A crash after the done tag leaves the holder branch in a done copy. The
/// copy opens (`scrub`, `root list`), and the holder is no ref of it. An
/// expiry pass removes the holder (it is expired from its start); in a second
/// copy, a rerun of the same command removes it.
#[test]
fn a_holder_left_by_a_crash_after_the_done_tag_goes_away() {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    let crash = |dst: &Path| {
        let a = RehashArgs { stop_after: Some(Step::Done), ..args(&store, dst, "sha256", false) };
        let e = err_text(rehash_report_with(&app, &a, &mut |_| {}));
        assert!(e.contains("test hook"), "{e}");
        assert!(is_done(dst));
        assert!(holder_left(dst), "the crash leaves the holder");
        slicefs_cli::scrub::run_scrub(&app, dst, false).unwrap();
        slicefs_cli::roots::list(&app, dst, None, false).unwrap();
        assert_eq!(kept_names(dst), kept_names(&store), "the holder is no ref of the copy");
    };

    // An expiry pass, at a fixed time after the start of the holder.
    let dst = copy_path(&store);
    crash(&dst);
    let refs = slicefs_cli::open::ref_map_for_write(&app, &dst).unwrap();
    slicefs_cli::expiry::sweep(&refs, 4_000_000_000).unwrap();
    drop(refs);
    assert!(!holder_left(&dst), "the expiry pass removes the holder");

    // A rerun of the same command.
    let dst2 = dir.path().join("second-copy");
    crash(&dst2);
    let report = rehash_report_with(&app, &args(&store, &dst2, "sha256", false), &mut |_| {}).unwrap();
    assert!(report.contains("is done already"), "{report}");
    assert!(!holder_left(&dst2), "the rerun removes the holder");
}

/// A temporary mount (`mount --commit H --temp`) that writes a file, syncs
/// its write log, and crashes: its temporary branch has requests that no
/// commit has. The dry-run names the branch and changes nothing. The real run
/// replays the log onto the temporary branch and commits it, as a mount start
/// does, then copies: the copy has the file, byte for byte, and the source
/// has the recovery commit.
#[test]
fn a_crashed_temporary_mount_is_replayed_and_copied() {
    let app = common::app(None);
    let dir = tag_only_store();
    let store = dir.path().join("store");
    let t = tag_t(&store);
    let started = slicefs_cli::mount::start(
        &app,
        &store,
        &slicefs_cli::mount::StartArgs { commit: Some(t.commit_key().to_hex()), temp: true, ..slicefs_cli::mount::StartArgs::default() },
        None,
    )
    .unwrap();
    let bytes = data(41, 90 << 10);
    write_logged(&started.fs, "crash.bin", &bytes);
    // A crash: the log is synced, and the mount stops with no commit.
    started.fs.meta().flush_wal().unwrap();
    started.stop();
    let temp = kept(&store).into_iter().find(|i| i.kind == RefKind::Temp).expect("the crash keeps the temporary branch");
    assert_eq!(temp.commit_key(), t.commit_key(), "no commit after the write");
    let pending = slicefs_cli::branch_read::read_branch(&app, &store, &temp.engine_name).unwrap().pending;
    assert!(pending > 0, "the write log of the temporary branch has requests");

    let files = tree(&store);
    let report = rehash(&store, "sha256", true);
    assert!(report.contains(&format!("has {pending} request(s) that no commit has")), "{report}");
    assert_eq!(tree(&store), files, "the dry-run changes no file");
    assert!(!copy_path(&store).exists());

    let dst = copy_path(&store);
    let mut lines = Vec::new();
    let report = rehash_report_with(&app, &args(&store, &dst, "sha256", false), &mut |l| lines.push(l.to_owned())).unwrap();
    assert!(lines.iter().any(|l| l.starts_with("Replayed ")), "{lines:?}");
    assert!(report.contains("recovery commit of 1 branch(es)"), "{report}");
    let after = kept(&store).into_iter().find(|i| i.engine_name == temp.engine_name).expect("the temporary branch stays");
    assert_ne!(after.commit_key(), t.commit_key(), "the source has the recovery commit");
    assert_eq!(slicefs_cli::branch_read::read_branch(&app, &store, &temp.engine_name).unwrap().pending, 0, "the log is empty");
    assert_eq!(ref_file_bytes(&store, &after, "crash.bin"), bytes);
    assert!(is_done(&dst));
    let copied = kept(&dst).into_iter().find(|i| i.engine_name == temp.engine_name).expect("the copy has the temporary branch");
    assert_eq!(ref_file_bytes(&dst, &copied, "crash.bin"), bytes, "the copy has the write of the crashed mount");
    assert_eq!(kept_names(&dst), kept_names(&store));
}

/// Issue #686: a crash late in a run (the done tag, the cleanup, the close of
/// the copy), as the power-loss test of `scripts/power-loss/` finds it, and
/// the same command again. A crash here is a crash of the process: from the
/// crash point on, no call of the run reaches the store of the copy, so the
/// lease of the run stays (a clean drop would give it back, see the `Drop` of
/// `ChunkStore`). The crash comes from a backend of the copy (the test seam of
/// `AppBuilder::backend`); the time of a lease wait is the virtual time of a
/// `ManualClock`.
mod rehash_crash {
    use super::*;
    use slicefs::{Backend, DirBackend, FileSync, Location, Parts};
    use slicefs_cli::mount::StartArgs;
    use std::ffi::OsString;
    use std::sync::atomic::{AtomicBool, Ordering};
    use storage::{ErrorKind, Listed, PackName, SharedPacks, SnapName, Space, StoreError, Values, Version};
    use storage_engine::{ManualClock, WriterId};

    /// The crash of the store of the copy. The swap of `at` (a space and a
    /// key), or a call of [`Crash::fire`], is the crash point: that call
    /// and every later call of the copy fail with an I/O error, before they
    /// reach the store, reads too. The calls of the source pass: the source is
    /// checked after the crash.
    struct Crash {
        /// The file name of the store of the copy.
        store: OsString,
        /// The swap that crashes.
        at: Option<(Space, String)>,
        fired: AtomicBool,
    }

    impl Crash {
        fn new(dst: &Path, at: Option<(Space, &str)>) -> Arc<Crash> {
            Arc::new(Crash { store: dst.file_name().unwrap().to_owned(), at: at.map(|(s, k)| (s, k.to_owned())), fired: AtomicBool::new(false) })
        }

        fn fire(&self) {
            self.fired.store(true, Ordering::SeqCst);
        }

        fn fired(&self) -> bool {
            self.fired.load(Ordering::SeqCst)
        }

        fn check(&self, call: &'static str) -> storage::Result<()> {
            match self.fired() {
                true => Err(StoreError::with(ErrorKind::Io, call, "the process crashed (test)")),
                false => Ok(()),
            }
        }

        fn check_swap(&self, space: Space, key: &str) -> storage::Result<()> {
            if self.at.as_ref().is_some_and(|(s, k)| *s == space && k == key) {
                self.fire();
            }
            self.check("values.swap")
        }
    }

    /// The directory backend, with [`Crash`] on the store of the copy.
    struct CrashBackend(Arc<Crash>);

    impl Backend for CrashBackend {
        fn scheme(&self) -> &str {
            DirBackend.scheme()
        }

        fn home_key(&self, at: &Location) -> Vec<u8> {
            DirBackend.home_key(at)
        }

        fn connect(&self, at: &Location, home: &Path) -> std::io::Result<Parts> {
            let inner = DirBackend.connect_with(at, home, FileSync::Skip)?;
            if at.path().file_name() != Some(self.0.store.as_os_str()) {
                return Ok(inner);
            }
            Ok(Parts {
                packs: Arc::new(CrashPacks { inner: inner.packs, crash: Arc::clone(&self.0) }),
                values: Arc::new(CrashValues { inner: inner.values, crash: Arc::clone(&self.0) }),
                scratch: inner.scratch,
            })
        }
    }

    struct CrashPacks {
        inner: Arc<dyn SharedPacks>,
        crash: Arc<Crash>,
    }

    impl SharedPacks for CrashPacks {
        fn max_pack(&self) -> u64 {
            self.inner.max_pack()
        }
        fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
            self.crash.check("packs.write")?;
            self.inner.write(name, data)
        }
        fn write_shared(&self, name: PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
            self.crash.check("packs.write_shared")?;
            self.inner.write_shared(name, data)
        }
        fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
            self.crash.check("packs.read")?;
            self.inner.read(name, off, buf)
        }
        fn remove(&self, names: &[PackName]) -> storage::Result<()> {
            self.crash.check("packs.remove")?;
            self.inner.remove(names)
        }
        fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
            self.crash.check("packs.each")?;
            self.inner.each(f)
        }
        fn snap_write(&self, name: SnapName, from: &std::fs::File) -> storage::Result<()> {
            self.crash.check("packs.snap_write")?;
            self.inner.snap_write(name, from)
        }
        fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
            self.crash.check("packs.snap_read")?;
            self.inner.snap_read(name, off, buf)
        }
        fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
            self.crash.check("packs.snap_each")?;
            self.inner.snap_each(f)
        }
        fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
            self.crash.check("packs.snap_remove")?;
            self.inner.snap_remove(names)
        }
    }

    struct CrashValues {
        inner: Arc<dyn Values>,
        crash: Arc<Crash>,
    }

    impl Values for CrashValues {
        fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
            self.crash.check("values.get")?;
            self.inner.get(space, key)
        }
        fn swap(&self, space: Space, key: &str, expected: Option<&Version>, new: &[u8]) -> storage::Result<Version> {
            self.crash.check_swap(space, key)?;
            self.inner.swap(space, key, expected, new)
        }
        fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
            self.crash.check("values.remove")?;
            self.inner.remove(space, key)
        }
        fn remove_if(&self, space: Space, key: &str, version: &Version) -> storage::Result<()> {
            self.crash.check("values.remove_if")?;
            self.inner.remove_if(space, key, version)
        }
        fn list(&self, space: Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
            self.crash.check("values.list")?;
            self.inner.list(space, prefix, after, limit)
        }
    }

    /// The services of a test whose store of the copy crashes by `crash`.
    fn crash_app(crash: &Arc<Crash>) -> slicefs::App {
        common::builder(slicefs::Config::default()).backend(Arc::new(CrashBackend(Arc::clone(crash)))).build().unwrap()
    }

    /// A run of `rehash --to sha256` of `store` into `copy_path(store)` that
    /// crashes at the swap `at`, or at the start of the step `fire_at` (the
    /// run then goes on with a crashed copy; with `stop_after` it stops
    /// there, as a kill does). The error text of the run.
    fn crashed_run(store: &Path, at: Option<(Space, &str)>, fire_at: Option<Step>, stop_after: Option<Step>) -> String {
        let dst = copy_path(store);
        let crash = Crash::new(&dst, at);
        let app = crash_app(&crash);
        let on_step = |s: Step| {
            if Some(s) == fire_at {
                crash.fire();
            }
        };
        let a = RehashArgs { stop_after, on_step: Some(&on_step), ..args(store, &dst, "sha256", false) };
        let e = err_text(rehash_report_with(&app, &a, &mut |_| {}));
        assert!(crash.fired(), "the crash point was not reached: {e}");
        e
    }

    /// The writer that holds the lease of the branch `name` of the copy
    /// `dst`, done or not.
    fn copy_writer(dst: &Path, name: &str) -> Option<WriterId> {
        let app = common::app(None);
        slicefs_cli::open::copy_ref_map(&app, dst).unwrap().store().branch_writer(name).ok().flatten()
    }

    /// The key of the tag `sys/rehash-done` in the name space of the engine.
    fn done_key() -> String {
        storage::encode(header::REHASH_DONE_TAG)
    }

    /// A copy of the directory `from` at `to` (new files: a lock file gets a
    /// new inode, as with `cp -a` or a move to another machine).
    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let target = to.join(e.file_name());
            match e.file_type().unwrap().is_dir() {
                true => copy_dir(&e.path(), &target),
                false => drop(std::fs::copy(e.path(), &target).unwrap()),
            }
        }
    }

    /// Points 105 to 107 of the power-loss test: the crash comes in the
    /// publish of the done tag, at the swap that makes the tag. The copy is
    /// not done, and the same command again finishes it. The done tag names
    /// an object with the hash of the copy (SHA-256, tag 0x12).
    #[test]
    fn rehash_crash_in_the_done_tag_is_finished_by_a_rerun() {
        let dir = seeded_store();
        let store = dir.path().join("store");
        let dst = copy_path(&store);
        let before = record(&store);
        let files = tree(&store);
        crashed_run(&store, Some((Space::Name, &done_key())), None, None);
        assert_eq!(tree(&store), files, "the source is not changed");
        assert_refused_at_open(&dst);

        let report = rehash(&store, "sha256", false);
        assert!(!report.contains("is done already"), "{report}");
        assert_finished(&dst, &before);
        assert!(copy_writer(&dst, &common::branch()).is_none(), "no lease in the done copy");
        let tag = chunk_store::engine::dir_store(&dst).unwrap().tag(header::REHASH_DONE_TAG).unwrap();
        assert_eq!((tag.root.tag(), tag.kind), (0x12, metadata::kinds::K_CHUNK), "the done object has the hash of the copy");
    }

    /// Points 108 to 113 of the power-loss test: a crash after the done tag.
    /// The run closed the branch of the copy before the tag, so the done copy
    /// has no lease of the run, also with no rerun. A copy of the directory
    /// (the check of the power-loss test, or a store moved to another
    /// machine) has no proof that a writer is dead, so a lease there would
    /// make an open wait `expire`. The same command into that copy and a
    /// mount of it do not wait, and the mount gives the files of the source.
    #[test]
    fn rehash_crash_after_the_done_tag_leaves_no_lease() {
        let dir = seeded_store();
        let store = dir.path().join("store");
        let dst = copy_path(&store);
        let before = record(&store);
        crashed_run(&store, None, Some(Step::Done), None);
        assert!(is_done(&dst));
        assert!(!dst.join(REHASH_TMP_DIR).exists(), "rehash-tmp goes before the done tag");

        let moved = dir.path().join("moved");
        copy_dir(&dst, &moved);
        let report = rehash_report_with(&common::app(None), &args(&store, &moved, "sha256", false), &mut |_| {}).unwrap();
        assert!(report.contains("is done already"), "{report}");
        assert!(copy_writer(&moved, &common::branch()).is_none(), "no lease of the dead run in the done copy");
        same_store(&before, &moved);

        let _dog = common::watchdog("rehash_crash_after_the_done_tag_leaves_no_lease", Duration::from_secs(120));
        let (poll, expire) = (Duration::from_millis(50), Duration::from_secs(60));
        let clock = ManualClock::new();
        let app = common::manual_app(Arc::clone(&clock), common::short_lease(Duration::from_millis(200), poll, expire));
        let start = clock.now();
        let started = clock.drive(poll, expire * 2, || slicefs_cli::mount::start(&app, &moved, &StartArgs::default(), None)).unwrap_or_else(|e| panic!("mount of the moved copy: {e}"));
        let used = clock.now() - start;
        let head = scan_store(&store).head.expect("a head");
        let files = common::dump(&started.fs);
        started.stop();
        assert!(used < expire, "the mount of the moved copy waited {used:?} of the clock for a lease");
        assert_eq!(files, dump_root(&store, &head.root), "the mount gives the files of the source");
    }

    /// A crash in the close of the branch of the copy, before the done tag:
    /// the copy is not done and keeps the lease of the dead run. The rerun
    /// takes the branch (the proof of the same kernel and lock file),
    /// finishes the copy, and gives the lease back.
    #[test]
    fn rehash_crash_in_the_close_is_finished_by_a_rerun() {
        let dir = seeded_store();
        let store = dir.path().join("store");
        let dst = copy_path(&store);
        let before = record(&store);
        crashed_run(&store, None, Some(Step::Refs), None);
        assert_refused_at_open(&dst);
        assert!(copy_writer(&dst, &common::branch()).is_some(), "the crash leaves the lease of the run");

        let report = rehash(&store, "sha256", false);
        assert!(!report.contains("is done already"), "{report}");
        assert_finished(&dst, &before);
        assert!(copy_writer(&dst, &common::branch()).is_none(), "no lease in the done copy");
    }

    /// The crash after the done tag with a source with tags only: the branch
    /// of the switch is the temporary holder, closed before the tag. The
    /// crash leaves the holder with no lease, and the rerun deletes it.
    #[test]
    fn rehash_crash_after_the_done_tag_with_tags_only_leaves_no_holder_after_a_rerun() {
        let dir = tag_only_store();
        let store = dir.path().join("store");
        let dst = copy_path(&store);
        crashed_run(&store, None, Some(Step::Done), None);
        assert!(is_done(&dst));
        let holder = holder_branch(node(&dst));
        assert!(holder_left(&dst), "the crash leaves the holder");
        assert!(copy_writer(&dst, &holder).is_none(), "the holder has no lease of the run");

        let report = rehash(&store, "sha256", false);
        assert!(report.contains("is done already"), "{report}");
        assert!(!holder_left(&dst), "the rerun removes the holder: {:?}", all_refs(&dst));
        assert_eq!(kept_names(&dst), kept_names(&store));
    }

    /// A copy that a run of an older build left (points 105 to 107 of the
    /// power-loss test before #686): that run published the done tag through
    /// the branch of the copy and crashed at the swap that makes the tag,
    /// after the lease of the branch named it (`committing`). Here the run
    /// stops after the refs, then a front of the branch of the copy publishes
    /// the tag and the copy crashes at that swap. The open of the rerun ends
    /// the dead lease and so makes that tag (another commit, the same
    /// object). The done tag of the rerun counts it as made, and the rerun
    /// finishes the copy.
    #[test]
    fn rehash_crash_in_the_done_tag_of_the_branch_is_finished_by_a_rerun() {
        let dir = seeded_store();
        let store = dir.path().join("store");
        let dst = copy_path(&store);
        let before = record(&store);
        let e = stopped_run(&store, Some(Step::Refs));
        assert!(e.contains("test hook"), "{e}");
        let crash = Crash::new(&dst, Some((Space::Name, &done_key())));
        let (cs, log) = slicefs_cli::open::open_copy_target(&crash_app(&crash), &dst, &common::branch(), None).unwrap();
        let e = err_text(header::write_done(&cs));
        assert!(crash.fired(), "the crash point was not reached: {e}");
        drop((cs, log));
        assert_refused_at_open(&dst);
        assert!(copy_writer(&dst, &common::branch()).is_some(), "the crash leaves the lease that names the tag");

        let report = rehash(&store, "sha256", false);
        assert!(!report.contains("is done already"), "{report}");
        assert_finished(&dst, &before);
        assert!(copy_writer(&dst, &common::branch()).is_none(), "no lease in the done copy");
    }

    /// A done copy with `rehash-tmp` (points 108 to 111 of the power-loss test
    /// before #686: a run of an older build removed it after the done tag).
    /// The same command into the done copy removes it and changes nothing else.
    #[test]
    fn rehash_into_a_done_copy_removes_a_left_rehash_tmp() {
        let dir = seeded_store();
        let store = dir.path().join("store");
        let before = record(&store);
        let dst = copy(&store, "sha256");
        let files = tree(&dst);
        let tmp = dst.join(REHASH_TMP_DIR);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("map"), b"left by a crash").unwrap();

        let report = rehash(&store, "sha256", false);
        assert!(report.contains("is done already"), "{report}");
        assert!(!tmp.exists(), "the rerun removes rehash-tmp");
        assert_eq!(tree(&dst), files, "nothing else changes");
        assert_finished(&dst, &before);
    }

    /// A done copy whose branch keeps the lease of a dead writer (a run of an
    /// older build crashed in the close, after the done tag). The same
    /// command into the done copy ends that lease, by the proof of the same
    /// kernel and lock file.
    #[test]
    fn rehash_into_a_done_copy_ends_a_dead_lease_of_an_older_run() {
        let dir = seeded_store();
        let store = dir.path().join("store");
        let dst = copy(&store, "sha256");
        let crash = Crash::new(&dst, None);
        let (cs, log) = slicefs_cli::open::open_copy_target(&crash_app(&crash), &dst, &common::branch(), None).unwrap();
        crash.fire();
        drop((cs, log));
        assert!(copy_writer(&dst, &common::branch()).is_some(), "the crash leaves the lease");

        let report = rehash(&store, "sha256", false);
        assert!(report.contains("is done already"), "{report}");
        assert!(copy_writer(&dst, &common::branch()).is_none(), "the rerun ends the dead lease");
    }
}

/// The keys of the store index of `store`: (manifest keys, delta keys). The
/// folder `sindex/` is made by the first key write.
fn index_keys(store: &Path) -> (usize, usize) {
    let Ok(dir) = std::fs::read_dir(store.join("sindex")) else { return (0, 0) };
    let names: Vec<String> = dir.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    (names.iter().filter(|n| n.starts_with("m-")).count(), names.iter().filter(|n| n.starts_with("d-")).count())
}

/// The files under `snap/` and `pack/` of `store`.
fn object_files(store: &Path) -> (BTreeSet<PathBuf>, BTreeSet<PathBuf>) {
    let list = |d: &str| -> BTreeSet<PathBuf> {
        let mut out = BTreeSet::new();
        let mut todo = vec![store.join(d)];
        while let Some(dir) = todo.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries {
                let p = e.unwrap().path();
                if p.is_dir() {
                    todo.push(p);
                } else {
                    out.insert(p);
                }
            }
        }
        out
    };
    (list("snap"), list("pack"))
}

/// The index states of a store for the rule "rehash always works". `None`
/// is the state of the other tests of this file.
#[derive(Clone, Copy, Debug)]
enum IndexState {
    /// One collector round built the index.
    Complete,
    /// A complete index, then a commit by a writer with `store_index` off
    /// (as a writer of v2.6.0 or v2.7.0): packs that no delta names.
    Partial,
    /// A complete index, then some bytes of its run object changed.
    Damaged,
}

/// The kept refs and the head of `store`: what a store state is made of.
fn shape(store: &Path) -> (Vec<(RefKind, String)>, bool) {
    (kept_names(store), scan_store(store).head.is_some())
}

/// Puts `store` into the index state `state`. The index is built by one
/// round of the collector as `slicefs gc` runs it ([`collect_now`]), not by
/// the whole command: the expiry pass of `slicefs gc` would remove the
/// expired temporary branch of one store state. The refs and the head of the
/// store stay as they were.
fn with_index(store: &Path, state: IndexState) {
    let refs = shape(store);
    let (snaps, _) = object_files(store);
    let c = collect_now(store);
    assert_eq!(c.index, storage_engine::IndexBuild::Built, "the round builds the index: {c:?}");
    assert_eq!(index_keys(store), (1, 0), "one manifest key and no delta key");
    let (after, _) = object_files(store);
    let made: Vec<PathBuf> = after.difference(&snaps).cloned().collect();
    assert_eq!(made.len(), 2, "one shard: a run and a filter: {made:?}");
    match state {
        IndexState::Complete => {}
        IndexState::Partial => {
            let (_, packs) = object_files(store);
            let app = common::app_with(storage_engine::Tuning { store_index: false, ..storage_engine::Tuning::default() });
            let (io, log) = slicefs_cli::open::store_io_on_branch(&app, store, &common::branch(), None, None).unwrap();
            let io = Arc::new(Mutex::new(io));
            let mut meta = common::load_attached_with(store, io.clone(), &log);
            meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
            let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
            write_file(&fs, 1, "partial.bin", &data(57, 60 << 10));
            close_fs(fs);
            assert_eq!(index_keys(store), (1, 0), "the writer with the index off writes no delta");
            assert!(object_files(store).1.len() > packs.len(), "the writer added packs that the index does not name");
        }
        IndexState::Damaged => {
            // The run is the object of the two with no filter tail
            // (`slfsfilt`).
            let run = made
                .iter()
                .find(|p| {
                    let b = std::fs::read(p).unwrap();
                    !b.windows(8).any(|w| w == b"slfsfilt")
                })
                .expect("the run object");
            let mut bytes = std::fs::read(run).unwrap();
            let mid = bytes.len() / 2;
            for b in &mut bytes[mid..mid + 8] {
                *b ^= 0xFF;
            }
            std::fs::write(run, &bytes).unwrap();
        }
    }
    assert_eq!(shape(store), refs, "the index state keeps the refs and the head");
}

/// The rule "rehash always works", on `store` with an index: around the
/// dry run, `record` and the tree of the files show no change. The source
/// scrub separately reports deliberately damaged index metadata, without
/// reporting bad user objects. The real run copies every kept ref, even
/// with the damaged index still present; the copy has no index until GC.
fn rehash_with_index(store: &Path, state: IndexState) {
    let before = record(store);
    let files = tree(store);
    rehash(store, "sha256", true);
    same_files(&before, store);
    assert_eq!(tree(store), files, "the dry run changes no file");
    let app = common::app(None);
    let scrub = slicefs_cli::scrub::run_scrub(&app, store, false);
    if matches!(state, IndexState::Damaged) {
        // Scrub now diagnoses index corruption and may publish an advisory
        // repair request. Do not run GC here: rehash must work while the
        // damaged index remains, and the dry run itself was read-only.
        let err = scrub.expect_err("the intentionally damaged index must be diagnosed");
        let damage = err.downcast_ref::<slicefs_cli::scrub::DamageFound>().expect("scrub found damage, not an I/O error");
        assert_eq!(damage.bad_objects, 0, "advisory metadata is not user-data damage");
        assert!(damage.errors > 0);
    } else {
        scrub.unwrap();
        assert_eq!(tree(store), files, "clean scrub changes no file");
    }
    let dst = copy_and_compare(store, &[]);
    assert!(!dst.join("sindex").exists(), "the copy has no store index until its first gc");
}

/// A store state of the rule "rehash always works": its name and its
/// builder.
type State = (&'static str, fn() -> TempDir);

/// Runs `check` on each `(name, build)` in its own thread, and fails with the
/// names of the states that fail.
fn each_state(states: Vec<State>, check: &(dyn Fn(&Path) + Sync)) {
    std::thread::scope(|s| {
        let runs: Vec<_> = states
            .into_iter()
            .map(|(name, build)| {
                let h = std::thread::Builder::new()
                    .name(name.to_owned())
                    .spawn_scoped(s, move || {
                        let dir = build();
                        check(&dir.path().join("store"));
                    })
                    .unwrap();
                (name, h)
            })
            .collect();
        let failed: Vec<&str> = runs.into_iter().filter_map(|(name, h)| h.join().is_err().then_some(name)).collect();
        assert!(failed.is_empty(), "the store states that failed: {failed:?}");
    });
}

/// The owner rule "rehash always works", with a complete store index: on each
/// store state of the tests above (a new empty store, tags only, pins only
/// with a name in its grace time, branches of other hosts only, mixed refs
/// with no branch of this host and with an expired temporary branch, a kept
/// temporary branch, mixed refs with the branch of this host, every kind of
/// ref, and the rich store of edits), one round of the collector builds the
/// index, and then `rehash --dry-run` and `rehash` work (see
/// [`rehash_with_index`]).
#[test]
fn rehash_works_with_a_complete_index_on_each_store_state() {
    let states: Vec<State> = vec![
        ("new-empty", new_empty_store),
        ("tags-only", tag_only_store),
        ("pins-only", pins_only_store),
        ("other-hosts", other_hosts_store),
        ("mixed-no-host", || mixed_no_host_store().0),
        ("kept-temp", kept_temp_store),
        ("mixed-host", mixed_host_store),
        ("many-refs", many_refs_store),
        ("rich", || rich_store(None, None)),
    ];
    each_state(states, &|store| {
        with_index(store, IndexState::Complete);
        rehash_with_index(store, IndexState::Complete);
    });
}

/// The owner rule "rehash always works", with a partial and with a damaged
/// store index (see [`IndexState`]), on the rich store of edits and on the
/// store with every kind of ref: `rehash --dry-run` and `rehash` work, the
/// dry run changes nothing, and the copy reads back.
#[test]
fn rehash_works_with_a_partial_or_damaged_index() {
    let states: Vec<State> = vec![
        ("rich-partial", || rich_store(None, None)),
        ("many-refs-partial", many_refs_store),
        ("rich-damaged", || rich_store(None, None)),
        ("many-refs-damaged", many_refs_store),
    ];
    each_state(states, &|store| {
        let name = std::thread::current().name().unwrap_or_default().to_owned();
        let state = if name.ends_with("-partial") { IndexState::Partial } else { IndexState::Damaged };
        with_index(store, state);
        rehash_with_index(store, state);
    });
}
