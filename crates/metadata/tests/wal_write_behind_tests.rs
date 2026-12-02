//! The write log keeps few unsynced bytes in the page cache (issue #170).
//!
//! The per-op write log gets the bytes of every write request and syncs only
//! at fsync and commit. Before the write-behind, the kernel held up to about
//! 1 GiB of them dirty and then wrote them back in one burst; on a slow disk
//! every pack sync and commit sync waited behind that burst for tens of
//! seconds, and the 10 s waits of the chunk store and of the log ended in
//! EIO. This test logs 64 MiB of request records in each `--wal` mode that
//! keeps them, and reads the dirty and writeback pages of the segment file
//! from the kernel (`cachestat`, Linux 6.5 or later) after each record: they
//! must stay near `BEHIND_CAP`.
//!
//! Linux only. It skips (with a line on stderr) when the kernel has no
//! `cachestat`, and on tmpfs and overlayfs, where the file has no dirty pages
//! of its own to count (overlayfs keeps them in the upper file).

#[cfg(target_os = "linux")]
mod linux {
    use metadata::segment::writer::BEHIND_CAP;
    use metadata::wal::{create_wal, WalConfig, WalEntry, BUFFER_CAP_BYTES};
    use std::os::fd::AsRawFd;
    use std::path::Path;

    const MIB: usize = 1 << 20;
    const PAGE: u64 = 4096;

    #[repr(C)]
    struct Range {
        off: u64,
        len: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Stat {
        nr_cache: u64,
        nr_dirty: u64,
        nr_writeback: u64,
        nr_evicted: u64,
        nr_recently_evicted: u64,
    }

    /// The `cachestat` system call number (the same on every architecture).
    const SYS_CACHESTAT: libc::c_long = 451;

    /// Dirty plus writeback pages of the whole file, or the errno.
    fn unsynced_pages(f: &std::fs::File) -> Result<u64, i32> {
        let range = Range { off: 0, len: 0 };
        let mut st = Stat::default();
        // SAFETY: cachestat reads `range` and writes one `Stat`; both live for the call.
        let rc = unsafe { libc::syscall(SYS_CACHESTAT, f.as_raw_fd(), &range as *const Range, &mut st as *mut Stat, 0u32) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
        }
        Ok(st.nr_dirty + st.nr_writeback)
    }

    /// Why the file system at `dir` cannot show the pages, if it cannot.
    fn unsuitable(dir: &Path) -> Option<&'static str> {
        const TMPFS_MAGIC: i64 = 0x0102_1994;
        const OVERLAYFS_MAGIC: i64 = 0x794c_7630;
        let c = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: statfs writes one struct into zeroed memory; the path is a valid C string.
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
            return Some("statfs failed");
        }
        match s.f_type as i64 {
            TMPFS_MAGIC => Some("tmpfs"),
            OVERLAYFS_MAGIC => Some("overlayfs"),
            _ => None,
        }
    }

    /// Log 64 MiB of 1 MiB request records with `config` and check the
    /// unsynced pages of the segment after each one. `held` is the most
    /// bytes that the mode keeps in RAM before it writes them out.
    fn check(config: WalConfig, held: u64) {
        let name = format!("{config:?}");
        // Under the target dir: in Docker that is a volume, not the overlay root.
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        if let Some(why) = unsuitable(dir.path()) {
            eprintln!("SKIP the_write_log_keeps_few_unsynced_bytes ({name}): {why} has no dirty pages of its own to count");
            return;
        }
        std::fs::create_dir_all(dir.path().join("segments")).unwrap();
        let wal = create_wal(config, dir.path(), 1).unwrap();
        let seg = std::fs::File::open(dir.path().join("segments").join("segment-000001.seg")).unwrap();
        if let Err(errno) = unsynced_pages(&seg) {
            eprintln!("SKIP the_write_log_keeps_few_unsynced_bytes ({name}): cachestat failed with errno {errno} (Linux 6.5 or later, and no seccomp block)");
            return;
        }
        // The bound: the cap, plus one write-out past it (one record, or the
        // records a buffered mode held) and slack for the partial pages at
        // the ends of the synced ranges.
        let limit = (BEHIND_CAP + held + 2 * MIB as u64) / PAGE;
        let mut most = 0;
        for i in 0..64u8 {
            wal.log_mutation(&WalEntry::Op { bytes: vec![i; MIB] }).unwrap();
            let pages = unsynced_pages(&seg).unwrap();
            most = most.max(pages);
            assert!(
                pages <= limit,
                "{name}: after {} MiB of records the segment has {} KiB unsynced in the page cache (bound {} KiB)",
                i as u64 + 1,
                pages * PAGE / 1024,
                limit * PAGE / 1024
            );
        }
        eprintln!("{name}: most unsynced {} KiB of 64 MiB logged", most * PAGE / 1024);
    }

    #[test]
    fn the_write_log_keeps_few_unsynced_bytes() {
        check(WalConfig::PerOp, 0);
        check(WalConfig::FlushOnFsync, BUFFER_CAP_BYTES as u64 + MIB as u64);
        check(WalConfig::Periodic { interval_secs: 3600 }, BUFFER_CAP_BYTES as u64 + MIB as u64);
    }
}
