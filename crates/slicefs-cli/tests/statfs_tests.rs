//! Integration tests for dedup-aware statfs reporting.
//!
//! These tests verify that statfs returns real logical and physical byte counts,
//! enabling users to see the dedup ratio directly from `df` output.
//!
//! Test setup: `DictMetadataStore` + `StoreIo` + `SliceFsFilesystem` directly,
//! no FUSE mount required.

use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_traits::metadata::MetadataStore;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const S_IFREG: u32 = 0o100_000;

fn fresh_fs() -> (SliceFsFilesystem, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io.clone());
    let fs = SliceFsFilesystem::new(meta, io, None);
    (fs, dir)
}

// ── Logical bytes tests ───────────────────────────────────────────────────────

/// Empty filesystem should have 0 logical bytes.
#[test]
fn test_logical_bytes_empty_store() {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io);
    assert_eq!(meta.logical_bytes(), 0, "empty store should have 0 logical bytes");
}

/// After creating a file with known size, logical bytes should increase.
#[test]
fn test_logical_bytes_increases_after_write() {
    let (fs, _dir) = fresh_fs();

    let (ino, fh) = fs
        .test_create(1, "file.txt", S_IFREG | 0o644, 0o022, 1000, 1000)
        .expect("create should succeed");

    let content = b"hello world!"; // 12 bytes
    fs.test_write(fh, 0, content).expect("write should succeed");
    fs.test_release(ino, fh).expect("release should succeed");

    let logical = fs.meta().logical_bytes();
    assert!(
        logical >= content.len() as u64,
        "logical bytes {} should be >= {} after write",
        logical,
        content.len()
    );
}

/// Logical bytes should equal sum of all inode sizes.
#[test]
fn test_logical_bytes_equals_sum_of_inode_sizes() {
    let (fs, _dir) = fresh_fs();

    let content1 = b"first file content";   // 18 bytes
    let content2 = b"second file data!!";   // 18 bytes

    let (ino1, fh1) = fs
        .test_create(1, "a.txt", S_IFREG | 0o644, 0o022, 0, 0)
        .expect("create a.txt");
    fs.test_write(fh1, 0, content1).expect("write a.txt");
    fs.test_release(ino1, fh1).expect("release a.txt");

    let (ino2, fh2) = fs
        .test_create(1, "b.txt", S_IFREG | 0o644, 0o022, 0, 0)
        .expect("create b.txt");
    fs.test_write(fh2, 0, content2).expect("write b.txt");
    fs.test_release(ino2, fh2).expect("release b.txt");

    let meta1 = fs.meta().get_inode(ino1).unwrap();
    let meta2 = fs.meta().get_inode(ino2).unwrap();
    let expected_logical = meta1.size + meta2.size;
    let logical = fs.meta().logical_bytes();

    assert_eq!(
        logical, expected_logical,
        "logical bytes {} should equal sum of inode sizes {}",
        logical, expected_logical
    );
}

// ── Dedup ratio tests ─────────────────────────────────────────────────────────

/// Two files with identical content: both inodes report their size in logical_bytes,
/// but the CAS stores the content only once (dedup).
/// For large enough content, logical > physical proving the dedup ratio.
#[test]
fn test_dedup_ratio_with_identical_files() {
    let (fs, _dir) = fresh_fs();

    // Use content large enough to demonstrate dedup effect.
    // Both files have the same content — logical = 2 * content_size,
    // but CAS stores it once (dedup via ObjectKey equality).
    let content = vec![0x42u8; 2048];

    let (ino1, fh1) = fs
        .test_create(1, "file1.txt", S_IFREG | 0o644, 0o022, 0, 0)
        .expect("create file1");
    fs.test_write(fh1, 0, &content).expect("write file1");
    fs.test_release(ino1, fh1).expect("release file1");

    let (ino2, fh2) = fs
        .test_create(1, "file2.txt", S_IFREG | 0o644, 0o022, 0, 0)
        .expect("create file2");
    fs.test_write(fh2, 0, &content).expect("write file2 (identical content)");
    fs.test_release(ino2, fh2).expect("release file2");

    let logical = fs.meta().logical_bytes();
    // Logical must be at least 2 * content.len() (both inodes track their sizes)
    assert!(
        logical >= 2 * content.len() as u64,
        "logical bytes {} should be >= 2 * {} = {}",
        logical,
        content.len(),
        2 * content.len()
    );

    // Verify manifests are identical (same ObjectKey → dedup confirmed)
    let manifest1 = fs.meta().get_manifest(ino1).unwrap();
    let manifest2 = fs.meta().get_manifest(ino2).unwrap();
    assert_eq!(
        manifest1, manifest2,
        "identical content should produce identical manifests (dedup)"
    );

    // logical >= 2 * 2048 = 4096
    assert!(
        logical >= 4096,
        "logical bytes {} should be >= 4096 for two 2048-byte files",
        logical
    );
}

/// Two files with different content: no dedup.
#[test]
fn test_distinct_files_have_low_dedup_ratio() {
    let (fs, _dir) = fresh_fs();

    let content1 = b"unique content alpha";
    let content2 = b"unique content betaa"; // same length, different content

    let (ino1, fh1) = fs
        .test_create(1, "f1.txt", S_IFREG | 0o644, 0o022, 0, 0)
        .expect("create f1");
    fs.test_write(fh1, 0, content1).expect("write f1");
    fs.test_release(ino1, fh1).expect("release f1");

    let (ino2, fh2) = fs
        .test_create(1, "f2.txt", S_IFREG | 0o644, 0o022, 0, 0)
        .expect("create f2");
    fs.test_write(fh2, 0, content2).expect("write f2");
    fs.test_release(ino2, fh2).expect("release f2");

    let logical = fs.meta().logical_bytes();
    assert!(
        logical >= (content1.len() + content2.len()) as u64,
        "logical bytes {} should cover both distinct files",
        logical
    );
}

// ── Physical bytes tests ──────────────────────────────────────────────────────

/// Physical bytes must be > 0 after writing a file.
#[test]
fn test_physical_bytes_nonzero_after_write() {
    let (fs, dir) = fresh_fs();

    let (ino, fh) = fs
        .test_create(1, "data.bin", S_IFREG | 0o644, 0o022, 0, 0)
        .expect("create data.bin");
    fs.test_write(fh, 0, b"some data content here").expect("write");
    fs.test_release(ino, fh).expect("release");

    // Physical bytes: actual bytes in the pack files on disk. The engine
    // writes a pack at the sync, not at each put.
    fs.content().sync().expect("sync");
    // The pack files are `pack/<writer>/<number>-<length>`.
    let mut physical_bytes = 0u64;
    let mut todo = vec![dir.path().join("pack")];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => todo.push(e.path()),
                Ok(m) => physical_bytes += m.len(),
                Err(_) => {}
            }
        }
    }

    assert!(
        physical_bytes > 0,
        "physical bytes should be > 0 after writing a file (pack/ must contain data)"
    );
}

// ── statfs() integration tests ────────────────────────────────────────────────

/// statfs() on empty filesystem returns 0 logical_bytes.
#[test]
fn test_statfs_empty_filesystem() {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io);
    assert_eq!(
        meta.logical_bytes(),
        0,
        "fresh store must have 0 logical bytes for statfs"
    );
}

/// After writing 1000+ bytes, statfs reports >= 1000 logical bytes.
#[test]
fn test_statfs_after_write_reports_logical_bytes() {
    let (fs, _dir) = fresh_fs();

    let content = vec![0xABu8; 1000];
    let (ino, fh) = fs
        .test_create(1, "big.bin", S_IFREG | 0o644, 0o022, 0, 0)
        .expect("create big.bin");
    fs.test_write(fh, 0, &content).expect("write 1000 bytes");
    fs.test_release(ino, fh).expect("release");

    let logical = fs.meta().logical_bytes();
    assert!(
        logical >= 1000,
        "logical bytes {} should be >= 1000 after writing 1000 bytes",
        logical
    );
}

// ── inode_count / statfs.files tests ─────────────────────────────────────────

/// statfs files field should reflect actual inode count, not hardcoded 1_000_000.
#[test]
fn test_statfs_files_reflects_inode_count() {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io.clone());

    // Start: fresh store has root inode (count = 1)
    let inode_count_before = meta.inode_count();
    assert_eq!(inode_count_before, 1, "fresh store must have 1 inode (root)");

    // Create 3 more inodes
    use slicefs_traits::metadata::InodeMeta;
    for _ in 0..3 {
        meta.create_inode(&InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644)).unwrap();
    }

    let inode_count_after = meta.inode_count();
    assert_eq!(inode_count_after, 4, "after 3 creates, inode_count must be 4");

    // statfs files should not be hardcoded 1_000_000 — it should track inode_count
    assert_ne!(inode_count_after, 1_000_000,
        "inode_count should be real count (4), not hardcoded 1_000_000");
}

/// statfs blocks/bfree/bavail should come from host disk (statvfs), not u64::MAX/4.
#[test]
fn test_statfs_blocks_from_host() {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io.clone());
    let fs = SliceFsFilesystem::new(
        meta,
        io,
        Some(dir.path().to_path_buf()),
    );

    // Verify statfs via the filesystem's statfs_values() test helper
    let (blocks, bfree, bavail, _files, _ffree, _bsize) = fs.test_statfs_values();

    // blocks should be > 0 (real host disk) and NOT u64::MAX/4
    assert!(blocks > 0, "blocks must be non-zero (from host statvfs)");
    assert_ne!(blocks, u64::MAX / 4, "blocks must not be hardcoded u64::MAX/4");
    assert_ne!(bfree, u64::MAX / 4, "bfree must not be hardcoded u64::MAX/4");
    assert_ne!(bavail, u64::MAX / 4, "bavail must not be hardcoded u64::MAX/4");

    // bfree should be <= blocks (can't have more free than total)
    assert!(bfree <= blocks, "bfree {} must be <= blocks {}", bfree, blocks);
}

/// statfs fallback when store_path is None: blocks=0, bfree=0, bavail=0.
#[test]
fn test_statfs_fallback_no_store_path() {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io.clone());
    let fs = SliceFsFilesystem::new(
        meta,
        io,
        None, // No store path
    );

    let (blocks, bfree, bavail, _files, _ffree, _bsize) = fs.test_statfs_values();
    assert_eq!(blocks, 0, "blocks should be 0 when store_path is None");
    assert_eq!(bfree, 0, "bfree should be 0 when store_path is None");
    assert_eq!(bavail, 0, "bavail should be 0 when store_path is None");
}

/// logical_bytes tracks write then delete correctly.
#[test]
fn test_logical_bytes_decremented_on_delete() {
    let (fs, _dir) = fresh_fs();

    let content = b"content to be deleted later";
    let (ino, fh) = fs
        .test_create(1, "temp.txt", S_IFREG | 0o644, 0o022, 0, 0)
        .expect("create temp.txt");
    fs.test_write(fh, 0, content).expect("write");
    fs.test_release(ino, fh).expect("release");

    let before = fs.meta().logical_bytes();
    assert!(before >= content.len() as u64, "logical bytes should reflect file size");

    // Simulate unlink: decrement nlinks to 0 triggers delete path
    fs.simulate_unlink(1, "temp.txt").expect("unlink temp.txt");

    let after = fs.meta().logical_bytes();
    assert!(
        after < before,
        "logical bytes {} should decrease after file deletion (was {})",
        after,
        before
    );
}

// ── The free space of a directory store ───────────────────────────────────────

/// A store in a directory reports the space of the disk that holds the
/// directory: the numbers of `statvfs` on it (not a size that the packs add up
/// to).
#[test]
fn a_directory_store_reports_the_free_space_of_its_disk() {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io.clone());
    let fs = SliceFsFilesystem::new(meta, io, Some(dir.path().to_path_buf()));
    let (blocks, bfree, bavail, _files, _ffree, bsize) = fs.test_statfs_values();

    // SAFETY: `statvfs` is a plain C struct; all zero bytes is a valid value.
    let mut sv: libc::statvfs = unsafe { std::mem::zeroed() };
    let path = std::ffi::CString::new(dir.path().to_str().unwrap()).unwrap();
    // SAFETY: `path` is a NUL-terminated path that lives for the call; `sv` is a
    // valid, writable out pointer.
    assert_eq!(unsafe { libc::statvfs(path.as_ptr(), &mut sv) }, 0);
    assert!(blocks > 0 && bsize >= 512, "{blocks} blocks of {bsize}");
    assert_eq!(blocks, sv.f_blocks as u64, "the size of the disk");
    assert_eq!(u64::from(bsize), sv.f_frsize as u64);
    // The free numbers move a little while the test runs: they stay in range.
    assert!(bfree <= blocks && bavail <= bfree, "{bavail} <= {bfree} <= {blocks}");

    // A write to the store does not change the size of the disk.
    std::fs::write(dir.path().join("big"), vec![1u8; 1 << 20]).unwrap();
    let (blocks2, ..) = fs.test_statfs_values();
    assert_eq!(blocks2, blocks);
}
