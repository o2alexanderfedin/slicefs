//! The same stream sent in tiny and large requests must have the same root.
#![cfg(not(miri))]

use std::sync::Arc;
use chunk_store::{ChunkStore, Options, file::{FileReader, FileWriter}};
use storage::mem_shared::MemShared;

#[test]
fn adaptive_stream_boundaries() {
    if std::env::var_os("SLICEFS_TEST_STREAM_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "adaptive_stream_boundaries"])
            .env("SLICEFS_TEST_STREAM_CHILD", "1")
            .env("SLICEFS_IO_MIB", "32")
            .status().unwrap();
        assert!(status.success());
        return;
    }
    let mut x = 12345u64;
    let bytes: Vec<_> = (0..(2 << 20) + 173).map(|_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x as u8
    }).collect();
    let write = |piece: usize| {
        let store = ChunkStore::on_mem_tuned(Arc::new(MemShared::new()), Options::default(), |t| {
            t.pack_objects = 12;
        }).unwrap();
        let mut writer = FileWriter::new();
        for part in bytes.chunks(piece) {
            writer.write(&store, part).unwrap();
        }
        let root = writer.finish(&store).unwrap();
        store.sync().unwrap();
        let mut reader = FileReader::open(&store, root).unwrap();
        assert_eq!(reader.read(&store, 0, bytes.len()).unwrap(), bytes);
        root
    };
    let small = write(4093);
    // With small writes the held bytes never reach 128 KiB: no helper task ran.
    assert!(storage_engine::tasks::stats().split_whitespace().any(|p| p == "cpu_tasks=0"));
    assert_eq!(small, write(1 << 20));
    // The large writes used the batch path. With one core the CPU pool has
    // no helper, and the batch path falls back to the serial puts.
    if std::thread::available_parallelism().map_or(1, usize::from) > 1 {
        assert!(!storage_engine::tasks::stats().split_whitespace().any(|p| p == "cpu_tasks=0"));
    }
}
