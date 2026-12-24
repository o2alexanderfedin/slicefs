//! The client and the tiny server hold a small, fixed amount of memory. The
//! test counts the bytes that the program has from the allocator. It does not
//! look at the RSS: on macOS the allocator keeps freed pages, and the RSS has
//! them too, so it rises when nothing is held. The counters are of the whole
//! process, so this file has one test.

pub mod common;

use common::mini::Mini;
use common::world;
use lab_facade::{BlobSpace, PutCond};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const MIB: usize = 1 << 20;
const PIECE: usize = 8 * MIB;
/// Enough for a copy in the client and one in the server, and small next to
/// the bytes of one step.
const LIMIT: usize = 24 * MIB;

struct Counter;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn add(n: usize) {
    PEAK.fetch_max(LIVE.fetch_add(n, Relaxed) + n, Relaxed);
}

// SAFETY: each call goes to the system allocator with the same arguments.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size());
        unsafe { System.alloc(l) }
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        add(l.size());
        unsafe { System.alloc_zeroed(l) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        // Both can be there for a short time.
        add(n);
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static COUNTER: Counter = Counter;

/// How far the memory rises over `base` while `step` runs.
fn rise(base: usize, step: impl FnOnce()) -> usize {
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    step();
    PEAK.load(Relaxed).saturating_sub(base)
}

#[test]
fn memory_does_not_grow_with_the_bytes_sent() {
    let mini = Mini::start();
    let dir = tempfile::tempdir().unwrap();
    let w = world(&mini.url, "memory", dir.path());
    let data: Vec<u8> = (0..PIECE).map(|i| (i % 251) as u8).collect();
    let mut buf = vec![0; PIECE];
    w.put("first", b"x", PutCond::Always).unwrap();
    let base = LIVE.load(Relaxed);
    let mut rises = Vec::new();

    // 96 MiB of puts.
    let up = rise(base, || {
        for i in 0..12 {
            w.put(&format!("k{i}"), &data, PutCond::IfAbsent).unwrap();
        }
    });
    rises.push(("put", up));

    // 48 MiB in parts. The last part is a copy.
    let u = w.upload_begin("big").unwrap();
    let mut parts = Vec::new();
    let up = rise(base, || {
        for n in 1..=5 {
            parts.push((n, w.upload_part(&u, n, &data).unwrap()));
        }
        let copied = w.upload_copy_part(&u, 6, "k0", 0, PIECE as u64);
        parts.push((6, copied.unwrap()));
    });
    rises.push(("parts", up));
    let up = rise(base, || {
        w.upload_complete(&u, &parts, PutCond::IfAbsent).unwrap();
    });
    rises.push(("complete", up));

    let up = rise(base, || {
        for i in 0..6 {
            let n = w.get_range("big", (i * PIECE) as u64, &mut buf).unwrap();
            assert!(n == PIECE && buf == data, "piece {i}");
        }
    });
    rises.push(("read", up));

    println!("{rises:?}");
    for (step, up) in rises {
        assert!(up <= LIMIT, "{step}: {up} B, the limit is {LIMIT} B");
    }
}
