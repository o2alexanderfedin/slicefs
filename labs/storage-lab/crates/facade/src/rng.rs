//! Seeded random numbers and seeded test data.

use crate::error::{ErrorKind, Result, StoreError};
use crate::types::Source;

/// A good mix of 64 bits (the finish step of splitmix64).
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// A seeded generator (xorshift64*). The same seed gives the same numbers.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    /// A generator with this seed. Every seed is good.
    pub fn new(seed: u64) -> Self {
        Rng(match mix(seed) {
            0 => 1,
            s => s,
        })
    }

    /// The next number.
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A number from 0 to `n` - 1. Zero when `n` is 0.
    pub fn below(&mut self, n: u64) -> u64 {
        ((u128::from(self.next_u64()) * u128::from(n)) >> 64) as u64
    }

    /// Fills a buffer.
    pub fn fill(&mut self, buf: &mut [u8]) {
        for c in buf.chunks_mut(8) {
            let n = self.next_u64().to_le_bytes();
            c.copy_from_slice(&n[..c.len()]);
        }
    }
}

/// A [`Source`] of any length made from a seed. It holds no data: a byte
/// depends only on the seed and on its offset.
#[derive(Clone, Debug)]
pub struct SeededSource {
    seed: u64,
    len: u64,
}

impl SeededSource {
    /// A source of `len` bytes.
    pub fn new(seed: u64, len: u64) -> Self {
        SeededSource {
            seed: mix(seed),
            len,
        }
    }
}

impl Source for SeededSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        let end = off.checked_add(buf.len() as u64);
        if end.is_none_or(|e| e > self.len) {
            return Err(StoreError::with(
                ErrorKind::Io,
                "source.read_at",
                "past the end",
            ));
        }
        let mut pos = off;
        let mut rest = buf;
        while !rest.is_empty() {
            let word = mix(self.seed ^ mix(pos / 8)).to_le_bytes();
            let at = (pos % 8) as usize;
            let n = rest.len().min(8 - at);
            let (now, later) = rest.split_at_mut(n);
            now.copy_from_slice(&word[at..at + n]);
            pos += n as u64;
            rest = later;
        }
        Ok(())
    }
}
