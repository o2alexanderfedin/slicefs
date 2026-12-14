//! Each backend passes the conformance suite of the storage layer (the L of
//! SOLID). The S3 backend connects through the same `S3Store` that
//! `crates/storage-s3/tests/emulator.rs` runs this suite on.

use std::path::Path;

use slicefs::{Backend, DirBackend, Location};
use storage::conformance;
use storage::TempScratch;

#[test]
fn the_directory_backend_passes_the_shared_store_suite() {
    let dir = tempfile::tempdir().unwrap();
    let at = Location::Dir(dir.path().join("store"));
    let home = Path::new("/nonexistent/home");
    conformance::shared(
        &|| {
            let parts = DirBackend.connect(&at, home).unwrap();
            (parts.packs, parts.values)
        },
        true,
    );
}

#[test]
fn the_scratch_folder_of_the_directory_backend_passes_the_scratch_suite() {
    let dir = tempfile::tempdir().unwrap();
    let parts = DirBackend.connect(&Location::Dir(dir.path().join("store")), Path::new("/nonexistent/home")).unwrap();
    std::fs::create_dir_all(&parts.scratch).unwrap();
    conformance::scratch(&TempScratch::new(&parts.scratch));
}
