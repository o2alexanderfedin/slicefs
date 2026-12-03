//! An exact GC mark in RAM with no temp files: a perfect hash vector (#207).
//!
//! A minimal perfect hash function (MPHF) of the IDs in the index gives each
//! of them its own position `0..n`; the mark is one bit at that position. So
//! the mark is exact (no false positive) at about 4.7 bits for each object:
//! about 3.3 bits for the function, about 0.4 for its rank table, and 1 for
//! the live bit. Data Domain uses the same idea for its physical GC
//! (Douglis et al., "The Logic of Physical Garbage Collection in
//! Deduplicating Storage", FAST 2017).
//!
//! The function is the BBHash construction (Limasset et al., 2017): level
//! `l` is a bit array of `GAMMA` x (keys left) bits; each key left goes to
//! one position of it (a hash of the key and `l`); a position that exactly
//! one key takes keeps that key, and the other keys go to the next level.
//! The rank of a kept position, over all levels, is the key's number.
//!
//! The keys are not held in RAM: each level reads the keys again from
//! `scan` (the index, in a fixed order). When few keys are left
//! (`IN_RAM_KEYS`), they are copied to RAM and the last levels use that
//! copy, so a store of 1B objects needs about 9 scans of the index (one to
//! count, then one for each level), not about 25.
//!
//! An ID that was not in the index when the function was made gets some
//! position or none: never use the vector for such an ID. A GC holds the
//! objects put or read after its start in the touched set, so their packs
//! do not change (see `ChunkStore::live_vector`).

use crate::{ObjectId, Result, DIGEST_LEN};

/// The bits of a level for each key left (BBHash "gamma"). 2 gives about 3.2
/// bits for each key in all, and about 61 % of the keys left are kept at
/// each level.
const GAMMA: f64 = 2.0;

/// Below this many keys left, the keys are copied to RAM (32 bytes each,
/// 32 MiB at most) and are not read from the index again.
const IN_RAM_KEYS: u64 = 1 << 20;

/// The most levels. The keys left shrink to about 39 % at each level, so
/// only keys with the same digest (two objects of two hash kinds with the
/// same digest) can need more.
const MAX_LEVELS: u32 = 64;

/// The 64-bit words of a rank block: one rank entry for each 512 bits
/// (12.5 % on top of the bits).
const RANK_WORDS: usize = 8;

/// One level: its bits and, for each block of `RANK_WORDS` words, the kept
/// positions before the block (over all levels before it too).
struct Level {
    bits: Vec<u64>,
    rank: Vec<u64>,
}

impl Level {
    fn len(&self) -> u64 {
        self.bits.len() as u64 * 64
    }

    fn has(&self, i: u64) -> bool {
        self.bits[(i / 64) as usize] >> (i % 64) & 1 == 1
    }
}

/// A scan of the keys of [`Mphf::build`]: calls its argument with each key.
pub type KeyScan<'a> = dyn FnMut(&mut dyn FnMut(&ObjectId)) -> Result<()> + 'a;

/// A minimal perfect hash function of a fixed set of IDs: `get` gives each
/// of them its own number in `0..len()`.
pub struct Mphf {
    levels: Vec<Level>,
    n: u64,
}

/// The position of `digest` in a level of `len` bits.
fn position(digest: &[u8; DIGEST_LEN], level: u32, len: u64) -> u64 {
    let w = |i: usize| u64::from_le_bytes(digest[i * 8..i * 8 + 8].try_into().expect("8 bytes"));
    // The digests are uniform (BLAKE3, SHA-256); each level mixes other
    // words with its own salt.
    let l = u64::from(level);
    let h = crate::mark::mix(w((level % 4) as usize) ^ crate::mark::mix(l.wrapping_add(0x9E37_79B9_7F4A_7C15)))
        ^ w(((level + 1) % 4) as usize).rotate_left(l as u32 % 64);
    // Lemire's reduction: uniform in 0..len with no division.
    ((u128::from(crate::mark::mix(h)) * u128::from(len)) >> 64) as u64
}

fn set(bits: &mut [u64], i: u64) -> bool {
    let (w, b) = ((i / 64) as usize, 1u64 << (i % 64));
    let was = bits[w] & b != 0;
    bits[w] |= b;
    was
}

impl Mphf {
    /// The function of the `n` IDs that `scan` gives, in the same order at
    /// each call, each ID once. `scan(f)` calls `f` with each ID. An error of
    /// `scan` ends the build with it.
    pub fn build(n: u64, scan: &mut KeyScan<'_>) -> Result<Mphf> {
        Self::build_with(n, IN_RAM_KEYS, scan)
    }

    /// [`Mphf::build`], with the keys copied to RAM below `in_ram` keys left.
    fn build_with(
        n: u64,
        in_ram_keys: u64,
        scan: &mut KeyScan<'_>,
    ) -> Result<Mphf> {
        let mut f = Mphf { levels: Vec::new(), n };
        let mut left = n;
        let mut in_ram: Option<Vec<[u8; DIGEST_LEN]>> = None;
        while left > 0 {
            let level = f.levels.len() as u32;
            if level >= MAX_LEVELS {
                return Err(crate::Error::Io(std::io::Error::other(format!(
                    "GC mark: no perfect hash for {left} of {n} IDs (the same digest twice?)"
                ))));
            }
            let words = ((GAMMA * left as f64) as u64).div_ceil(64).max(1) as usize;
            let len = words as u64 * 64;
            let (mut a, mut c) = (vec![0u64; words], vec![0u64; words]);
            let mut take = |d: &[u8; DIGEST_LEN]| {
                let i = position(d, level, len);
                if set(&mut a, i) {
                    set(&mut c, i);
                }
            };
            let copy = in_ram.is_none() && left <= in_ram_keys;
            let mut keys = Vec::new();
            match &in_ram {
                Some(ks) => ks.iter().for_each(&mut take),
                None => scan(&mut |id| {
                    let d = id.digest();
                    if f.get_digest(d).is_none() {
                        take(d);
                        if copy {
                            keys.push(*d);
                        }
                    }
                })?,
            }
            if copy {
                in_ram = Some(keys);
            }
            for (x, y) in a.iter_mut().zip(&c) {
                *x &= !y;
            }
            let kept: u64 = a.iter().map(|w| u64::from(w.count_ones())).sum();
            let mut base = n - left;
            let mut rank = Vec::with_capacity(words.div_ceil(RANK_WORDS));
            for block in a.chunks(RANK_WORDS) {
                rank.push(base);
                base += block.iter().map(|w| u64::from(w.count_ones())).sum::<u64>();
            }
            f.levels.push(Level { bits: a, rank });
            left = left.checked_sub(kept).ok_or_else(|| {
                crate::Error::Io(std::io::Error::other("GC mark: the index gave more IDs than it counted"))
            })?;
            if let Some(ks) = in_ram.as_mut() {
                ks.retain(|d| f.get_digest(d).is_none());
            }
        }
        Ok(f)
    }

    /// The number of IDs.
    pub fn len(&self) -> u64 {
        self.n
    }

    /// True if the function has no ID.
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// The number of `id` in `0..len()` if it was one of the IDs; for
    /// another ID some number or `None`.
    pub fn get(&self, id: &ObjectId) -> Option<u64> {
        self.get_digest(id.digest())
    }

    fn get_digest(&self, d: &[u8; DIGEST_LEN]) -> Option<u64> {
        for (l, lv) in self.levels.iter().enumerate() {
            let i = position(d, l as u32, lv.len());
            if lv.has(i) {
                let w = (i / 64) as usize;
                let start = w / RANK_WORDS * RANK_WORDS;
                let whole: u64 = lv.bits[start..w].iter().map(|x| u64::from(x.count_ones())).sum();
                let below = lv.bits[w] & ((1u64 << (i % 64)) - 1);
                return Some(lv.rank[w / RANK_WORDS] + whole + u64::from(below.count_ones()));
            }
        }
        None
    }

    /// The RAM of the function in bytes.
    pub fn ram(&self) -> u64 {
        self.levels.iter().map(|l| (l.bits.len() + l.rank.len()) as u64 * 8).sum()
    }
}

/// An exact mark: a live bit for each ID of an [`Mphf`] (see the module).
pub struct LiveVector {
    phf: Mphf,
    live: Vec<u64>,
    filter: Box<dyn Fn(&ObjectId) -> bool + Send + Sync>,
}

impl LiveVector {
    /// A vector with no live bit for the IDs of `phf`; `filter` tells which
    /// IDs the function has (the others count as live: see `may_contain`).
    pub fn new(phf: Mphf, filter: Box<dyn Fn(&ObjectId) -> bool + Send + Sync>) -> LiveVector {
        let words = phf.len().div_ceil(64) as usize;
        LiveVector { phf, live: vec![0; words], filter }
    }

    /// Mark `id` live. False if `filter` does not take it (nothing to do).
    /// `id` must have been in the index when the function was made.
    pub fn insert(&mut self, id: &ObjectId) -> bool {
        if !(self.filter)(id) {
            return false;
        }
        if let Some(i) = self.phf.get(id) {
            set(&mut self.live, i);
        }
        true
    }

    /// True if `id` (of the filter) is marked live already. Exact for the
    /// IDs that were in the index, so a walk can skip what it saw.
    pub fn contains(&self, id: &ObjectId) -> bool {
        (self.filter)(id) && self.phf.get(id).is_some_and(|i| self.live[(i / 64) as usize] >> (i % 64) & 1 == 1)
    }

    /// The IDs of the function.
    pub fn len(&self) -> u64 {
        self.phf.len()
    }

    /// True if the function has no ID.
    pub fn is_empty(&self) -> bool {
        self.phf.is_empty()
    }

    /// The RAM of the vector and its function in bytes.
    pub fn ram(&self) -> u64 {
        self.phf.ram() + self.live.len() as u64 * 8
    }
}

impl crate::LiveSet for LiveVector {
    /// Live if marked, or if not of the filter (another part of a
    /// partitioned GC). An ID that the function does not know counts as
    /// live (an object put after the function was made; the touched set
    /// keeps it too).
    fn may_contain(&self, id: &ObjectId) -> bool {
        if !(self.filter)(id) {
            return true;
        }
        match self.phf.get(id) {
            Some(i) => self.live[(i / 64) as usize] >> (i % 64) & 1 == 1,
            None => true,
        }
    }
}

/// The estimated RAM of a [`LiveVector`] of `n` IDs: about 5 bits each (4.7 measured).
pub fn live_vector_ram(n: u64) -> u64 {
    n.saturating_mul(5).div_ceil(8).saturating_add(64 << 10)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LiveSet;
    use std::collections::HashSet;

    fn ids(n: u64, seed: u64) -> Vec<ObjectId> {
        (0..n)
            .map(|i| {
                let d = blake3::hash(&(i ^ (seed << 40)).to_le_bytes());
                let mut b = [0u8; crate::ID_LEN];
                b[1..].copy_from_slice(d.as_bytes());
                ObjectId(b)
            })
            .collect()
    }

    fn build(keys: &[ObjectId]) -> (Mphf, u32) {
        let mut scans = 0u32;
        let f = Mphf::build(keys.len() as u64, &mut |f| {
            scans += 1;
            for k in keys.iter() {
                f(k);
            }
            Ok(())
        })
        .unwrap();
        (f, scans)
    }

    #[test]
    fn each_id_gets_its_own_number() {
        for n in [0u64, 1, 2, 63, 64, 65, 1000, 50_000] {
            let keys = ids(n, 1);
            let (f, _) = build(&keys);
            let got: HashSet<u64> = keys.iter().map(|k| f.get(k).expect("an ID of the set")).collect();
            assert_eq!(got.len() as u64, n, "{n}: two IDs share a number");
            assert!(got.iter().all(|&i| i < n), "{n}: a number out of range");
            if n >= 1000 {
                let bits = f.ram() as f64 * 8.0 / n as f64;
                assert!(bits < 4.5, "{n}: {bits:.2} bits per ID");
            }
        }
    }

    #[test]
    fn few_keys_left_are_read_from_ram_not_scanned_again() {
        // More keys than IN_RAM_KEYS would take long in a unit test; with
        // fewer, the first level copies them, so one scan does it all.
        let keys = ids(10_000, 2);
        let (_, scans) = build(&keys);
        assert_eq!(scans, 1);
    }

    #[test]
    fn with_many_keys_left_each_level_scans_again_until_few_are_left() {
        let keys = ids(30_000, 5);
        let mut scans = 0u32;
        let f = Mphf::build_with(keys.len() as u64, 500, &mut |f| {
            scans += 1;
            for k in keys.iter() {
                f(k);
            }
            Ok(())
        })
        .unwrap();
        // 30,000 x 0.39^l <= 500 after about 5 levels.
        assert!((3..=8).contains(&scans), "{scans} scans");
        let got: HashSet<u64> = keys.iter().map(|k| f.get(k).unwrap()).collect();
        assert_eq!(got.len(), keys.len());
        assert!(got.iter().all(|&i| i < keys.len() as u64));
    }

    #[test]
    fn a_scan_error_ends_the_build() {
        let r = Mphf::build(10, &mut |_| Err(crate::Error::Io(std::io::Error::other("bad page"))));
        assert!(r.is_err());
    }

    #[test]
    fn a_count_that_is_too_low_is_an_error() {
        let keys = ids(100, 3);
        let r = Mphf::build(50, &mut |f| {
            for k in keys.iter() {
                f(k);
            }
            Ok(())
        });
        assert!(r.is_err());
    }

    #[test]
    fn the_vector_is_exact_for_its_ids_and_keeps_the_others() {
        let keys = ids(20_000, 4);
        let (f, _) = build(&keys);
        let mut v = LiveVector::new(f, Box::new(|_| true));
        let live: Vec<&ObjectId> = keys.iter().step_by(3).collect();
        for id in &live {
            assert!(v.insert(id));
        }
        for (i, id) in keys.iter().enumerate() {
            assert_eq!(v.may_contain(id), i % 3 == 0, "ID {i}");
            assert_eq!(v.contains(id), i % 3 == 0, "ID {i}");
        }
        // A filter: the IDs it does not take count as live, and are not
        // marked.
        let (f, _) = build(&keys);
        let even = |id: &ObjectId| id.digest()[0].is_multiple_of(2);
        let mut v = LiveVector::new(f, Box::new(even));
        assert!(keys.iter().filter(|k| !even(k)).all(|k| v.may_contain(k) && !v.insert(k)));
    }

    /// The size of a function and of a live vector: the count of IDs, empty
    /// only with none, and a RAM figure that grows with the IDs.
    #[test]
    fn len_is_empty_and_ram_follow_the_ids() {
        let (empty, _) = build(&[]);
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        let v = LiveVector::new(empty, Box::new(|_| true));
        assert!(v.is_empty());
        assert_eq!(v.len(), 0);
        let keys = ids(5000, 7);
        let (f, _) = build(&keys);
        assert!(!f.is_empty());
        assert_eq!(f.len(), 5000);
        let f_ram = f.ram();
        let v = LiveVector::new(f, Box::new(|_| true));
        assert!(!v.is_empty());
        assert_eq!(v.len(), 5000);
        // The live bits: one u64 per 64 IDs on top of the function.
        assert_eq!(v.ram(), f_ram + 5000u64.div_ceil(64) * 8);
    }

    /// The same ID twice has no perfect hash: the build stops with an
    /// error after its last level, it does not loop.
    #[test]
    fn a_repeated_id_is_an_error() {
        let mut keys = ids(100, 8);
        keys.push(keys[0]);
        let r = Mphf::build(keys.len() as u64, &mut |f| {
            for k in keys.iter() {
                f(k);
            }
            Ok(())
        });
        let err = r.err().expect("a build with a repeated ID fails").to_string();
        assert!(err.contains("the same digest twice"), "{err}");
    }
}
