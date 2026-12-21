//! Real in-process FUSE mounts (Linux only), so that the FUSE callbacks of
//! `fuse_callbacks.rs` run under `cargo test` and count in the tests-only
//! coverage number (`scripts/docker-linux-test/coverage.sh`).
//!
//! Each test seeds a store, runs `mount::run_mount` on a thread of the test
//! process, waits (bounded) until the mount is in `/proc/self/mountinfo`, works
//! on the mount through `std::fs` and libc, then unmounts with `fusermount3 -u`
//! (or `umount`) and waits (bounded) for `run_mount` to return, so `destroy`
//! and the stop steps ran. A remount then checks that the data stayed.
//!
//! With no `/dev/fuse` (a CI runner, a container without the device) each
//! test prints a skip line and passes. Never built on macOS: no mount there
//! from tests.
//!
//! Callbacks the kernel does not send to this mount, so not reached here:
//! `access` (the mount has `default_permissions`, so the kernel checks the
//! mode itself) and `getlk`/`setlk` (fuser does not ask for
//! `FUSE_POSIX_LOCKS`, so the kernel keeps POSIX locks itself).
#![cfg(target_os = "linux")]

mod common;

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use slicefs_cli::filesystem::DirtyConfig;
use slicefs_cli::mount::{MountOptions, StartArgs};
use tempfile::TempDir;

/// One test at a time in this test binary: `run_mount` installs the signal
/// handlers of the process (a second install replaces the first: the
/// signals then reach only the handler of the second call), and the env
/// value below is read once per process. So each test runs one `run_mount`
/// at a time, as one `slicefs mount` command does. The one case of two
/// `run_mount` calls at a time is `two_roots_of_one_store_share_one_process`:
/// the second call finds the store process of the first (Phase 60) and joins
/// it through the request spool of `ctl/`, so one store process serves both
/// mounts, as two `slicefs mount` commands of one store do.
static ONE_MOUNT: Mutex<()> = Mutex::new(());

/// The bound of each wait: for the mount to appear and for `run_mount` to return.
const WAIT: Duration = Duration::from_secs(60);

/// The size of the big file: many chunks (FastCDC 4/8/32 KiB), written and
/// read in `PIECE` pieces, so no test buffer holds the whole file.
const BIG: usize = 1 << 20;
const PIECE: usize = 64 << 10;

/// The services of a mount of a test: the defaults.
fn app() -> slicefs::App {
    slicefs::App::new(slicefs::Config::default()).unwrap()
}

/// True when the FUSE device exists; else print a skip line.
fn fuse_available(test: &str) -> bool {
    if Path::new("/dev/fuse").exists() {
        true
    } else {
        println!("SKIP {test}: no /dev/fuse");
        false
    }
}

/// Wait until this container is 45 s old (see `scripts/docker-linux-test/run.sh`:
/// OrbStack holds the mounts of a brand-new container for a short time, which
/// keeps the FUSE connection open after the unmount). PID 1 is the init of
/// the container (or of the host, where this returns at once). Polls the age
/// from `/proc/uptime` every `AGE_POLL`; fails after 60 s.
fn wait_container_age() {
    const AGE_POLL: Duration = Duration::from_millis(200);
    let Ok(stat) = fs::read_to_string("/proc/1/stat") else { return };
    // The fields after the command name: field 22 (starttime) is index 19 there.
    let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else { return };
    let Some(start_ticks) = rest.split_whitespace().nth(19).and_then(|v| v.parse::<f64>().ok()) else { return };
    // SAFETY: sysconf has no preconditions.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    if hz <= 0.0 {
        return;
    }
    // The age in seconds, from a new read of /proc/uptime; None when it does not parse.
    let age = || Some(fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse::<f64>().ok()? - start_ticks / hz);
    let t = Instant::now();
    while age().is_some_and(|a| a < 45.0) {
        assert!(t.elapsed() < Duration::from_secs(60), "the container did not reach an age of 45 s");
        // real time: event poll: the age of the container (/proc/uptime) reaches 45 s (OrbStack holds new mounts)
        thread::sleep(AGE_POLL);
    }
}

/// True when `mp` is a mount point in this process's mount table.
fn is_mounted(mp: &Path) -> bool {
    let want = mp.as_os_str().as_bytes();
    fs::read("/proc/self/mountinfo").is_ok_and(|t| {
        t.split(|&b| b == b'\n').any(|line| line.split(|&b| b == b' ').nth(4) == Some(want))
    })
}

/// A running mount: the `run_mount` thread and its result channel.
struct Mounted {
    mp: PathBuf,
    store: PathBuf,
    done: mpsc::Receiver<Result<(), String>>,
    thread: Option<thread::JoinHandle<()>>,
}

/// Mount `store` at `mp` with `workers` request workers, and wait until the
/// mount is there. Panics if `run_mount` ends first or the wait times out.
fn mount(store: &Path, mp: &Path, workers: usize) -> Mounted {
    let start = StartArgs {
        noatime: false,
        commit_interval_secs: slicefs_cli::commit_timer::DEFAULT_COMMIT_INTERVAL_SECS,
        dirty: DirtyConfig::default(),
        meta_cache_size: Some(64 << 20),
        ..StartArgs::default()
    };
    mount_with(store, mp, workers, start)
}

/// `mount` with the start arguments `start`.
fn mount_with(store: &Path, mp: &Path, workers: usize, start: StartArgs) -> Mounted {
    fs::create_dir_all(mp).unwrap();
    let (tx, done) = mpsc::channel();
    let (s, m) = (store.to_path_buf(), mp.to_path_buf());
    let thread = thread::spawn(move || {
        let opts = MountOptions {
            store: s,
            mountpoint: m,
            start,
            workers: Some(workers),
            ..MountOptions::default()
        };
        let r = slicefs_cli::mount::run_mount(&app(), &opts);
        let _ = tx.send(r.map_err(|e| e.to_string()));
    });
    let deadline = Instant::now() + WAIT;
    while !is_mounted(mp) {
        if let Ok(r) = done.try_recv() {
            panic!("run_mount ended before the mount appeared: {r:?}");
        }
        assert!(Instant::now() < deadline, "no mount at {} after {WAIT:?}", mp.display());
        // real time: event poll: the FUSE mount appears in the mount table (no event; a real mount)
        thread::sleep(Duration::from_millis(20));
    }
    Mounted { mp: mp.to_path_buf(), store: store.to_path_buf(), done, thread: Some(thread) }
}

impl Mounted {
    /// Unmount and wait (bounded) until `run_mount` returned Ok: the session
    /// ended, `destroy` ran and the stop steps released the store.
    fn unmount(self) {
        self.unmount_with(false);
    }

    /// `unmount`, through `slicefs unmount --store` (`unmount::run_unmount`):
    /// it waits until no mount holds the store (the stop steps of the mount
    /// ended).
    fn unmount_cli(self) {
        self.unmount_with(true);
    }

    fn unmount_with(mut self, cli: bool) {
        let mp = self.mp.clone();
        if cli {
            slicefs_cli::unmount::run_unmount(&app(), &mp, Some(&self.store)).unwrap();
            assert!(common::writer_of(&self.store, &common::branch()).is_none(), "the unmount waited until the mount gave back its lease");
        }
        let deadline = Instant::now() + WAIT;
        loop {
            let ok = ["fusermount3", "fusermount"]
                .iter()
                .any(|p| Command::new(p).arg("-u").arg(&mp).status().is_ok_and(|s| s.success()))
                || Command::new("umount").arg(&mp).status().is_ok_and(|s| s.success());
            if ok || !is_mounted(&mp) {
                break;
            }
            // EBUSY just after the last close: try again, bounded.
            assert!(Instant::now() < deadline, "cannot unmount {}", mp.display());
            // real time: event poll: the FUSE mount is no longer busy (EBUSY) and the unmount works
            thread::sleep(Duration::from_millis(50));
        }
        let r = self
            .done
            .recv_timeout(WAIT)
            .unwrap_or_else(|e| panic!("run_mount did not return {WAIT:?} after the unmount: {e}"));
        assert_eq!(r, Ok(()), "run_mount result");
        self.thread.take().unwrap().join().unwrap();
    }
}

impl Drop for Mounted {
    /// A failed test: lazy-unmount, so the test process does not hang on the mount.
    fn drop(&mut self) {
        if self.thread.is_some() && is_mounted(&self.mp) {
            let _ = Command::new("umount").arg("-l").arg(&self.mp).status();
            let _ = Command::new("fusermount3").arg("-uz").arg(&self.mp).status();
        }
    }
}

/// A seeded store (the tag `base`, cloned to the branch of this host) and
/// a mount point in one temp dir; also turns on the per-request trace lines
/// of the FUSE callbacks (read once per process).
fn setup() -> (TempDir, PathBuf, PathBuf) {
    // SAFETY: the tests of this binary hold ONE_MOUNT here, and no other
    // thread of this process reads the environment at this point.
    unsafe { std::env::set_var("SLICEFS_FUSE_TRACE", "1") };
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("seed.txt"), b"seed-file\n").unwrap();
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app(), &store, &src, "base", None).unwrap();
    let mp = dir.path().join("mnt");
    wait_container_age();
    (dir, store, mp)
}

/// The byte at offset `i` of the big file: a cheap pseudo-random pattern.
fn pattern(i: usize) -> u8 {
    let x = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (x >> 29) as u8 ^ (i >> 12) as u8
}

/// Write `BIG` bytes of `pattern` to `path`, piece by piece.
fn write_big(path: &Path) {
    let mut f = File::create(path).unwrap();
    let mut buf = vec![0u8; PIECE];
    for off in (0..BIG).step_by(PIECE) {
        for (k, b) in buf.iter_mut().enumerate() {
            *b = pattern(off + k);
        }
        f.write_all(&buf).unwrap();
    }
    f.sync_all().unwrap();
}

/// Check `path` against `pattern`, piece by piece.
fn check_big(path: &Path) {
    let mut f = File::open(path).unwrap();
    assert_eq!(f.metadata().unwrap().len(), BIG as u64);
    let mut buf = vec![0u8; PIECE];
    for off in (0..BIG).step_by(PIECE) {
        f.read_exact(&mut buf).unwrap();
        for (k, b) in buf.iter().enumerate() {
            assert_eq!(*b, pattern(off + k), "byte {} of {}", off + k, path.display());
        }
    }
}

fn cpath(p: &Path) -> CString {
    CString::new(p.as_os_str().as_bytes()).unwrap()
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// The extended attribute calls through libc: set, get (size query, then
/// value), list, remove, and the ENODATA of a missing name.
fn xattr_round_trip(p: &Path) {
    let c = cpath(p);
    let name = CString::new("user.k").unwrap();
    let val = b"value-1";
    // SAFETY: valid C strings and buffers of the given lengths.
    unsafe {
        assert_eq!(libc::setxattr(c.as_ptr(), name.as_ptr(), val.as_ptr().cast(), val.len(), 0), 0, "setxattr");
        assert_eq!(libc::getxattr(c.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0), val.len() as isize, "getxattr size");
        let mut out = [0u8; 64];
        let n = libc::getxattr(c.as_ptr(), name.as_ptr(), out.as_mut_ptr().cast(), out.len());
        assert_eq!(&out[..n as usize], val, "getxattr value");
        // A buffer that is too small: ERANGE.
        let mut small = [0u8; 2];
        assert_eq!(libc::getxattr(c.as_ptr(), name.as_ptr(), small.as_mut_ptr().cast(), small.len()), -1);
        assert_eq!(errno(), libc::ERANGE, "getxattr small buffer");
        let size = libc::listxattr(c.as_ptr(), std::ptr::null_mut(), 0);
        assert!(size > 0, "listxattr size");
        let mut list = vec![0u8; size as usize];
        let n = libc::listxattr(c.as_ptr(), list.as_mut_ptr().cast(), list.len());
        assert!(list[..n as usize].split(|&b| b == 0).any(|s| s == b"user.k"), "listxattr has user.k");
        // XATTR_CREATE on an existing name: EEXIST; XATTR_REPLACE on a
        // missing name: ENODATA.
        assert_eq!(libc::setxattr(c.as_ptr(), name.as_ptr(), val.as_ptr().cast(), val.len(), libc::XATTR_CREATE), -1);
        assert_eq!(errno(), libc::EEXIST, "setxattr XATTR_CREATE");
        let other = CString::new("user.absent").unwrap();
        assert_eq!(libc::setxattr(c.as_ptr(), other.as_ptr(), val.as_ptr().cast(), val.len(), libc::XATTR_REPLACE), -1);
        assert_eq!(errno(), libc::ENODATA, "setxattr XATTR_REPLACE");
        assert_eq!(libc::setxattr(c.as_ptr(), name.as_ptr(), val.as_ptr().cast(), val.len(), libc::XATTR_REPLACE), 0, "replace");
        assert_eq!(libc::removexattr(c.as_ptr(), name.as_ptr()), 0, "removexattr");
        assert_eq!(libc::getxattr(c.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0), -1);
        assert_eq!(errno(), libc::ENODATA, "getxattr after remove");
        assert_eq!(libc::removexattr(c.as_ptr(), name.as_ptr()), -1);
        assert_eq!(errno(), libc::ENODATA, "removexattr of a missing name");
    }
}

/// Most of the file system calls on one mount, with their error paths.
fn exercise(m: &Path) {
    // Lookup and read of the seeded file; getattr.
    assert_eq!(fs::read(m.join("seed.txt")).unwrap(), b"seed-file\n");
    assert!(fs::metadata(m).unwrap().is_dir());

    // create, small write, read, flush and release on close.
    let small = m.join("small.txt");
    fs::write(&small, b"hello").unwrap();
    assert_eq!(fs::read(&small).unwrap(), b"hello");
    // Append and write at an offset (open of an existing file).
    {
        let mut f = OpenOptions::new().append(true).open(&small).unwrap();
        f.write_all(b" world").unwrap();
        f.flush().unwrap();
        f.sync_data().unwrap();
    }
    {
        let mut f = OpenOptions::new().read(true).write(true).open(&small).unwrap();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.write_all(b"J").unwrap();
        let mut s = String::new();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.read_to_string(&mut s).unwrap();
        assert_eq!(s, "Jello world");
    }
    // O_CREAT|O_EXCL on an existing name: EEXIST.
    let e = OpenOptions::new().write(true).create_new(true).open(&small).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::AlreadyExists);

    // A file of many chunks.
    write_big(&m.join("big.bin"));
    check_big(&m.join("big.bin"));

    // setattr: chmod, truncate (shrink and grow), times.
    fs::set_permissions(&small, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::metadata(&small).unwrap().mode() & 0o777, 0o600);
    {
        let f = OpenOptions::new().write(true).open(&small).unwrap();
        f.set_len(5).unwrap();
        f.set_len(8).unwrap();
        let t = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000);
        f.set_times(fs::FileTimes::new().set_accessed(t).set_modified(t)).unwrap();
        f.sync_all().unwrap();
    }
    let md = fs::metadata(&small).unwrap();
    assert_eq!(md.len(), 8);
    assert_eq!(md.mtime(), 1_000_000);
    assert_eq!(fs::read(&small).unwrap(), b"Jello\0\0\0");
    // truncate by path (setattr with no file handle).
    // SAFETY: a valid C string.
    assert_eq!(unsafe { libc::truncate(cpath(&small).as_ptr(), 3) }, 0);
    assert_eq!(fs::read(&small).unwrap(), b"Jel");

    // fallocate: the file system answers ENOSYS, the kernel turns that into EOPNOTSUPP.
    {
        let f = OpenOptions::new().write(true).open(&small).unwrap();
        // SAFETY: a valid open fd.
        let r = unsafe { libc::fallocate(f.as_raw_fd(), 0, 0, 4096) };
        assert_eq!(r, -1, "fallocate is not supported");
        assert_eq!(errno(), libc::EOPNOTSUPP, "fallocate errno");
        // POSIX locks: the kernel keeps them (no FUSE_POSIX_LOCKS), they work.
        let mut fl: libc::flock = unsafe { std::mem::zeroed() };
        fl.l_type = libc::F_WRLCK as libc::c_short;
        fl.l_whence = libc::SEEK_SET as libc::c_short;
        // SAFETY: a valid fd and flock.
        assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETLK, &fl) }, 0);
        assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETLK, &mut fl) }, 0);
    }

    // xattr.
    xattr_round_trip(&small);

    // mkdir, readdir, EEXIST, ENOTEMPTY, rmdir, fsyncdir.
    let d = m.join("d");
    fs::create_dir(&d).unwrap();
    assert_eq!(fs::create_dir(&d).unwrap_err().kind(), ErrorKind::AlreadyExists);
    for i in 0..150 {
        File::create(d.join(format!("f{i:03}-{}", "x".repeat(100)))).unwrap();
    }
    assert_eq!(fs::read_dir(&d).unwrap().count(), 150);
    File::open(&d).unwrap().sync_all().unwrap();
    let e = fs::remove_dir(&d).unwrap_err();
    assert_eq!(e.raw_os_error(), Some(libc::ENOTEMPTY));
    for entry in fs::read_dir(&d).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    fs::remove_dir(&d).unwrap();
    assert_eq!(fs::metadata(&d).unwrap_err().kind(), ErrorKind::NotFound);

    // ENOENT: lookup, open, unlink, rmdir of missing names.
    assert_eq!(File::open(m.join("missing")).unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(fs::remove_file(m.join("missing")).unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(fs::remove_dir(m.join("missing")).unwrap_err().kind(), ErrorKind::NotFound);
    // rmdir of a file: ENOTDIR.
    assert_eq!(fs::remove_dir(&small).unwrap_err().raw_os_error(), Some(libc::ENOTDIR));

    // symlink, readlink.
    let ln = m.join("ln");
    std::os::unix::fs::symlink("small.txt", &ln).unwrap();
    assert_eq!(fs::read_link(&ln).unwrap(), Path::new("small.txt"));
    assert!(fs::symlink_metadata(&ln).unwrap().file_type().is_symlink());
    assert_eq!(fs::read(&ln).unwrap(), b"Jel");

    // hard link.
    let hl = m.join("hl");
    fs::hard_link(&small, &hl).unwrap();
    assert_eq!(fs::metadata(&small).unwrap().nlink(), 2);
    assert_eq!(fs::read(&hl).unwrap(), b"Jel");
    fs::remove_file(&hl).unwrap();
    assert_eq!(fs::metadata(&small).unwrap().nlink(), 1);

    // mknod: a FIFO.
    let fifo = m.join("fifo");
    // SAFETY: a valid C string.
    assert_eq!(unsafe { libc::mkfifo(cpath(&fifo).as_ptr(), 0o644) }, 0, "mkfifo");
    assert!(fs::symlink_metadata(&fifo).unwrap().file_type().is_fifo());
    fs::remove_file(&fifo).unwrap();

    // rename: plain, into a dir, over a file, RENAME_NOREPLACE, RENAME_EXCHANGE.
    let a = m.join("a.txt");
    let b = m.join("b.txt");
    fs::write(&a, b"A").unwrap();
    fs::rename(&a, &b).unwrap();
    assert_eq!(fs::read(&b).unwrap(), b"A");
    fs::write(&a, b"A2").unwrap();
    fs::rename(&a, &b).unwrap();
    assert_eq!(fs::read(&b).unwrap(), b"A2");
    let sub = m.join("sub");
    fs::create_dir(&sub).unwrap();
    fs::rename(&b, sub.join("b.txt")).unwrap();
    fs::rename(sub.join("b.txt"), &b).unwrap();
    fs::write(&a, b"A3").unwrap();
    let (ca, cb) = (cpath(&a), cpath(&b));
    // SAFETY: valid C strings, AT_FDCWD with absolute paths.
    unsafe {
        assert_eq!(libc::renameat2(libc::AT_FDCWD, ca.as_ptr(), libc::AT_FDCWD, cb.as_ptr(), libc::RENAME_NOREPLACE), -1);
        assert_eq!(errno(), libc::EEXIST, "RENAME_NOREPLACE over an existing name");
        let c = cpath(&m.join("c.txt"));
        assert_eq!(libc::renameat2(libc::AT_FDCWD, ca.as_ptr(), libc::AT_FDCWD, c.as_ptr(), libc::RENAME_NOREPLACE), 0);
        assert_eq!(libc::renameat2(libc::AT_FDCWD, c.as_ptr(), libc::AT_FDCWD, ca.as_ptr(), 0), 0);
        // Exchange is refused by SliceFS (EINVAL).
        assert_eq!(libc::renameat2(libc::AT_FDCWD, ca.as_ptr(), libc::AT_FDCWD, cb.as_ptr(), libc::RENAME_EXCHANGE), -1);
    }
    assert_eq!(fs::read(&a).unwrap(), b"A3");
    // A missing source: ENOENT.
    assert_eq!(fs::rename(m.join("missing"), m.join("x")).unwrap_err().kind(), ErrorKind::NotFound);
    fs::remove_dir(&sub).unwrap();

    // statfs.
    // SAFETY: a valid C string and an out struct.
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        assert_eq!(libc::statvfs(cpath(m).as_ptr(), &mut st), 0, "statvfs");
        assert!(st.f_bsize > 0);
    }
    // access: the kernel answers it (default_permissions).
    // SAFETY: a valid C string.
    assert_eq!(unsafe { libc::access(cpath(&small).as_ptr(), libc::R_OK) }, 0);

    // unlink.
    fs::remove_file(&a).unwrap();
    fs::remove_file(&ln).unwrap();
}

/// One request thread (no pool): the calls above, an unmount, a remount
/// that still has the data.
#[test]
fn mount_serves_the_fuse_callbacks_and_keeps_data() {
    let _one = ONE_MOUNT.lock().unwrap_or_else(|e| e.into_inner());
    if !fuse_available("mount_serves_the_fuse_callbacks_and_keeps_data") {
        return;
    }
    let (_dir, store, mp) = setup();
    let mounted = mount(&store, &mp, 1);
    exercise(&mp);
    mounted.unmount();
    assert!(!is_mounted(&mp));

    let mounted = mount(&store, &mp, 1);
    check_big(&mp.join("big.bin"));
    assert_eq!(fs::read(mp.join("small.txt")).unwrap(), b"Jel");
    assert_eq!(fs::read(mp.join("b.txt")).unwrap(), b"A2");
    assert!(!mp.join("a.txt").exists());
    mounted.unmount_cli();
}

/// A pool of 4 workers: the same calls, plus writers on 4 threads at once.
#[test]
fn mount_with_a_worker_pool() {
    let _one = ONE_MOUNT.lock().unwrap_or_else(|e| e.into_inner());
    if !fuse_available("mount_with_a_worker_pool") {
        return;
    }
    let (_dir, store, mp) = setup();
    let mounted = mount(&store, &mp, 4);
    exercise(&mp);
    let handles: Vec<_> = (0..4)
        .map(|t| {
            let p = mp.join(format!("w{t}.bin"));
            thread::spawn(move || {
                write_big(&p);
                check_big(&p);
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    mounted.unmount();

    let mounted = mount(&store, &mp, 4);
    for t in 0..4 {
        check_big(&mp.join(format!("w{t}.bin")));
    }
    mounted.unmount_cli();
}

/// `slicefs unmount` of a busy mount (a process has its working directory
/// in it): the soft unmount fails with EBUSY, so the force step lazily
/// unmounts it; the session ends when that process exits, and the unmount
/// returns once the store is free. The data stays.
#[test]
fn unmount_of_a_busy_mount_is_forced() {
    let _one = ONE_MOUNT.lock().unwrap_or_else(|e| e.into_inner());
    if !fuse_available("unmount_of_a_busy_mount_is_forced") {
        return;
    }
    let (_dir, store, mp) = setup();
    let mounted = mount(&store, &mp, 1);
    fs::write(mp.join("kept.txt"), b"kept").unwrap();
    let mut busy = Command::new("sleep").arg("2").current_dir(&mp).spawn().unwrap();
    mounted.unmount_cli();
    busy.wait().unwrap();

    let mounted = mount(&store, &mp, 1);
    assert_eq!(fs::read(mp.join("kept.txt")).unwrap(), b"kept");
    mounted.unmount();
}

/// `mount --root rel --tar` through the kernel (OBJ-07): the root lists one
/// read-only file, `rel.tar`, whose bytes are the bytes of `root tar`, also
/// at an offset; a missing name is ENOENT and an open for write is EROFS.
/// The unmount ends the session, and `run_mount` returns Ok.
#[test]
fn a_tar_mount_serves_the_view_through_the_kernel() {
    let _one = ONE_MOUNT.lock().unwrap_or_else(|e| e.into_inner());
    if !fuse_available("a_tar_mount_serves_the_view_through_the_kernel") {
        return;
    }
    let (dir, _, mp) = setup();
    let src = dir.path().join("src");
    write_big(&src.join("big.bin"));
    let store = dir.path().join("tar-store");
    slicefs_cli::store_create::create(&app(), &store, &slicefs_cli::store_create::Request::default()).unwrap();
    let opts = slicefs_cli::seed::SeedOptions { name: "rel".to_owned(), tar_view: true, ..slicefs_cli::seed::SeedOptions::default() };
    slicefs_cli::seed::run_seed_opts(&app(), &store, &src, &opts).unwrap();
    let mut expected = Vec::new();
    let from = slicefs_cli::roots::write_tar(&app(), &store, "rel", &mut expected).unwrap();
    assert_eq!(from, slicefs_cli::roots::TarFrom::View);

    let mounted = mount_with(&store, &mp, 1, StartArgs { root: Some("rel".into()), tar: true, ..StartArgs::default() });
    let names: Vec<_> = fs::read_dir(&mp).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, ["rel.tar"]);
    let file = mp.join("rel.tar");
    let md = fs::metadata(&file).unwrap();
    assert!(md.is_file());
    assert_eq!((md.len(), md.permissions().mode() & 0o777), (expected.len() as u64, 0o444));
    assert!(fs::read(&file).unwrap() == expected, "the file is the bytes of root tar");
    let mut f = File::open(&file).unwrap();
    let at = expected.len() as u64 / 2 + 3;
    f.seek(SeekFrom::Start(at)).unwrap();
    let mut part = vec![0u8; 10_000];
    f.read_exact(&mut part).unwrap();
    assert!(part == expected[at as usize..at as usize + 10_000], "a read at an offset");
    drop(f);
    assert_eq!(fs::metadata(mp.join("other")).unwrap_err().kind(), ErrorKind::NotFound);
    let w = OpenOptions::new().write(true).open(&file).unwrap_err();
    assert_eq!(w.raw_os_error(), Some(libc::EROFS), "{w}");
    // SAFETY: a valid C string and an out struct.
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        assert_eq!(libc::statvfs(cpath(&mp).as_ptr(), &mut st), 0, "statvfs");
    }
    mounted.unmount();
    assert!(!is_mounted(&mp));
}

/// The exit code, stdout and stderr of `slicefs report <store>`.
fn report_of(store: &Path) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_slicefs")).arg("report").arg(store).stdin(std::process::Stdio::null()).output().expect("run slicefs report");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

/// RPT-01, RPT-02, PD-05 with a real FUSE mount through `run_mount`: the
/// report lists the mount with the workers that run_mount added to its
/// record, and has neither the mount point nor the store path; after the
/// unmount the report has no mount.
#[test]
fn report_lists_the_live_mount_without_its_path() {
    let _one = ONE_MOUNT.lock().unwrap_or_else(|e| e.into_inner());
    if !fuse_available("report_lists_the_live_mount_without_its_path") {
        return;
    }
    let (dir, store, _) = setup();
    let mp = dir.path().join("mnt-canary-F4J8");
    let start = StartArgs { commit_interval_secs: slicefs_cli::commit_timer::DEFAULT_COMMIT_INTERVAL_SECS, meta_cache_size: Some(64 << 20), ..StartArgs::default() };
    let mounted = mount_with(&store, &mp, 4, start);
    let (code, stdout, stderr) = report_of(&store);
    println!("{stdout}");
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    let value = |key: &str| stdout.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(": ")).map(str::to_owned);
    for (key, want) in [("mounts", "1"), ("mounts.scope", "locked-only"), ("mount.1.recorded", "yes"), ("mount.1.workers", "4"), ("mount.1.workers_from", "set"), ("mount.1.access", "read-write"), ("fuse.library", "fuser"), ("stats.mounted", "yes")] {
        assert_eq!(value(key).as_deref(), Some(want), "{key}:\n{stdout}");
    }
    assert!(value("fuse.helper").is_some_and(|h| h != "none"), "{stdout}");
    let mut canaries = vec!["mnt-canary-F4J8".to_owned(), mp.to_string_lossy().into_owned(), store.to_string_lossy().into_owned(), dir.path().to_string_lossy().into_owned()];
    if let Ok(branch) = slicefs_cli::host::default_branch()
        && branch.len() >= 4
    {
        canaries.push(branch);
    }
    for c in &canaries {
        assert!(!stdout.contains(c.as_str()) && !stderr.contains(c.as_str()), "the report has {c:?}:\n{stdout}\n{stderr}");
    }
    mounted.unmount();
    let (code, stdout, stderr) = report_of(&store);
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.lines().any(|l| l == "mounts: 0"), "{stdout}");
}

/// MULTI-01 in the test binary (Phase 60): the first `run_mount` (the branch
/// of this host) becomes the store process of the store; a second
/// `run_mount` of the same store (branch `b2`), on its own thread, joins it
/// through the spool of `ctl/` and returns when its own mount ends. Each
/// mount reads back its own files and does not show the files of the other.
/// The unmount of the joined mount leaves the first one working; then both
/// `run_mount` calls returned Ok.
#[test]
fn two_roots_of_one_store_share_one_process() {
    let _one = ONE_MOUNT.lock().unwrap_or_else(|e| e.into_inner());
    if !fuse_available("two_roots_of_one_store_share_one_process") {
        return;
    }
    let (dir, store, mp) = setup();
    // b2 is a clone of the tag, so it is a ref before the mount: a branch
    // that a mount makes is not a ref until its first commit (#740).
    slicefs_cli::roots::clone(&app(), &store, "base", Some("b2"), metadata::names::RefKind::Branch, false).unwrap();
    let a = mount(&store, &mp, 1);
    let mp_b = dir.path().join("mnt-b");
    let start_b = StartArgs {
        branch: Some("b2".into()),
        commit_interval_secs: slicefs_cli::commit_timer::DEFAULT_COMMIT_INTERVAL_SECS,
        dirty: DirtyConfig::default(),
        meta_cache_size: Some(64 << 20),
        ..StartArgs::default()
    };
    let b = mount_with(&store, &mp_b, 1, start_b);
    fs::write(mp.join("in-a.txt"), b"bytes of a").unwrap();
    fs::write(mp_b.join("in-b.txt"), b"bytes of b").unwrap();
    write_big(&mp_b.join("big-b.bin"));
    assert_eq!(fs::read(mp.join("in-a.txt")).unwrap(), b"bytes of a");
    assert_eq!(fs::read(mp_b.join("in-b.txt")).unwrap(), b"bytes of b");
    check_big(&mp_b.join("big-b.bin"));
    assert!(!mp.join("in-b.txt").exists() && !mp.join("big-b.bin").exists(), "a does not show the files of b");
    assert!(!mp_b.join("in-a.txt").exists(), "b does not show the files of a");
    assert_eq!(fs::read(mp_b.join("seed.txt")).unwrap(), b"seed-file\n", "b has the seed of its tag");
    b.unmount();
    assert!(!is_mounted(&mp_b));
    // The first mount still serves.
    assert_eq!(fs::read(mp.join("in-a.txt")).unwrap(), b"bytes of a");
    fs::write(mp.join("after-b.txt"), b"after").unwrap();
    assert_eq!(fs::read(mp.join("after-b.txt")).unwrap(), b"after");
    a.unmount();
    assert!(!is_mounted(&mp));
}
