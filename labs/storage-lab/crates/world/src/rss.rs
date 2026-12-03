//! The memory of the process.

/// The peak resident set size of this process so far, in bytes.
pub fn peak_rss_bytes() -> u64 {
    // SAFETY: rusage is plain numbers, so all zeros is a value of it.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: the pointer is to a rusage that lives through the call.
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    assert_eq!(rc, 0, "getrusage: {}", std::io::Error::last_os_error());
    let peak = u.ru_maxrss as u64;
    // macOS gives bytes, Linux gives KiB.
    if cfg!(target_os = "macos") {
        peak
    } else {
        peak * 1024
    }
}
