//! The object id, the hashers, the chunk profile and the external sort.
//!
//! These items had been in `chunk-store`. They are here so that both
//! `chunk-store` and `storage-engine` can use them without one crate
//! depending on the other. `chunk-store` re-exports all of them, so existing
//! paths such as `chunk_store::ObjectId` keep working.

use std::ops::Range;

pub mod extsort;
pub mod hash;

/// The ID of an object: a tag byte that names the hash (see
/// [`hash::ObjectHasher`]), then the 32-byte digest of the uncompressed bytes. The
/// same size as the `ObjectKey` that the metadata uses for content keys. A
/// global, decentralized store needs the full 2^128 collision bound, and the
/// tag lets the hash change without a new ID format.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId(pub [u8; ID_LEN]);

/// Length of a digest in bytes (every hash gives this many).
pub const DIGEST_LEN: usize = 32;

/// Length of an object ID in bytes: the tag, then the digest.
pub const ID_LEN: usize = 1 + DIGEST_LEN;

impl ObjectId {
    /// The ID with this tag and digest.
    pub fn new(tag: u8, digest: [u8; DIGEST_LEN]) -> Self {
        let mut b = [0u8; ID_LEN];
        b[0] = tag;
        b[1..].copy_from_slice(&digest);
        ObjectId(b)
    }

    /// The tag of the hash that made this ID.
    pub fn tag(&self) -> u8 {
        self.0[0]
    }

    /// The digest (without the tag).
    pub fn digest(&self) -> &[u8; DIGEST_LEN] {
        self.0[1..].try_into().unwrap()
    }

    /// Lowercase hex of all bytes (tag first).
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl std::fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ObjectId({:02x}:{})", self.tag(), &self.to_hex()[2..18])
    }
}

/// FastCDC v2020 chunk sizes (bytes) of the default profile
/// ([`ChunkProfile::DEFAULT`]). Code with a store uses `store.profile()`.
/// The minimum is one 4 KiB disk block: no cut inside a file makes a chunk
/// smaller than a block (min 2 KiB stored less than 1 % less data on source
/// trees and tars, with 5-9 % more chunks).
pub const CHUNK_MIN: u32 = 4 * 1024;
pub const CHUNK_AVG: u32 = 8 * 1024;
pub const CHUNK_MAX: u32 = 32 * 1024;

/// Content-defined chunk boundaries of `data` with the default profile
/// (FastCDC v2020, 4/8/32 KiB): `ChunkProfile::DEFAULT.ranges(data)`. Code
/// with a store uses `store.profile().ranges(data)`. The ranges cover
/// `data` without gaps; empty input gives no chunks.
pub fn chunk_ranges(data: &[u8]) -> Vec<Range<usize>> {
    ChunkProfile::DEFAULT.ranges(data)
}

/// A FastCDC v2020 profile: the min, average and max chunk size in bytes.
/// A store has one profile, fixed when the store is made (the caller keeps
/// it in the store header). Made only by [`ChunkProfile::new`], which
/// checks the limits, or [`ChunkProfile::DEFAULT`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChunkProfile {
    min: u32,
    avg: u32,
    max: u32,
}

impl ChunkProfile {
    /// 4/8/32 KiB ([`CHUNK_MIN`], [`CHUNK_AVG`], [`CHUNK_MAX`]).
    pub const DEFAULT: ChunkProfile = ChunkProfile { min: CHUNK_MIN, avg: CHUNK_AVG, max: CHUNK_MAX };

    /// The largest max chunk size (bytes): 16 MiB, the largest max of
    /// fastcdc v2020. A streaming file keeps up to max + 1 MiB in its
    /// `FileWriter` outside the dirty budget of a mount, so this limit bounds
    /// that at about 17 MiB per stream.
    pub const MAX_LIMIT: u32 = 16 << 20;

    /// The profile `min`/`avg`/`max` (bytes). Refused: a size that is not a
    /// power of two, sizes not in the order min < avg < max, a max above
    /// [`ChunkProfile::MAX_LIMIT`] (16 MiB; fastcdc keeps min at most 1 MiB
    /// and avg at most 4 MiB), a size below the fastcdc v2020 minimums (min
    /// 64 B, avg 256 B, max 1 KiB), and a profile that does not cut a run
    /// of zeros into chunks of `max` bytes (the zero chunk of the readers
    /// and of `splice` needs it). The checks run in this order, so FastCDC
    /// never gets values that make it panic. The error is the reason only
    /// (it does not repeat the sizes): the caller names the profile in the
    /// unit of its input.
    pub fn new(min: u32, avg: u32, max: u32) -> std::result::Result<ChunkProfile, String> {
        use fastcdc::v2020::{AVERAGE_MAX, AVERAGE_MIN, MAXIMUM_MAX, MAXIMUM_MIN, MINIMUM_MAX, MINIMUM_MIN};
        if !(min.is_power_of_two() && avg.is_power_of_two() && max.is_power_of_two()) {
            return Err("each size must be a power of two".to_string());
        }
        if !(min < avg && avg < max) {
            return Err("the sizes must be min < avg < max".to_string());
        }
        if max > Self::MAX_LIMIT {
            return Err("the max is above the limit of 16384 KiB (16 MiB)".to_string());
        }
        if !(MINIMUM_MIN..=MINIMUM_MAX).contains(&min)
            || !(AVERAGE_MIN..=AVERAGE_MAX).contains(&avg)
            || !(MAXIMUM_MIN..=MAXIMUM_MAX).contains(&max)
        {
            return Err("below the fastcdc limits (min at least 64 B, avg at least 256 B, max at least 1 KiB)".to_string());
        }
        let p = ChunkProfile { min, avg, max };
        let m = max as usize;
        let lens: Vec<usize> = p.ranges(&vec![0u8; 2 * m + 1]).iter().map(|r| r.len()).collect();
        if lens != [m, m, 1] {
            return Err("a run of zeros does not cut into chunks of the max size".to_string());
        }
        Ok(p)
    }

    /// Content-defined chunk boundaries of `data` (FastCDC v2020 with this
    /// profile). The ranges cover `data` without gaps; empty input gives no
    /// chunks.
    pub fn ranges(&self, data: &[u8]) -> Vec<Range<usize>> {
        fastcdc::v2020::FastCDC::new(data, self.min, self.avg, self.max)
            .map(|c| c.offset..c.offset + c.length)
            .collect()
    }

    /// The length of the first chunk of `data`. When `data` has at least
    /// `max` bytes, this is the length of the first range of
    /// [`ChunkProfile::ranges`] of any longer data that starts with `data`:
    /// FastCDC ends the first chunk within `max` bytes, so later bytes cannot
    /// move it. Empty input gives 0.
    pub fn first_len(&self, data: &[u8]) -> usize {
        fastcdc::v2020::FastCDC::new(data, self.min, self.avg, self.max).next().map_or(0, |c| c.length)
    }

    /// The min chunk size (bytes).
    pub fn min(&self) -> u32 {
        self.min
    }

    /// The average chunk size (bytes).
    pub fn avg(&self) -> u32 {
        self.avg
    }

    /// The max chunk size (bytes).
    pub fn max(&self) -> u32 {
        self.max
    }
}

impl std::fmt::Display for ChunkProfile {
    /// `16/64/256 KiB` when each size is whole KiB, else `64/256/1024 B`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (a, b, c) = (self.min, self.avg, self.max);
        if [a, b, c].iter().all(|s| s % 1024 == 0) {
            write!(f, "{}/{}/{} KiB", a / 1024, b / 1024, c / 1024)
        } else {
            write!(f, "{a}/{b}/{c} B")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_object_id_keeps_its_tag_and_digest() {
        let id = ObjectId::new(0x1e, [7u8; DIGEST_LEN]);
        assert_eq!(id.tag(), 0x1e);
        assert_eq!(id.digest(), &[7u8; DIGEST_LEN]);
        assert_eq!(id.0.len(), ID_LEN);
        assert!(id.to_hex().starts_with("1e0707"));
        assert_eq!(id.to_hex().len(), 2 * ID_LEN);
        assert!(format!("{id:?}").starts_with("ObjectId(1e:0707"));
    }

    #[test]
    fn the_default_profile_has_the_constants() {
        let p = ChunkProfile::DEFAULT;
        assert_eq!((p.min(), p.avg(), p.max()), (CHUNK_MIN, CHUNK_AVG, CHUNK_MAX));
        assert_eq!(p.to_string(), "4/8/32 KiB");
        assert_eq!(ChunkProfile::new(64, 256, 1024).unwrap().to_string(), "64/256/1024 B");
        assert_eq!(ChunkProfile::new(CHUNK_MIN, CHUNK_AVG, CHUNK_MAX).unwrap(), p);
    }

    #[test]
    fn a_bad_profile_is_refused() {
        assert!(ChunkProfile::new(3, 8, 32).is_err(), "not a power of two");
        assert!(ChunkProfile::new(8, 8, 32).is_err(), "not in order");
        assert!(ChunkProfile::new(1 << 12, 1 << 14, 1 << 25).is_err(), "above the limit");
        assert!(ChunkProfile::new(32, 256, 1024).is_err(), "below the fastcdc limit");
    }

    #[test]
    fn ranges_cover_the_data_without_gaps() {
        assert!(chunk_ranges(&[]).is_empty());
        let data: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8).collect();
        let r = chunk_ranges(&data);
        assert_eq!(r.first().unwrap().start, 0);
        assert_eq!(r.last().unwrap().end, data.len());
        assert!(r.windows(2).all(|w| w[0].end == w[1].start));
        assert!(r.iter().all(|c| c.len() <= CHUNK_MAX as usize));
    }
}
