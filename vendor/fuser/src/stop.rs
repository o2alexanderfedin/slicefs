//! End a session from another thread (local patch 5, see `PATCHES.md`).

use std::io;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

/// Ends [`Session::run`](crate::Session::run) from another thread (Linux).
///
/// The kernel ends a session when the last reference to its mount is gone. An unmount
/// removes the mount only from the mount namespace of the caller: a copy of that namespace
/// (a process that ran `unshare -m` after the mount, or a container runtime that holds the
/// mounts of a container) keeps the connection alive, so the session waits for requests
/// that never come and `destroy` never runs. After its own unmount, the owner calls
/// [`SessionStop::stop`]: the request loops return and `destroy` runs, as at the end of the
/// connection.
///
/// Give the stop to the session with [`Session::set_stop`](crate::Session::set_stop). A
/// stop is level-triggered: a stop before the run starts ends the run at once.
///
/// The stop wins over queued requests: a loop finishes the request it has in hand, then
/// reads no more, so a busy peer cannot delay the end. The kernel fails the requests that
/// are still queued when the device is closed.
///
/// Linux only. On other systems the session ignores the stop and ends with the connection.
#[derive(Debug, Clone)]
pub struct SessionStop(Arc<StopState>);

#[derive(Debug)]
struct StopState {
    stopped: AtomicBool,
    /// Gets one byte at the stop, which is never read: it stays readable, so it wakes
    /// every loop that waits in poll(2), now and later
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    wake_rx: UnixStream,
    wake_tx: UnixStream,
}

impl SessionStop {
    /// A stop that is not set.
    /// # Errors
    /// Returns an error if the socket pair of the wake-up cannot be made.
    pub fn new() -> io::Result<Self> {
        let (wake_tx, wake_rx) = UnixStream::pair()?;
        Ok(Self(Arc::new(StopState {
            stopped: AtomicBool::new(false),
            wake_rx,
            wake_tx,
        })))
    }

    /// Set the stop and wake the request loops. Only the first call does something.
    pub fn stop(&self) {
        if !self.0.stopped.swap(true, Ordering::SeqCst) {
            // The socket buffer is empty, so one byte always fits.
            let _ = (&self.0.wake_tx).write(&[1]);
        }
    }

    /// True once [`SessionStop::stop`] was called.
    pub fn is_stopped(&self) -> bool {
        self.0.stopped.load(Ordering::SeqCst)
    }

    /// Wait until `device` has something to read (or an error), or until the stop. A
    /// signal ends the wait too. The caller looks at the stop before its next read.
    #[cfg(target_os = "linux")]
    pub(crate) fn wait(&self, device: std::os::fd::BorrowedFd<'_>) -> nix::Result<()> {
        use std::os::fd::AsFd;

        use nix::poll::PollFd;
        use nix::poll::PollFlags;
        use nix::poll::PollTimeout;

        let mut fds = [
            PollFd::new(device, PollFlags::POLLIN),
            PollFd::new(self.0.wake_rx.as_fd(), PollFlags::POLLIN),
        ];
        match nix::poll::poll(&mut fds, PollTimeout::NONE) {
            Ok(_) | Err(nix::errno::Errno::EINTR) => Ok(()),
            Err(err) => Err(err),
        }
    }
}

#[cfg(test)]
mod test {
    use super::SessionStop;

    #[test]
    fn a_stop_is_seen_by_every_clone_and_stays_set() {
        let stop = SessionStop::new().unwrap();
        let other = stop.clone();
        assert!(!other.is_stopped());
        stop.stop();
        stop.stop();
        assert!(other.is_stopped());
        assert!(stop.is_stopped());
    }

    /// The wake socket stays readable after the stop, so a wait after the stop returns
    /// at once, also a second one.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_wait_after_the_stop_returns_at_once() {
        use std::os::fd::AsFd;
        use std::os::unix::net::UnixStream;

        // A device with nothing to read: only the stop can end the wait.
        let (_kernel, device) = UnixStream::pair().unwrap();
        let stop = SessionStop::new().unwrap();
        stop.stop();
        stop.wait(device.as_fd()).unwrap();
        stop.wait(device.as_fd()).unwrap();
    }
}

/// A whole session on a seqpacket socket pair, which the session reads as a device: the
/// test holds the kernel end and keeps it open, as a mount namespace that still holds the
/// mount keeps the kernel connection open.
#[cfg(all(test, target_os = "linux"))]
mod session_test {
    use std::io::Read;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::Duration;

    use nix::sys::socket::AddressFamily;
    use nix::sys::socket::SockFlag;
    use nix::sys::socket::SockType;
    use nix::sys::socket::socketpair;

    use super::SessionStop;
    use crate::Config;
    use crate::Filesystem;
    use crate::INodeNo;
    use crate::ReplyStatfs;
    use crate::Request;
    use crate::Session;
    use crate::SessionACL;

    /// Counts its statfs requests and records `destroy`.
    struct Probe {
        statfs: Arc<AtomicUsize>,
        destroyed: Arc<AtomicBool>,
    }

    impl Filesystem for Probe {
        fn destroy(&mut self) {
            self.destroyed.store(true, Ordering::SeqCst);
        }

        fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
            self.statfs.fetch_add(1, Ordering::SeqCst);
            reply.statfs(0, 0, 0, 0, 0, 512, 255, 0);
        }
    }

    /// A request: the 40-byte header with `opcode` and `unique`, then `body`.
    fn request(opcode: u32, unique: u64, body: &[u8]) -> Vec<u8> {
        let mut r = Vec::with_capacity(40 + body.len());
        r.extend_from_slice(&((40 + body.len()) as u32).to_ne_bytes());
        r.extend_from_slice(&opcode.to_ne_bytes());
        r.extend_from_slice(&unique.to_ne_bytes());
        r.extend_from_slice(&1u64.to_ne_bytes()); // nodeid
        r.extend_from_slice(&[0; 16]); // uid, gid, pid, padding
        r.extend_from_slice(body);
        r
    }

    /// FUSE_INIT of protocol 7.8, as in the request tests of `ll`.
    fn init() -> Vec<u8> {
        let mut body = Vec::new();
        for v in [7u32, 8, 4096, 0] {
            body.extend_from_slice(&v.to_ne_bytes()); // major, minor, max_readahead, flags
        }
        body.resize(64, 0);
        request(26, 1, &body)
    }

    /// FUSE_STATFS.
    fn statfs_request(unique: u64) -> Vec<u8> {
        request(17, unique, &[])
    }

    /// A session after the handshake, the kernel end of its connection, and its probe.
    fn session() -> (Session<Probe>, UnixStream, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let (kernel, device): (OwnedFd, OwnedFd) = socketpair(
            AddressFamily::Unix,
            SockType::SeqPacket,
            None,
            SockFlag::SOCK_CLOEXEC,
        )
        .unwrap();
        let mut kernel = UnixStream::from(kernel);
        std::io::Write::write_all(&mut kernel, &init()).unwrap();
        let statfs = Arc::new(AtomicUsize::new(0));
        let destroyed = Arc::new(AtomicBool::new(false));
        let probe = Probe {
            statfs: statfs.clone(),
            destroyed: destroyed.clone(),
        };
        let session = Session::from_fd(probe, device, SessionACL::All, Config::default()).unwrap();
        // The INIT reply
        let mut buf = [0u8; 4096];
        assert!(kernel.read(&mut buf).unwrap() >= 16);
        (session, kernel, statfs, destroyed)
    }

    /// Run `session` on a thread; the receiver gets its result.
    fn run(session: Session<Probe>) -> mpsc::Receiver<std::io::Result<()>> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(session.run());
        });
        rx
    }

    /// The bound of a wait for the end of a run: a hang guard only, a run that works
    /// ends at once.
    const HANG: Duration = Duration::from_secs(20);

    /// The loop waits for the next request while the kernel end stays open; the stop
    /// ends the run, and `destroy` runs.
    #[test]
    fn a_stop_ends_the_run_while_the_connection_stays_open() {
        let (mut session, mut kernel, statfs, destroyed) = session();
        let stop = SessionStop::new().unwrap();
        session.set_stop(stop.clone());
        let done = run(session);
        // One request and its reply: the loop runs, then waits for the next one.
        std::io::Write::write_all(&mut kernel, &statfs_request(2)).unwrap();
        let mut buf = [0u8; 4096];
        assert!(kernel.read(&mut buf).unwrap() >= 16, "the statfs reply");
        assert_eq!(statfs.load(Ordering::SeqCst), 1);
        assert!(!destroyed.load(Ordering::SeqCst));
        stop.stop();
        done.recv_timeout(HANG)
            .expect("the stop ends the run")
            .unwrap();
        assert!(destroyed.load(Ordering::SeqCst), "destroy ran");
        drop(kernel);
    }

    /// A stop before the run ends it at once, and the stop wins over a queued request:
    /// that request is not served.
    #[test]
    fn a_stop_before_the_run_wins_over_a_queued_request() {
        let (mut session, mut kernel, statfs, destroyed) = session();
        let stop = SessionStop::new().unwrap();
        stop.stop();
        session.set_stop(stop);
        std::io::Write::write_all(&mut kernel, &statfs_request(2)).unwrap();
        run(session)
            .recv_timeout(HANG)
            .expect("a stopped session ends at once")
            .unwrap();
        assert_eq!(statfs.load(Ordering::SeqCst), 0, "no request after the stop");
        assert!(destroyed.load(Ordering::SeqCst), "destroy ran");
    }
}
