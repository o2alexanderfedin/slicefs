//! Allocator settings and numbers (Phase 21 [Allocator]).
//!
//! The only place with calls into the C allocator. With glibc, each writer
//! thread gets its own malloc arena, and freed memory stays in that arena:
//! the RSS grows with the writer count, not with the live data (phase 21
//! `runs/s7-memory-diagnosis-NOTES.md`). A fixed mmap threshold of 128 KiB
//! gives large blocks their own mmap, so a free gives them back at once.
//!
//! The macOS allocator has no such setting: it keeps freed big blocks dirty
//! in its large cache, and its medium regions grow, so the memory of the
//! daemon grew with the count of big chunks read (plan 55-07). [`MapBig`]
//! is the same policy for macOS: a global allocator that gives each block
//! above the largest read buffer class its own mmap. The `slicefs` binary
//! sets it; the library never sets a global allocator, so a program that
//! embeds SliceFS picks its own.

/// The mmap threshold that `tune_at_start` sets on Linux glibc, in bytes.
pub const MMAP_THRESHOLD: usize = 128 * 1024;

/// Allocator numbers of the whole process, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocStats {
    /// Bytes in live blocks (glibc: `uordblks + hblkhd`; macOS: in use).
    pub live_bytes: u64,
    /// Free bytes that the allocator keeps (glibc: `fordblks`, free in the
    /// arenas; macOS: allocated minus in use). Not the RSS minus the live heap.
    pub free_bytes: u64,
    /// Bytes in blocks with a mmap of their own (glibc: `hblkhd`; macOS: the
    /// live blocks of [`MapBig`], 0 when it is not the global allocator).
    pub mmap_bytes: u64,
}

/// Set the allocator for the daemon. Call it once at start, before other
/// threads start. On Linux glibc: `mallopt(M_MMAP_THRESHOLD, 128 KiB)`. A
/// fixed threshold also stops glibc from raising it (and the trim
/// threshold) after a free of a mmapped block. Returns the threshold set,
/// or `None` when nothing was set (other systems, or `mallopt` refused).
pub fn tune_at_start() -> Option<usize> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: mallopt takes two integers; glibc owns the state.
        let ok = unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD as libc::c_int) };
        (ok == 1).then_some(MMAP_THRESHOLD)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        None
    }
}

/// The allocator numbers now (`None` where the allocator does not give them).
pub fn stats() -> Option<AllocStats> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: mallinfo2 takes no pointers; glibc owns the state.
        let mi = unsafe { libc::mallinfo2() };
        Some(AllocStats {
            live_bytes: (mi.uordblks + mi.hblkhd) as u64,
            free_bytes: mi.fordblks as u64,
            mmap_bytes: mi.hblkhd as u64,
        })
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: `malloc_statistics_t` is a plain C struct; all zero bytes
        // is a valid value.
        let mut s: libc::malloc_statistics_t = unsafe { std::mem::zeroed() };
        // SAFETY: a null zone means all zones; `s` is a valid out pointer.
        unsafe { libc::malloc_zone_statistics(std::ptr::null_mut(), &mut s) };
        Some(AllocStats {
            live_bytes: s.size_in_use as u64,
            free_bytes: s.size_allocated.saturating_sub(s.size_in_use) as u64,
            mmap_bytes: map_big::stats().live,
        })
    }
    #[cfg(not(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos")))]
    {
        None
    }
}

/// The physical footprint of this process in bytes, now and its peak so
/// far (macOS: the memory that the system charges to the process; the peak
/// is "peak memory footprint" of `/usr/bin/time -l`). It counts the freed
/// blocks that the allocator keeps dirty. `None` on other systems.
pub fn footprint() -> Option<(u64, u64)> {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: `rusage_info_v4` is a plain C struct; all zero bytes is a
        // valid value.
        let mut ri: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        // SAFETY: the pid of this process and a valid out pointer of the
        // flavor RUSAGE_INFO_V4.
        let rc = unsafe { libc::proc_pid_rusage(std::process::id() as libc::c_int, libc::RUSAGE_INFO_V4, (&mut ri as *mut libc::rusage_info_v4).cast()) };
        (rc == 0).then_some((ri.ri_phys_footprint, ri.ri_lifetime_max_phys_footprint))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
pub use map_big::{MapBig, MapStats, MAP_THRESHOLD};

/// [`MapBig`]: the blocks above the largest read buffer class get their own
/// mmap on macOS.
#[cfg(target_os = "macos")]
pub mod map_big {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    /// The smallest block that [`MapBig`] maps: one byte above the largest
    /// class of the read buffers (`storage_engine::BUFFER_CLASSES`, 1152
    /// KiB). The pool keeps and reuses the buffers of the classes, so they
    /// stay with the system allocator; every larger read buffer (the
    /// buffer of a chunk of more than about 1 MiB, of a batch of them, or
    /// of a decode) is freed after its use, so it goes back to the system
    /// at once. The size of each block is its own size, rounded up to a
    /// page by the kernel only.
    pub const MAP_THRESHOLD: usize = storage_engine::BUFFER_CLASSES[storage_engine::BUFFER_CLASSES.len() - 1] + 1;

    /// The most alignment of a mapped block: a mapping starts on a page, and
    /// a page is at least 4 KiB.
    const MAP_ALIGN: usize = 4096;

    static LIVE: AtomicU64 = AtomicU64::new(0);
    static PEAK: AtomicU64 = AtomicU64::new(0);
    static MAPS: AtomicU64 = AtomicU64::new(0);

    /// The counters of [`MapBig`].
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct MapStats {
        /// The bytes of the mapped blocks that are live now.
        pub live: u64,
        /// The most `live` since the start (or since [`reset_peak`]).
        pub peak: u64,
        /// The blocks mapped so far.
        pub maps: u64,
    }

    /// The counters now.
    pub fn stats() -> MapStats {
        MapStats { live: LIVE.load(Relaxed), peak: PEAK.load(Relaxed), maps: MAPS.load(Relaxed) }
    }

    /// Sets the peak to the live bytes now (for a test of one phase).
    #[doc(hidden)]
    pub fn reset_peak() {
        PEAK.store(LIVE.load(Relaxed), Relaxed);
    }

    /// A global allocator: the system allocator, except that a block of at
    /// least [`MAP_THRESHOLD`] bytes (with an alignment of at most 4 KiB)
    /// is its own anonymous mmap, and its free is an munmap. So a freed big
    /// block never stays charged to the process. A realloc across the
    /// threshold or of a mapped block copies the bytes into a new block.
    pub struct MapBig;

    fn mapped(layout: &Layout) -> bool {
        layout.size() >= MAP_THRESHOLD && layout.align() <= MAP_ALIGN
    }

    fn map(size: usize) -> *mut u8 {
        // SAFETY: an anonymous private mapping of `size` bytes; no file and
        // no fixed address.
        let p = unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) };
        if p == libc::MAP_FAILED {
            return std::ptr::null_mut();
        }
        MAPS.fetch_add(1, Relaxed);
        let live = LIVE.fetch_add(size as u64, Relaxed) + size as u64;
        PEAK.fetch_max(live, Relaxed);
        p.cast()
    }

    /// # Safety
    /// `p` and `size` are those of a block that [`map`] gave.
    unsafe fn unmap(p: *mut u8, size: usize) {
        // SAFETY: the caller gives a mapping of `size` bytes from `map`.
        let rc = unsafe { libc::munmap(p.cast(), size) };
        // A global allocator must not unwind, and a panic message allocates.
        // A failed munmap means a bad pointer or size, so stop the process.
        if rc != 0 {
            std::process::abort();
        }
        LIVE.fetch_sub(size as u64, Relaxed);
    }

    // SAFETY: each block is either from `System` (small) or from `map`
    // (big), and the layout of a free, which the caller must give as it was
    // at the alloc, tells which one. A new mapping is zero filled and page
    // aligned, which covers `alloc_zeroed` and alignments up to 4 KiB.
    unsafe impl GlobalAlloc for MapBig {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if mapped(&layout) {
                map(layout.size())
            } else {
                // SAFETY: the contract of `GlobalAlloc::alloc` passes on.
                unsafe { System.alloc(layout) }
            }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            if mapped(&layout) {
                map(layout.size())
            } else {
                // SAFETY: the contract of `GlobalAlloc::alloc_zeroed` passes on.
                unsafe { System.alloc_zeroed(layout) }
            }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            if mapped(&layout) {
                // SAFETY: a mapped layout was a block of `map`.
                unsafe { unmap(ptr, layout.size()) }
            } else {
                // SAFETY: the contract of `GlobalAlloc::dealloc` passes on.
                unsafe { System.dealloc(ptr, layout) }
            }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            // SAFETY: `realloc` gives a size that, with the old alignment,
            // makes a valid layout.
            let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
            if !mapped(&layout) && !mapped(&new) {
                // SAFETY: the contract of `GlobalAlloc::realloc` passes on.
                return unsafe { System.realloc(ptr, layout, new_size) };
            }
            // SAFETY: `new` has a size above zero (that of `realloc`).
            let q = unsafe { self.alloc(new) };
            if !q.is_null() {
                // SAFETY: both blocks are live and do not overlap; the copy
                // is the bytes that both hold.
                unsafe {
                    std::ptr::copy_nonoverlapping(ptr, q, layout.size().min(new_size));
                    self.dealloc(ptr, layout);
                }
            }
            q
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_threshold_is_above_the_largest_buffer_class() {
            assert_eq!(MAP_THRESHOLD, (1152 << 10) + 1);
        }

        /// The allocator by itself (not as the global one of this test
        /// binary): small blocks go to the system, big ones are mapped and
        /// counted, a realloc keeps the bytes across the threshold.
        #[test]
        fn big_blocks_are_mapped_and_counted() {
            let a = MapBig;
            let big = Layout::from_size_align(2 << 20, 8).unwrap();
            let small = Layout::from_size_align(64, 8).unwrap();
            let before = stats();
            // SAFETY: valid layouts above zero; each block is freed once with
            // its layout.
            unsafe {
                let s = a.alloc(small);
                assert!(!s.is_null());
                s.write(7);
                let z = a.alloc_zeroed(big);
                assert!(!z.is_null() && *z == 0 && *z.add((2 << 20) - 1) == 0, "a new mapping is zero filled");
                let mid = stats();
                assert!(mid.maps > before.maps && mid.live >= before.live + (2 << 20), "{mid:?}");
                let grown = a.realloc(s, small, 3 << 20);
                assert_eq!(*grown, 7, "a realloc across the threshold keeps the bytes");
                grown.add((3 << 20) - 1).write(9);
                let bigger = a.realloc(grown, Layout::from_size_align(3 << 20, 8).unwrap(), 4 << 20);
                assert!(*bigger == 7 && *bigger.add((3 << 20) - 1) == 9, "a realloc of a mapped block keeps all its bytes");
                let grown = a.realloc(bigger, Layout::from_size_align(4 << 20, 8).unwrap(), 3 << 20);
                assert!(*grown == 7 && *grown.add((3 << 20) - 1) == 9, "a mapped block that shrinks keeps its first bytes");
                let shrunk = a.realloc(grown, Layout::from_size_align(3 << 20, 8).unwrap(), 32);
                assert_eq!(*shrunk, 7, "and back");
                a.dealloc(shrunk, Layout::from_size_align(32, 8).unwrap());
                a.dealloc(z, big);
                let page = Layout::from_size_align(2 << 20, 8192).unwrap();
                let p = a.alloc(page);
                assert!(!p.is_null() && (p as usize).is_multiple_of(8192), "an alignment above 4 KiB goes to the system");
                a.dealloc(p, page);
            }
            assert!(stats().peak >= stats().live);
        }
    }
}
