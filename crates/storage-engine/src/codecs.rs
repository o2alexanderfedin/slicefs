//! [`Codecs`]: the zstd contexts of a store, from pools that the composition
//! root gives.
//!
//! A one-shot `zstd::bulk::compress` or `decompress` makes a new zstd context
//! for each object, about 128 for each MiB of 8 KiB chunks. `Codecs` takes a
//! context from a pool and gives it back after the call. The bytes do not
//! change: a reused compressor gets the level of each call, and a zstd frame
//! does not depend on the earlier frames of its context.

use std::fmt;
use std::sync::{Arc, Mutex};

use pools::{BoundedPool, NoPool, Pool, PoolStats, try_take_or};
use zstd::bulk::{Compressor, Decompressor};

use crate::pack::BIG_OBJECT;

/// The default bound of [`Codecs::pooled`] in [`crate::Store::new`]: at most
/// this many idle contexts of each kind (compressors, decompressors). An idle
/// compressor keeps the work memory of the largest object it compressed
/// below [`BIG_OBJECT`]: about 1 MiB or less at the default level 3 and
/// chunks of the default profile, much more at a high level (level 19 with
/// objects of 1 MiB: some tens of MiB).
pub const DEFAULT_CODECS: usize = 16;

/// The output buffer of the compression of big objects, as long as the bound
/// of the longest big object so far. It stays.
static BIG_OUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// The counters of the two pools of a [`Codecs`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodecStats {
    pub compress: PoolStats,
    pub decompress: PoolStats,
}

impl fmt::Display for CodecStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "compress {} decompress {}", self.compress, self.decompress)
    }
}

/// The zstd compression and decompression of a store.
pub struct Codecs {
    compressors: Arc<dyn Pool<Compressor<'static>>>,
    decompressors: Arc<dyn Pool<Decompressor<'static>>>,
}

impl fmt::Debug for Codecs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Codecs").field("stats", &self.stats()).finish()
    }
}

/// [`Codecs::pooled`] with [`DEFAULT_CODECS`].
impl Default for Codecs {
    fn default() -> Self {
        Codecs::pooled(DEFAULT_CODECS)
    }
}

impl Codecs {
    /// Codecs over the given pools.
    pub fn new(compressors: Arc<dyn Pool<Compressor<'static>>>, decompressors: Arc<dyn Pool<Decompressor<'static>>>) -> Self {
        Codecs { compressors, decompressors }
    }

    /// Codecs that keep at most `cap` idle contexts of each kind.
    pub fn pooled(cap: usize) -> Self {
        Codecs::new(Arc::new(BoundedPool::new("zstd compressors", cap)), Arc::new(BoundedPool::new("zstd decompressors", cap)))
    }

    /// Codecs that keep no context: each call makes a new one, as a
    /// one-shot `zstd::bulk` call does. For A/B runs.
    pub fn none() -> Self {
        Codecs::new(Arc::new(NoPool::new()), Arc::new(NoPool::new()))
    }

    /// The counters of the two pools.
    pub fn stats(&self) -> CodecStats {
        CodecStats { compress: self.compressors.stats(), decompress: self.decompressors.stats() }
    }

    /// The stored form of an object, or `None` when it is stored as it is.
    ///
    /// A big object (above [`BIG_OBJECT`], so a chunk of a big-chunk profile)
    /// is compressed into one shared buffer under a lock, and only a result
    /// that is worth it is copied out. A one-shot compression makes a new
    /// output buffer of the size of the object for each call, and random data
    /// fills it: eight threads that put 16 MiB chunks at the same time would
    /// hold 128 MiB of buffers. The cost is that big objects compress one at
    /// a time. A big object gets a new context, not one of the pool: a
    /// context keeps the work memory of its largest object, and the pool
    /// would keep that.
    pub fn compress(&self, data: &[u8], level: i32) -> Option<Vec<u8>> {
        // The result is used only when it is shorter than this.
        let worth = data.len() - data.len() / 16;
        if data.len() <= BIG_OBJECT {
            let z = self.compress_small(data, level)?;
            return (z.len() < worth).then_some(z);
        }
        let mut out = BIG_OUT.lock().unwrap_or_else(|e| e.into_inner());
        // The room that zstd needs to be sure of the end. The buffer stays
        // this long, so only the first big object of a size pays for the
        // zeros.
        let room = zstd::zstd_safe::compress_bound(data.len());
        if out.len() < room {
            out.resize(room, 0);
        }
        let n = zstd::bulk::compress_to_buffer(data, &mut out[..room], level).ok()?;
        (n < worth).then(|| out[..n].to_vec())
    }

    /// `zstd::bulk::compress(data, level)` with a context of the pool. A
    /// context that gave an error is dropped, not given back.
    fn compress_small(&self, data: &[u8], level: i32) -> Option<Vec<u8>> {
        let mut c = try_take_or(&*self.compressors, || Compressor::new(level)).ok()?;
        // A context of the pool can have another level.
        let z = c.set_compression_level(level).and_then(|()| c.compress(data));
        if z.is_err() {
            drop(c.into_inner());
        }
        z.ok()
    }

    /// `zstd::bulk::decompress(stored, raw)` with a context of the pool. A
    /// context that gave an error is dropped, not given back.
    pub fn decompress(&self, stored: &[u8], raw: usize) -> Option<Vec<u8>> {
        let mut d = try_take_or(&*self.decompressors, Decompressor::new).ok()?;
        let data = d.decompress(stored, raw);
        if data.is_err() {
            drop(d.into_inner());
        }
        data.ok()
    }

    /// Decompresses one zstd frame into `out`, with a context of the pool,
    /// and gives the count `n` of bytes written. An `out` that is too small
    /// for the frame is an error, as a bad frame is: both give `None`, and a
    /// context that gave an error is dropped, not given back.
    ///
    /// zstd can use all of its output as work space: it can put the literals
    /// of a block at the end of it. So a frame that tells its size, as each
    /// frame of a store does (`zstd::bulk` writes it), gets only that many
    /// bytes of `out` at most, and the bytes after them do not change. A
    /// frame with no size can change all bytes of `out`.
    pub fn decompress_into(&self, stored: &[u8], out: &mut [u8]) -> Option<usize> {
        let out = match zstd::zstd_safe::get_frame_content_size(stored).ok()? {
            Some(size) => {
                let room = usize::try_from(size).map_or(out.len(), |s| s.min(out.len()));
                &mut out[..room]
            }
            None => out,
        };
        let mut d = try_take_or(&*self.decompressors, Decompressor::new).ok()?;
        let n = d.decompress_to_buffer(stored, out);
        if n.is_err() {
            drop(d.into_inner());
        }
        n.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes that compress by a good factor, `n` of them, with `seed` in them.
    fn text(n: usize, seed: u8) -> Vec<u8> {
        (0..n).map(|i| b"abcdefgh"[(i / 7 + i % 3) % 8] ^ if i % 5 == 0 { seed } else { 0 }).collect()
    }

    /// Bytes that do not compress, `n` of them.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// What the store wrote before `Codecs`: one-shot calls.
    fn one_shot(data: &[u8], level: i32) -> Option<Vec<u8>> {
        let worth = data.len() - data.len() / 16;
        let z = zstd::bulk::compress(data, level).unwrap();
        (z.len() < worth).then_some(z)
    }

    /// The inputs of the identity tests: sizes about 8 KiB, small after large,
    /// one at the limit, one above it, and noise.
    fn inputs() -> Vec<Vec<u8>> {
        vec![
            text(8 << 10, 1),
            text(4 << 10, 2),
            text(32 << 10, 3),
            text(100, 4),
            text(BIG_OBJECT, 5),
            text(7000, 6),
            noise(8 << 10, 7),
            text(1, 8),
            text(BIG_OBJECT + 1, 9),
            text(8 << 10, 10),
        ]
    }

    #[test]
    fn pooled_and_no_pool_give_the_bytes_of_one_shot_calls() {
        let pooled = Codecs::pooled(2);
        let none = Codecs::none();
        // One pooled context goes through all inputs and all level changes.
        for level in [1, 3, 19, 3, 1, 19] {
            for data in inputs() {
                let want = one_shot(&data, level);
                assert_eq!(pooled.compress(&data, level), want, "pooled, level {level}, {} bytes", data.len());
                assert_eq!(none.compress(&data, level), want, "none, level {level}, {} bytes", data.len());
            }
        }
        let s = pooled.stats().compress;
        assert!(s.hits > 0, "the contexts are reused: {s}");
        assert!(s.held <= 2);
        assert_eq!(none.stats().compress.hits, 0);
    }

    #[test]
    fn a_level_change_on_the_same_context_is_honored() {
        let c = Codecs::pooled(1);
        let data = text(64 << 10, 3);
        let fast = c.compress(&data, 1).unwrap();
        let slow = c.compress(&data, 19).unwrap();
        let fast_again = c.compress(&data, 1).unwrap();
        assert_eq!(fast, zstd::bulk::compress(&data, 1).unwrap());
        assert_eq!(slow, zstd::bulk::compress(&data, 19).unwrap());
        assert_eq!(fast_again, fast);
        assert_ne!(fast, slow, "the levels give other bytes for this input");
        assert_eq!(c.stats().compress.misses, 1, "one context did all three");
    }

    #[test]
    fn decompress_gives_the_data_back() {
        for codecs in [Codecs::pooled(2), Codecs::none()] {
            for data in inputs() {
                let z = zstd::bulk::compress(&data, 3).unwrap();
                assert_eq!(codecs.decompress(&z, data.len()), Some(data.clone()));
                assert_eq!(codecs.decompress(&z, data.len()), zstd::bulk::decompress(&z, data.len()).ok());
            }
        }
    }

    #[test]
    fn corrupt_input_gives_none_and_does_not_poison_the_pool() {
        let c = Codecs::pooled(2);
        let data = text(8 << 10, 1);
        let z = zstd::bulk::compress(&data, 3).unwrap();
        assert_eq!(c.decompress(&z, data.len()), Some(data.clone()));
        assert_eq!(c.stats().decompress.held, 1);
        let mut bad = z.clone();
        let mid = bad.len() / 2;
        bad[mid] ^= 0xff;
        bad.truncate(bad.len() - 3);
        assert_eq!(c.decompress(&bad, data.len()), None);
        assert_eq!(c.decompress(b"no frame", 8), None);
        // Too small an output is an error too.
        assert_eq!(c.decompress(&z, data.len() - 1), None);
        let s = c.stats().decompress;
        assert_eq!(s.held, 0, "a context that failed is dropped: {s}");
        assert_eq!(c.decompress(&z, data.len()), Some(data));
    }

    #[test]
    fn decompress_into_gives_the_bytes_of_decompress_and_keeps_the_tail() {
        for codecs in [Codecs::pooled(2), Codecs::none()] {
            for data in inputs() {
                let z = zstd::bulk::compress(&data, 3).unwrap();
                let n = data.len();
                let mut out = vec![0x5A; n + 9];
                assert_eq!(codecs.decompress_into(&z, &mut out), Some(n));
                assert_eq!(out[..n], data[..]);
                assert_eq!(Some(out[..n].to_vec()), codecs.decompress(&z, n));
                assert!(out[n..].iter().all(|b| *b == 0x5A), "the bytes past n do not change: {n} bytes");
            }
        }
    }

    #[test]
    fn decompress_into_a_short_out_or_a_bad_frame_gives_none_and_drops_the_context() {
        let c = Codecs::pooled(2);
        let data = text(8 << 10, 1);
        let z = zstd::bulk::compress(&data, 3).unwrap();
        let mut out = vec![0; data.len()];
        assert_eq!(c.decompress_into(&z, &mut out), Some(data.len()));
        assert_eq!(c.stats().decompress.held, 1);
        // One byte too short.
        assert_eq!(c.decompress_into(&z, &mut out[..data.len() - 1]), None);
        let s = c.stats().decompress;
        assert_eq!(s.held, 0, "a context that failed is dropped: {s}");
        // A frame with no end.
        assert_eq!(c.decompress_into(&z, &mut out), Some(data.len()));
        assert_eq!(c.stats().decompress.held, 1);
        let mut bad = z.clone();
        bad.truncate(bad.len() - 3);
        assert_eq!(c.decompress_into(&bad, &mut out), None);
        assert_eq!(c.stats().decompress.held, 0);
        assert_eq!(c.decompress_into(b"no frame", &mut out), None);
        assert_eq!(c.stats().decompress.held, 0);
        // The next good call works.
        out.fill(0);
        assert_eq!(c.decompress_into(&z, &mut out), Some(data.len()));
        assert_eq!(out, data);
    }

    /// A frame of a compressor that does not write the size.
    fn frame_with_no_size(data: &[u8]) -> Vec<u8> {
        let mut z = Compressor::new(3).unwrap();
        z.set_parameter(zstd::zstd_safe::CParameter::ContentSizeFlag(false)).unwrap();
        let frame = z.compress(data).unwrap();
        assert!(matches!(zstd::zstd_safe::get_frame_content_size(&frame), Ok(None)));
        frame
    }

    #[test]
    fn decompress_into_reads_a_frame_with_no_size_and_drops_a_context_that_fails_on_it() {
        let c = Codecs::pooled(2);
        let data = text(8 << 10, 2);
        let z = frame_with_no_size(&data);
        let mut out = vec![0; data.len()];
        assert_eq!(c.decompress_into(&z, &mut out), Some(data.len()));
        assert_eq!(out, data);
        assert_eq!(c.stats().decompress.held, 1);
        // Here zstd finds the short out: the context fails, and it is dropped.
        assert_eq!(c.decompress_into(&z, &mut out[..data.len() - 1]), None);
        let s = c.stats().decompress;
        assert_eq!(s.held, 0, "a context that failed is dropped: {s}");
    }

    #[test]
    fn each_frame_of_codecs_tells_its_size() {
        let c = Codecs::pooled(1);
        for data in inputs() {
            if let Some(z) = c.compress(&data, 3) {
                let size = zstd::zstd_safe::get_frame_content_size(&z);
                assert!(matches!(size, Ok(Some(n)) if n == data.len() as u64), "{} bytes", data.len());
            }
        }
    }

    #[test]
    fn many_threads_compress_at_once_and_get_their_own_bytes() {
        let c = Codecs::pooled(4);
        std::thread::scope(|s| {
            for t in 0..8u8 {
                let c = &c;
                s.spawn(move || {
                    for round in 0..50usize {
                        let level = [1, 3, 19][(round + t as usize) % 3];
                        let data = text((4 << 10) + round * 97, t.wrapping_mul(31).wrapping_add(round as u8));
                        let z = c.compress(&data, level).expect("text is smaller");
                        assert_eq!(z, zstd::bulk::compress(&data, level).unwrap());
                        assert_eq!(c.decompress(&z, data.len()), Some(data));
                    }
                });
            }
        });
        let s = c.stats();
        assert!(s.compress.held <= 4 && s.decompress.held <= 4);
        assert_eq!(s.compress.hits + s.compress.misses, 400);
    }

    #[test]
    fn the_stats_line_names_both_pools() {
        let c = Codecs::none();
        c.compress(&text(100, 1), 3);
        assert_eq!(c.stats().to_string(), "compress hits=0 misses=1 returns=0 dropped=1 held=0 decompress hits=0 misses=0 returns=0 dropped=0 held=0");
        assert!(format!("{c:?}").starts_with("Codecs"));
    }
}
