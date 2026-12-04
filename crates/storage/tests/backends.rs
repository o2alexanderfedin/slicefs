//! The conformance tests on the memory backend and on a directory.

use std::path::Path;
use std::sync::Arc;
use storage::conformance as c;
use storage::mem::MemStore;
use storage::{FileJournal, LocalPacks, LocalRoots, SharedDir, TempScratch};

fn local(dir: &Path) -> c::Handle {
    (
        Arc::new(LocalPacks::open(dir).unwrap()),
        Arc::new(LocalRoots::open(dir).unwrap()),
    )
}

#[test]
fn local_store() {
    let dir = tempfile::tempdir().unwrap();
    // A relative name of the directory of the host part is made too.
    c::store(&|| local(dir.path()), &dir.path().join("host/a"), 3);
}

#[test]
fn local_root_create_race() {
    for _ in 0..10 {
        let dir = tempfile::tempdir().unwrap();
        c::root_create_race(&|| local(dir.path()));
    }
}

#[test]
fn mem_store() {
    let dir = tempfile::tempdir().unwrap();
    let m = Arc::new(MemStore::new().unwrap());
    c::store(&|| (m.clone(), m.clone()), dir.path(), 3);
}

#[test]
fn mem_root_create_race() {
    for _ in 0..10 {
        let m = Arc::new(MemStore::new().unwrap());
        c::root_create_race(&|| (m.clone(), m.clone()));
    }
}

#[test]
fn shared_directory() {
    let dir = tempfile::tempdir().unwrap();
    let open = || Arc::new(SharedDir::open(dir.path()).unwrap());
    c::shared(&|| (open(), open()), true);
}

#[test]
fn journals() {
    let dir = tempfile::tempdir().unwrap();
    c::journal(&FileJournal::open(dir.path()).unwrap());
    c::journal(&MemStore::new().unwrap());
}

#[test]
fn scratch_files() {
    let dir = tempfile::tempdir().unwrap();
    c::scratch(&TempScratch::new(dir.path()));
    // No file has a name.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
