//! File content of the load: the bytes of a write are a function of its tag
//! and of the file offset, so the model never holds file bytes.
//!
//! Byte x of tag t is byte `x % 8` (little endian) of `splitmix(t ^ (x / 8))`.
//! The same tag over the same range gives the same bytes in any file.

/// The largest block that is made, read or hashed at one time.
pub const BLOCK: usize = 64 * 1024;

/// The number of tags in the shared pool.
pub const POOL: u64 = 16;

/// SplitMix64 (a copy of the one in `tests/stress_harness.rs`).
pub fn splitmix(x: u64) -> u64 {
    let mut x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Tag `i` of the shared pool (the same for all processes, rounds and runs).
pub fn pool_tag(i: u64) -> u64 {
    splitmix(0x5EED_0000_0000_0000 ^ (i % POOL))
}

/// Puts bytes [off, off + buf.len()) of tag `tag` into `buf`.
pub fn fill(tag: u64, off: u64, buf: &mut [u8]) {
    let mut word_at = u64::MAX;
    let mut word = [0u8; 8];
    for (i, b) in buf.iter_mut().enumerate() {
        let x = off + i as u64;
        if x / 8 != word_at {
            word_at = x / 8;
            word = splitmix(tag ^ word_at).to_le_bytes();
        }
        *b = word[(x % 8) as usize];
    }
}

/// A seeded random source (SplitMix64 as a stream).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next(&mut self) -> u64 {
        let r = splitmix(self.0);
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        r
    }

    /// A value in [0, n); 0 when n is 0.
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }

    /// A value in [lo, hi] (hi >= lo).
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
}
