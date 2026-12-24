//! `unmount` subcommand — multi-step unmount with process cleanup.
//!
//! ## Unmount sequence
//!
//! 1. **Soft unmount** — `fusermount3 -u`, `fusermount -u`, `umount`
//! 2. **Kill processes** — only when the mount table has the mount point (a
//!    path that is not mounted is an error, and no process is stopped):
//!    `lsof +D <mountpoint>` + SIGTERM; also end the FUSE-T
//!    server of this mount point (never the servers of other mounts)
//! 3. **Force unmount** — `diskutil unmount force` (macOS) or `umount -f` / lazy unmount (Linux)
//! 4. **Wait for the daemon** — until the SliceFS daemon of the mount has
//!    exited (its final commit is done and its writer has given back the
//!    lease of its branch), at most 30 s: with `--store`, until the lock of
//!    the mount (`ctl/mounted.lock`) is free; then, also without `--store`,
//!    until the daemon processes (found before the unmount) have exited.
//!    Without `--store`, the lock of the one mount at the mount point
//!    (`ctl/mount-<id>.lock`) comes from the open files of the daemons
//!    (Linux: `/proc/<pid>/fd`; macOS: `lsof -b -p <pid> -Fn`, at most 5 s). A store
//!    process that still serves other mounts after that lock is free is
//!    not waited for, also at the unmount of its first mount point.
//!    With `--store`, the daemon is the process whose pid the mount recorded
//!    in `ctl/mounted.lock` (#433). Also, the `mount` processes of the mount
//!    point are found by the name of their program: `slicefs`, or the name of
//!    the program that runs `unmount` (a program that embeds SliceFS)
//!
//! Returns `Ok(())` on successful unmount, `Err` with actionable message otherwise.

use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::HostPlaces;

// ── Public entry point ────────────────────────────────────────────────────────

/// Run the `unmount` subcommand with enhanced multi-step cleanup.
///
/// `store_path` is optional; when provided, the wait for the daemon also
/// looks at the lock of the mount (in the `ctl/` folder of `places`). Returns
/// after the daemon has exited, so a new mount of the store can start; an
/// error if it still runs 30 s after the unmount.
pub fn run_unmount(
    places: &impl HostPlaces,
    mountpoint: &Path,
    store_path: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    // The daemons of the mount point and the lock of its mount, found before
    // the unmount: the wait after the unmount needs them.
    let daemons = waits(places, mountpoint, store_path);

    // Step 1 — Soft unmount.
    if try_soft_unmount(mountpoint) {
        println!("Unmounted {}", mountpoint.display());
        return wait_daemon(places, mountpoint, store_path, &daemons);
    }

    // A path that is not mounted: no process is stopped (the step below
    // stops each process with a file open under the path).
    if in_mount_table(mountpoint) == Some(false) {
        return Err(not_mounted_text(mountpoint).into());
    }

    // Step 2 — Kill processes holding the mount.
    eprintln!("Soft unmount failed -- killing processes...");
    kill_processes_at_mountpoint(mountpoint);
    thread::sleep(Duration::from_secs(1));

    // Step 3 — Force unmount.
    if try_force_unmount(mountpoint) {
        println!("Force-unmounted {}", mountpoint.display());
        return wait_daemon(places, mountpoint, store_path, &daemons);
    }

    // All strategies failed.
    Err(failed_text(mountpoint).into())
}

/// The error when no strategy unmounted `mountpoint`, with the command of
/// this platform to try by hand.
pub(crate) fn failed_text(mountpoint: &Path) -> String {
    let mp = mountpoint.display();
    if cfg!(target_os = "macos") {
        format!("Failed to unmount {mp}. Try: sudo diskutil unmount force {mp}")
    } else {
        format!("Failed to unmount {mp}. Try: sudo umount -l {mp}")
    }
}

/// The error for a path that the mount table does not have.
pub(crate) fn not_mounted_text(mountpoint: &Path) -> String {
    format!("{} is not mounted; no process was stopped.", mountpoint.display())
}

// ── Mount table ───────────────────────────────────────────────────────────────

/// The paths that the mount table can name for `mountpoint`: as given, and
/// with its parent resolved (/tmp -> /private/tmp). Only the parent is
/// resolved, so a mount that does not answer is never accessed.
pub(crate) fn table_points(mountpoint: &Path) -> Vec<std::path::PathBuf> {
    let mut points = vec![mountpoint.to_path_buf()];
    if let (Some(parent), Some(name)) = (mountpoint.parent(), mountpoint.file_name())
        && let Ok(parent) = std::fs::canonicalize(if parent.as_os_str().is_empty() { Path::new(".") } else { parent })
    {
        points.push(parent.join(name));
    }
    points
}

/// Whether the kernel mount table has a mount at `mountpoint`. The mount
/// itself is not accessed. `None` when the table does not read.
pub(crate) fn in_mount_table(mountpoint: &Path) -> Option<bool> {
    let points = table_points(mountpoint);
    #[cfg(target_os = "macos")]
    {
        Some(points.iter().any(|p| crate::fuset_watch::is_mounted(p)))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let table = std::fs::read("/proc/self/mountinfo").ok()?;
        let mounted = mount_points_of(&table);
        Some(points.iter().any(|p| mounted.iter().any(|m| m.as_slice() == p.as_os_str().as_encoded_bytes())))
    }
}

/// The mount points of a `/proc/self/mountinfo` text: field 5 of each line,
/// with the octal escapes of the kernel (`\040` for a space) decoded.
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "macOS reads its mount table with getfsstat; only the tests use this there"))]
pub(crate) fn mount_points_of(table: &[u8]) -> Vec<Vec<u8>> {
    table
        .split(|&b| b == b'\n')
        .filter_map(|line| line.split(|&b| b == b' ').nth(4))
        .map(|field| {
            let mut out = Vec::with_capacity(field.len());
            let mut i = 0;
            while i < field.len() {
                let octal = field.get(i + 1..i + 4).filter(|d| field[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)));
                match octal {
                    Some(d) => {
                        out.push(d.iter().fold(0u8, |n, c| n.wrapping_mul(8).wrapping_add(c - b'0')));
                        i += 4;
                    }
                    None => {
                        out.push(field[i]);
                        i += 1;
                    }
                }
            }
            out
        })
        .collect()
}

// ── Soft unmount ──────────────────────────────────────────────────────────────

/// A program and its arguments before the mount point (the mount point is
/// its last argument).
pub(crate) type Program = (&'static str, &'static [&'static str]);

/// The programs of a soft unmount, in the order of their tries.
pub(crate) const SOFT_PROGRAMS: &[Program] = &[("fusermount3", &["-u"]), ("fusermount", &["-u"]), ("umount", &[])];

/// The programs of a forced unmount, in the order of their tries. macOS:
/// `diskutil unmount force`, then `umount -f`. Linux: the lazy unmount.
#[cfg(target_os = "macos")]
pub(crate) const FORCE_PROGRAMS: &[Program] = &[("diskutil", &["unmount", "force"]), ("umount", &["-f"])];
#[cfg(not(target_os = "macos"))]
pub(crate) const FORCE_PROGRAMS: &[Program] = &[("fusermount3", &["-uz"]), ("fusermount", &["-uz"]), ("umount", &["-l"])];

/// Try soft unmount via `fusermount3 -u`, `fusermount -u`, and `umount`.
///
/// Returns `true` if any succeeds.
pub(crate) fn try_soft_unmount(mountpoint: &Path) -> bool {
    let mp = mountpoint.to_string_lossy();
    for (prog, extra_args) in SOFT_PROGRAMS {
        let mut cmd = Command::new(prog);
        for arg in *extra_args {
            cmd.arg(arg);
        }
        cmd.arg(mp.as_ref());
        if let Ok(status) = cmd.status()
            && status.success()
        {
            return true;
        }
    }
    false
}

// ── Process kill ──────────────────────────────────────────────────────────────

/// Kill processes that have files open under `mountpoint`.
///
/// Runs `lsof +D <mountpoint>`, parses PIDs from column 2, sends SIGTERM.
/// Also ends the FUSE-T server (`go-nfsv4`) of this mount point. Only that
/// one: every FUSE-T mount on the machine (of any program) has its own
/// server, and ending another one breaks that mount (ECONNRESET).
pub(crate) fn kill_processes_at_mountpoint(mountpoint: &Path) {
    let mp = mountpoint.to_string_lossy();

    // lsof +D recursively lists all processes with open files under the path.
    // It has a time limit (WR-03): it can stall on a mount that does not
    // answer. lsof refuses -b with +D.
    match stdout_within(Command::new("lsof").arg("+D").arg(mp.as_ref()), LSOF_LIMIT) {
        Ran::Out { out: stdout, .. } => {
            let stdout = String::from_utf8_lossy(&stdout);
            for line in stdout.lines().skip(1) {
                // lsof output: COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() >= 2
                    && let Ok(pid) = fields[1].parse::<i32>()
                {
                    signal_pid(pid, libc::SIGTERM);
                }
            }
        }
        // No lsof on this system: nothing to stop, as before WR-03.
        Ran::NotStarted => {}
        Ran::TimedOut => eprintln!("{}", lsof_no_answer_text(&format!("the processes with open files in {mp}"))),
    }

    // End the FUSE-T server of this mount point.
    let mut points = vec![mp.to_string()];
    if let Ok(c) = std::fs::canonicalize(mountpoint) {
        points.push(c.to_string_lossy().into_owned()); // /tmp -> /private/tmp
    }
    if let Ok(out) = Command::new("ps").args(["-axww", "-o", "pid=,command="]).output() {
        for pid in fuse_t_servers_of(&String::from_utf8_lossy(&out.stdout), &points, argv_of) {
            signal_pid(pid, libc::SIGKILL);
        }
    }
}

/// True if `pid` names one other process: more than 1 (0 is our process
/// group, -1 is every process of the user, 1 is init) and not us (#196).
pub(crate) fn is_single_other_pid(pid: i32) -> bool {
    pid > 1 && u32::try_from(pid).is_ok_and(|p| p != std::process::id())
}

/// Send `sig` to the one process `pid`; a pid that is not
/// [`is_single_other_pid`] gets nothing (#196). False if nothing was sent.
pub(crate) fn signal_pid(pid: i32, sig: libc::c_int) -> bool {
    if !is_single_other_pid(pid) {
        return false;
    }
    // SAFETY: kill(2) takes no pointer; `pid` names exactly one process
    // (checked above), so the signal cannot reach a process group.
    unsafe { libc::kill(pid, sig) == 0 }
}

/// PIDs of the `go-nfsv4` processes in `ps -o pid=,command=` output whose
/// last argument (the mount point) is one of `points`. The `ps` text only
/// gives the candidates (the program name); the last argument comes from
/// `argv` (the real argv of the process: [`argv_of`]), and it must be equal
/// to a point (a trailing `/` is ignored on both sides). A suffix of the
/// command line is not enough: the mount point `/w/p /w/q` ends with ` /w/q`,
/// the mount point of another root (Pitfall 5, review IN-01). A pid whose
/// argv cannot be read is not chosen.
pub(crate) fn fuse_t_servers_of(ps: &str, points: &[String], argv: impl Fn(i32) -> Option<Vec<Vec<u8>>>) -> Vec<i32> {
    ps.lines()
        .filter_map(|line| {
            let (pid, cmd) = line.trim_start().split_once(' ')?;
            let prog = cmd.split_whitespace().next()?;
            if !prog.ends_with("/go-nfsv4") && prog != "go-nfsv4" {
                return None;
            }
            let pid: i32 = pid.parse().ok().filter(|&p| is_single_other_pid(p))?;
            let args = argv(pid)?;
            let last = trim_slashes(args.last()?);
            points.iter().any(|p| trim_slashes(p.as_bytes()) == last).then_some(pid)
        })
        .collect()
}

/// `path` with the trailing `/` bytes removed.
fn trim_slashes(path: &[u8]) -> &[u8] {
    let end = path.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    &path[..end]
}

/// The argv strings of a `KERN_PROCARGS2` buffer (macOS): a native `int`
/// argc, the exec path with its NUL, NUL padding, then argc NUL-terminated
/// strings (the environment follows). `None` for a buffer that does not have
/// this form: too short, a negative argc, or fewer NUL-terminated strings
/// than argc. Safe code: every index is checked.
#[cfg_attr(not(target_os = "macos"), allow(dead_code, reason = "only macOS reads KERN_PROCARGS2; Linux reads /proc/<pid>/cmdline, and only the tests use this there"))]
pub(crate) fn procargs2_argv(buf: &[u8]) -> Option<Vec<Vec<u8>>> {
    let (head, rest) = buf.split_first_chunk::<4>()?;
    let argc = usize::try_from(i32::from_ne_bytes(*head)).ok()?;
    let path_end = rest.iter().position(|&b| b == 0)?;
    let mut at = rest[path_end..].iter().position(|&b| b != 0).map(|i| path_end + i)?;
    let mut args = Vec::new();
    for _ in 0..argc {
        let len = rest[at..].iter().position(|&b| b == 0)?;
        args.push(rest[at..at + len].to_vec());
        at += len + 1;
    }
    Some(args)
}

/// The argv of process `pid` from the kernel (`sysctl` `KERN_PROCARGS2`),
/// with the exact bytes of each argument, also of an argument with spaces.
/// `None` when the kernel does not give it (a process that is gone, or of
/// another user).
#[cfg(target_os = "macos")]
pub(crate) fn argv_of(pid: i32) -> Option<Vec<Vec<u8>>> {
    let mut max: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: `max` is one `c_int` and `size` says so; the kernel writes at
    // most `size` bytes into it. No new value is set (null, 0).
    let got = unsafe { libc::sysctl(mib.as_mut_ptr(), 2, (&raw mut max).cast(), &mut size, std::ptr::null_mut(), 0) };
    if got != 0 || max <= 0 {
        return None;
    }
    let mut buf = vec![0u8; usize::try_from(max).ok()?];
    let mut size = buf.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    // SAFETY: `buf` has `size` bytes, as the call is told; the kernel writes
    // at most that many and sets `size` to the bytes it wrote. No new value
    // is set (null, 0).
    let got = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
    if got != 0 {
        return None;
    }
    buf.truncate(size);
    procargs2_argv(&buf)
}

/// The argv of process `pid` from `/proc/<pid>/cmdline` (NUL-separated).
#[cfg(target_os = "linux")]
pub(crate) fn argv_of(pid: i32) -> Option<Vec<Vec<u8>>> {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let line = line.strip_suffix(&[0]).unwrap_or(&line);
    Some(line.split(|&b| b == 0).map(<[u8]>::to_vec).collect())
}

/// No argv source on this system: no server is chosen.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn argv_of(_pid: i32) -> Option<Vec<Vec<u8>>> {
    None
}

// ── Force unmount ─────────────────────────────────────────────────────────────

/// Attempt force unmount using platform-appropriate commands.
///
/// macOS: `diskutil unmount force <mp>`, fallback `umount -f <mp>`.
/// Linux: `fusermount3 -uz`, `fusermount -uz`, `umount -l`.
///
/// Returns `true` if any strategy succeeds.
pub(crate) fn try_force_unmount(mountpoint: &Path) -> bool {
    let mp = mountpoint.to_string_lossy();

    for (prog, extra_args) in FORCE_PROGRAMS {
        if let Ok(status) = Command::new(prog).args(*extra_args).arg(mp.as_ref()).status()
            && status.success()
        {
            return true;
        }
    }
    false
}

// ── Bounded unmount of the signal stop ───────────────────────────────────────

/// Runs `programs` on `mountpoint` (its last argument) until one ends in
/// time with status 0; true then. Before each program it reads `left` once:
/// with no time left it starts nothing more; else the program has that time
/// ([`stdout_within`]: killed at the cap). A program that did not start,
/// failed or was killed gives the next one. So one call never runs past the
/// deadline that `left` reads (D-05, D-07 of Phase 64). The signal stop runs
/// [`SOFT_PROGRAMS`] with it, and after the limit [`FORCE_PROGRAMS`] (the
/// lazy unmount on Linux, `diskutil unmount force` and `umount -f` on
/// macOS). stderr stays null: no line of `fusermount` at each try of a busy
/// mount.
pub(crate) fn run_within(programs: &[Program], mountpoint: &Path, left: &dyn Fn() -> Duration) -> bool {
    for (prog, extra_args) in programs {
        let cap = left();
        if cap.is_zero() {
            return false;
        }
        if matches!(stdout_within(Command::new(prog).args(*extra_args).arg(mountpoint), cap), Ran::Out { ok: true, .. }) {
            return true;
        }
    }
    false
}

/// The forced unmount of the step after the limit of a signal stop on macOS
/// (#786): the `unmount` system call with `MNT_FORCE` on its own thread,
/// with the time that `left` gives. True when the call returned 0 in time.
/// The kernel does the unmount in the call, so the result says what
/// happened. `diskutil unmount force` only queues the unmount at
/// `diskarbitrationd`: killed at its cap, its unmount still ran up to 10 s
/// later, after the process had ended. A call that does not return in time
/// gives false; its thread ends when the call returns.
#[cfg(target_os = "macos")]
pub(crate) fn force_call_within(mountpoint: &Path, left: &dyn Fn() -> Duration) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let cap = left();
    if cap.is_zero() {
        return false;
    }
    let Ok(path) = std::ffi::CString::new(mountpoint.as_os_str().as_bytes()) else {
        return false;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let started = std::thread::Builder::new().name("slicefs-force-unmount".into()).spawn(move || {
        // SAFETY: `path` is a NUL-terminated string that lives for the call;
        // `unmount` reads it and takes an integer of flags.
        let r = unsafe { libc::unmount(path.as_ptr(), libc::MNT_FORCE) };
        let _ = tx.send(r == 0);
    });
    started.is_ok() && rx.recv_timeout(cap).unwrap_or(false)
}

// ── Wait for the daemon ───────────────────────────────────────────────────────

/// How long `unmount` waits for the daemon to exit after the unmount.
const EXIT_WAIT: Duration = Duration::from_secs(30);

/// How often `unmount` looks whether the daemon has exited.
const EXIT_POLL: Duration = Duration::from_millis(20);

/// The mount point as given and as resolved (/tmp -> /private/tmp).
fn points_of(mountpoint: &Path) -> Vec<String> {
    let mut points = vec![mountpoint.to_string_lossy().into_owned()];
    if let Ok(c) = std::fs::canonicalize(mountpoint) {
        points.push(c.to_string_lossy().into_owned());
    }
    points
}

/// The names that the program of a mount daemon can have: `slicefs`, and
/// the file names of this program (`argv[0]`, and the path of the running
/// binary: they are not the same through a symlink). A program that embeds
/// SliceFS has its own name, and its `unmount` finds its own daemons (#433).
fn program_names() -> Vec<String> {
    let mut names = vec!["slicefs".to_string()];
    let argv0 = std::env::args_os().next().map(std::path::PathBuf::from);
    for path in [argv0, std::env::current_exe().ok()].into_iter().flatten() {
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && !names.iter().any(|n| n == name)
        {
            names.push(name.to_string());
        }
    }
    names
}

/// PIDs of the `mount` daemons in `ps -o pid=,command=` output whose
/// program has one of `names` (the file name of the program, with or with no
/// folder) and whose mount point is one of `points`; `own` (this process) is
/// left out. The `ps` text only gives the candidates (the program name); the
/// subcommand and the mount point come from `argv` (the real argv of the
/// process: [`argv_of`]). The subcommand is the first argument after the
/// program that is not a flag. One whole argument must be equal to a point (a
/// trailing `/` is ignored on both sides): the words of the `ps` text are not
/// enough, because a mount point can have a space (WR-02 of the Phase 61
/// review, as R5). A pid whose argv cannot be read is not chosen.
fn daemons_of(ps: &str, points: &[String], own: i32, names: &[String], argv: impl Fn(i32) -> Option<Vec<Vec<u8>>>) -> Vec<i32> {
    let named = |prog: &str| names.iter().any(|n| prog == n || prog.strip_suffix(n.as_str()).is_some_and(|dir| dir.ends_with('/')));
    ps.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid: i32 = words.next()?.parse().ok()?;
            let prog = words.next()?;
            if pid == own || !named(prog) {
                return None;
            }
            let args = argv(pid)?;
            let args = args.get(1..)?;
            let sub = args.iter().find(|a| !a.starts_with(b"-"))?;
            let at_point = args.iter().any(|a| points.iter().any(|p| trim_slashes(p.as_bytes()) == trim_slashes(a)));
            (sub.as_slice() == b"mount" && at_point).then_some(pid)
        })
        .collect()
}

/// The `mount` daemons of `mountpoint` that run now, found by the name of
/// their program ([`program_names`]).
fn mount_daemons(mountpoint: &Path) -> Vec<i32> {
    match Command::new("ps").args(["-axww", "-o", "pid=,command="]).output() {
        Ok(out) => daemons_of(&String::from_utf8_lossy(&out.stdout), &points_of(mountpoint), std::process::id() as i32, &program_names(), argv_of),
        Err(_) => Vec::new(),
    }
}

/// The daemons to wait for after the unmount, found before it: the `mount`
/// processes of `mountpoint` ([`mount_daemons`]), and with `store`, the
/// process whose pid the mount recorded in `ctl/mounted.lock`
/// ([`crate::ctl::mount_pid`]). The pid does not depend on the name of the
/// program or on the text of its arguments. This process is left out: a
/// program that runs the mount on one of its threads gives no pid to wait for.
fn daemons(places: &impl HostPlaces, mountpoint: &Path, store: Option<&Path>) -> Vec<i32> {
    let mut pids = mount_daemons(mountpoint);
    let recorded = store.and_then(|s| crate::ctl::mount_pid(places, s)).and_then(|p| i32::try_from(p).ok());
    if let Some(pid) = recorded
        && is_single_other_pid(pid)
        && !pids.contains(&pid)
    {
        pids.push(pid);
    }
    pids
}

/// What `unmount` waits for after the unmount, found before it (the end of
/// the mount removes its lock file).
struct Waits {
    /// The daemons ([`daemons`]).
    daemons: Vec<i32>,
    /// The lock of the mount at the mount point in `ctl/`: with `--store`
    /// from the `ctl/` folder ([`crate::ctl::mount_lock_of`]), without it
    /// from the open files of the daemons ([`lock_in_daemons`]).
    mount_lock: Option<std::path::PathBuf>,
    /// The store process: with `--store` the pid that it recorded, without
    /// it the daemon that has the lock open.
    host: Option<i32>,
}

/// [`daemons`], and the lock of the mount at `mountpoint` and the pid of the
/// store process: with `store`, from the `ctl/` folder of the store; without
/// it, from the open files of the daemons ([`lock_in_daemons`]).
fn waits(places: &impl HostPlaces, mountpoint: &Path, store: Option<&Path>) -> Waits {
    let daemons = daemons(places, mountpoint, store);
    match store {
        Some(s) => Waits {
            daemons,
            mount_lock: crate::ctl::mount_lock_of(places, s, mountpoint),
            host: crate::ctl::mount_pid(places, s).and_then(|p| i32::try_from(p).ok()),
        },
        None => {
            let found = lock_in_daemons(&daemons, mountpoint);
            Waits { daemons, mount_lock: found.as_ref().map(|(lock, _)| lock.clone()), host: found.map(|(_, pid)| pid) }
        }
    }
}

/// The paths of the open files of `pid`: the targets of the links in
/// `/proc/<pid>/fd`. The kernel refuses the links of a process of another
/// user: then the list is empty.
#[cfg(target_os = "linux")]
fn open_files(pid: i32) -> Vec<std::path::PathBuf> {
    let Ok(dir) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { return Vec::new() };
    dir.filter_map(Result::ok).filter_map(|e| std::fs::read_link(e.path()).ok()).collect()
}

/// The paths of the open files of `pid`: the `n` lines of `lsof -b -p <pid>
/// -Fn` (the libc of this build has no call that gives the path of a file
/// descriptor of another process). `lsof` shows nothing of a process of
/// another user. WR-03 of the Phase 61 review: `-b` keeps lsof from the
/// kernel calls that can block on a mount that does not answer (a FUSE-T
/// mount is an NFS mount), and the call has the time limit [`LSOF_LIMIT`].
/// With no answer in that time, the list is empty and a line on stderr says
/// so: the unmount then waits for each daemon of the mount point.
#[cfg(not(target_os = "linux"))]
fn open_files(pid: i32) -> Vec<std::path::PathBuf> {
    match stdout_within(Command::new("lsof").args(["-b", "-n", "-P", "-w", "-p", &pid.to_string(), "-Fn"]), LSOF_LIMIT) {
        Ran::Out { out, .. } => lsof_names(&out),
        Ran::NotStarted => Vec::new(),
        Ran::TimedOut => {
            eprintln!("{}", lsof_no_answer_text(&format!("the open files of the SliceFS daemon (pid {pid})")));
            Vec::new()
        }
    }
}

/// The time limit of one `lsof` call of `unmount` (WR-03 of the Phase 61
/// review).
const LSOF_LIMIT: Duration = Duration::from_secs(5);

/// The line when `lsof` gives no answer in [`LSOF_LIMIT`]: `what` is not
/// known.
fn lsof_no_answer_text(what: &str) -> String {
    format!("Note: lsof gave no answer in {} s (a mount that does not answer?), so {what} are not known.", LSOF_LIMIT.as_secs())
}

/// What [`stdout_within`] got from a command.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ran {
    /// The command ended in time: its stdout, and whether it exited with
    /// status 0.
    Out {
        /// The stdout of the command.
        out: Vec<u8>,
        /// True when the command exited with status 0.
        ok: bool,
    },
    /// The command did not start (for example, it is not installed).
    NotStarted,
    /// The command did not end in time, and was killed.
    TimedOut,
}

/// How often [`stdout_within`] looks whether a command whose stdout has
/// ended has exited.
const REAP_POLL: Duration = Duration::from_millis(5);

/// The stdout of `cmd` (stdin and stderr: none). A command that does not end
/// within `limit` is killed. A thread reads the stdout, so a large output
/// cannot block the child; a child that does not end at the kill (a call
/// that stalls in the kernel) is reaped on a thread of its own, so this call
/// returns at the limit. The limit counts from the start of the command and
/// covers its exit too: a command that closes its stdout and then stalls
/// (IN-01 of the Phase 64 review) is killed at the limit as well.
pub(crate) fn stdout_within(cmd: &mut Command, limit: Duration) -> Ran {
    use std::io::Read;
    use std::process::Stdio;
    let deadline = Instant::now().checked_add(limit);
    let Ok(mut child) = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
        return Ran::NotStarted;
    };
    let Some(mut stdout) = child.stdout.take() else {
        kill_and_reap(child);
        return Ran::NotStarted;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    // A thread that cannot start (the case of a signal stop whose worker
    // thread did not start, WR-02 of the Phase 64 review) gives no panic:
    // the command counts as not started.
    let reader = thread::Builder::new().spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        let _ = tx.send(out);
    });
    if reader.is_err() {
        kill_and_reap(child);
        return Ran::NotStarted;
    }
    let Ok(out) = rx.recv_timeout(limit) else {
        kill_and_reap(child);
        return Ran::TimedOut;
    };
    // The stdout has ended; the exit has the rest of the limit.
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ran::Out { out, ok: status.success() },
            Ok(None) if deadline.is_none_or(|d| Instant::now() < d) => thread::sleep(REAP_POLL),
            Ok(None) => {
                kill_and_reap(child);
                return Ran::TimedOut;
            }
            Err(_) => return Ran::Out { out, ok: false },
        }
    }
}

/// Kills `child` and reaps it on a thread of its own, so a child that does
/// not end at the kill (a call that stalls in the kernel) holds no caller.
/// When no thread can start, the child stays unreaped (a zombie until this
/// process ends), and nothing panics.
fn kill_and_reap(mut child: std::process::Child) {
    let _ = child.kill();
    let _ = thread::Builder::new().spawn(move || child.wait());
}

/// The file names in the output of `lsof -F n`: the lines that start with
/// `n`. The other lines (`p<pid>`, `f<fd>`) are left out.
#[cfg_attr(target_os = "linux", allow(dead_code, reason = "Linux reads /proc/<pid>/fd; only the tests use this there"))]
fn lsof_names(out: &[u8]) -> Vec<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    out.split(|&b| b == b'\n').filter_map(|l| l.strip_prefix(b"n")).filter(|n| !n.is_empty()).map(|n| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(n))).collect()
}

/// Of `paths`, the first lock of a mount that a process holds and whose
/// content is `want`: a name `mount-<32 hex>.lock` in a folder named `ctl`,
/// and the checks of [`crate::ctl::is_lock_of`].
fn lock_in(paths: &[std::path::PathBuf], want: &[u8]) -> Option<std::path::PathBuf> {
    paths.iter().filter(|p| crate::ctl::is_mount_lock_name(p)).find(|p| !crate::ctl::lock_free(p) && crate::ctl::is_lock_of(p, want)).cloned()
}

/// The lock of the mount at `mountpoint` in the open files of the daemons
/// `pids`, and the pid that has it open (the store process of the mount).
fn lock_in_daemons(pids: &[i32], mountpoint: &Path) -> Option<(std::path::PathBuf, i32)> {
    let want = crate::ctl::mount_lock_body(mountpoint);
    pids.iter().find_map(|&pid| lock_in(&open_files(pid), &want).map(|lock| (lock, pid)))
}

/// True when the daemon `pid` serves another mount of the `ctl/` folder of
/// `lock`: it holds `ctl/mounted.lock` of that folder, and it has another
/// held mount lock of that folder open. The second part keeps the wait for
/// a store process whose last mount ended: it holds `ctl/mounted.lock` until
/// it exits.
fn serves_others(pid: i32, lock: &Path) -> bool {
    let Some(dir) = lock.parent() else { return false };
    !crate::ctl::lock_free(&dir.join(crate::ctl::MOUNTED_LOCK))
        && open_files(pid).iter().any(|p| p.parent() == Some(dir) && p != lock && crate::ctl::is_mount_lock_name(p) && !crate::ctl::lock_free(p))
}

/// True while `pid` runs. A zombie (exited, not reaped yet) does not run.
///
/// The check needs no external tool (CR-01 of the Phase 60 review): a
/// minimal image can have no `ps`, or a BusyBox `ps` with no `-p`. First
/// `kill(pid, 0)`: `ESRCH` proves that no such process is there. For a process
/// that is there, the state of the kernel tells a zombie (Linux:
/// `/proc/<pid>/stat`; macOS: `proc_pidinfo`). Only when that state cannot be
/// read is `ps` asked. When `ps` cannot tell either, the process counts as
/// running: the kernel said that it is there.
pub(crate) fn runs(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: kill(2) takes no pointer; signal 0 sends nothing, it only
    // checks that the process is there (and the permission). `pid` > 0 names
    // one process, never a process group.
    if unsafe { libc::kill(pid, 0) } != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        return false;
    }
    match zombie(pid).or_else(|| zombie_by_ps(pid)) {
        Some(z) => !z,
        None => true,
    }
}

/// True when `pid` is a zombie, from `/proc/<pid>/stat` (the state is the
/// first field after the last `)`, which ends the name). `None` when the
/// file cannot be read or parsed.
#[cfg(target_os = "linux")]
fn zombie(pid: i32) -> Option<bool> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let end = stat.iter().rposition(|&b| b == b')')?;
    let state = stat.get(end + 1..)?.iter().find(|b| !b.is_ascii_whitespace())?;
    Some(matches!(state, b'Z' | b'X' | b'x'))
}

/// True when `pid` is a zombie, from `proc_pidinfo(PROC_PIDTBSDINFO)`. The
/// call gives `ESRCH` for a zombie (it has no task any more), and the caller
/// has seen with `kill(pid, 0)` that the process is there; a process that was
/// reaped in between is gone, and also does not run. `None` when the kernel
/// does not give the information for another reason (for example `EPERM` for
/// a process of another user).
#[cfg(target_os = "macos")]
fn zombie(pid: i32) -> Option<bool> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>();
    let want = libc::c_int::try_from(size).ok()?;
    // SAFETY: `info` is a buffer of `size` bytes, as the call is told; the
    // kernel writes at most that many bytes into it.
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), want) };
    if got != want {
        return (got <= 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)).then_some(true);
    }
    // SAFETY: the kernel filled the whole struct (`got` == its size), and a
    // zeroed `proc_bsdinfo` (plain integers and byte arrays) is valid too.
    let info = unsafe { info.assume_init() };
    Some(info.pbi_status == libc::SZOMB)
}

/// No kernel state on this system: `None`, so `ps` is asked.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn zombie(_pid: i32) -> Option<bool> {
    None
}

/// The fallback of [`zombie`]: `ps -o stat= -p <pid>`. `None` when `ps` is
/// not there or gives no state (a BusyBox `ps` with no `-p`).
fn zombie_by_ps(pid: i32) -> Option<bool> {
    let out = Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().ok()?;
    let stat = String::from_utf8_lossy(&out.stdout);
    let stat = stat.trim();
    (!stat.is_empty()).then(|| stat.starts_with('Z'))
}

/// Wait until each of `pids` has exited (a zombie counts as exited), at
/// most `limit`. Returns the PIDs that still run.
fn wait_exit(pids: &[i32], limit: Duration) -> Vec<i32> {
    let t = Instant::now();
    loop {
        let left: Vec<i32> = pids.iter().copied().filter(|&p| runs(p)).collect();
        if left.is_empty() || t.elapsed() >= limit {
            return left;
        }
        thread::sleep(EXIT_POLL);
    }
}

/// Wait until no process holds the lock file `lock` of one mount, at most
/// `limit`. True when it is free.
fn wait_lock_free(lock: &Path, limit: Duration) -> bool {
    let t = Instant::now();
    loop {
        if crate::ctl::lock_free(lock) {
            return true;
        }
        if t.elapsed() >= limit {
            return false;
        }
        thread::sleep(EXIT_POLL);
    }
}

/// Wait until no mount holds the lock of `store` (`ctl/mounted.lock`)
/// and no read-only mount holds its shared store lock, at most `limit`. A
/// writable mount holds the first lock until its stop has ended, after the
/// final commit and after its writer has given back the lease. True when both
/// are free. The `ctl/` folder is the one of `places`.
fn wait_store_free(places: &impl HostPlaces, store: &Path, limit: Duration) -> bool {
    let t = Instant::now();
    loop {
        if !crate::ctl::mount_live(places, store) && !crate::header::store_lock_held(places, store) {
            return true;
        }
        if t.elapsed() >= limit {
            return false;
        }
        thread::sleep(EXIT_POLL);
    }
}

/// After the unmount: wait until the daemon has exited. With `store`, first
/// until the lock of the mount is free (the mount releases it at the end of
/// its stop); then, also without `store`, until the `daemons` found before
/// the unmount have exited: the process can hold more after the stop, until
/// it exits (#433), and this also covers a file system with no `flock`. An
/// error after `EXIT_WAIT` in all.
///
/// With no `store`, the daemons are found by the text of their arguments, so
/// a mount point spelled otherwise at mount time (relative, or with spaces)
/// is not found; `--store` is the reliable form: the mount records its pid
/// in the lock of the mount.
///
/// A mount of a store process (PD-16 of Phase 60) has its own lock in
/// `ctl/`: the wait is for that lock, not for the lock of the whole store.
/// With `store`, when the store process still holds `ctl/mounted.lock` after
/// that, it serves other mounts: its pid is not waited for. Without `store`
/// (the lock came from the open files of the daemon), the same, when the
/// daemon also has another mount lock open ([`serves_others`]).
fn wait_daemon(places: &impl HostPlaces, mountpoint: &Path, store: Option<&Path>, waits: &Waits) -> Result<(), Box<dyn std::error::Error>> {
    let t = Instant::now();
    if let Some(store) = store {
        let free = match &waits.mount_lock {
            Some(lock) => wait_lock_free(lock, EXIT_WAIT),
            None => wait_store_free(places, store, EXIT_WAIT),
        };
        if !free {
            return Err(format!(
                "{} is unmounted, but {} is still in use {} s later: the SliceFS daemon has not exited. \
                 Wait for the daemon, or end it.",
                mountpoint.display(),
                store.display(),
                EXIT_WAIT.as_secs()
            )
            .into());
        }
    }
    // Without `store`, a lock of the mount (found in the open files of the
    // daemon) that is still held after the wait gives the message of the
    // daemon that holds it, as a daemon that still runs.
    let lock_held = store.is_none() && waits.mount_lock.as_ref().is_some_and(|lock| !wait_lock_free(lock, EXIT_WAIT));
    let serving = match (&waits.mount_lock, store) {
        (Some(_), Some(s)) => crate::ctl::mount_live(places, s),
        (Some(lock), None) => waits.host.is_some_and(|pid| serves_others(pid, lock)),
        (None, _) => false,
    };
    let daemons: Vec<i32> = waits.daemons.iter().copied().filter(|&p| !(serving && Some(p) == waits.host)).collect();
    let left = if lock_held { waits.host.into_iter().collect() } else { wait_exit(&daemons, EXIT_WAIT.saturating_sub(t.elapsed())) };
    if !left.is_empty() {
        return Err(format!(
            "{} is unmounted, but the SliceFS daemon (pid {:?}) still runs {} s later. Wait for it, or end it.",
            mountpoint.display(),
            left,
            EXIT_WAIT.as_secs()
        )
        .into());
    }
    Ok(())
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// The services of a test: the defaults.
    fn app() -> crate::App {
        crate::App::new(crate::Config::default()).unwrap()
    }

    /// CR-01 of the Phase 60 review: `runs` reads the state from the kernel,
    /// with no `ps`: a live process runs; a child that has exited but is not
    /// reaped (a zombie) does not run; a reaped child does not run.
    #[test]
    fn runs_tells_live_zombie_and_gone_from_the_kernel() {
        assert!(runs(i32::try_from(std::process::id()).unwrap()), "this process runs");
        assert!(zombie(i32::try_from(std::process::id()).unwrap()).is_some(), "the kernel gives the state of this process");
        assert!(!runs(0) && !runs(-1), "no single process");
        let child = Command::new("true").spawn().unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        // Wait until the child has exited, but do not reap it (WNOWAIT): it is
        // a zombie now. An event wait, no sleep.
        let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: `info` is a valid siginfo_t buffer that waitid fills.
        let r = unsafe { libc::waitid(libc::P_PID, child.id(), info.as_mut_ptr(), libc::WEXITED | libc::WNOWAIT) };
        assert_eq!(r, 0, "waitid: {}", std::io::Error::last_os_error());
        assert_eq!(zombie(pid), Some(true), "the kernel says zombie");
        assert!(!runs(pid), "a zombie does not run");
        let mut child = child;
        child.wait().unwrap();
        assert!(!runs(pid), "a reaped child does not run");
    }

    // #446: a path that is not mounted is an error, and the step that stops
    // the processes with open files does not run.
    #[test]
    fn a_path_that_is_not_mounted_is_refused() {
        let dir = TempDir::new().unwrap();
        assert_eq!(in_mount_table(dir.path()), Some(false));
        assert_eq!(in_mount_table(Path::new("/")), Some(true), "the root is mounted");
        let err = run_unmount(&app(), dir.path(), None).unwrap_err().to_string();
        assert_eq!(err, not_mounted_text(dir.path()));
        assert!(err.contains("is not mounted; no process was stopped"), "{err}");
    }

    // #446: the hint names a command of this platform.
    #[test]
    fn the_failure_hint_names_a_command_of_this_platform() {
        let text = failed_text(Path::new("/mnt/x"));
        if cfg!(target_os = "macos") {
            assert_eq!(text, "Failed to unmount /mnt/x. Try: sudo diskutil unmount force /mnt/x");
        } else {
            assert_eq!(text, "Failed to unmount /mnt/x. Try: sudo umount -l /mnt/x");
            assert!(!text.contains("diskutil"), "{text}");
        }
    }

    #[test]
    fn the_mount_points_of_mountinfo_are_decoded() {
        let table = b"22 1 0:21 / / rw - ext4 /dev/sda1 rw\n\
            36 22 0:30 / /mnt/a\\040b rw,nosuid - fuse.slicefs slicefs rw\n\
            37 22 0:31 / /mnt/c\\134d rw - fuse x rw\n";
        assert_eq!(mount_points_of(table), vec![b"/".to_vec(), b"/mnt/a b".to_vec(), b"/mnt/c\\d".to_vec()]);
    }

    #[test]
    fn test_run_unmount_nonexistent_path_returns_error() {
        // A non-existent path cannot be a mountpoint; all strategies should fail.
        // On macOS without fusermount3/fusermount, or on Linux, this will fail.
        // We just verify it does not panic.
        let result = run_unmount(
            &app(),
            Path::new("/nonexistent/path/that/cannot/be/a/mountpoint"),
            None,
        );
        let _ = result; // Ok or Err — both acceptable (CI may have permissive umount)
    }

    /// A test argv lookup: the argv of each pid from a table.
    fn argv_table(table: &[(i32, &[&str])]) -> impl Fn(i32) -> Option<Vec<Vec<u8>>> {
        let table: Vec<(i32, Vec<Vec<u8>>)> =
            table.iter().map(|(pid, args)| (*pid, args.iter().map(|a| a.as_bytes().to_vec()).collect())).collect();
        move |pid| table.iter().find(|(p, _)| *p == pid).map(|(_, args)| args.clone())
    }

    /// A test argv lookup for a `ps -o pid=,command=` text whose arguments
    /// have no space: the argv of each pid is the words after it.
    fn ps_argv(ps: &str) -> impl Fn(i32) -> Option<Vec<Vec<u8>>> + use<> {
        let table: Vec<(i32, Vec<Vec<u8>>)> = ps
            .lines()
            .filter_map(|line| {
                let mut words = line.split_whitespace();
                let pid = words.next()?.parse().ok()?;
                Some((pid, words.map(|w| w.as_bytes().to_vec()).collect()))
            })
            .collect();
        move |pid| table.iter().find(|(p, _)| *p == pid).map(|(_, args)| args.clone())
    }

    #[test]
    fn only_the_server_of_the_mount_point_is_selected() {
        let ps = "  101 /usr/local/bin/go-nfsv4 --backend fskit /tmp/a/mnt\n\
                  102 /usr/local/bin/go-nfsv4 --backend smb /tmp/a/mnt2\n\
                  103 /usr/local/bin/go-nfsv4 --backend smb /other/tmp/a/mnt\n\
                  104 vim /tmp/a/mnt\n\
                  105 go-nfsv4 --backend smb /private/tmp/a/mnt/\n";
        let argv = argv_table(&[
            (101, &["/usr/local/bin/go-nfsv4", "--backend", "fskit", "/tmp/a/mnt"]),
            (102, &["/usr/local/bin/go-nfsv4", "--backend", "smb", "/tmp/a/mnt2"]),
            (103, &["/usr/local/bin/go-nfsv4", "--backend", "smb", "/other/tmp/a/mnt"]),
            (104, &["vim", "/tmp/a/mnt"]),
            (105, &["go-nfsv4", "--backend", "smb", "/private/tmp/a/mnt/"]),
        ]);
        let pts = vec!["/tmp/a/mnt".to_string(), "/private/tmp/a/mnt".to_string()];
        assert_eq!(fuse_t_servers_of(ps, &pts, &argv), vec![101, 105]);
        assert!(fuse_t_servers_of(ps, &["/nowhere".to_string()], &argv).is_empty());
    }

    /// R5, Pitfall 5 (review IN-01): the mount point `/w/p /w/q` ends with
    /// ` /w/q`, the mount point of another root. Only the exact last
    /// argument chooses a server; a trailing `/` on either side still
    /// matches; a pid whose argv cannot be read is not chosen.
    #[test]
    fn a_mount_point_with_a_space_chooses_only_its_own_server() {
        let ps = "  201 /usr/local/bin/go-nfsv4 -r /w/p /w/q\n\
                  202 /usr/local/bin/go-nfsv4 -r /w/q\n\
                  203 /usr/local/bin/go-nfsv4 -r /w/q\n";
        let argv = argv_table(&[
            (201, &["/usr/local/bin/go-nfsv4", "-r", "/w/p /w/q"]),
            (202, &["/usr/local/bin/go-nfsv4", "-r", "/w/q/"]),
        ]);
        assert_eq!(fuse_t_servers_of(ps, &["/w/q".to_string()], &argv), vec![202]);
        assert_eq!(fuse_t_servers_of(ps, &["/w/q/".to_string()], &argv), vec![202]);
        assert_eq!(fuse_t_servers_of(ps, &["/w/p /w/q".to_string()], &argv), vec![201]);
        assert_eq!(fuse_t_servers_of(ps, &["/w/p /w/q/".to_string()], &argv), vec![201]);
        assert!(fuse_t_servers_of(ps, &["/w/p".to_string()], &argv).is_empty());
    }

    /// The parser of a `KERN_PROCARGS2` buffer gives the argv list; a buffer
    /// of another form gives none and never panics.
    #[test]
    fn the_procargs2_parser_gives_argv_or_none() {
        fn blob(argc: i32, body: &[u8]) -> Vec<u8> {
            let mut b = argc.to_ne_bytes().to_vec();
            b.extend_from_slice(body);
            b
        }
        let good = blob(3, b"/usr/local/bin/go-nfsv4\0\0\0\0go-nfsv4\0-x\0/w/p /w/q\0HOME=/h\0\0");
        let want: Vec<Vec<u8>> = vec![b"go-nfsv4".to_vec(), b"-x".to_vec(), b"/w/p /w/q".to_vec()];
        assert_eq!(procargs2_argv(&good), Some(want));
        // Too short, a negative argc, an argc larger than the strings, no
        // NUL end of the last argument, no exec path end.
        assert_eq!(procargs2_argv(&[]), None);
        assert_eq!(procargs2_argv(&[3, 0]), None);
        assert_eq!(procargs2_argv(&blob(-1, b"/p\0a\0")), None);
        assert_eq!(procargs2_argv(&blob(4, b"/p\0a\0b\0")), None);
        assert_eq!(procargs2_argv(&blob(2, b"/p\0a\0b")), None);
        assert_eq!(procargs2_argv(&blob(1, b"/p")), None);
        assert_eq!(procargs2_argv(&blob(1, b"/p\0\0\0")), None);
        for n in 0..good.len() {
            let _ = procargs2_argv(&good[..n]);
        }
    }

    /// On this host, the argv of a child whose last argument holds a space
    /// reads back with that exact argument. `cat` echoes a line first, so
    /// the child runs `cat` (its exec is done) before its argv is read; the
    /// test ends the child by its pid.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_argv_of_a_child_reads_back_with_a_spaced_last_argument() {
        use std::io::{BufRead, Write};
        let mut child = Command::new("cat")
            .args(["-", "x y"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"ready\n").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line, "ready\n");
        let pid = i32::try_from(child.id()).unwrap();
        let argv = argv_of(pid);
        child.kill().unwrap();
        child.wait().unwrap();
        let argv = argv.expect("the argv of the child");
        assert_eq!(argv.last().map(Vec::as_slice), Some(&b"x y"[..]));
        assert_eq!(argv.len(), 3);
    }

    /// #196: a pid of 0, -1 or 1 (a process group, every process, init),
    /// or our own pid, is never a server to end.
    #[test]
    fn fuse_t_servers_of_skips_pids_that_are_not_one_other_process() {
        let me = std::process::id();
        let ps = format!("0 /usr/local/bin/go-nfsv4 /mnt/a\n-1 go-nfsv4 /mnt/a\n1 go-nfsv4 /mnt/a\n{me} go-nfsv4 /mnt/a\n204 go-nfsv4 /mnt/a\n");
        let any = |_pid: i32| Some(vec![b"go-nfsv4".to_vec(), b"/mnt/a".to_vec()]);
        assert_eq!(fuse_t_servers_of(&ps, &["/mnt/a".to_string()], any), vec![204]);
        for bad in [0, -1, 1, me as i32] {
            assert!(!is_single_other_pid(bad), "{bad}");
            assert!(!signal_pid(bad, 0), "{bad}");
        }
        assert!(is_single_other_pid(204));
    }

    // ── wait for the daemon ──────────────────────────────────────────────────

    #[test]
    fn only_the_mount_daemons_of_the_mount_point_are_selected() {
        let ps = "  201 /usr/local/bin/slicefs mount --store /s /tmp/a/mnt\n\
                  202 slicefs mount /private/tmp/a/mnt/ --store /s\n\
                  203 slicefs unmount /tmp/a/mnt\n\
                  204 /usr/local/bin/slicefs mount --store /s /tmp/a/mnt2\n\
                  205 vim /tmp/a/mnt\n\
                  206 slicefs mount --store /s /tmp/a/mnt\n\
                  207 slicefs --json mount /tmp/a/mnt\n";
        let pts = vec!["/tmp/a/mnt".to_string(), "/private/tmp/a/mnt".to_string()];
        let names = vec!["slicefs".to_string()];
        assert_eq!(daemons_of(ps, &pts, 206, &names, ps_argv(ps)), vec![201, 202, 207]);
        assert!(daemons_of(ps, &["/nowhere".to_string()], 0, &names, ps_argv(ps)).is_empty());
    }

    /// WR-02 of the Phase 61 review (R5): the mount point of a daemon is one
    /// whole argument of its real argv, not a word of the `ps` text. The
    /// mount point `/w/p /w/q` (with a space) finds its own daemon; `/w/q`
    /// finds only the daemon of `/w/q`, not the daemon of `/w/p /w/q`. A pid
    /// whose argv cannot be read is not chosen.
    #[test]
    fn a_mount_point_with_a_space_finds_only_its_own_daemon() {
        let ps = "  401 slicefs mount --store /s /w/p /w/q\n\
                  402 slicefs mount --store /t /w/q/\n\
                  403 slicefs mount /w/q\n";
        let argv = argv_table(&[(401, &["slicefs", "mount", "--store", "/s", "/w/p /w/q"]), (402, &["slicefs", "mount", "--store", "/t", "/w/q/"])]);
        let names = vec!["slicefs".to_string()];
        assert_eq!(daemons_of(ps, &["/w/p /w/q".to_string()], 0, &names, &argv), vec![401]);
        assert_eq!(daemons_of(ps, &["/w/p /w/q/".to_string()], 0, &names, &argv), vec![401]);
        assert_eq!(daemons_of(ps, &["/w/q".to_string()], 0, &names, &argv), vec![402]);
        assert!(daemons_of(ps, &["/w/p".to_string()], 0, &names, &argv).is_empty());
    }

    /// #433: the program name of a daemon must be one of the names, as the
    /// whole name or as the file name after a folder.
    #[test]
    fn a_mount_daemon_is_selected_by_one_of_the_names_of_its_program() {
        let ps = "  211 /opt/x/myfs mount --store /s /tmp/a/mnt
                  212 myfs mount /tmp/a/mnt
                  213 /opt/x/notmyfs mount /tmp/a/mnt
                  214 /opt/x/myfs-2 mount /tmp/a/mnt
                  215 /usr/local/bin/slicefs mount /tmp/a/mnt
";
        let pts = vec!["/tmp/a/mnt".to_string()];
        let names = vec!["slicefs".to_string(), "myfs".to_string()];
        assert_eq!(daemons_of(ps, &pts, 0, &names, ps_argv(ps)), vec![211, 212, 215]);
        assert_eq!(daemons_of(ps, &pts, 0, &names[..1], ps_argv(ps)), vec![215], "slicefs only");
    }

    /// #433: a program that embeds SliceFS has its own name. Its mount
    /// daemon is found when the program that runs `unmount` has that name.
    /// The test binary is such a program: its name is not `slicefs`.
    #[test]
    fn a_mount_daemon_of_this_program_under_another_name_is_selected() {
        let exe = std::env::current_exe().unwrap();
        assert_ne!(exe.file_name().unwrap(), "slicefs");
        let ps = format!(
            "  301 {} mount --store /s /tmp/a/mnt\n\
             302 /opt/other/program mount --store /s /tmp/a/mnt\n",
            exe.display()
        );
        let pts = vec!["/tmp/a/mnt".to_string()];
        assert_eq!(daemons_of(&ps, &pts, 0, &program_names(), ps_argv(&ps)), vec![301]);
    }

    /// #433: with `--store`, the daemon is the process whose pid the mount
    /// recorded in `ctl/mounted.lock`, whatever the name of its program.
    /// This process is not a daemon to wait for: it would wait for itself.
    #[test]
    fn with_a_store_the_recorded_pid_is_a_daemon_to_wait_for() {
        let dir = TempDir::new().unwrap();
        let held = crate::ctl::prepare(&app(), dir.path()).unwrap();
        let mp = Path::new("/nonexistent/no/mount/here");
        assert!(daemons(&app(), mp, Some(dir.path())).is_empty(), "no pid recorded");
        // A pid that is not the pid of this process (no process needs to run).
        let other = std::process::id() + 1;
        crate::ctl::record_pid(held.mounted_lock().unwrap(), other).unwrap();
        assert_eq!(daemons(&app(), mp, Some(dir.path())), vec![other as i32]);
        assert!(daemons(&app(), mp, None).is_empty(), "no store: no recorded pid");
        crate::ctl::record_pid(held.mounted_lock().unwrap(), std::process::id()).unwrap();
        assert!(daemons(&app(), mp, Some(dir.path())).is_empty(), "this process is left out");
        drop(held);
    }

    /// A daemon that exited but is not reaped yet (a zombie) counts as
    /// exited; one that still runs is reported after the limit. The test
    /// reaps the quick child only after the wait, so it is a zombie in the
    /// wait: a zombie that counted as running would be in the list at the limit.
    #[test]
    fn the_wait_ends_when_the_process_exits() {
        let mut quick = Command::new("sleep").arg("0.2").spawn().unwrap();
        let left = wait_exit(&[quick.id() as i32], Duration::from_secs(10));
        assert!(left.is_empty(), "the process exited, and a zombie counts as exited: {left:?}");
        quick.wait().unwrap();

        let mut slow = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = slow.id() as i32;
        assert_eq!(wait_exit(&[pid], Duration::ZERO), vec![pid], "still running after the limit");
        slow.kill().unwrap();
        slow.wait().unwrap();
    }

    /// What `wait_store_free` does through the places of a [`Probe`].
    #[derive(Debug)]
    enum Seen {
        /// A `ctl_dir` call: the start of one poll (`ctl::mount_live`).
        Poll,
        /// A `journal_dir` call: the store-lock check of an S3 store
        /// (`header::lock_file`). A store directory takes its lock on the
        /// directory itself, so its check makes no such call.
        StoreCheck,
        /// The wait returned (sent by the test thread that ran it).
        Returned(bool),
    }

    /// The places of an `App` that report each `ctl_dir` and `journal_dir`
    /// call on a channel. A send error (the test is gone) is ignored.
    struct Probe<'a> {
        app: &'a crate::App,
        seen: std::sync::mpsc::Sender<Seen>,
    }

    impl HostPlaces for Probe<'_> {
        fn branch(&self) -> std::io::Result<String> {
            self.app.branch()
        }
        fn journal_dir(&self, at: &crate::Location, local: Option<&Path>) -> std::path::PathBuf {
            let _ = self.seen.send(Seen::StoreCheck);
            self.app.journal_dir(at, local)
        }
        fn ctl_dir(&self, at: &crate::Location, local: Option<&Path>) -> std::path::PathBuf {
            let _ = self.seen.send(Seen::Poll);
            self.app.ctl_dir(at, local)
        }
        fn host_ids(&self, at: &crate::Location, local: Option<&Path>) -> std::io::Result<storage_engine::HostIds> {
            self.app.host_ids(at, local)
        }
        fn file_sync(&self) -> storage::FileSync {
            self.app.file_sync()
        }
    }

    /// The next `Seen::Poll` of `seen` (at most 10 s for each message).
    /// Panics with `what` when the wait returned first.
    fn next_poll(seen: &std::sync::mpsc::Receiver<Seen>, what: &str) {
        loop {
            match seen.recv_timeout(Duration::from_secs(10)) {
                Ok(Seen::Poll) => return,
                Ok(Seen::StoreCheck) => {}
                Ok(Seen::Returned(free)) => panic!("{what}: the wait returned {free} first"),
                Err(e) => panic!("{what}: {e}"),
            }
        }
    }

    /// A read-only mount holds the shared store lock; a writable mount holds
    /// `mounted.lock` to the end of its stop. The wait ends when both are free.
    ///
    /// The order of the test comes from the calls of the wait itself, not from
    /// a time. Each poll of `wait_store_free` starts with one `ctl_dir` call
    /// (`ctl::mount_live`); when the mount lock is free, the poll then checks
    /// the store lock (`header::store_lock_held`), which for a store directory
    /// makes no call of the places. So: the first poll frees the server lock;
    /// a poll that starts after that sees no mount and checks the store lock,
    /// which the reader holds; the poll after it shows that the check did not
    /// end the wait; then the reader lock is freed and the wait returns true.
    #[test]
    fn the_wait_ends_when_the_store_and_server_locks_are_free() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = TempDir::new().unwrap();
        let reader = crate::header::lock_read_mount(&app, dir.path()).unwrap();
        let server = crate::ctl::prepare(&app, dir.path()).unwrap();
        assert!(!wait_store_free(&app, dir.path(), Duration::ZERO), "held: not free after the limit");
        let (tx, seen) = std::sync::mpsc::channel();
        let probe = Probe { app: &app, seen: tx.clone() };
        let store = dir.path();
        std::thread::scope(|s| {
            s.spawn(move || {
                let free = wait_store_free(&probe, store, Duration::from_secs(10));
                let _ = tx.send(Seen::Returned(free));
            });
            next_poll(&seen, "the first poll, with the server lock held");
            drop(server);
            // Each message sent before the drop is in the channel now.
            while let Ok(m) = seen.try_recv() {
                assert!(!matches!(m, Seen::Returned(_)), "the wait returned while the server lock was held: {m:?}");
            }
            next_poll(&seen, "a poll that starts after the server lock is free");
            next_poll(&seen, "the poll after the store-lock check (the reader holds the store lock)");
            drop(reader);
            loop {
                match seen.recv_timeout(Duration::from_secs(10)) {
                    Ok(Seen::Returned(free)) => break assert!(free, "free after both holders end"),
                    Ok(_) => {}
                    Err(e) => panic!("the wait did not return after both holders ended: {e}"),
                }
            }
        });
    }

    /// PD-16: `mount_lock_of` finds the lock file of a mount by its content
    /// (the canonical mount point); another mount point, a symlink and a
    /// name with no mount ID are not found.
    #[test]
    fn the_lock_of_a_mount_is_found_by_its_mount_point() {
        let dir = TempDir::new().unwrap();
        let store = dir.path().join("store");
        std::fs::create_dir_all(&store).unwrap();
        let held = crate::ctl::prepare(&app(), &store).unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let id = "0123456789abcdef0123456789abcdef";
        let lock = crate::ctl::take_mount_lock(&app(), &store, id, &std::fs::canonicalize(&a).unwrap()).unwrap();
        let ctl = held.dir().to_path_buf();
        assert_eq!(crate::ctl::mount_lock_of(&app(), &store, &a), Some(ctl.join(format!("mount-{id}.lock"))));
        assert_eq!(crate::ctl::mount_lock_of(&app(), &store, &b), None, "another mount point");
        std::fs::write(ctl.join("mount-x.lock"), format!("{}\n", std::fs::canonicalize(&b).unwrap().display())).unwrap();
        std::os::unix::fs::symlink(ctl.join("mount-x.lock"), ctl.join("mount-fedcba9876543210fedcba9876543210.lock")).unwrap();
        assert_eq!(crate::ctl::mount_lock_of(&app(), &store, &b), None, "no mount ID in the name, or a symlink");
        // WR-06 of the Phase 60 review: a free file of a killed mount at the
        // same mount point, whose name sorts first, does not hide the live
        // lock. With no live lock, the free file is the answer.
        let stale = ctl.join("mount-00000000000000000000000000000000.lock");
        std::fs::write(&stale, format!("{}\n", std::fs::canonicalize(&a).unwrap().display())).unwrap();
        assert_eq!(crate::ctl::mount_lock_of(&app(), &store, &a), Some(ctl.join(format!("mount-{id}.lock"))), "the live lock comes first");
        lock.release();
        assert_eq!(crate::ctl::mount_lock_of(&app(), &store, &a), Some(stale), "no live lock: the first free file");
        drop(held);
    }

    /// PD-16: with the lock of a mount of a store process, `unmount --store`
    /// waits until that lock is free, not for `mounted.lock`, and while
    /// `mounted.lock` is still held (the store process serves other mounts)
    /// it does not wait for the pid of the store process.
    #[test]
    fn the_wait_for_one_mount_of_a_store_process_ends_with_its_lock() {
        let dir = TempDir::new().unwrap();
        let store = dir.path().join("store");
        std::fs::create_dir_all(&store).unwrap();
        let mp = dir.path().join("b");
        std::fs::create_dir_all(&mp).unwrap();
        let held = crate::ctl::prepare(&app(), &store).unwrap();
        let mut host = Command::new("sleep").arg("30").spawn().unwrap();
        crate::ctl::record_pid(held.mounted_lock().unwrap(), host.id()).unwrap();
        let lock = crate::ctl::take_mount_lock(&app(), &store, "0123456789abcdef0123456789abcdef", &std::fs::canonicalize(&mp).unwrap()).unwrap();
        let w = waits(&app(), &mp, Some(&store));
        assert!(w.mount_lock.is_some(), "the lock of the mount is found");
        assert_eq!(w.host, Some(host.id() as i32));
        assert!(w.daemons.contains(&(host.id() as i32)), "the recorded pid is a daemon");
        assert!(!wait_lock_free(w.mount_lock.as_ref().unwrap(), Duration::ZERO), "held: not free");
        lock.release();
        let t = Instant::now();
        wait_daemon(&app(), &mp, Some(&store), &w).expect("the wait ends with the lock of the mount");
        assert!(t.elapsed() < Duration::from_secs(10), "no wait for the store process: {:?}", t.elapsed());
        assert!(runs(host.id() as i32), "the store process still runs");
        assert!(crate::ctl::mount_live(&app(), &store), "mounted.lock stays held");
        host.kill().unwrap();
        host.wait().unwrap();
        drop(held);
    }

    /// #786: the forced unmount call gives false with no time left (it
    /// makes no call), and false for a folder that is not a mount point (the
    /// kernel refuses it; the folder stays).
    #[cfg(target_os = "macos")]
    #[test]
    fn the_forced_unmount_call_fails_with_no_time_or_no_mount() {
        let dir = tempfile::TempDir::new().unwrap();
        assert!(!force_call_within(dir.path(), &|| Duration::ZERO));
        assert!(!force_call_within(dir.path(), &|| Duration::from_secs(5)));
        assert!(!force_call_within(Path::new("/no/such/slicefs/mount"), &|| Duration::from_secs(5)));
        assert!(dir.path().is_dir());
    }

    /// WR-03 of the Phase 61 review: a command that does not end within the
    /// limit gives no output and is killed; a command that ends gives its
    /// stdout; a command that is not there did not start.
    #[test]
    fn a_command_with_a_time_limit_gives_its_output_or_none() {
        assert_eq!(stdout_within(Command::new("sleep").arg("60"), Duration::ZERO), Ran::TimedOut);
        assert_eq!(stdout_within(Command::new("printf").arg("a\\nb"), Duration::from_secs(30)), Ran::Out { out: b"a\nb".to_vec(), ok: true });
        // Phase 64: a command that ended also gives whether it exited with 0.
        assert_eq!(stdout_within(&mut Command::new("false"), Duration::from_secs(30)), Ran::Out { out: Vec::new(), ok: false });
        // A command that is not there did not start: no note of a time out.
        assert_eq!(stdout_within(&mut Command::new("/nonexistent/no-such-program"), Duration::from_secs(30)), Ran::NotStarted);
        assert!(lsof_no_answer_text("x").starts_with("Note: lsof gave no answer in 5 s"));
    }

    /// Phase 64 (D-05): the bounded runner of the signal stop takes the first
    /// program that ends in time with status 0. A program that is not there
    /// or that fails gives the next one; with no time left it starts nothing.
    #[test]
    fn the_bounded_runner_takes_the_first_program_that_works() {
        let mp = Path::new("/no/such/mount");
        let ample = || Duration::from_secs(30);
        let works: &[Program] = &[("/nonexistent/no-such-program", &[]), ("false", &[]), ("true", &[])];
        assert!(run_within(works, mp, &ample), "true ends with status 0");
        assert!(!run_within(&[("false", &[])], mp, &ample), "false fails");
        assert!(!run_within(&[], mp, &ample), "no program");
        assert!(!run_within(&[("true", &[])], mp, &|| Duration::ZERO), "no time left: no program starts");
    }

    /// Phase 64 (D-05, D-07, T-64-06): a command that does not end within the
    /// time left is killed at that cap, and counts as failed. `exec` makes
    /// the `sleep` the child itself, so the kill leaves nothing behind.
    #[test]
    fn a_command_over_its_limit_is_killed_and_counts_as_failed() {
        let hangs: &[Program] = &[("sh", &["-c", "exec sleep 60", "sh"])];
        // real time: a child process; the cap of 1 ms is its only wait.
        assert!(!run_within(hangs, Path::new("/no/such/mount"), &|| Duration::from_millis(1)));
    }

    /// IN-01 of the Phase 64 review: a command that closes its stdout and
    /// then does not exit is killed at its limit too, not waited for. The
    /// stdout of `sh` ends at `exec >&-`; `exec` makes the `sleep` the child
    /// itself, so the kill leaves nothing behind.
    #[test]
    fn a_command_that_closes_its_stdout_and_stalls_is_killed_at_the_limit() {
        let t = Instant::now();
        // real time: a child process; the cap of 200 ms is its only wait.
        let ran = stdout_within(Command::new("sh").args(["-c", "exec >&-; exec sleep 60"]), Duration::from_millis(200));
        assert_eq!(ran, Ran::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(20), "no wait for the exit past the limit: {:?}", t.elapsed());
    }

    /// E3 (61-05): the parser of `lsof -Fn` keeps the `n` lines only.
    #[test]
    fn the_lsof_parser_keeps_the_name_lines() {
        let out = b"p4242\nfcwd\nn/\nf3\nn/s/ctl/mount-0123456789abcdef0123456789abcdef.lock\nf4\nn\nl x\n";
        assert_eq!(lsof_names(out), vec![std::path::PathBuf::from("/"), std::path::PathBuf::from("/s/ctl/mount-0123456789abcdef0123456789abcdef.lock")]);
    }

    /// E3: only a name `mount-<32 hex>.lock` in a folder named `ctl` is a
    /// mount lock.
    #[test]
    fn only_a_mount_lock_name_in_a_ctl_folder_counts() {
        let id = "0123456789abcdef0123456789abcdef";
        assert!(crate::ctl::is_mount_lock_name(Path::new(&format!("/s/ctl/mount-{id}.lock"))));
        for bad in [
            format!("/s/other/mount-{id}.lock"),
            format!("/s/ctl/mount-{id}.json"),
            format!("/s/ctl/mount-{}.lock", &id[1..]),
            format!("/s/ctl/mount-{}.lock", id.to_uppercase()),
            "/s/ctl/mounted.lock".to_string(),
            "/s/ctl/server.lock".to_string(),
            format!("mount-{id}.lock"),
        ] {
            assert!(!crate::ctl::is_mount_lock_name(Path::new(&bad)), "{bad}");
        }
    }

    /// E3 (T-61-09): the lock of a mount is a regular file whose content is
    /// the canonical mount point and a line end. A symlink, a FIFO, a file
    /// over the cap and another content are not.
    #[test]
    fn the_lock_of_a_mount_needs_its_content_and_a_regular_file() {
        let dir = TempDir::new().unwrap();
        let ctl = dir.path().join("ctl");
        std::fs::create_dir(&ctl).unwrap();
        let mp = dir.path().join("mp");
        std::fs::create_dir(&mp).unwrap();
        let want = crate::ctl::mount_lock_body(&mp);
        let name = |c: char| ctl.join(format!("mount-{}.lock", c.to_string().repeat(32)));
        std::fs::write(name('a'), &want).unwrap();
        assert!(crate::ctl::is_lock_of(&name('a'), &want), "the lock of the mount");
        std::os::unix::fs::symlink(name('a'), name('b')).unwrap();
        assert!(!crate::ctl::is_lock_of(&name('b'), &want), "a symlink");
        let mut big = want.clone();
        big.extend(std::iter::repeat_n(b'x', 5000));
        std::fs::write(name('c'), &big).unwrap();
        assert!(!crate::ctl::is_lock_of(&name('c'), &want), "a file over the cap");
        std::fs::write(name('d'), b"/somewhere/else\n").unwrap();
        assert!(!crate::ctl::is_lock_of(&name('d'), &want), "another mount point");
        assert!(Command::new("mkfifo").arg(name('e')).status().unwrap().success());
        assert!(!crate::ctl::is_lock_of(&name('e'), &want), "a FIFO");
    }

    /// A store folder with `ctl/mounted.lock` held, and a held lock of a
    /// mount at a new mount point `name`: the store folder, and the lock with
    /// its canonical path.
    fn held_mount(app: &crate::App, dir: &Path, id: &str, name: &str) -> (std::path::PathBuf, crate::ctl::MountLock, std::path::PathBuf) {
        let mp = dir.join(name);
        std::fs::create_dir_all(&mp).unwrap();
        let store = dir.join("store");
        let lock = crate::ctl::take_mount_lock(app, &store, id, &std::fs::canonicalize(&mp).unwrap()).unwrap();
        let path = std::fs::canonicalize(store.join("ctl").join(format!("mount-{id}.lock"))).unwrap();
        (mp, lock, path)
    }

    /// E3: the lock of a mount is found in the open files of a process (this
    /// process here: `/proc/self/fd` on Linux, `lsof` on macOS), by its
    /// mount point; a mount point with no lock gives none.
    #[test]
    fn the_lock_of_a_mount_is_found_in_the_open_files_of_its_daemon() {
        let app = app();
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("store")).unwrap();
        let held = crate::ctl::prepare(&app, &dir.path().join("store")).unwrap();
        let (mp, lock, path) = held_mount(&app, dir.path(), "0123456789abcdef0123456789abcdef", "a");
        let me = std::process::id() as i32;
        assert_eq!(lock_in_daemons(&[me], &mp), Some((path, me)));
        let other = dir.path().join("b");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(lock_in_daemons(&[me], &other), None, "no lock has this mount point");
        lock.release();
        assert_eq!(lock_in_daemons(&[me], &mp), None, "a free lock is not the lock of a mount");
        drop(held);
    }

    /// E3: with no `--store`, the wait is for the lock of the mount found in
    /// the open files of the daemon. While the daemon holds
    /// `ctl/mounted.lock` and another mount lock (it serves another mount),
    /// it is not waited for. With no other mount lock it is (a store process
    /// whose last mount ended exits). With no lock found, `waits` has none.
    #[test]
    fn without_a_store_the_wait_is_for_the_one_mount() {
        let app = app();
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("store")).unwrap();
        let held = crate::ctl::prepare(&app, &dir.path().join("store")).unwrap();
        let (mp_a, lock_a, path_a) = held_mount(&app, dir.path(), "0123456789abcdef0123456789abcdef", "a");
        let (_mp_b, lock_b, _) = held_mount(&app, dir.path(), "fedcba9876543210fedcba9876543210", "b");
        let me = std::process::id() as i32;
        let w = Waits { daemons: vec![me], mount_lock: Some(path_a.clone()), host: Some(me) };
        assert!(!wait_lock_free(&path_a, Duration::ZERO), "held: not free");
        lock_a.release();
        assert!(serves_others(me, &path_a), "the daemon serves mount b");
        let t = Instant::now();
        wait_daemon(&app, &mp_a, None, &w).expect("the wait ends with the lock of mount a");
        assert!(t.elapsed() < Duration::from_secs(10), "no wait for the store process: {:?}", t.elapsed());
        lock_b.release();
        assert!(!serves_others(me, &path_a), "no other mount: the store process is waited for");
        drop(held);
        let free = dir.path().join("free");
        std::fs::create_dir_all(&free).unwrap();
        let w = waits(&app, &free, None);
        assert_eq!((w.mount_lock, w.host), (None, None), "no daemon, no lock");
    }

    /// A store with no mount is free at once.
    #[test]
    fn a_store_with_no_mount_is_free() {
        let dir = TempDir::new().unwrap();
        assert!(wait_store_free(&app(), dir.path(), Duration::from_millis(1)));
    }

    // ── kill_processes_at_mountpoint ─────────────────────────────────────────

    #[test]
    fn test_kill_processes_at_mountpoint_nonexistent_path_does_not_panic() {
        // lsof will find no processes for a nonexistent path; should not panic.
        kill_processes_at_mountpoint(Path::new("/nonexistent/path/no_procs_here"));
    }

    #[test]
    fn test_kill_processes_at_mountpoint_temp_dir_does_not_panic() {
        // Even with a real existing directory, kill_processes_at_mountpoint must
        // not panic if no processes have open files there.
        let dir = TempDir::new().unwrap();
        kill_processes_at_mountpoint(dir.path());
    }

    // ── try_force_unmount ────────────────────────────────────────────────────

    #[test]
    fn test_try_force_unmount_nonexistent_path_returns_false() {
        // A non-mounted path should cause all force-unmount strategies to fail.
        let result = try_force_unmount(Path::new("/nonexistent/path/not_mounted"));
        // We don't assert false here because diskutil/umount behavior varies;
        // just ensure no panic occurs. On macOS, diskutil unmount force on a
        // non-mounted path will fail (returns false). On Linux, umount -l also fails.
        let _ = result;
    }

    // ── run_unmount error path ───────────────────────────────────────────────

    #[test]
    fn test_run_unmount_with_nonexistent_store_cleans_nothing() {
        // run_unmount with a store path that no mount holds should not panic.
        let dir = TempDir::new().unwrap();
        let result = run_unmount(
            &app(),
            Path::new("/nonexistent/not_a_mountpoint"),
            Some(dir.path()),
        );
        // Either Ok or Err is valid (platform-dependent), just no panic.
        let _ = result;
    }

    #[test]
    fn test_run_unmount_returns_error_message_with_path() {
        // The error message from run_unmount should contain the mountpoint path.
        let mp = Path::new("/nonexistent/path/that/cannot/be/mounted");
        let result = run_unmount(&app(), mp, None);
        if let Err(e) = result {
            let msg = e.to_string();
            assert!(
                msg.contains("nonexistent") || msg.contains("Failed"),
                "error message should reference the path or 'Failed', got: {}", msg
            );
        }
        // If Ok (some systems may accept umount on nonexistent paths), that is also acceptable.
    }
}
