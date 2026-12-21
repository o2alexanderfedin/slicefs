//! End the FUSE-T session when the mount goes away (macOS).
//!
//! FUSE-T serves the mount from a `go-nfsv4` child process. With the NFS
//! backend (now removed), that child exited when the volume was unmounted,
//! the FUSE channel reached EOF, and the session ended (destroy, final
//! commit). With the SMB backend (now removed) the child kept running after
//! the unmount: the session never ended and the daemon never exited. The
//! FSKit server may also not exit, so the watcher stays.
//!
//! This watcher polls the kernel mount table (`getfsstat`, which never
//! touches the FUSE mount, so it cannot hang on it). When the mount it saw is
//! gone, it ends its own `go-nfsv4` children with SIGKILL (they ignore
//! SIGTERM). The channel then reaches EOF and the session ends normally.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::stop::StopSignal;

/// How often the watcher reads the mount table while the volume is
/// mounted. The end of the session waits for this poll after an unmount,
/// so it is short; one `getfsstat` call costs a few microseconds.
const POLL_MOUNTED: Duration = Duration::from_millis(50);

/// How often the watcher reads the mount table before the volume appears.
const POLL_NOT_YET: Duration = Duration::from_millis(100);

/// True if a file system is mounted at exactly `path` (from the kernel mount
/// table; the mount itself is not accessed).
pub fn is_mounted(path: &Path) -> bool {
    let want = path.as_os_str().as_encoded_bytes();
    // SAFETY: getfsstat with a null buffer returns the count; then it fills
    // at most `n` entries of the buffer we give it.
    unsafe {
        let n = libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT);
        if n <= 0 {
            return false;
        }
        let mut buf: Vec<libc::statfs> = vec![std::mem::zeroed(); n as usize + 8];
        let size = (buf.len() * std::mem::size_of::<libc::statfs>()) as libc::c_int;
        let got = libc::getfsstat(buf.as_mut_ptr(), size, libc::MNT_NOWAIT);
        if got <= 0 {
            return false;
        }
        buf.truncate(got as usize);
        buf.iter().any(|s| {
            let name = std::ffi::CStr::from_ptr(s.f_mntonname.as_ptr());
            name.to_bytes() == want
        })
    }
}

/// PIDs of this process's `go-nfsv4` children.
fn go_nfsv4_children() -> Vec<i32> {
    let out = std::process::Command::new("pgrep")
        .args(["-P", &std::process::id().to_string(), "go-nfsv4"])
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .split_whitespace()
            .filter_map(|p| p.parse().ok())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Watch `mountpoint`; see the module docs. Prints `on_mounted` when the mount
/// first appears. Ends when `shutdown` is set or after it ended the children
/// once; a stop wakes it at once. Returns true if the mount appeared at all: a FUSE-T session can start
/// and end without a volume (for example a backend that cannot mount).
pub fn spawn_unmount_watcher(
    mountpoint: &Path,
    on_mounted: String,
    shutdown: Arc<StopSignal>,
) -> std::thread::JoinHandle<bool> {
    // The kernel mount table holds the resolved path (/tmp -> /private/tmp).
    let path: PathBuf = std::fs::canonicalize(mountpoint).unwrap_or_else(|_| mountpoint.to_path_buf());
    // The thread takes its track before this returns: a clock that a test
    // moves waits for each pass of this loop, also the first (#489).
    shutdown
        .spawn_loop("slicefs-unmount-watch", move |shutdown| {
            let mut seen = false;
            loop {
                let stop = shutdown.is_stopped();
                let mounted = is_mounted(&path);
                if mounted && !seen {
                    println!("{on_mounted}");
                }
                seen |= mounted;
                if stop {
                    return seen;
                }
                if mounted {
                    shutdown.wait(POLL_MOUNTED);
                    continue;
                }
                if !seen {
                    shutdown.wait(POLL_NOT_YET);
                    continue; // not mounted yet
                }
                for pid in go_nfsv4_children() {
                    eprintln!("[unmount-watch] {} is unmounted; ending FUSE-T server pid {pid}", path.display());
                    crate::unmount::signal_pid(pid, libc::SIGKILL);
                }
                return true;
            }
        })
        .expect("spawn unmount watcher")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_is_mounted_and_a_plain_directory_is_not() {
        assert!(is_mounted(Path::new("/")));
        let dir = tempfile::tempdir().unwrap();
        let p = std::fs::canonicalize(dir.path()).unwrap();
        assert!(!is_mounted(&p));
    }

    /// Pitfall 1b: of the `go-nfsv4` servers in `ps` output, only the
    /// children of this process whose command line ends with the mount
    /// point are chosen: the server of another root of the same process,
    /// and a server of another process at the same path, are kept.
    #[test]
    fn only_the_own_server_of_the_mount_point_is_chosen() {
        let ps = "  101    50 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/x/a\n\
                  102    50 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/x/b\n\
                  103    77 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/x/a\n\
                  104    50 /bin/sleep 100 /private/tmp/x/a\n";
        assert_eq!(own_servers(ps, 50, &["/private/tmp/x/a".to_owned()]), vec![101]);
        assert_eq!(own_servers(ps, 50, &["/private/tmp/x/b".to_owned()]), vec![102]);
        assert_eq!(own_servers(ps, 77, &["/private/tmp/x/a".to_owned()]), vec![103]);
        assert!(own_servers(ps, 50, &["/private/tmp/x/c".to_owned()]).is_empty());
        assert!(own_servers("garbage\n  12\n", 50, &["/private/tmp/x/a".to_owned()]).is_empty());
    }

    /// A volume that never appears: with a bound, the watcher gives up when
    /// the clock passes it, calls no `on_mounted`, and says that no volume
    /// was seen. The clock is a manual clock: only the test moves it.
    #[test]
    fn a_volume_that_never_appears_ends_the_watch_at_the_bound() {
        let manual = storage_engine::ManualClock::new();
        let stop = StopSignal::with_clock(manual.clone());
        let dir = tempfile::tempdir().unwrap();
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&called);
        let h = spawn_unmount_watcher(
            dir.path(),
            move || flag.store(true, std::sync::atomic::Ordering::SeqCst),
            Some(Duration::from_secs(30)),
            Arc::clone(&stop),
        );
        manual.advance(Duration::from_secs(30));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(h.join().unwrap());
        });
        // real time: watchdog: the real-time bound of a watcher that must end at its bound
        let seen = rx.recv_timeout(Duration::from_secs(10)).expect("the watcher ends at its bound");
        assert!(!seen, "no volume was seen");
        assert!(!called.load(std::sync::atomic::Ordering::SeqCst), "no on_mounted");
        assert!(!stop.is_stopped(), "the bound ended the watch, not the stop");
    }

    /// The watcher of a mounted path ends at once on its stop, not after
    /// its poll. The watcher runs on a manual clock that nobody moves, so
    /// only the stop can end its wait.
    #[test]
    fn the_watcher_ends_at_once_on_stop() {
        let manual = storage_engine::ManualClock::new();
        let stop = StopSignal::with_clock(manual.clone());
        let h = spawn_unmount_watcher(Path::new("/"), || {}, None, Arc::clone(&stop));
        // The watcher is in its wait for the next poll of a mounted path.
        let hang_guard = std::time::Instant::now() + Duration::from_secs(5);
        while manual.next_deadline() != Some(POLL_MOUNTED) {
            assert!(std::time::Instant::now() < hang_guard, "the watcher is not in its wait: {:?}", manual.next_deadline());
            // real time: event poll: the watcher thread reaches its wait on the clock
            std::thread::yield_now();
        }
        stop.stop();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(h.join().unwrap());
        });
        // real time: watchdog: the real-time bound of a stop that waits for a poll
        let seen = rx.recv_timeout(Duration::from_secs(5)).expect("the watcher ends with no move of the clock");
        assert!(seen, "the root is mounted");
        assert_eq!(storage_engine::Clock::now(&*manual), Duration::ZERO, "the stop used no time of the clock");
    }
}
