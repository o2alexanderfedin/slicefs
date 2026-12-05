//! The `slicefs rehash` command: it writes a copy of a store with another
//! hash and/or chunk profile. Every live object of the copy has the target
//! tag, the files, the head and the refs are the same, the source store is
//! not changed, and a copy that is not done is refused at open until the same
//! command finishes it.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::file::file_objects;
use chunk_store::{ChunkProfile, ObjectId};
use metadata::segment::{load_store_from_segments, scan_store, scan_store_with_log};
use metadata::store::{content_keys, referenced_roots, tree_nodes, DictMetadataStore};
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::content::{self, FORMAT, REHASH_TMP_DIR};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::header::{self, HASH_SHA256_FLAG, HASH_SHA256_RELEASE};
use slicefs_cli::rehash::{rehash_report_with, run_rehash, RehashArgs, Step};
use slicefs_cli::seed::{run_seed, run_seed_with};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;
fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}

fn next_segment(store: &Path) -> u64 {
    std::fs::read_dir(store.join("segments"))
        .unwrap()
        .filter_map(|e| {
            let n = e.ok()?.file_name().to_string_lossy().to_string();
            n.strip_prefix("segment-")?.strip_suffix(".seg")?.parse::<u64>().ok()
        })
        .max()
        .unwrap_or(0)
        + 1
}

/// Open the store as a mount does, with a write log per operation.
fn open_fs(store: &Path) -> SliceFsFilesystem {
    let io = Arc::new(Mutex::new(content::store_io(store).unwrap()));
    let mut meta = common::load_attached(store, io.clone());
    meta.set_wal(create_wal(WalConfig::PerOp, store, next_segment(store)).unwrap());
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

fn marker(store: &Path) -> String {
    common::header_text(store)
}

/// True when the copy `dst` is done: the create-once tag `sys/rehash-done`.
fn is_done(dst: &Path) -> bool {
    header::rehash_done(dst).unwrap()
}

/// The first line of the header, the node line and the `refs` flag of the
/// store `store` (what `FORMAT` starts with in a format 10 store).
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
    run_seed(&store, &src, None).unwrap();
    let fs = open_fs(&store);
    write_file(&fs, 1, "new.bin", &data(5, 100 << 10));
    close_fs(fs);
    dir
}
/// The tree under `root`, read through a read-only node store.
fn dump_root(store: &Path, root: &ObjectKey) -> BTreeMap<String, String> {
    let io = Arc::new(Mutex::new(content::store_io_read_only(store).unwrap()));
    let meta = DictMetadataStore::load_from_root(io.clone(), root).unwrap();
    let fs = SliceFsFilesystem::new(meta, io, None);
    common::dump(&fs)
}

/// The tree roots of the store: the head root first, then the tree of every
/// other ref (the one root function, `StoreState::gc_roots`).
fn loader_roots(store: &Path) -> Vec<ObjectKey> {
    let state = scan_store(&store.join("segments")).unwrap();
    let head = state.head.as_ref().expect("a head").root;
    let mut io = content::store_io_read_only(store).unwrap();
    let all = state.gc_roots(&mut io).unwrap().meta_roots;
    std::iter::once(head).chain(all.into_iter().filter(|r| *r != head)).collect()
}

/// Every object of every root: the commit objects, the root records, the
/// metadata nodes, the manifest pages, the file contents, and their manifest
/// trees and chunks.
fn live_ids(store: &Path) -> BTreeSet<ObjectId> {
    let mut io = content::store_io_read_only(store).unwrap();
    let cs = Arc::clone(io.store());
    let mut ids = BTreeSet::new();
    let state = scan_store(&store.join("segments")).unwrap();
    // A commit is one object.
    for c in state.gc_roots(&mut io).unwrap().file_roots {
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
    let dst = copy_path(store);
    rehash_report_with(&args(store, &dst, to, dry_run), &mut |_| {}).unwrap()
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
    assert!(!is_done(dst), "no done tag");
    let all = [
        err_text(content::open(dst)),
        err_text(content::open_read_only(dst)),
        err_text(slicefs_cli::scrub::run_scrub(dst, false)),
        err_text(slicefs_cli::mount::load_store(dst, WalConfig::PerOp, None)),
        err_text(header::check(dst, header::Want::Read)),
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
    let dir = tracer_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let segs = store.join("segments");
    let (root, _) = load_store_from_segments(&segs).unwrap();
    let root = root.unwrap();
    let cur_dump = dump_root(&store, &root);
    assert!(cur_dump.contains_key("/new.bin"));
    assert_eq!(all_tags(&store), BTreeSet::from([0x1e]));
    let refs = ref_dumps(&store);
    assert_eq!(refs.len(), 2, "the default branch and a tag");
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
    let (new_root, _) = load_store_from_segments(&dst.join("segments")).unwrap();
    let new_root = new_root.unwrap();
    assert_ne!(new_root, root);
    assert_eq!(dump_root(&dst, &new_root), cur_dump, "the same files");
    same_store(&before, &dst);
    let after = ref_dumps(&dst);
    assert_eq!(after.keys().collect::<Vec<_>>(), refs.keys().collect::<Vec<_>>(), "the same refs");
    for (id, (old, old_dump)) in &refs {
        let (new, new_dump) = &after[id];
        assert_eq!(new_dump, old_dump, "ref {id} reads the same files");
        assert_eq!((new.time, new.node, &new.message), (old.time, old.node, &old.message), "ref {id}");
        assert_eq!(new.tree.tag(), 0x12);
    }
    let new_head = scan_store(&dst.join("segments")).unwrap().head.unwrap();
    let old_head = scan_store(&segs).unwrap().head.unwrap();
    assert_eq!(new_head.owner, old_head.owner, "the same head branch");
    assert_eq!(commit_of(&dst, &new_head.commit).message, commit_of(&store, &old_head.commit).message, "the same head commit");
    slicefs_cli::scrub::run_scrub(&dst, false).unwrap();
}

/// D-16, R-02: a writable open removes a `rehash-tmp` that a crash left; a
/// read-only open leaves it.
#[test]
fn a_writable_open_removes_a_stale_rehash_tmp() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let tmp = store.join(REHASH_TMP_DIR);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("x"), b"left by a crash").unwrap();
    drop(content::open_read_only(&store).unwrap());
    assert!(tmp.join("x").exists(), "a read-only open writes nothing");
    content::open(&store).unwrap().close().unwrap();
    assert!(!tmp.exists());
}

/// A BLAKE3-256 store at `<dir>/store` with one small file.
fn seeded_small() -> TempDir {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(7, 20 << 10)).unwrap();
    run_seed(&dir.path().join("store"), &src, None).unwrap();
    dir
}
/// The error text of a run that must fail.
fn refused(store: &Path, to: &str, dry_run: bool) -> String {
    let dst = copy_path(store);
    err_text(rehash_report_with(&args(store, &dst, to, dry_run), &mut |_| {}))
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

/// D-02: a mount or a command holds the store lock exclusive.
#[test]
fn refuse_while_the_store_lock_is_held_exclusive() {
    let dir = seeded_small();
    let store = dir.path().join("store");
    let lock = header::lock_offline(&store).unwrap();
    assert_refused_and_unchanged(&store, &["in use", "a mount writes it: commit and unmount first"], || refused(&store, "sha256", false));
    drop(lock);
}

/// A read-only mount holds the store lock shared: a copy only reads the
/// source, so it runs, and the source does not change.
#[test]
fn a_read_only_mount_does_not_stop_a_copy() {
    let dir = seeded_small();
    let store = dir.path().join("store");
    let lock = header::lock_read_mount(&store).unwrap();
    let files = tree(&store);
    let dst = copy(&store, "sha256");
    assert_eq!(tree(&store), files);
    assert!(is_done(&dst));
    drop(lock);
}

/// R-01: a `mount.lock` file with a free store lock (a crashed mount).
#[test]
fn refuse_with_a_mount_lock_file() {
    let dir = seeded_small();
    let store = dir.path().join("store");
    std::fs::write(store.join("mount.lock"), b"").unwrap();
    assert_refused_and_unchanged(&store, &["mount.lock", "mount and unmount the store once"], || refused(&store, "sha256", false));
}

/// Write-log records after the last root, and the store open with no
/// commit: the store as a crashed mount leaves it.
fn store_with_log_records() -> TempDir {
    let dir = seeded_small();
    let store = dir.path().join("store");
    let fs = open_fs(&store);
    // A logged request, as a mount runs it.
    let r = slicefs_cli::handlers::handle_mkdir(&fs, 1, "not-in-a-root", 0o040_755, 0o022, 0, 0);
    assert!(matches!(r, slicefs_cli::handlers::EntryResult::Ok(..)));
    fs.meta().flush_wal().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
    drop(fs);
    let (_, _, log) = scan_store_with_log(&store.join("segments")).unwrap();
    assert!(!log.is_empty(), "the write log has records");
    dir
}
/// D-17: write-log records after the last root.
#[test]
fn refuse_with_write_log_records_after_the_last_root() {
    let dir = store_with_log_records();
    let store = dir.path().join("store");
    assert_refused_and_unchanged(&store, &["write log has records that are not in a root", "commit and unmount first"], || refused(&store, "sha256", false));
}

/// D-23: an unknown target.
#[test]
fn refuse_an_unknown_target() {
    let dir = seeded_small();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    assert_refused_and_unchanged(&store, &["unknown hash \"md5\""], || err_text(run_rehash(&store, Some(&dst), Some("md5"), None, false)));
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
    std::fs::create_dir_all(store.join("segments")).unwrap();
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
    let dir = seeded_small();
    let store = dir.path().join("store");
    let files = tree(&store);
    let e = err_text(run_rehash(&store, None, Some("sha256"), None, false));
    assert!(e.contains("give the path of the new store"), "{e}");
    assert_eq!(tree(&store), files);
    run_rehash(&store, None, Some("sha256"), None, true).unwrap();
}

/// The same hash and the same profile as the source: nothing to copy, and
/// no new store.
#[test]
fn refuse_the_same_hash_and_profile() {
    let dir = seeded_small();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let both_default = ["already has the hash blake3-256", "give --to or --chunk-profile with another value"];
    assert_refused_and_unchanged(&store, &both_default, || err_text(run_rehash(&store, Some(&dst), Some("blake3-256"), None, false)));
    assert_refused_and_unchanged(&store, &both_default, || err_text(run_rehash(&store, Some(&dst), None, None, false)));
    let same_profile = Some(ChunkProfile::DEFAULT);
    assert_refused_and_unchanged(&store, &both_default, || err_text(run_rehash(&store, Some(&dst), None, same_profile, false)));
}

/// The new store is not the source.
#[test]
fn refuse_a_new_store_that_is_the_source() {
    let dir = seeded_small();
    let store = dir.path().join("store");
    let files = tree(&store);
    let e = err_text(run_rehash(&store, Some(&store), Some("sha256"), None, false));
    assert!(e.contains("is the source store"), "{e}");
    assert_eq!(tree(&store), files);
}

/// A path that exists and is not a copy of this source is refused and not
/// touched: a directory with a file, a real store, and the copy of another
/// source.
#[test]
fn refuse_a_new_store_that_is_not_a_copy_of_the_source() {
    let dir = seeded_small();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let part = "exists and is not a copy of";

    std::fs::create_dir_all(&dst).unwrap();
    std::fs::write(dst.join("keep.txt"), b"mine").unwrap();
    let files = tree(&dst);
    let e = err_text(run_rehash(&store, Some(&dst), Some("sha256"), None, false));
    assert!(e.contains(part), "{e}");
    assert_eq!(tree(&dst), files, "the directory is not touched");
    std::fs::remove_dir_all(&dst).unwrap();

    // A real store of its own.
    let other = seeded_small();
    let other_store = other.path().join("store");
    let files = tree(&other_store);
    let e = err_text(run_rehash(&store, Some(&other_store), Some("sha256"), None, false));
    assert!(e.contains(part), "{e}");
    assert_eq!(tree(&other_store), files);

    // The done copy of another source (another node ID).
    let copied = copy(&other_store, "sha256");
    let files = tree(&copied);
    let e = err_text(run_rehash(&store, Some(&copied), Some("sha256"), None, false));
    assert!(e.contains(part), "{e}");
    assert_eq!(tree(&copied), files);
}

/// Names of the segment files.
fn segment_names(store: &Path) -> BTreeSet<String> {
    std::fs::read_dir(store.join("segments")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect()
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
    run_seed(&store, &src, None).unwrap();
    let dry = read_counts(&rehash(&store, "sha256", true));
    let real = read_counts(&rehash(&store, "sha256", false));
    assert_eq!(dry, real);
}

/// D-22: the dry-run makes the checks of a real run and refuses with the
/// same text.
#[test]
fn dry_run_refuses_like_a_real_run() {
    let dir = seeded_small();
    let store = dir.path().join("store");
    let lock = header::lock_offline(&store).unwrap();
    assert_eq!(refused(&store, "sha256", true), refused(&store, "sha256", false));
    drop(lock);

    std::fs::write(store.join("mount.lock"), b"").unwrap();
    assert_eq!(refused(&store, "sha256", true), refused(&store, "sha256", false));
    std::fs::remove_file(store.join("mount.lock")).unwrap();

    let dir = store_with_log_records();
    let store = dir.path().join("store");
    let real = refused(&store, "sha256", false);
    assert!(real.contains("write log has records"), "{real}");
    assert_eq!(refused(&store, "sha256", true), real);
}

/// D-21: the report of a real run.
#[test]
fn report_has_the_counts() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let report = rehash(&store, "sha256", false);
    for prefix in ["Rehash to sha256, chunk profile 4/8/32 KiB:", "Read:", "Written:", "Stale refcount rows dropped:", "store disk usage: source"] {
        assert!(report.lines().any(|l| l.starts_with(prefix)), "no {prefix:?} line in:\n{report}");
    }
}

/// D-21: a progress line at each step, in order.
#[test]
fn progress_lines_come_at_each_step() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let mut lines = Vec::new();
    let args = RehashArgs { progress_every: Duration::ZERO, ..args(&store, &dst, "sha256", false) };
    rehash_report_with(&args, &mut |l| lines.push(l.to_string())).unwrap();
    let at = |part: &str| lines.iter().position(|l| l.contains(part)).unwrap_or_else(|| panic!("no {part:?} line in {lines:#?}"));
    at("copy: root 1 of 1");
    let order = [at("checks passed"), at("header of the new store"), at("copy: "), at("rehash: synced"), at("rehash: switch"), at("rehash: copy done")];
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
    run_seed_with(&store, &src, hash, profile).unwrap();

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

/// The files are as recorded, and scrub passes.
fn same_store(before: &Recorded, store: &Path) {
    let now = record(store);
    assert_eq!(now.dumps.len(), before.dumps.len());
    for (i, (a, b)) in before.dumps.iter().zip(&now.dumps).enumerate() {
        assert!(a == b, "root {i}: {:#?}", common::first_differences(a, b, 5));
    }
    slicefs_cli::scrub::run_scrub(store, false).unwrap();
}

/// D-05, HASH-02: the key of each file content of each root is the key of
/// a fresh write of its bytes in the store opened as a mount opens it (the
/// write hash and the chunk profile of the header).
fn assert_fresh_write_keys(store: &Path) {
    let keys: BTreeSet<ObjectKey> = {
        let mut io = content::store_io_read_only(store).unwrap();
        loader_roots(store).iter().flat_map(|r| content_keys(&mut io, r).unwrap()).filter(|k| *k != ObjectKey::ZERO).collect()
    };
    assert!(keys.len() > 3, "{} keys", keys.len());
    let cs = content::open(store).unwrap();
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
    let large = ChunkProfile::new(16384, 65536, 262144).unwrap();
    let dir = rich_store(None, Some(large));
    let store = dir.path().join("store");
    assert_eq!(content::open_read_only(&store).unwrap().profile(), large);
    let dst = rehash_and_check(&store, "sha256", 0x12);
    assert_eq!(content::open_read_only(&dst).unwrap().profile(), large, "the copy keeps the profile of the source");
}

/// The size of the largest object of the live tree of `store`.
fn max_object_len(store: &Path) -> usize {
    let cs = content::open_read_only(store).unwrap();
    live_ids(store).iter().map(|id| cs.read(id).unwrap().len()).max().unwrap()
}

/// A copy with another chunk profile cuts the bytes again: with 64/256/1024
/// KiB the chunks of a big file are larger than the 32 KiB maximum of the
/// default profile; the files are the same, the keys are the keys of fresh
/// writes under the new profile, and the hash stays.
#[test]
fn a_copy_with_another_profile_rechunks() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), data(61, 8 << 20)).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    std::fs::write(src.join("mid.bin"), data(62, 300 << 10)).unwrap();
    std::fs::write(src.join("mid2.bin"), data(63, 200 << 10)).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    assert!(max_object_len(&store) <= 32 << 10, "the default profile cuts at 32 KiB");
    let before = record(&store);
    let files = tree(&store);
    let big = ChunkProfile::new(64 << 10, 256 << 10, 1 << 20).unwrap();
    let dst = copy_path(&store);
    let a = RehashArgs { profile: Some(big), ..RehashArgs::new(&store, Some(&dst), None, false) };
    let report = rehash_report_with(&a, &mut |_| {}).unwrap();
    assert!(report.contains("chunk profile 64/256/1024 KiB"), "{report}");
    assert_eq!(tree(&store), files, "the source is not changed");
    assert_eq!(content::open_read_only(&dst).unwrap().profile(), big);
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
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), data(71, 40 << 20)).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    std::fs::write(src.join("mid.bin"), data(72, 3 << 20)).unwrap();
    std::fs::write(src.join("mid2.bin"), data(73, 2 << 20)).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let before = record(&store);
    let files = tree(&store);
    let huge = ChunkProfile::new(1 << 20, 4 << 20, 16 << 20).unwrap();
    let dst = copy_path(&store);
    let a = RehashArgs { profile: Some(huge), ..RehashArgs::new(&store, Some(&dst), None, false) };
    let report = rehash_report_with(&a, &mut |_| {}).unwrap();
    assert!(report.contains("chunk profile 1024/4096/16384 KiB"), "{report}");
    assert_eq!(tree(&store), files, "the source is not changed");
    assert_eq!(content::open_read_only(&dst).unwrap().profile(), huge);
    assert!(marker(&dst).contains(&format!("chunks {} {} {}\n", 1 << 20, 4 << 20, 16 << 20)), "{}", marker(&dst));
    assert!(max_object_len(&dst) > 1 << 20, "a 40 MiB file has chunks above 1 MiB");
    assert!(marker(&dst).contains("hash blake3-256\n"), "the hash stays: {}", marker(&dst));
    same_store(&before, &dst);
    assert_fresh_write_keys(&dst);
}

/// A run to SHA-256 that a hook stops; the error text.
fn stopped_run(store: &Path, stop_after: Option<Step>) -> String {
    let dst = copy_path(store);
    let a = RehashArgs { stop_after, ..args(store, &dst, "sha256", false) };
    err_text(rehash_report_with(&a, &mut |_| {}))
}

/// Files ending in `.seg.tmp` in `segments/`.
fn seg_tmps(store: &Path) -> Vec<String> {
    segment_names(store).into_iter().filter(|n| n.ends_with(".seg.tmp")).collect()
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
    assert_eq!(seg_tmps(dst), Vec::<String>::new());
}

/// HASH-04, D-06, D-18, T-41-58: after a crash at each step the copy is not
/// done and every open of it is refused (before the first write there is no
/// copy; after the last one it is done); the source is never changed; the
/// same command again finishes the job.
#[test]
fn crash_after_each_step_then_rerun() {
    for step in [Step::Checked, Step::Created, Step::Copied, Step::Synced, Step::Switched, Step::Done] {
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
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let before = record(&store);
    let files = tree(&store);
    let a = RehashArgs { stop_after_values: Some(3), ..args(&store, &dst, "sha256", false) };
    let e = err_text(rehash_report_with(&a, &mut |_| {}));
    assert!(e.contains("stopped after 3 rewritten values") && e.contains("run the same slicefs rehash command again"), "{e}");
    assert!(dst.join(REHASH_TMP_DIR).exists());
    assert_refused_at_open(&dst);
    assert_eq!(tree(&store), files);
    rehash(&store, "sha256", false);
    assert_finished(&dst, &before);
}

/// R-06: a stale `.seg.tmp` (a switch that a crash cut before its rename)
/// is ignored by the loaders and removed by the rerun.
#[test]
fn crash_with_a_stale_seg_tmp_then_rerun() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let before = record(&store);
    stopped_run(&store, Some(Step::Synced));
    std::fs::create_dir_all(dst.join("segments")).unwrap();
    let junk = dst.join("segments").join("segment-999999.seg.tmp");
    std::fs::write(&junk, b"a switch segment cut by a crash").unwrap();
    assert_refused_at_open(&dst);
    rehash(&store, "sha256", false);
    assert!(!junk.exists());
    assert_finished(&dst, &before);
}

/// R-06: a switch segment that a crash left before the marker is replaced by
/// the switch of the rerun, and the older segment goes (IN-02).
#[test]
fn crash_after_the_switch_then_rerun_leaves_one_segment() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let before = record(&store);
    stopped_run(&store, Some(Step::Switched));
    assert_eq!(segment_names(&dst).iter().filter(|n| n.ends_with(".seg")).count(), 1);
    assert_refused_at_open(&dst);
    rehash(&store, "sha256", false);
    assert_finished(&dst, &before);
    assert_eq!(segment_names(&dst).iter().filter(|n| n.ends_with(".seg")).count(), 1, "{:?}", segment_names(&dst));
}

/// An unfinished copy is finished only with the same options: another hash
/// or profile is refused, and nothing in it changes.
#[test]
fn an_unfinished_copy_with_other_options_is_refused() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    stopped_run(&store, Some(Step::Created));
    let files = tree(&dst);
    let part = "unfinished copy with another hash or chunk profile";
    let e = err_text(run_rehash(&store, Some(&dst), Some(TEST_HASH), None, false));
    assert!(e.contains(part), "{e}");
    let big = ChunkProfile::new(64 << 10, 256 << 10, 1 << 20).unwrap();
    let e = err_text(run_rehash(&store, Some(&dst), Some("sha256"), Some(big), false));
    assert!(e.contains(part), "{e}");
    assert_eq!(tree(&dst), files);
}

/// The verify error of a direct read of `id`, which must be `Corrupt`.
fn corrupt_cause(store: &Path, id: &ObjectId) -> String {
    let cs = content::open_read_only(store).unwrap();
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
    use chunk_store::ObjectHasher;
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let bytes = data(31, 256 << 10);
    std::fs::write(src.join("data"), &bytes).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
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

/// A ref that names the head commit names the new head commit after a
/// copy, and the ref stays in the checkpoint (REG-02).
#[test]
fn a_rehash_moves_a_ref_to_the_new_head_commit() {
    use metadata::registry::{RefEntry, RefId, RefKind, Registry};
    use metadata::segment::{RootState, SegmentEntry, SegmentWriter};

    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(1, 50 << 10)).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();

    // Rewrite the seed's segment with a registry that has one tag on the head.
    let segs = store.join("segments");
    let head = scan_store(&segs).unwrap().head.unwrap();
    let id = RefId::new_v7(1_700_000_000_000, [3; 10]);
    let mut registry = Registry::new();
    registry.apply_put(RefEntry {
        id,
        kind: RefKind::Tag,
        target: head.commit,
        created_at: 1_700_000_000,
        parent: None,
        props: BTreeMap::new(),
    });
    let path = segs.join("segment-000001.seg");
    std::fs::remove_file(&path).unwrap();
    let mut w = SegmentWriter::new(&path, 1).unwrap();
    let state = RootState { owner: head.owner, commit: head.commit, root: head.root, registry: registry.encode_checkpoint() };
    w.write_entry(&SegmentEntry::RootUpdate(state)).unwrap();
    w.close().unwrap();

    let dst = copy(&store, "sha256");
    let after = scan_store(&dst.join("segments")).unwrap();
    let new_head = after.head.unwrap();
    assert_ne!(new_head.commit, head.commit);
    assert_eq!(after.registry.len(), 1);
    assert_eq!(after.registry.get(&id).unwrap().target, new_head.commit);
}

/// GC-01, CMT-03: the head commit of the copy has the head root as its
/// tree, it carries the node of the header, and a mount passes the head
/// check. Its parent (the seed commit) is not live: no ref names it, so it
/// keeps its old hash, is not in the copy, reads as pruned, and is no scrub
/// finding.
#[test]
fn a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it() {
    use metadata::commit::read_commit;
    use metadata::store_io::NodeReader;

    let dir = seeded_store();
    let store = dir.path().join("store");
    let old = scan_store(&store.join("segments")).unwrap().head.unwrap();
    let old_parents = commit_of(&store, &old.commit).parents;
    assert_eq!(old_parents.len(), 1, "the mount commit follows the seed commit");
    let dst = copy(&store, "sha256");
    let head = scan_store(&dst.join("segments")).unwrap().head.unwrap();
    assert_ne!(head.commit, old.commit);

    let io = content::store_io_read_only(&dst).unwrap();
    let mut reader = NodeReader(Arc::clone(io.store()));
    let commit = read_commit(&mut reader, &head.commit).expect("the head commit is in the copy");
    assert_eq!(commit.tree, head.root);
    assert_eq!(commit.node, node(&dst));
    assert_eq!(commit.parents, old_parents, "a parent that is not live keeps its old hash");
    assert!(read_commit(&mut reader, &old_parents[0]).is_err(), "the parent is not in the copy");
    drop(reader);
    drop(io);
    let report = slicefs_cli::scrub::scrub(&dst, false).unwrap();
    assert!(report.is_clean(), "a pruned parent is no scrub finding: {:?}", report.errors);

    let (_meta, _io, _locks) = slicefs_cli::mount::load_store(&dst, WalConfig::PerOp, None).expect("mount passes the head check");
}

/// A BLAKE3-256 store: the seed, a Tag on the seed commit, then a mount that
/// drops `big.bin` and adds `new.bin`. The default branch and the tag name
/// two different trees.
fn seeded_with_tag() -> TempDir {
    use metadata::registry::{RefEntry, RefId, RefKind};

    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("big.bin"), data(1, 300 << 10)).unwrap();
    std::fs::write(src.join("small.txt"), b"ten bytes!").unwrap();
    std::fs::write(src.join("empty"), b"").unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let fs = open_fs(&store);
    let tag = RefEntry {
        id: RefId::new_v7(1_700_000_000_000, [5; 10]),
        kind: RefKind::Tag,
        target: fs.meta().head_commit().unwrap(),
        created_at: 1_700_000_000,
        parent: None,
        props: BTreeMap::from([("name".to_owned(), "v1".to_owned())]),
    };
    fs.meta().put_ref(tag).unwrap();
    fs.simulate_unlink(1, "big.bin").unwrap();
    write_file(&fs, 1, "new.bin", &data(5, 100 << 10));
    close_fs(fs);
    dir
}
/// Each ref of the store: its commit and the tree files of its commit.
fn ref_dumps(store: &Path) -> BTreeMap<metadata::registry::RefId, (metadata::commit::Commit, BTreeMap<String, String>)> {
    let registry = scan_store(&store.join("segments")).unwrap().registry;
    let io = content::store_io_read_only(store).unwrap();
    let mut reader = metadata::store_io::NodeReader(Arc::clone(io.store()));
    registry
        .iter()
        .map(|e| {
            let c = metadata::commit::read_commit(&mut reader, &e.target).unwrap();
            let dump = dump_root(store, &c.tree);
            (e.id, (c, dump))
        })
        .collect()
}

/// The target of each ref of the store.
fn ref_targets(store: &Path) -> BTreeMap<metadata::registry::RefId, ObjectKey> {
    scan_store(&store.join("segments")).unwrap().registry.iter().map(|e| (e.id, e.target)).collect()
}

/// GC-01, CMT-03: a copy has the tree and the commit of every ref; the tag
/// keeps its files, each commit keeps time, node and message. The parent of
/// main's commit is the tag's commit, a live commit: main's new commit
/// names the tag's new commit (parents first).
#[test]
fn a_store_with_a_tag_copies_every_ref_to_sha256() {
    let dir = seeded_with_tag();
    let store = dir.path().join("store");
    assert_eq!(all_tags(&store), BTreeSet::from([0x1e]));
    let before = ref_dumps(&store);
    assert_eq!(before.len(), 2, "the default branch and the tag");
    let trees: BTreeSet<_> = before.values().map(|(c, _)| c.tree).collect();
    assert_eq!(trees.len(), 2, "two different trees");
    let dumps: BTreeSet<_> = before.values().map(|(_, d)| d.keys().cloned().collect::<Vec<_>>()).collect();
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
    for (id, (old, old_dump)) in &before {
        let (new, new_dump) = &after[id];
        assert_eq!(new_dump, old_dump, "ref {id} reads the same files");
        assert_ne!(new.tree, old.tree);
        assert_eq!((new.time, new.node, &new.message), (old.time, old.node, &old.message), "ref {id}");
    }
    // The tag is on the seed commit (no parents); main's commit has the seed
    // commit as its one parent. In the copy, main's parent is the tag's new
    // commit: it reads, and its tree is the tag's new tree.
    let tag = metadata::registry::RefId::new_v7(1_700_000_000_000, [5; 10]);
    let main = *before.keys().find(|id| **id != tag).unwrap();
    let targets = ref_targets(&dst);
    assert_eq!(before[&main].0.parents.len(), 1);
    assert_eq!(after[&tag].0.parents, Vec::<ObjectKey>::new(), "the tag's commit keeps its parents (none)");
    assert_eq!(after[&main].0.parents, vec![targets[&tag]], "main names the tag's new commit");
    let parent = commit_of(&dst, &after[&main].0.parents[0]);
    assert_eq!(parent.tree, after[&tag].0.tree);
    let report = slicefs_cli::scrub::scrub(&dst, false).unwrap();
    assert!(report.is_clean(), "{:?}", report.errors);
    drop(slicefs_cli::mount::load_store(&dst, WalConfig::PerOp, None).expect("a mount accepts the store"));

    // A second run finds a done copy and moves no ref.
    let again = rehash(&store, "sha256", false);
    assert!(again.contains("is done already"), "{again}");
    assert_eq!(ref_targets(&dst), targets, "a second run moves no ref");
}

/// T-31-28: a ref whose commit is missing refuses the run before any write.
#[test]
fn rehash_refuses_a_ref_whose_commit_is_missing() {
    use metadata::registry::{RefEntry, RefId, RefKind};
    use metadata::segment::{SegmentEntry, SegmentWriter};

    let dir = seeded_with_tag();
    let store = dir.path().join("store");
    let ghost = RefEntry {
        id: RefId::new_v7(1_700_000_000_001, [6; 10]),
        kind: RefKind::Tag,
        target: ObjectKey::example(4242),
        created_at: 1,
        parent: None,
        props: BTreeMap::new(),
    };
    let id = next_segment(&store);
    let mut w = SegmentWriter::new(&store.join("segments").join(format!("segment-{id:06}.seg")), id).unwrap();
    w.write_entry(&SegmentEntry::RefPut(ghost.encode())).unwrap();
    w.close().unwrap();

    let ghost_id = ghost.id.to_string();
    assert_refused_and_unchanged(&store, &["rehash refused", &ghost_id], || refused(&store, "sha256", false));
    assert_refused_and_unchanged(&store, &["rehash refused", &ghost_id], || refused(&store, "sha256", true));
}

/// The refs of the chain fixture, by ID.
struct Chain {
    main: metadata::registry::RefId,
    v1: metadata::registry::RefId,
    v2: metadata::registry::RefId,
    p1: metadata::registry::RefId,
}

/// A ref entry of the chain fixture.
fn chain_ref(id: metadata::registry::RefId, kind: metadata::registry::RefKind, target: ObjectKey, name: &str) -> metadata::registry::RefEntry {
    metadata::registry::RefEntry {
        id,
        kind,
        target,
        created_at: 1_700_000_000,
        parent: None,
        props: BTreeMap::from([("name".to_owned(), name.to_owned())]),
    }
}

/// A BLAKE3-256 store with a chain of three commits: the seed (C0) with the
/// tag `v1`, a write and a commit (C1) with the tag `v2` and the pin `p1`,
/// a write and a commit (C2, main). The IDs of the tags put main before
/// `v2` and `v2` before `v1` in the registry, so a rewrite in registry
/// order sees each child before its parent.
fn chain_store() -> (TempDir, Chain) {
    use metadata::registry::{RefId, RefKind};

    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(41, 60 << 10)).unwrap();
    std::fs::write(src.join("a.txt"), b"first").unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let main = scan_store(&store.join("segments")).unwrap().head.unwrap().owner;
    // UUIDv7 IDs with a time after the seed's: they sort after main; v2 sorts
    // before v1. `created_at` stays small.
    let chain = Chain {
        main,
        v1: RefId::new_v7(0xFFFF_FFFF_FFFF, [1; 10]),
        v2: RefId::new_v7(0xFFFF_FFFF_FF00, [2; 10]),
        p1: RefId::new_v7(1_700_000_000_000, [3; 10]),
    };
    let fs = open_fs(&store);
    let c0 = fs.meta().head_commit().unwrap();
    fs.meta().put_ref(chain_ref(chain.v1, RefKind::Tag, c0, "v1")).unwrap();
    write_file(&fs, 1, "b.bin", &data(42, 50 << 10));
    fs.meta().commit().unwrap();
    let c1 = fs.meta().head_commit().unwrap();
    assert_ne!(c1, c0);
    fs.meta().put_ref(chain_ref(chain.v2, RefKind::Tag, c1, "v2")).unwrap();
    fs.meta().put_ref(chain_ref(chain.p1, RefKind::Pin, c1, "p1")).unwrap();
    write_file(&fs, 1, "c.bin", &data(43, 40 << 10));
    close_fs(fs);
    (dir, chain)
}
/// The commit `key` of the store.
fn commit_of(store: &Path, key: &ObjectKey) -> metadata::commit::Commit {
    let io = content::store_io_read_only(store).unwrap();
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

/// SC1, OPS-01, CMT-03: a chain of three commits, its refs in the registry
/// in the order child before parent, is copied parents first: each new
/// commit names the new commit of its parent. Every ref reads the same
/// files, scrub is clean, and every ref opens through `mount::start` (main
/// writable, the tags and the pin read-only).
#[test]
fn a_three_level_chain_is_copied_parents_first() {
    let (dir, chain) = chain_store();
    let store = dir.path().join("store");
    let order: Vec<_> = scan_store(&store.join("segments")).unwrap().registry.iter().map(|e| e.id).collect();
    let at = |id| order.iter().position(|x| *x == id).unwrap();
    assert!(at(chain.main) < at(chain.v2) && at(chain.v2) < at(chain.v1), "registry order: main, v2, v1");
    assert_chain_links(&store, &chain);
    assert_eq!(all_tags(&store), BTreeSet::from([0x1e]));
    let before = ref_dumps(&store);
    assert_eq!(before.len(), 4);

    let dst = copy(&store, "sha256");
    assert_eq!(all_tags(&dst), BTreeSet::from([0x12]));
    assert_chain_links(&dst, &chain);
    let after = ref_dumps(&dst);
    for (id, (old, old_dump)) in &before {
        let (new, new_dump) = &after[id];
        assert_eq!(new_dump, old_dump, "ref {id} reads the same files");
        assert_eq!((new.time, new.node, &new.message), (old.time, old.node, &old.message), "ref {id}");
    }
    let report = slicefs_cli::scrub::scrub(&dst, false).unwrap();
    assert!(report.is_clean(), "{:?}", report.errors);

    // Each ref opens as `mount --root` opens it; main is last, as its
    // writable mount can write the store.
    for (sel, id, read_only) in [("v1", chain.v1, true), ("v2", chain.v2, true), ("p1", chain.p1, true), ("main", chain.main, false)] {
        let args = slicefs_cli::mount::StartArgs { root: Some(sel.to_owned()), ..Default::default() };
        let started = slicefs_cli::mount::start(&dst, &args, None).unwrap_or_else(|e| panic!("start --root {sel}: {e}"));
        assert_eq!(started.fs.is_read_only(), read_only, "{sel}");
        assert_eq!(common::dump(&started.fs), after[&id].1, "{sel} reads its files through the mount");
        assert!(started.fs.shutdown(), "{sel}: the final commit must work");
        started.stop();
    }
}

/// HASH-04, D-18 over the chain: after a stop at each step, a run again
/// gives the parent links, and the run after that changes nothing.
#[test]
fn a_chain_after_a_stop_at_each_step_then_rerun() {
    for step in [Step::Checked, Step::Created, Step::Copied, Step::Synced, Step::Switched, Step::Done] {
        let (dir, chain) = chain_store();
        let store = dir.path().join("store");
        let dst = copy_path(&store);
        let e = stopped_run(&store, Some(step));
        assert!(e.contains("test hook"), "{step:?}: {e}");
        rehash(&store, "sha256", false);
        assert_eq!(all_tags(&dst), BTreeSet::from([0x12]), "{step:?}");
        assert_chain_links(&dst, &chain);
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

/// A ref made by `root clone` has the commit of its source as its parent.
/// That commit is live (the clone names it), so in the copy `root list`
/// shows its new hash as the parent, the same as the target.
#[test]
fn root_list_shows_the_new_parent_of_a_clone_in_the_copy() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.bin"), data(51, 40 << 10)).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(["root".as_ref(), "clone".as_ref(), store.as_os_str(), "main".as_ref(), "--name".as_ref(), "dev".as_ref()])
        .output()
        .unwrap();
    assert!(out.status.success(), "root clone: {}", String::from_utf8_lossy(&out.stderr));
    // Main moves on; the clone keeps the seed commit as its target and parent.
    let fs = open_fs(&store);
    write_file(&fs, 1, "b.bin", &data(52, 30 << 10));
    close_fs(fs);
    let before = listed(&store, "dev");
    assert_eq!(before["parent"], before["target"]);
    assert!(before["parent"].as_str().unwrap().starts_with("1e"), "{before}");

    let dst = copy(&store, "sha256");
    let after = listed(&dst, "dev");
    assert_ne!(after["target"], before["target"]);
    assert!(after["parent"].as_str().unwrap().starts_with("12"), "{after}");
    assert_eq!(after["parent"], after["target"], "the parent has the new hash of the seed commit");
    assert_eq!(listed(&store, "dev"), before, "the source still lists the old hash");
}

/// The copy is not done until the create-once tag `sys/rehash-done` exists, and
/// the tag is the last thing that the command makes: after the switch segment
/// the copy is still refused at every open; after the tag it opens and is
/// complete. A rerun of a done copy changes nothing.
#[test]
fn a_rehash_copy_is_refused_until_sys_rehash_done() {
    let dir = seeded_store();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    let before = record(&store);
    let e = stopped_run(&store, Some(Step::Switched));
    assert!(e.contains("test hook"), "{e}");
    // The header is there, with the rehash-of line; the switch segment is
    // written; the tag is not.
    assert!(marker(&dst).contains("rehash-of "), "{}", marker(&dst));
    assert!(!segment_names(&dst).is_empty(), "the switch segment is written");
    assert!(!is_done(&dst));
    assert_refused_at_open(&dst);
    // The tag is made last.
    let e = stopped_run(&store, Some(Step::Done));
    assert!(e.contains("test hook"), "{e}");
    assert!(is_done(&dst));
    let tag = chunk_store::engine::dir_store(&dst).unwrap().tag(header::REHASH_DONE_TAG).unwrap();
    assert_eq!(tag.kind, metadata::kinds::K_CHUNK, "the tag names a plain object");
    same_store(&before, &dst);
    content::open_read_only(&dst).unwrap();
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
    let dir = seeded_small();
    let store = dir.path().join("store");
    let dst = copy_path(&store);
    std::fs::create_dir_all(dst.join("pack")).unwrap();
    std::fs::write(dst.join("pack").join("orphan"), b"x").unwrap();
    drop(chunk_store::engine::dir_store(&dst).unwrap());
    assert!(header::read(&dst).unwrap().is_none());
    let report = rehash(&store, "sha256", false);
    assert!(report.contains("copied into"), "{report}");
    assert!(is_done(&dst));
    assert!(marker(&dst).contains("rehash-of "));
}
