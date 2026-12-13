//! OBJ-05, D-7 (49-OWNER-DECISIONS): a reader of a snapshot commit makes
//! exactly one GET of the snapshot object when it opens it, and reads no pack
//! table. The read of the tag record and of the hold lease count on their own.
//!
//! The S3 side is the stub of `common/stub.rs`: its waits run on paused tokio
//! time. The engine runs on a `ManualClock`. Each test has a real-time
//! watchdog.

mod common;
#[path = "common/stub.rs"]
#[allow(dead_code, reason = "these tests use a part of the stub")]
mod stub_server;

use common::{config, paused_shared};
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use storage_engine::conformance::{node, TestRefs};
use storage_engine::{Clock, ManualClock, ObjectId, Reader, Store, Tuning, Writer};
use stub_server::Stub;

const LIMIT: Duration = Duration::from_secs(300);

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// Bytes that do not compress.
fn noise(n: u64, len: usize) -> Vec<u8> {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// An engine store on the stub, on `clock`.
fn engine(stub: &Stub, scratch: &Path, clock: &Arc<ManualClock>) -> Store {
    let cfg = config(&stub.url, "ACCESSKEYTEXT", "SECRETKEYTEXT");
    let (packs, values) = paused_shared(&cfg);
    let mut s = Store::new(packs, values, scratch.to_path_buf());
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s
}

/// `small` objects below the minimum chunk size (100 to 3,000 bytes) and one
/// object of 1 MiB (a pack of its own).
fn objects(small: u64) -> Vec<Vec<u8>> {
    let small = (0..small).map(|n| noise(n, 100 + (n as usize * 37) % 2900));
    small.chain(std::iter::once(noise(1_000_000, 1 << 20))).collect()
}

/// D-7: a tag with a snapshot object of more than the first read of an open
/// (64 KiB) and less than `Tuning::snapshot_whole_max`. The open of a reader
/// of the tag and the reads of its root node and of every object make one GET
/// of the snapshot object and no GET of a pack table.
#[test]
fn a_small_tag_reads_its_object_with_one_get() {
    let _dog = watchdog("a_small_tag_reads_its_object_with_one_get", LIMIT);
    let clock = ManualClock::new();
    let stub = Stub::start();
    let scratch = tempfile::tempdir().unwrap();
    let s = engine(&stub, scratch.path(), &clock);

    let tree = objects(2_000);
    let w = Writer::open(&s).unwrap();
    let ids: Vec<ObjectId> = tree.iter().map(|o| w.put(o).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    let tag = w.publish_with_snapshot("t", root, 1, b"", &TestRefs).unwrap();
    w.close().unwrap();
    let snap = tag.snap.expect("the tag has a snapshot object");
    let whole_max = Tuning::default().snapshot_whole_max;
    eprintln!("snapshot object: {} bytes; whole read up to {whole_max} bytes", snap.len);
    assert!(snap.len > 64 << 10, "the object is longer than the first read of an open: {}", snap.len);
    assert!(snap.len <= whole_max, "the object is read whole: {}", snap.len);
    stub.seen_by_class();

    // A reader with a hold, as a mount of the tag has.
    let r = Reader::open_tag(&s, "t", true).unwrap();
    assert_eq!(r.get(&root).unwrap(), node(&ids), "the root reads back");
    for (chunk, want) in ids.chunks(500).zip(tree.chunks(500)) {
        assert!(r.get_many(chunk).unwrap() == want, "the objects read back");
    }
    let counts = stub.seen_by_class();
    let line: Vec<String> = counts.iter().map(|(c, n)| format!("{c}={n}")).collect();
    eprintln!("requests of the open and the reads: {}", line.join(" "));
    assert_eq!(counts["snap_get"], 1, "one GET of the snapshot object: {counts:?}");
    assert_eq!(counts["pack_table_get"], 0, "no GET of a pack table: {counts:?}");
    r.close().unwrap();
}
