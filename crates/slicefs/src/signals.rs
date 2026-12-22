//! SIGTERM, SIGINT and SIGHUP end a mount cleanly (FUSET-05).
//!
//! The handler only writes the signal number to a pipe (async-signal-safe).
//! A thread reads the pipe and gives the first signal to a second thread,
//! which calls `on_stop`. `on_stop` unmounts each mount
//! point of the process the same way as `slicefs unmount`, then sets the
//! stop of its FUSE session (#606: a copy of the mount in another mount namespace keeps the
//! kernel connection open after the unmount). The session then ends, so
//! `destroy()` does the final commit and seals the pack. In the store
//! process, a mount that does not unmount within the limit (default 5 s,
//! `mount.unmount_limit`) is named on a line of its own ([`late_text`]), and
//! its session is stopped all the same (Phase 64). A second signal ends the
//! process at once, also while `on_stop` still runs.
//!
//! This uses a handler and not a blocked signal mask: child processes keep
//! a mask (the FUSE-T server must still stop on SIGTERM), but exec resets a
//! handler. A signal that is ignored at start (`nohup`, or SIGINT in a
//! background job) stays ignored.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

/// The signals that end a mount.
pub const SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

/// Write end of the pipe, read by the handler.
static PIPE_WRITE: AtomicI32 = AtomicI32::new(-1);

/// The `errno` of the calling thread.
fn errno_ptr() -> *mut libc::c_int {
    // SAFETY: both calls take no argument and return the address of the
    // calling thread's `errno`; they are async-signal-safe.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::__errno_location()
    }
    #[cfg(target_os = "macos")]
    unsafe {
        libc::__error()
    }
}

extern "C" fn on_signal(sig: libc::c_int) {
    // write(2) can change `errno`; the interrupted code must see its own
    // value again (#197).
    let e = errno_ptr();
    // SAFETY: `e` is the address of this thread's `errno`, valid while the
    // thread runs.
    let saved = unsafe { *e };
    let fd = PIPE_WRITE.load(Ordering::Relaxed);
    if fd >= 0 {
        let b = sig as u8;
        // SAFETY: write(2) is async-signal-safe; `b` lives for the call.
        unsafe { libc::write(fd, &b as *const u8 as *const libc::c_void, 1) };
    }
    // SAFETY: as above.
    unsafe { *e = saved };
}

/// A pipe whose two ends have `FD_CLOEXEC` before this returns, so no child
/// that another thread starts can inherit them (#198). Linux: `pipe2`.
/// macOS (no `pipe2`): `pipe`, then `FD_CLOEXEC` on each end at once, with
/// the result checked; on an error both ends are closed.
fn cloexec_pipe() -> io::Result<[libc::c_int; 2]> {
    let mut fds = [0 as libc::c_int; 2];
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `fds` has room for the two descriptors.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: `fds` has room for the two descriptors.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in fds {
            // SAFETY: `fd` is a descriptor that pipe(2) just opened.
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
                let e = io::Error::last_os_error();
                // SAFETY: both descriptors are ours and not used elsewhere.
                unsafe {
                    libc::close(fds[0]);
                    libc::close(fds[1]);
                }
                return Err(e);
            }
        }
    }
    Ok(fds)
}

/// The line of the first signal. With no busy mount point: the unmount of
/// every mount started. The store process always prints this form (Phase
/// 64): a mount that does not unmount within the limit gets a line of its
/// own later ([`late_text`]). With busy mount points: the busy mount points
/// (printable form) and what a second signal does (E3 of Phase 61). Only the
/// client of a joined mount prints this form, when the first unmount of its
/// mount point fails.
pub fn stop_text(sig: libc::c_int, busy: &[PathBuf]) -> String {
    if busy.is_empty() {
        return format!("Signal {sig}: unmount, then a final commit.");
    }
    let list = busy.iter().map(|p| crate::roots::printable(&p.to_string_lossy())).collect::<Vec<_>>().join(", ");
    format!(
        "Signal {sig}: these mount points are busy: {list}. The other mounts unmount with a final commit. Close the open files in the busy mount points, or send the signal again to exit at once with no final commit for the mounts that still run."
    )
}

/// The line of a mount that did not unmount within `limit` at the signal
/// `sig` (D-02 of Phase 64): its FUSE session stops now, with its final
/// commit. The mount point is in printable form.
pub fn late_text(sig: libc::c_int, mountpoint: &Path, limit: Duration) -> String {
    let mp = crate::roots::printable(&mountpoint.to_string_lossy());
    let secs = limit.as_secs();
    format!(
        "Signal {sig}: {mp} did not unmount in {secs} s. Its FUSE session stops now, and its final commit follows. Programs with open files in it get I/O errors."
    )
}

/// Install the handlers and start the threads that serve them.
///
/// `on_stop(sig)` runs once, on the first signal: it unmounts each mount of
/// the process and prints its own lines ([`stop_text`], [`late_text`]). It
/// prints each line before the session stop that can end the process, as
/// nothing waits for the thread that runs it. In the store process, a mount
/// that is still busy at the limit has its session stopped after the limit
/// (Phase 64). On the next signal, the process exits with `128 + sig` and no
/// final commit, also while `on_stop` still runs (an unmount that does not
/// end). Call this only once in a process.
pub fn install<F>(on_stop: F) -> io::Result<()>
where
    F: FnOnce(libc::c_int) + Send + 'static,
{
    let fds = cloexec_pipe()?;
    PIPE_WRITE.store(fds[1], Ordering::SeqCst);

    for sig in SIGNALS {
        // SAFETY: a zeroed sigaction is a valid value; the pointers are valid
        // for each call.
        unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(sig, std::ptr::null(), &mut old) != 0 {
                return Err(io::Error::last_os_error());
            }
            if old.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            sa.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut sa.sa_mask);
            if libc::sigaction(sig, &sa, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }

    start(fds[0], on_stop, |code| std::process::exit(code))
}

/// Start the thread that reads the signal numbers from `read_fd`, and the
/// thread that runs `on_stop`. The first signal goes to the stop thread; the
/// next one calls `exit(128 + sig)`, then the reader ends (`exit` of a
/// process does not return). `on_stop` does not run on the reader (WR-01 of
/// the Phase 61 review): an unmount that does not end cannot keep the second
/// signal in the pipe.
fn start<F, E>(read_fd: libc::c_int, on_stop: F, mut exit: E) -> io::Result<()>
where
    F: FnOnce(libc::c_int) + Send + 'static,
    E: FnMut(libc::c_int) + Send + 'static,
{
    let (first, first_rx) = std::sync::mpsc::channel::<libc::c_int>();
    // The stop thread starts before the first signal, so a failed start is an
    // error of `install` and not a lost stop.
    std::thread::Builder::new().name("signal-stop".into()).spawn(move || {
        // An error: the reader ended with no signal.
        if let Ok(sig) = first_rx.recv() {
            on_stop(sig);
        }
    })?;
    std::thread::Builder::new().name("signals".into()).spawn(move || {
        let mut stopping = false;
        loop {
            let mut b = 0u8;
            // SAFETY: reads one byte into `b`.
            let n = unsafe { libc::read(read_fd, &mut b as *mut u8 as *mut libc::c_void, 1) };
            if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if n <= 0 {
                return;
            }
            let sig = libc::c_int::from(b);
            if stopping {
                eprintln!("Signal {sig} again: exit now, without a final commit.");
                exit(128 + sig);
                return;
            }
            stopping = true;
            // The stop thread waits for this one value, so the send works.
            let _ = first.send(sig);
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #198: both ends of the pipe have `FD_CLOEXEC` when it returns.
    #[test]
    fn both_pipe_ends_are_close_on_exec() {
        let fds = cloexec_pipe().unwrap();
        for fd in fds {
            // SAFETY: `fd` is an open descriptor of this test.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0, "fd {fd}: flags {flags}");
        }
        // SAFETY: both descriptors are ours.
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
    }

    /// E3: the line of the first signal. No busy mount point: the old line.
    /// Busy mount points: each one, in printable form, and the second signal.
    #[test]
    fn the_first_signal_names_each_busy_mount_point() {
        assert_eq!(stop_text(15, &[]), "Signal 15: unmount, then a final commit.");
        let text = stop_text(15, &[PathBuf::from("/m/b"), PathBuf::from("/m/c\nd")]);
        assert!(text.starts_with("Signal 15: these mount points are busy: /m/b, "), "{text}");
        assert!(!text.contains('\n'), "a control character is shown in printable form: {text}");
        assert!(text.contains("send the signal again to exit at once with no final commit"), "{text}");
    }

    /// D-02 of Phase 64: the line of a late mount names the mount point in
    /// printable form, and the limit in seconds.
    #[test]
    fn the_line_of_a_late_mount_names_it() {
        let text = late_text(15, Path::new("/m/b"), Duration::from_secs(5));
        assert!(text.starts_with("Signal 15: /m/b did not unmount in 5 s."), "{text}");
        assert!(text.contains("final commit") && text.contains("I/O errors"), "{text}");
        let text = late_text(2, Path::new("/m/c\nd"), Duration::from_secs(9));
        assert!(text.starts_with("Signal 2: /m/c"), "{text}");
        assert!(text.contains(" in 9 s."), "{text}");
        assert!(!text.contains('\n'), "a control character is shown in printable form: {text}");
    }

    /// WR-01 of the Phase 61 review (E3): the stop of the first signal does
    /// not run on the thread that reads the signals. So while that stop still
    /// waits (an unmount that does not end), a second signal exits at once.
    /// The stop here waits until the test lets it go; `exit` only reports.
    #[test]
    fn a_second_signal_exits_while_the_first_stop_still_runs() {
        use std::io::Write;
        use std::os::fd::AsRawFd;
        use std::sync::mpsc;
        const WAIT: std::time::Duration = std::time::Duration::from_secs(5);
        let (read, mut write) = std::io::pipe().unwrap();
        let (entered_tx, entered) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let (exit_tx, exited) = mpsc::channel();
        let stop = move |sig| {
            entered_tx.send(sig).unwrap();
            let _ = released.recv();
        };
        start(read.as_raw_fd(), stop, move |code| exit_tx.send(code).unwrap()).unwrap();
        write.write_all(&[libc::SIGTERM as u8]).unwrap();
        assert_eq!(entered.recv_timeout(WAIT).expect("the stop of the first signal ran"), libc::SIGTERM);
        write.write_all(&[libc::SIGINT as u8]).unwrap();
        let code = exited.recv_timeout(WAIT);
        release.send(()).unwrap();
        assert_eq!(code, Ok(128 + libc::SIGINT), "the second signal exits while the first stop still runs");
        // The reader thread has ended (or ends at the end of the pipe).
        drop(write);
        drop(read);
    }

    /// #197: the handler leaves `errno` as it found it, also when its
    /// write(2) fails (a closed pipe gives EBADF).
    #[test]
    fn the_handler_restores_errno() {
        let fds = cloexec_pipe().unwrap();
        // SAFETY: both descriptors are ours; the write end is closed so the
        // handler's write fails and sets errno.
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        let before = PIPE_WRITE.swap(fds[1], Ordering::SeqCst);
        // SAFETY: the address of this thread's errno.
        unsafe { *errno_ptr() = libc::EAGAIN };
        on_signal(libc::SIGTERM);
        // SAFETY: as above.
        let after = unsafe { *errno_ptr() };
        PIPE_WRITE.store(before, Ordering::SeqCst);
        assert_eq!(after, libc::EAGAIN);
    }
}
