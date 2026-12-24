//! #165, part 1: the file system keeps no reference count. Writes,
//! overwrites and unlinks change the maps only; `slicefs stats` still
//! shows the sharing (a walk of the live tree), and `slicefs scrub` is
//! clean and has no count line.

pub mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use metadata::store::DictMetadataStore;
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::test_flow::create_seed_clone;
use slicefs_cli::stats::content_stats;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// `n` bytes from `seed` (no two chunks of one file are the same).
fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}

/// The file system on the seeded store `store`.
fn open_fs(store: &Path) -> SliceFsFilesystem {
    let (io, log) = common::branch_io(store);
    let io = Arc::new(Mutex::new(io));
    let mut meta: DictMetadataStore = common::load_attached_with(store, io.clone(), &log);
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()))
}

/// Commit, stop the write log and close the content store.
fn close_fs(fs: SliceFsFilesystem) {
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
}

/// Create `name` in the root directory with `bytes`; returns its inode.
fn write_new(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) -> u64 {
    let (ino, fh) = fs.test_create(1, name, 0o644, 0, 0, 0).unwrap();
    assert_eq!(fs.test_write(fh, 0, bytes).unwrap() as usize, bytes.len());
    fs.test_release(ino, fh).unwrap();
    ino
}

fn read_all(fs: &SliceFsFilesystem, ino: u64) -> Vec<u8> {
    let size = fs.test_getattr(ino).unwrap().size;
    fs.test_read(ino, 0, size as u32).unwrap()
}

/// Write A, write B with the same bytes: one content that two files share.
/// Overwrite A with other bytes and unlink B: no content is shared, and A
/// reads its new bytes. Scrub is clean and its report has no count field.
#[test]
fn writes_and_unlinks_need_no_count() {
    let app = common::app(None);
    let src = TempDir::new().unwrap();
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create_seed_clone(&app, &store, src.path(), "base", None).unwrap();

    let same = data(1, 300_000);
    let other = data(2, 200_000);

    let fs = open_fs(&store);
    let a = write_new(&fs, "a", &same);
    let b = write_new(&fs, "b", &same);
    fs.meta().commit().unwrap();
    assert_eq!(fs.meta().get_manifest(a).unwrap(), fs.meta().get_manifest(b).unwrap(), "one content for both files");
    let st = content_stats(fs.meta()).unwrap();
    assert_eq!((st.dist.unique, st.dist.shared_2x, st.dist.shared_3plus), (0, 1, 0), "one content shared two times");

    // Overwrite A: a truncate to 0, then a new write.
    fs.test_setattr_size(a, None, 0).unwrap();
    let (fh, _) = fs.test_open(a, libc::O_RDWR).unwrap();
    assert_eq!(fs.test_write(fh, 0, &other).unwrap() as usize, other.len());
    fs.test_release(a, fh).unwrap();
    fs.simulate_unlink(1, "b").unwrap();
    fs.meta().commit().unwrap();

    assert!(read_all(&fs, a) == other, "A reads its new bytes");
    assert!(fs.test_getattr(b).is_err(), "B is gone");
    let st = content_stats(fs.meta()).unwrap();
    assert_eq!((st.dist.unique, st.dist.shared_2x, st.dist.shared_3plus), (1, 0, 0), "no content is shared");
    assert_eq!(st.unique_content_bytes, other.len() as u64);
    close_fs(fs);

    let report = slicefs_cli::scrub::scrub(&app, &store, false).unwrap();
    assert!(report.is_clean(), "scrub: {:?}", report.errors);
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("saturated"), "the scrub report has no count field: {json}");

    // A new mount reads the same files.
    let fs = open_fs(&store);
    assert!(read_all(&fs, a) == other, "A after a new mount");
    assert!(fs.test_getattr(b).is_err(), "B after a new mount");
    close_fs(fs);
}
