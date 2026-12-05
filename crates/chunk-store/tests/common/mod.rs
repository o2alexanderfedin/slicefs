//! Helpers of the memory and limit tests of the front: the memory of this
//! process, a seeded byte stream, and a directory for big stores.
#![allow(dead_code, reason = "each test file uses a part of these helpers")]

use chunk_store::engine::EngineStore;
use chunk_store::{ChunkProfile, ObjectId};
use tempfile::TempDir;

pub const MIB: usize = 1 << 20;

/// A line of `/proc/self/status` in bytes (`VmHWM`, `VmRSS`). Linux only.
fn status_bytes(key: &str) -> u64 {
    let text = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = text.lines().find_map(|l| l.strip_prefix(key)).unwrap();
    line.trim_start_matches(':').trim().trim_end_matches(" kB").parse::<u64>().unwrap() * 1024
}

/// The memory of this process in bytes: the peak (`VmHWM`) on Linux, the
/// current size (`ps`) elsewhere. The Linux number is the one that counts:
/// macOS keeps freed blocks.
pub fn resident() -> u64 {
    if cfg!(target_os = "linux") {
        return status_bytes("VmHWM");
    }
    let pid = std::process::id().to_string();
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid]).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().parse::<u64>().unwrap() * 1024
}

/// Sets the peak of this process (`VmHWM`) to its current size, so a test that
/// runs after another one in the same process does not see the peak of the
/// first. Linux only (kernel 4.0 and later). It panics when the peak did not
/// drop, so a reset that failed cannot make a measurement look good.
pub fn reset_peak() {
    if cfg!(target_os = "linux") {
        std::fs::write("/proc/self/clear_refs", "5").expect("the peak of the process could not be reset");
        let (peak, now) = (status_bytes("VmHWM"), status_bytes("VmRSS"));
        assert!(peak <= now + (4 << 20), "the peak ({peak}) is above the size ({now}) after the reset");
    }
}

/// The growth of the memory of this process between `start` and the last
/// `sample` (the peak on Linux).
pub struct Meter {
    before: u64,
    peak: u64,
}

impl Meter {
    pub fn start() -> Meter {
        reset_peak();
        let before = resident();
        Meter { before, peak: before }
    }

    /// Looks at the memory now. Cheap on Linux, a `ps` call elsewhere, so call
    /// it not often.
    pub fn sample(&mut self) {
        self.peak = self.peak.max(resident());
    }

    /// Bytes that the process grew, at its peak.
    pub fn grew(&mut self) -> u64 {
        self.sample();
        self.peak.saturating_sub(self.before)
    }
}

/// The directory of big stores: `SLICEFS_LIMITS_DIR` when it is set, else the
/// temporary directory. The directory that is returned goes at the end.
pub fn big_dir() -> TempDir {
    match std::env::var_os("SLICEFS_LIMITS_DIR") {
        Some(d) => TempDir::new_in(d).unwrap(),
        None => TempDir::new().unwrap(),
    }
}

/// The next value of a seeded stream (xorshift64).
pub fn step(x: &mut u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x
}

/// The start state of the stream of `seed`.
pub fn seed_state(seed: u64) -> u64 {
    seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1
}

/// Fills `buf` from the stream `x`: 8 bytes for each step.
pub fn fill(buf: &mut [u8], x: &mut u64) {
    for c in buf.chunks_mut(8) {
        c.copy_from_slice(&step(x).to_le_bytes()[..c.len()]);
    }
}

/// `n` bytes of the stream of `seed`.
pub fn random(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed_state(seed);
    let mut v = vec![0u8; n];
    fill(&mut v, &mut x);
    v
}

/// One writer: a seeded stream of `total` bytes, cut as a streaming file writer cuts it
/// (a window of 2 x max, and all its chunks but the last), each chunk put
/// through the front. Returns the ids with the length of each chunk.
pub fn write_stream(s: &EngineStore, profile: ChunkProfile, seed: u64, total: usize) -> Vec<(ObjectId, usize)> {
    let max = profile.max() as usize;
    let mut x = seed_state(seed);
    let mut window: Vec<u8> = Vec::with_capacity(2 * max);
    let (mut fed, mut out) = (0, Vec::new());
    while fed < total || !window.is_empty() {
        let want = (2 * max - window.len()).min(total - fed);
        let at = window.len();
        window.resize(at + want, 0);
        fill(&mut window[at..], &mut x);
        fed += want;
        let mut ranges = profile.ranges(&window);
        if fed < total {
            ranges.pop();
        }
        let used = ranges.last().map_or(0, |r| r.end);
        for r in &ranges {
            out.push((s.put(&window[r.clone()]).unwrap(), r.len()));
        }
        window.drain(..used);
    }
    out
}
