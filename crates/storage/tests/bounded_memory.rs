//! INT-07: a large pack takes little memory. This file has one test, so no
//! other test changes the memory of the process.

use storage::conformance::bounded_memory;
use storage::mem::MemStore;
use storage::LocalPacks;

const MIB: usize = 1 << 20;

#[test]
fn memory_and_local_backends() {
    let dir = tempfile::tempdir().unwrap();
    let local = LocalPacks::open(dir.path()).unwrap();
    bounded_memory(&local, 256 * MIB as u64, 4 * MIB, 32 * MIB as u64);
    let mem = MemStore::new().unwrap();
    bounded_memory(&mem, 256 * MIB as u64, 4 * MIB, 32 * MIB as u64);
}
