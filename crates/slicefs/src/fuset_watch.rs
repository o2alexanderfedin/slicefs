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
//! gone (also from the kernel list of mounts, which keeps a mount while a
//! failed unmount of a busy volume runs: [`fsid_listed`]), it ends the
//! `go-nfsv4` server of its own mount point with SIGKILL
//! (it ignores SIGTERM). The channel then reaches EOF and the session ends
//! normally. Only that server: a store process serves several roots, each
//! with its own server child, and the end of one root must not end the
//! others (Pitfall 1b of Phase 60).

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
    mounted_fsid(path).is_some()
}

/// The file system id (`f_fsid`) of a mount.
type Fsid = [i32; 2];

/// The file system id of the file system mounted at exactly `path`, from
/// the kernel mount table (`getfsstat`; the mount itself is not accessed).
/// `getfsstat` skips a mount while an unmount of it runs, also an unmount
/// that then fails because the mount is busy: see [`fsid_listed`].
fn mounted_fsid(path: &Path) -> Option<Fsid> {
    let want = path.as_os_str().as_encoded_bytes();
    // SAFETY: getfsstat with a null buffer returns the count; then it fills
    // at most `n` entries of the buffer we give it. `fsid_t` is two i32
    // values (its field is private in libc), so it has the size of `Fsid`.
    unsafe {
        let n = libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT);
        if n <= 0 {
            return None;
        }
        let mut buf: Vec<libc::statfs> = vec![std::mem::zeroed(); n as usize + 8];
        let size = (buf.len() * std::mem::size_of::<libc::statfs>()) as libc::c_int;
        let got = libc::getfsstat(buf.as_mut_ptr(), size, libc::MNT_NOWAIT);
        if got <= 0 {
            return None;
        }
        buf.truncate(got as usize);
        buf.iter()
            .find(|s| std::ffi::CStr::from_ptr(s.f_mntonname.as_ptr()).to_bytes() == want)
            .map(|s| std::mem::transmute::<libc::fsid_t, Fsid>(s.f_fsid))
    }
}

/// True when the kernel list of mounts (the sysctl `vfs.generic.vfsidlist`)
/// has the file system `id`; `None` when the sysctl fails. A mount stays in
/// this list until its unmount has ended. `getfsstat` skips a mount while
/// an unmount of it runs, so a soft unmount of a busy FSKit volume (it fails
/// after about 60 ms) makes the volume look gone for that time (seen on
/// FUSE-T 1.2.9 in Phase 64: the watcher then ended the server of a mount
/// that stayed mounted).
fn fsid_listed(id: Fsid) -> Option<bool> {
    const NAME: &std::ffi::CStr = c"vfs.generic.vfsidlist";
    // SAFETY: the first call writes only `len` (the size of the list); the
    // second writes at most `len` bytes into the buffer of that size.
    unsafe {
        let mut len: libc::size_t = 0;
        if libc::sysctlbyname(NAME.as_ptr(), std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
        // Room for 16 more mounts, in case some mount comes between the calls.
        let mut ids: Vec<Fsid> = vec![[0, 0]; len / std::mem::size_of::<Fsid>() + 16];
        let mut len = ids.len() * std::mem::size_of::<Fsid>();
        if libc::sysctlbyname(NAME.as_ptr(), ids.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
        ids.truncate(len / std::mem::size_of::<Fsid>());
        Some(ids.contains(&id))
    }
}

/// The watcher's view of a volume that it saw with the id `seen`: it is
/// still mounted when the mount table has it at its path (`by_name`), or
/// when the kernel list of mounts still has its id (`listed`): then an
/// unmount of it runs and can still fail. When the list cannot be read, the
/// table alone decides.
fn still_mounted(by_name: Option<Fsid>, seen: Option<Fsid>, listed: impl Fn(Fsid) -> Option<bool>) -> bool {
    by_name.is_some() || seen.is_some_and(|id| listed(id) == Some(true))
}

/// PIDs of the `go-nfsv4` servers in `ps -axww -o pid=,ppid=,command=`
/// output that are children of `parent` and whose last argument (the mount
/// point) is one of `points`. The command lines go through
/// [`crate::unmount::fuse_t_servers_of`], which compares the exact last
/// argument from `argv` (the real argv: [`crate::unmount::argv_of`]), not a
/// suffix of the command line (R5).
pub(crate) fn own_servers(ps: &str, parent: u32, points: &[String], argv: impl Fn(i32) -> Option<Vec<Vec<u8>>>) -> Vec<i32> {
    let children: String = ps
        .lines()
        .filter_map(|line| {
            // The command line stays as it is after the pid and the ppid: a
            // mount point can hold two spaces in a row.
            let (pid, rest) = line.trim_start().split_once(char::is_whitespace)?;
            let (ppid, cmd) = rest.trim_start().split_once(char::is_whitespace)?;
            (ppid.parse::<u32>().ok()? == parent).then(|| format!("{pid} {}\n", cmd.trim_start()))
        })
        .collect();
    crate::unmount::fuse_t_servers_of(&children, points, argv)
}

/// The time limit of the `ps` call of [`end_own_server`]. `ps` reads no
/// mount, so it ends at once; the limit keeps the stop of a signal bounded.
const PS_LIMIT: Duration = Duration::from_secs(2);

/// Ends the `go-nfsv4` server of `path` that this process started, with
/// SIGKILL. `why` goes into the log line. Also the step after the limit of a
/// signal stop (Phase 64), when a forced unmount left the volume mounted.
pub(crate) fn end_own_server(path: &Path, why: &str) {
    let crate::unmount::Ran::Out { out, .. } = crate::unmount::stdout_within(std::process::Command::new("ps").args(["-axww", "-o", "pid=,ppid=,command="]), PS_LIMIT) else {
        return;
    };
    let points = [path.to_string_lossy().into_owned()];
    for pid in own_servers(&String::from_utf8_lossy(&out), std::process::id(), &points, crate::unmount::argv_of) {
        eprintln!("[unmount-watch] {} {why}; ending FUSE-T server pid {pid}", path.display());
        crate::unmount::signal_pid(pid, libc::SIGKILL);
    }
}

/// Watch `mountpoint`; see the module docs. Calls `on_mounted` once, when the
/// mount first appears. Ends when `shutdown` is set or after it ended the
/// server once; a stop wakes it at once. With `appear_within`, a volume that
/// has not appeared when that time of the clock of `shutdown` has passed ends
/// the watch: the watcher ends the server of the mount point (so the session
/// ends) and returns. Returns true if the mount appeared at all: a FUSE-T
/// session can start and end without a volume (for example a backend that
/// cannot mount).
pub fn spawn_unmount_watcher(
    mountpoint: &Path,
    on_mounted: impl FnOnce() + Send + 'static,
    appear_within: Option<Duration>,
    shutdown: Arc<StopSignal>,
) -> std::thread::JoinHandle<bool> {
    // The kernel mount table holds the resolved path (/tmp -> /private/tmp).
    let path: PathBuf = std::fs::canonicalize(mountpoint).unwrap_or_else(|_| mountpoint.to_path_buf());
    // The thread takes its track before this returns: a clock that a test
    // moves waits for each pass of this loop, also the first (#489).
    shutdown
        .spawn_loop("slicefs-unmount-watch", move |shutdown| {
            let mut seen = false;
            let mut seen_id: Option<Fsid> = None;
            let mut on_mounted = Some(on_mounted);
            let give_up = appear_within.and_then(|d| shutdown.clock().now().checked_add(d));
            loop {
                let stop = shutdown.is_stopped();
                let by_name = mounted_fsid(&path);
                // A volume that the table does not show is gone only when the
                // kernel list of mounts no longer has its id: a failed unmount
                // of a busy volume hides it from the table for a moment.
                let mounted = still_mounted(by_name, seen_id, fsid_listed);
                seen_id = by_name.or(seen_id);
                if mounted && let Some(f) = on_mounted.take() {
                    f();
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
                    // Not mounted yet: wait, up to the bound.
                    let left = give_up.map(|at| at.saturating_sub(shutdown.clock().now()));
                    if left.is_some_and(|l| l.is_zero()) {
                        end_own_server(&path, "did not appear in time");
                        return false;
                    }
                    shutdown.wait(left.map_or(POLL_NOT_YET, |l| l.min(POLL_NOT_YET)));
                    continue;
                }
                end_own_server(&path, "is unmounted");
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

    /// The kernel list of mounts has the id of a mounted file system (the
    /// root) and not an id that no mount has.
    #[test]
    fn the_kernel_list_of_mounts_has_the_id_of_the_root() {
        let root = mounted_fsid(Path::new("/")).expect("the root is mounted");
        assert_eq!(fsid_listed(root), Some(true));
        assert_eq!(fsid_listed([i32::MIN, i32::MIN]), Some(false));
    }

    /// Phase 64: a volume that the mount table does not show while the
    /// kernel list still has its id (a failed unmount of a busy volume runs)
    /// is still mounted; it is gone only when the list no longer has the id.
    /// With no list, the table alone decides; a volume never seen is not
    /// mounted until the table shows it.
    #[test]
    fn a_volume_hidden_by_a_failed_unmount_is_still_mounted() {
        let id: Fsid = [7, 9];
        assert!(still_mounted(Some(id), Some(id), |_| Some(false)), "the table shows it");
        assert!(still_mounted(None, Some(id), |x| Some(x == id)), "an unmount of it runs");
        assert!(!still_mounted(None, Some(id), |_| Some(false)), "the unmount has ended");
        assert!(!still_mounted(None, Some(id), |_| None), "no list: the table decides");
        assert!(!still_mounted(None, None, |_| Some(true)), "never seen");
    }

    /// Pitfall 1b: of the `go-nfsv4` servers in `ps` output, only the
    /// children of this process whose last argument is the mount point are
    /// chosen: the server of another root of the same process, and a server
    /// of another process at the same path, are kept. The argv comes from a
    /// test table here (the real one: `unmount::argv_of`).
    #[test]
    fn only_the_own_server_of_the_mount_point_is_chosen() {
        let ps = "  101    50 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/x/a\n\
                  102    50 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/x/b\n\
                  103    77 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/x/a\n\
                  104    50 /bin/sleep 100 /private/tmp/x/a\n\
                  105    50 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/x/my  mount\n\
                  106    50 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/x/p /private/tmp/x/b\n";
        let last = |pid: i32| {
            let point = match pid {
                101 | 103 | 104 => "/private/tmp/x/a",
                102 => "/private/tmp/x/b",
                105 => "/private/tmp/x/my  mount",
                106 => "/private/tmp/x/p /private/tmp/x/b",
                _ => return None,
            };
            Some(vec![b"go-nfsv4".to_vec(), point.as_bytes().to_vec()])
        };
        let one = |p: &str| vec![p.to_owned()];
        assert_eq!(own_servers(ps, 50, &one("/private/tmp/x/a"), last), vec![101]);
        assert_eq!(own_servers(ps, 50, &one("/private/tmp/x/b"), last), vec![102]);
        assert_eq!(own_servers(ps, 77, &one("/private/tmp/x/a"), last), vec![103]);
        assert!(own_servers(ps, 50, &one("/private/tmp/x/c"), last).is_empty());
        assert!(own_servers("garbage\n  12\n", 50, &one("/private/tmp/x/a"), last).is_empty());
        // A mount point with two spaces in a row keeps them.
        assert_eq!(own_servers(ps, 50, &one("/private/tmp/x/my  mount"), last), vec![105]);
        assert!(own_servers(ps, 50, &one("/private/tmp/x/my mount"), last).is_empty());
        // R5: the mount point `.../p .../b` ends with ` .../b`; each root
        // chooses only its own server.
        assert_eq!(own_servers(ps, 50, &one("/private/tmp/x/p /private/tmp/x/b"), last), vec![106]);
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
