//! Bounded directory-nlink design regression for #670; no FUSE or huge fixture.

use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_traits::metadata::MetadataStore;
use std::sync::{Arc, Mutex};

const DIR_MODE: u32 = 0o040755;

fn fresh_fs() -> (SliceFsFilesystem, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io.clone());
    (SliceFsFilesystem::new(meta, io, None), dir)
}

fn mkdir(fs: &SliceFsFilesystem, parent: u64, name: &str) -> u64 {
    fs.simulate_mkdir(parent, name, DIR_MODE, 0o022, 0, 0)
        .unwrap()
}

fn nlink(fs: &SliceFsFilesystem, ino: u64) -> u32 {
    fs.meta().get_inode(ino).unwrap().nlinks
}

#[test]
fn rmdir_checks_entries_not_the_reported_directory_nlink() {
    let (fs, _tmp) = fresh_fs();
    let wide = mkdir(&fs, 1, "wide");
    let child = mkdir(&fs, wide, "child");
    // A handful of real entries is enough to test structural emptiness.
    fs.meta().modify_inode(wide, |m| m.nlinks = 1).unwrap();
    assert_eq!(fs.simulate_rmdir(1, "wide"), Err(libc::ENOTEMPTY));
    assert_eq!(fs.test_lookup(wide, "child").unwrap().0, child);
    assert_eq!(nlink(&fs, wide), 1);
}

#[test]
#[ignore = "Enable with the feature-gated unknown directory nlink implementation (#670)"]
fn wide_directory_crosses_u32_boundary_without_losing_namespace_entries() {
    let (fs, _tmp) = fresh_fs();
    let wide = mkdir(&fs, 1, "wide");
    let other = mkdir(&fs, 1, "other");

    // Seed the actual representation boundary, not billions of entries.
    fs.meta()
        .modify_inode(wide, |m| m.nlinks = u32::MAX - 1)
        .unwrap();
    let last_exact = mkdir(&fs, wide, "last-exact");
    assert_eq!(nlink(&fs, wide), u32::MAX);

    let overflow = mkdir(&fs, wide, "overflow");
    assert_eq!(nlink(&fs, wide), 1, "directory count is now unknown");
    assert_eq!(fs.test_lookup(wide, "last-exact").unwrap().0, last_exact);
    assert_eq!(fs.test_lookup(wide, "overflow").unwrap().0, overflow);
    assert_eq!(fs.test_lookup(overflow, "..").unwrap().0, wide);
    assert_eq!(fs.simulate_rmdir(1, "wide"), Err(libc::ENOTEMPTY));

    fs.simulate_rename(wide, "overflow", other, "moved", 0)
        .unwrap();
    assert_eq!(nlink(&fs, wide), 1, "moving a child must not decrement the marker");
    assert_eq!(nlink(&fs, other), 3, "an ordinary parent still counts exactly");
    assert_eq!(fs.test_lookup(other, "moved").unwrap().0, overflow);
    assert_eq!(fs.test_lookup(overflow, "..").unwrap().0, other);

    fs.simulate_rmdir(wide, "last-exact").unwrap();
    assert_eq!(nlink(&fs, wide), 1, "removal must not turn the marker into zero");
    fs.simulate_rmdir(1, "wide").unwrap();
    assert!(fs.test_lookup(1, "wide").is_err());
}
