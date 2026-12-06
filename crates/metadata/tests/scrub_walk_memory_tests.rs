//! The memory of the scrub walk does not grow with the object count (plan
//! 41-22, INT-07: no whole map of objects in RAM). One test in one file, so
//! that the resident size of the process is the walk's and no other test's.

use std::sync::Arc;

use metadata::scrub_walk::{ScrubCounts, scrub_commit};
use storage::mem_shared::MemShared;
use storage_engine::conformance::{TestRefs, node};
use storage_engine::{ObjectId, Reader, Store, Writer};

/// Objects in the store: a chunk each, under nodes of `PER_NODE` chunks.
#[cfg(target_os = "linux")]
const OBJECTS: u64 = 2_000_000;
#[cfg(not(target_os = "linux"))]
const OBJECTS: u64 = 100_000;
const PER_NODE: u64 = 1000;

/// A field of `/proc/self/status` in KiB (Linux only).
#[cfg(target_os = "linux")]
fn status_kib(field: &str) -> u64 {
    let text = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = text.lines().find(|l| l.starts_with(field)).unwrap_or_else(|| panic!("no {field}"));
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn scrub_memory_does_not_grow_with_the_object_count() {
    let mem = Arc::new(MemShared::new());
    let scratch = tempfile::tempdir().unwrap();
    let store = Store::new(mem.clone(), mem.clone(), scratch.path().join("engine"));
    let w = Writer::open_branch(&store, "b", &mut |_, _| Ok(())).unwrap();
    let mut nodes = Vec::new();
    for first in (0..OBJECTS).step_by(PER_NODE as usize) {
        let ids: Vec<ObjectId> = (first..(first + PER_NODE).min(OBJECTS)).map(|n| w.put(&n.to_le_bytes()).unwrap()).collect();
        let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
        nodes.push(w.put_node(&node(&ids), &refs).unwrap());
    }
    let refs: Vec<(ObjectId, u8)> = nodes.iter().map(|id| (*id, 1)).collect();
    let root = w.put_node(&node(&nodes), &refs).unwrap();
    w.commit(root, 2, b"").unwrap();
    w.close().unwrap();
    let r = Reader::open_branch(&store, "b", true).unwrap();

    // The resident size before, and the highest one during the walk. Writing 5
    // to `clear_refs` sets the peak (VmHWM) to the current size.
    #[cfg(target_os = "linux")]
    let before = {
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        status_kib("VmRSS:")
    };
    let mut found = 0;
    let dir = scratch.path().join("scrub");
    let counts = scrub_commit(&r, &TestRefs, &dir, &mut |_| found += 1).unwrap();
    #[cfg(target_os = "linux")]
    {
        let grew = status_kib("VmHWM:").saturating_sub(before);
        eprintln!("SCRUB_MEMORY objects={OBJECTS} grew_kib={grew}");
        assert!(grew < 64 << 10, "the scrub of {OBJECTS} objects grew the process by {grew} KiB");
    }
    assert_eq!(found, 0);
    assert_eq!(counts, ScrubCounts { nodes: OBJECTS.div_ceil(PER_NODE) + 1, chunks: OBJECTS });
    assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 0, "the temp files are removed");
    r.close().unwrap();
}
