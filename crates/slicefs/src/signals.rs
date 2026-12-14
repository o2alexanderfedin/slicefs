//! SIGTERM, SIGINT and SIGHUP end a mount cleanly (FUSET-05).
//!
//! The handler only writes the signal number to a pipe (async-signal-safe).
//! A thread reads the pipe and calls `on_stop`, which unmounts the mount
//! point the same way as `slicefs unmount`, then sets the stop of the FUSE
//! session (#606: a copy of the mount in another mount namespace keeps the
//! kernel connection open after the unmount). The session then ends, so
//! `destroy()` does the final commit and seals the pack. A second signal
//! ends the process at once.
//!
//! This uses a handler and not a blocked signal mask: child processes keep
//! a mask (the FUSE-T server must still stop on SIGTERM), but exec resets a
//! handler. A signal that is ignored at start (`nohup`, or SIGINT in a
//! background job) stays ignored.

use std::io;
use std::sync::atomic::{AtomicI32, Ordering};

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

/// Install the handlers and start the thread that serves them.
///
/// `on_stop(sig)` runs on the first signal and returns `true` if the unmount
/// started. On the next signal, the process exits with `128 + sig` and no
/// final commit. Call this only once in a process.
pub fn install<F>(mut on_stop: F) -> io::Result<()>
where
    F: FnMut(libc::c_int) -> bool + Send + 'static,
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

    let read_fd = fds[0];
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
                std::process::exit(128 + sig);
            }
            stopping = true;
            if on_stop(sig) {
                eprintln!("Signal {sig}: unmount, then a final commit.");
            } else {
                eprintln!(
                    "Signal {sig}: the unmount failed (busy?). Close the open files, \
                     or send the signal again to exit without a final commit."
                );
            }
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
