//! The memory of the process.

/// The peak resident set size of this process so far, in bytes.
///
/// Linux keeps `ru_maxrss` over an exec, so a test that cargo starts would get
/// the peak of cargo. `VmHWM` is of this program only.
#[cfg(target_os = "linux")]
pub fn peak_rss_bytes() -> u64 {
    let text = std::fs::read_to_string("/proc/self/status").expect("/proc/self/status");
    let kib = text
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|l| l.trim().strip_suffix("kB"))
        .and_then(|n| n.trim().parse::<u64>().ok())
        .expect("VmHWM in /proc/self/status");
    kib * 1024
}

/// The peak resident set size of this process so far, in bytes.
#[cfg(not(target_os = "linux"))]
pub fn peak_rss_bytes() -> u64 {
    // SAFETY: rusage is plain numbers, so all zeros is a value of it.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: the pointer is to a rusage that lives through the call.
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    assert_eq!(rc, 0, "getrusage: {}", std::io::Error::last_os_error());
    let peak = u.ru_maxrss as u64;
    // macOS gives bytes, the others give KiB.
    if cfg!(target_os = "macos") {
        peak
    } else {
        peak * 1024
    }
}
