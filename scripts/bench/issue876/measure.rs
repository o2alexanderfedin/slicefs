// Used only in temporary A/B test binaries. The allocator is the existing
// xattr counting allocator; no new unsafe code in the product or harness.
#[path = "issue876_alloc.rs"]
mod alloc;

use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

/// Setup and post-check are outside the measured interval. Each sample is
/// a batch of ops; percentiles are distributions of batch mean ns/op, not
/// individual operation latency except when ops=1.
pub fn measure<T>(
    label: &str,
    samples: usize,
    ops: usize,
    setup: impl FnMut(usize) -> T,
    work: impl FnMut(&mut T, usize),
    check: impl FnMut(&mut T),
) {
    measure_warmed(label, samples, ops, 0, setup, work, check)
}

pub fn measure_warmed<T>(
    label: &str,
    samples: usize,
    ops: usize,
    warmups: usize,
    mut setup: impl FnMut(usize) -> T,
    mut work: impl FnMut(&mut T, usize),
    mut check: impl FnMut(&mut T),
) {
    for i in 0..warmups {
        let mut state = setup(i);
        work(&mut state, i);
        check(&mut state);
    }
    let mut timings = Vec::with_capacity(samples);
    let (mut alloc_calls, mut alloc_bytes, mut peak_heap) = (0usize, 0usize, 0usize);
    for sample in 0..samples {
        let mut state = setup(sample);
        let base = alloc::CURRENT.load(Relaxed);
        alloc::PEAK.store(base, Relaxed);
        let calls = alloc::CALLS.load(Relaxed);
        let requested = alloc::REQUESTED.load(Relaxed);
        let begin = Instant::now();
        work(&mut state, sample);
        let elapsed = begin.elapsed().as_nanos();
        alloc_calls += alloc::CALLS.load(Relaxed) - calls;
        alloc_bytes += alloc::REQUESTED.load(Relaxed) - requested;
        peak_heap = peak_heap.max(alloc::PEAK.load(Relaxed).saturating_sub(base));
        timings.push(elapsed as f64 / ops as f64);
        check(&mut state);
    }
    let mean_ns = timings.iter().sum::<f64>() / samples as f64;
    // Retain every GC latency in acquisition order for pooled percentiles,
    // outlier analysis and comparison between the two balanced passes.
    if label.starts_with("gc_") {
        for (i, ns) in timings.iter().enumerate() {
            println!("ISSUE876_SAMPLE {label} {i} {ns:.2}");
        }
    }
    timings.sort_by(f64::total_cmp);
    let p = |percent: usize| timings[(samples * percent).div_ceil(100) - 1];
    let rss_kib = std::fs::read_to_string("/proc/self/status").ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("VmHWM:"))
            .and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok()))
        .unwrap_or(0);
    println!("ISSUE876 {label} samples={samples} ops_per_sample={ops} mean_ns={mean_ns:.2} p50_ns={:.2} p95_ns={:.2} p99_ns={:.2} throughput_ops_s={:.2} allocation_calls={alloc_calls} requested_bytes={alloc_bytes} peak_extra_heap_bytes={peak_heap} process_hwm_rss_kib={rss_kib}",
        p(50), p(95), p(99), 1e9 / mean_ns);
}
