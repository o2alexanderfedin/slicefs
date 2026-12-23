//! Exercise the opt-in process settings without mutating the environment of
//! other tests. Use the same executable and isolate the enabled run.
#![cfg(not(miri))]

use std::sync::Arc;
use storage::mem_shared::MemShared;
use storage_engine::{Store, Writer, tasks};

#[test]
fn adaptive_round_trip() {
    if std::env::var_os("SLICEFS_TEST_ADAPTIVE_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "adaptive_round_trip", "--nocapture"])
            .env("SLICEFS_TEST_ADAPTIVE_CHILD", "1")
            .env("SLICEFS_IO_MIB", "16")
            .env("SLICEFS_IO_READERS", "2")
            .env("SLICEFS_IO_CPU", "2")
            .status().unwrap();
        assert!(status.success());
        return;
    }
    assert!(tasks::enabled());
    let dir = tempfile::tempdir().unwrap();
    let mem = Arc::new(MemShared::new());
    let mut s = Store::new(mem.clone(), mem, dir.path().to_path_buf());
    s.t.pack_objects = 2;
    let w = Writer::open(&s).unwrap();

    let ranges: Vec<_> = (0..16).map(|i| i * 8192..(i + 1) * 8192).collect();
    let block = Arc::new((0..16 * 8192).map(|i| (i / 8192) as u8).collect::<Vec<_>>());
    let expected: Vec<_> = ranges.iter().map(|r| s.object_id(&block[r.clone()])).collect();
    // Deny extra memory, then exercise admitted work with fresh data.
    assert!(tasks::reserve(usize::MAX).is_none());
    let held = tasks::reserve(16 << 20);
    assert_eq!(w.put(b"inline").unwrap(), s.object_id(b"inline"));
    drop(held);
    let ids = w.put_chunks(block.clone(), &ranges).unwrap();
    assert_eq!(ids, expected);
    assert!(!tasks::stats().split_whitespace().any(|p| p == "handoffs=0"));
    assert_eq!(w.put_chunks(block.clone(), &ranges).unwrap(), ids);
    w.flush().unwrap();
    let mut query = ids.clone();
    query.reverse();
    query.push(ids[0]);
    let got = w.get_many(&query).unwrap();
    for (i, data) in got.iter().take(16).enumerate() {
        assert_eq!(data, &vec![15 - i as u8; 8192]);
    }
    assert_eq!(got.last().unwrap(), &vec![0; 8192]);
    assert!(w.put_chunks(block, &[0..4, 3..8]).is_err());
    assert!(!tasks::stats().split_whitespace().any(|p| p == "read_tasks=0"));
    drop(w);
    assert!(tasks::stats().split_whitespace().any(|p| p == "io_used=0"));
}
