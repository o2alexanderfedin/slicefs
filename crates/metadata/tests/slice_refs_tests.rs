//! `SliceRefs` and the kinds of SliceFS objects (plan 41-14).
//!
//! - A file and the metadata trees, written as typed engine nodes, survive an
//!   engine collection that follows `SliceRefs`.
//! - `SliceRefs` is total, and an object under a wrong kind is `Ok` or
//!   `Corrupt`.
//! - The kind numbers are persisted, so a test fixes them.

use std::sync::Arc;
use std::time::Duration;

use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkStore, ObjectId, Options};
use metadata::kinds::*;
use metadata::refs::SliceRefs;
use storage::mem_shared::MemShared;
use storage_engine::{collect, CollectOptions, Store};
use tempfile::TempDir;

/// A seeded xorshift stream.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n + 8);
        while v.len() < n {
            v.extend_from_slice(&self.next().to_le_bytes());
        }
        v.truncate(n);
        v
    }
}

/// The options of a front that records links with `SliceRefs`.
fn typed() -> Options {
    Options { refs: Some(Arc::new(SliceRefs)), ..Options::default() }
}

/// Every object is dead that is in no tag: the collector acts at once.
fn collect_all(store: &Store) {
    let o = CollectOptions { grace: Duration::ZERO, dead_one_of: u64::MAX, ..CollectOptions::default() };
    collect(store, &SliceRefs, &o).unwrap();
}

/// A store in RAM, a front on it with `SliceRefs`, and a directory for the
/// temporary files of both.
struct Fixture {
    store: Store,
    _scratch: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let mem = Arc::new(MemShared::new());
        let scratch = TempDir::new().unwrap();
        let store = Store::new(mem.clone(), mem.clone(), scratch.path().to_path_buf());
        Fixture { store, _scratch: scratch }
    }

    fn front(&self) -> ChunkStore {
        ChunkStore::new(self.store.clone(), typed()).unwrap()
    }

    /// A front that only reads, on the same packs.
    fn reader(&self) -> ChunkStore {
        ChunkStore::new(self.store.clone(), Options { read_only: true, ..typed() }).unwrap()
    }
}

/// The content of the file `key`, read in whole in 1 MiB steps and compared
/// with `want`.
fn same_content(cs: &ChunkStore, key: ObjectId, want: &[u8]) -> bool {
    let mut r = FileReader::open(cs, key).unwrap();
    if r.len() != want.len() as u64 {
        return false;
    }
    let step = 1 << 20;
    (0..want.len()).step_by(step).all(|at| {
        let n = step.min(want.len() - at);
        r.read(cs, at as u64, n).unwrap() == want[at..at + n]
    })
}

#[test]
fn a_file_keeps_every_chunk_through_collect() {
    let fx = Fixture::new();
    let front = fx.front();
    let data = Rng(0x9e37_79b9_7f4a_7c15).bytes(20 << 20);

    let mut w = FileWriter::new();
    w.write(&front, &data).unwrap();
    let root = w.finish(&front).unwrap();
    front.sync().unwrap();
    front.publish_tag("t", root, K_SFM).unwrap();

    // Objects that no root names.
    let mut rng = Rng(7);
    let unrelated: Vec<ObjectId> = (0..100).map(|_| front.put(&rng.bytes(5000)).unwrap()).collect();
    front.sync().unwrap();
    // The packs of a live writer are not collected.
    front.close().unwrap();

    collect_all(&fx.store);

    let after = fx.reader();
    assert!(same_content(&after, root, &data), "the file reads back whole");
    assert!(unrelated.iter().all(|id| !after.contains(id)), "the unrelated chunks are gone");
    // The file has several levels, so the test covers links of SFM1 nodes too.
    let files = chunk_store::file::file_objects(&after, root).unwrap();
    assert!(files.len() > 1_500, "a 20 MiB file has thousands of chunks: {}", files.len());
}

#[test]
fn the_kind_numbers_are_fixed() {
    assert_eq!(
        [K_CHUNK, K_SFM, K_COMMIT, K_ROOT, K_MAP_MANIFEST, K_MAP_REFCOUNT, K_MAP_XATTR, K_MAP_INODE, K_MAP_DIR, K_MANIFEST_PAGE, K_FORMAT, K_HEAD],
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]
    );
    // `chunk-store` cannot name the kinds of this crate.
    assert_eq!(chunk_store::file::K_CHUNK, K_CHUNK);
    assert_eq!(chunk_store::file::K_SFM, K_SFM);
}
