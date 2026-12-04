//! The conformance tests on the memory backend and on a directory.

use std::path::Path;
use std::sync::Arc;
use storage::conformance as c;
use storage::mem::MemStore;
use storage::{
    ErrorKind, FileJournal, LocalPacks, LocalRoots, PackName, SharedDir, SharedPacks, TempScratch,
    WriterId,
};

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

#[test]
fn shared_dir_reads_many_packs_with_a_bounded_file_cache() {
    let dir = tempfile::tempdir().unwrap();
    let d = SharedDir::open(dir.path()).unwrap();
    let writer = WriterId(7);
    // More packs than the cache has files; each pack has its own bytes.
    let packs: Vec<(PackName, Vec<u8>)> = (0..100u64)
        .map(|n| {
            let data: Vec<u8> = (0..200 + n).map(|i| (i + n) as u8).collect();
            let name = PackName {
                writer,
                num: n,
                len: data.len() as u64,
            };
            (name, data)
        })
        .collect();
    for (name, data) in &packs {
        d.write(*name, data).unwrap();
    }
    let read = |name: PackName, want: &[u8]| {
        let mut buf = vec![0; want.len() - 10];
        assert_eq!(d.read(name, 5, &mut buf).unwrap(), buf.len());
        assert_eq!(buf, want[5..want.len() - 5]);
    };
    // Three rounds in a mixed order, from a fixed pseudo-random walk.
    let mut x = 12345u64;
    for _ in 0..300 {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let (name, data) = &packs[(x >> 33) as usize % packs.len()];
        read(*name, data);
    }
    for (name, data) in &packs {
        read(*name, data);
    }
    // Remove half of them: those fail, the others still read.
    let gone: Vec<PackName> = packs.iter().step_by(2).map(|p| p.0).collect();
    d.remove(&gone).unwrap();
    for (name, data) in &packs {
        if gone.contains(name) {
            let e = d.read(*name, 0, &mut [0; 4]).unwrap_err();
            assert_eq!(e.kind, ErrorKind::NotFound);
        } else {
            read(*name, data);
        }
    }
}
