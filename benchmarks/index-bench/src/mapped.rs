//! Option 2 of #110: the filter parts, the fence pages and the blocks of a
//! run are read in place from a read-only map of the run file. There is no
//! copy into the heap and no page cache.
//!
//! The run layout below is a private copy of `crates/storage-engine/src/index.rs`
//! (commit 696e79cc). The copy exists because Phase 62 changes no product
//! code, and the layout functions of the engine are private. Each run of the
//! bench checks the copy: the length of every run file must equal the length
//! that [`RunLayout`] gives for the count of its run.
//!
//! The page decode does not depend on where the bytes come from ([`Source`]),
//! so that plan 62-04 can read the same pages from the objects of a store.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::Path;
use storage_engine::{Loc, ObjectId};

const ID: usize = 33;
const ENTRY: usize = ID + 21;
/// The entries of a block.
const BLOCK: usize = 64;
const HASH: usize = 16;
const FULL: usize = BLOCK * ENTRY + HASH;
/// The bytes of a filter part or of a fence page.
const PAGE: usize = 4096;
/// The ids of a fence page.
const FAN: usize = (PAGE - HASH) / ID;
/// The bits of the filter for each id that a run can get.
const BITS: u64 = 10;
const PROBES: u64 = 7;
/// The bits of a filter part: the bytes of a page before its hash.
const PART_BITS: u64 = ((PAGE - HASH) * 8) as u64;

/// The blocks of `n` entries.
fn blocks(n: u64) -> u64 {
    n.div_ceil(BLOCK as u64)
}

/// The units of level `l` over `blocks` blocks: the blocks at level 0, the
/// pages above.
fn units(blocks: u64, l: usize) -> u64 {
    (0..l).fold(blocks, |u, _| u.div_ceil(FAN as u64))
}

/// The levels of fences over `blocks` blocks: the top level has one page.
fn depth(blocks: u64) -> usize {
    (1..).find(|&d| units(blocks, d) <= 1).expect("a level")
}

/// The offset of the side region of a run of at most `most` entries.
fn side_base(most: u64) -> u64 {
    blocks(most) * FULL as u64
}

/// The filter parts of a run of at most `most` entries.
fn parts(most: u64) -> u64 {
    (most * BITS).div_ceil(PART_BITS).max(1)
}

/// The filter part of an id: a range of its first 8 digest bytes, as a
/// big-endian number.
fn part_of(id: &ObjectId, parts: u64) -> u64 {
    let prefix = u64::from_be_bytes(id.0[1..9].try_into().expect("8 bytes"));
    ((u128::from(prefix) * u128::from(parts)) >> 64) as u64
}

fn le64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

/// The bits of an id in its filter part: the byte and the mask.
fn probes(id: &ObjectId) -> impl Iterator<Item = (usize, u8)> {
    let (a, b) = (le64(&id.0, 9), le64(&id.0, 17) | 1);
    (0..PROBES).map(move |i| {
        let bit = a.wrapping_add(b.wrapping_mul(i)) % PART_BITS;
        ((bit / 8) as usize, 1 << (bit % 8))
    })
}

/// The offset of the first page of each level, from level 1 up, for a run of
/// at most `most` entries. The levels come after the filter parts.
fn level_bases(most: u64) -> Vec<u64> {
    let b = blocks(most);
    let mut at = side_base(most) + parts(most) * PAGE as u64;
    (1..=depth(b))
        .map(|l| {
            let base = at;
            at += units(b, l) * PAGE as u64;
            base
        })
        .collect()
}

/// Where the regions of a run file are. The bench ids are unique, so the most
/// entries that a run can get is its count.
pub(crate) struct RunLayout {
    pub(crate) count: u64,
    /// The offset of the side region: the first filter part.
    side: u64,
    parts: u64,
    /// The offset of the first page of each level of fences, from level 1 up.
    bases: Vec<u64>,
    depth: usize,
    /// The length of the file: the end of the root page.
    pub(crate) len: u64,
}

impl RunLayout {
    pub(crate) fn new(count: u64) -> Self {
        let b = blocks(count);
        let (bases, depth) = (level_bases(count), depth(b));
        let len = bases[depth - 1] + units(b, depth) * PAGE as u64;
        RunLayout { count, side: side_base(count), parts: parts(count), bases, depth, len }
    }

    /// The kinds of bytes that a lookup reads in a run: the blocks, the filter
    /// parts, and each level of fences.
    pub(crate) fn slots(&self) -> usize {
        2 + self.depth
    }

    /// The kind of the bytes at an offset: 0 a block, 1 a filter part, 2 and
    /// up the fence level (slot - 1).
    pub(crate) fn slot(&self, off: u64) -> usize {
        if off < self.side {
            0
        } else if off < self.bases[0] {
            1
        } else {
            1 + self.bases.iter().rposition(|&b| b <= off).expect("a level") + 1
        }
    }

    /// The bytes of the filter parts and the fence pages.
    pub(crate) fn side_bytes(&self) -> u64 {
        self.len - self.side
    }

    /// The bytes before the side region: the blocks.
    pub(crate) fn data_bytes(&self) -> u64 {
        self.side
    }
}

/// Gives the bytes of one run file at an offset.
pub(crate) trait Source {
    /// The bytes of a page or a block: a slice of a map, or a page that a
    /// store gave.
    type Bytes<'a>: std::ops::Deref<Target = [u8]>
    where
        Self: 'a;

    fn at(&self, off: u64, len: usize) -> Self::Bytes<'_>;
}

/// Checks the hash at the end of a page or a block: the first 16 bytes of the
/// BLAKE3 hash of the bytes before it, as `short_hash` of the engine.
fn hash_ok(bytes: &[u8]) -> bool {
    let (data, hash) = bytes.split_at(bytes.len() - HASH);
    blake3::hash(data).as_bytes()[..HASH] == *hash
}

/// What the lookups touched.
#[derive(Default)]
pub(crate) struct Stat {
    /// The filter parts, fence pages and blocks that were read.
    pub(crate) pages: u64,
    /// The runs whose filter was read.
    pub(crate) runs: u64,
}

/// A run: its layout and the bytes of its file.
pub(crate) struct MappedRun<S: Source> {
    pub(crate) layout: RunLayout,
    pub(crate) src: S,
}

impl<S: Source> MappedRun<S> {
    /// False when the filter part of the run says that the id is not there.
    /// With `check` the hash of the page is checked first, as `read_page`
    /// does in the engine.
    fn may_have(&self, id: &ObjectId, check: bool, st: &mut Stat) -> Result<bool, &'static str> {
        let off = self.layout.side + part_of(id, self.layout.parts) * PAGE as u64;
        let page = self.src.at(off, PAGE);
        st.pages += 1;
        if check && !hash_ok(&page) {
            return Err("index.filter: hash of a filter part");
        }
        Ok(probes(id).all(|(byte, mask)| page[byte] & mask != 0))
    }

    /// The block that can have the id: down the tree from the root.
    fn block_of(&self, id: &ObjectId, check: bool, st: &mut Stat) -> Result<Option<usize>, &'static str> {
        if !self.may_have(id, check, st)? {
            return Ok(None);
        }
        let b = blocks(self.layout.count);
        let mut at = 0;
        for l in (1..=self.layout.depth).rev() {
            let n = (units(b, l - 1) - at * FAN as u64).min(FAN as u64) as usize;
            // Page `at` of fence level `l`.
            let off = self.layout.bases[l - 1] + at * PAGE as u64;
            let page = self.src.at(off, PAGE);
            st.pages += 1;
            if check && !hash_ok(&page) {
                return Err("index.fence: hash of a fence page");
            }
            let fences = &page[..n * ID];
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if fences[mid * ID..(mid + 1) * ID] <= id.0[..] {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            // None at the root: the id is below the run.
            let Some(i) = lo.checked_sub(1) else {
                return Ok(None);
            };
            at = at * FAN as u64 + i as u64;
        }
        Ok(Some(at as usize))
    }

    /// The entry of an id in a block, by binary search on the bytes.
    /// With `check` the hash of the block is checked first, as `FileRun::block`
    /// does in the engine.
    fn in_block(&self, b: usize, id: &ObjectId, check: bool, st: &mut Stat) -> Result<Option<Loc>, &'static str> {
        let n = (self.layout.count - (b * BLOCK) as u64).min(BLOCK as u64) as usize;
        let bytes = self.src.at((b * FULL) as u64, n * ENTRY + HASH);
        st.pages += 1;
        if check && !hash_ok(&bytes) {
            return Err("index.block: hash of a block");
        }
        let (mut lo, mut hi) = (0, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let e = &bytes[mid * ENTRY..(mid + 1) * ENTRY];
            match e[..ID].cmp(&id.0[..]) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    return Ok(Some(Loc {
                        pack: le64(e, ID),
                        off: le32(e, ID + 8),
                        stored: le32(e, ID + 12),
                        raw: le32(e, ID + 16),
                        kind: e[ID + 20],
                    }));
                }
            }
        }
        Ok(None)
    }

    /// The entry of an id in this run. A failed check is an error.
    pub(crate) fn find(&self, id: &ObjectId, check: bool, st: &mut Stat) -> Result<Option<Loc>, &'static str> {
        match self.block_of(id, check, st)? {
            Some(b) => self.in_block(b, id, check, st),
            None => Ok(None),
        }
    }
}

/// The element type of the result of `mincore`: libc differs by target.
#[cfg(target_os = "linux")]
type Vec1 = u8;
#[cfg(not(target_os = "linux"))]
type Vec1 = libc::c_char;

/// A read-only shared map of a whole file.
pub(crate) struct Map {
    ptr: *mut libc::c_void,
    len: usize,
}

impl Map {
    /// Maps the file. Its length must be `len`.
    pub(crate) fn open(path: &Path, len: u64) -> Result<Map, String> {
        let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let flen = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?.len();
        if flen != len || len == 0 {
            return Err(format!("{}: length {flen}, expected {len}", path.display()));
        }
        let len = len as usize;
        // SAFETY: a new read-only shared map of the whole file, at an address
        // that the system chooses. The descriptor is open for this call; the
        // map stays valid after the file is closed.
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, file.as_raw_fd(), 0) };
        if ptr == libc::MAP_FAILED {
            return Err(format!("{}: mmap: {}", path.display(), std::io::Error::last_os_error()));
        }
        // SAFETY: `ptr` and `len` are the map that was just made.
        let rc = unsafe { libc::madvise(ptr, len, libc::MADV_RANDOM) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            // SAFETY: the same map, which nothing else has seen.
            unsafe { libc::munmap(ptr, len) };
            return Err(format!("{}: madvise: {err}", path.display()));
        }
        Ok(Map { ptr, len })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: `ptr` is a map of `len` bytes that is read-only and valid
        // until the drop. The file does not change after the build, so no
        // other write changes these bytes.
        unsafe { std::slice::from_raw_parts(self.ptr.cast::<u8>(), self.len) }
    }

    /// The resident bytes (by `mincore`) of the pages before `split` and of
    /// the pages from `split` on. The boundary page counts with the second
    /// part: the pages before it are whole pages of the first region.
    pub(crate) fn resident(&self, split: u64) -> Result<(u64, u64), String> {
        // SAFETY: a plain query of the page size.
        let ps = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        let pages = self.len.div_ceil(ps);
        let mut v: Vec<Vec1> = vec![0; pages];
        // SAFETY: the map starts at a page boundary and is `len` bytes; `v`
        // has one byte for each page of it.
        let rc = unsafe { libc::mincore(self.ptr, self.len, v.as_mut_ptr()) };
        if rc != 0 {
            return Err(format!("mincore: {}", std::io::Error::last_os_error()));
        }
        let first = (split as usize / ps).min(pages);
        // The last page of the file can be partial.
        let bytes = |range: std::ops::Range<usize>| -> u64 {
            range.filter(|&i| (v[i] as u8) & 1 != 0).map(|i| ((i + 1) * ps).min(self.len) as u64 - (i * ps) as u64).sum()
        };
        Ok((bytes(0..first), bytes(first..pages)))
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: the map of `open`, not used after this call.
        unsafe { libc::munmap(self.ptr, self.len) };
    }
}

impl Source for Map {
    type Bytes<'a> = &'a [u8];

    fn at(&self, off: u64, len: usize) -> &[u8] {
        let off = off as usize;
        &self.bytes()[off..off + len]
    }
}
