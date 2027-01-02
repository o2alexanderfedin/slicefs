//! The request spool of a mount (D17, LIVE-01): `root commit` asks a live
//! mount through files in `<store>/ctl/`. The other ref commands need no mount
//! (see `Op`).
//!
//! A request is one file, named by a UUIDv7:
//! 1. the client writes `<id>.req.tmp` and renames it to `<id>.req`;
//! 2. the server claims it with a rename to `<id>.running` (one server, so
//!    the rename is the claim), runs it, writes `<id>.res.tmp`, renames it
//!    to `<id>.res`, and removes `<id>.running`;
//! 3. the client reads `<id>.res` and removes it.
//!
//! The body is JSON with `schema` 1. Both sides look every [`POLL`]. No
//! reply is synced: a reply is not durable state.
//!
//! A request is a commit ([`Op::Commit`]) or, from Phase 60, a mount
//! ([`Op::Mount`]): a later `slicefs mount` of another root of the store asks
//! the store process to mount that root in its own process. Both are schema
//! 1; an older server answers a mount request with "does not parse". The
//! server answers a commit at once. A mount takes long (a branch open, a
//! replay), so the server gives its [`Responder`] to another thread, and the
//! request stays `<id>.running` until that thread answers
//! ([`Reply::Mounted`]). A `Responder` that is dropped with no answer writes
//! an error reply. A server of one mount (`start()`) refuses a mount request.
//!
//! One thread (`slicefs-ctl`) serves the requests, one at a time. The thread
//! holds an exclusive `flock` on `ctl/server.lock` for its whole life; that
//! lock is the sign of a live server. The kernel frees it when the process
//! ends, also at a crash. A client sends only when the lock is held, and on
//! each poll it probes the lock again: a free lock means that the mount ended.
//!
//! The mount also holds an exclusive `flock` on `ctl/mounted.lock` from its
//! start to the very end of its stop (after the writer gave back the lease of
//! its branch). It is host-local and it fences no writer: the engine lease does
//! that. It tells `unmount` and `stats` that a mount of this store still runs
//! on this machine, and it keeps a second store process of the store off this
//! machine (a later `slicefs mount` joins the first). It clears `mounted.lock` when
//! it takes the lock. A process that ends when its mount ends (the `slicefs
//! mount` command) then writes its pid and a line end into the file
//! ([`record_pid`]). `unmount --store` reads the pid while the lock is held
//! ([`mount_pid`]) and waits until that process exits: the process can hold
//! more than the lock until it exits (#433).
//!
//! A mount start (a writable mount, and a tag or pin mount of a writable
//! store) does these steps in this order, after the open of its branch and
//! before the flusher and the commit timer start ([`prepare`]):
//! make `ctl/` with mode 0700 (or set that mode; a `ctl/` of another user
//! refuses the mount), refuse when a live mount holds `mounted.lock` (so the
//! cleanup never touches a live server), remove every file in it except the
//! regular files `server.lock` and `mounted.lock`, then take both locks. The
//! thread starts last (`crate::store_host::StoreHost::start_server`). The cleanup comes before the locks,
//! so it never removes the request of a client that saw the lock (Pitfall 5); a
//! stale request of a crashed mount never runs. A mount of a store that this
//! release can only read writes no data, so it makes no `ctl/` and starts no
//! server (F7).
//!
//! A mount that holds `mounted.lock` also writes one record file
//! `ctl/mount-<32 hex>.json` (PD-05, [`MountRecord`]): its options as typed
//! values (numbers, flags, fixed words), with no path, no ref name and no host
//! or user name. `slicefs report` lists the records
//! ([`mount_records_by_id`]) of the mounts whose own lock is held, and a
//! record with no lock file while `mounted.lock` is held. The mount start writes the record after
//! [`prepare`] ([`write_mount_record`]); `Started::stop` removes it before it
//! frees the lock ([`remove_mount_record`]); [`prepare`] removes a stale one
//! of a crashed mount with the other files. [`serve_once`] takes only
//! `<id>.req` names, so it never reads a record.
//!
//! Each mount that a store process serves holds `ctl/mount-<id>.lock` (the ID
//! of its record) with an exclusive `flock` for its life ([`take_mount_lock`]).
//! A mount that a later `slicefs mount` asked for ends with
//! `ctl/mount-<id>.end` ([`write_mount_end`]); then the store process frees and
//! removes the lock file, and the waiting client ([`join`]) reads `.end` and
//! removes it. The cleanup of [`prepare`] keeps a `mount-<id>.lock` that a
//! live mount holds, with its record (a mount of another process, for
//! example a read-only mount alone); a free one goes with its record and its
//! `.end`.
//!
//! On a file system with no `flock`, the server takes no lock, so no client
//! sees the server and every command runs offline (F4; see
//! `docs/user/limits.md`).
//!
//! The spool never uses inotify or a socket: a socket transport is #87.

use std::error::Error;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use metadata::names::RefId;
use serde::{Deserialize, Serialize};
use crate::{Hashers, HostPlaces, StoreOpener};

use crate::commit_timer;
use crate::filesystem::SliceFsFilesystem;
use crate::header::{self, Want};

/// The spool folder in the store.
pub(crate) const CTL_DIR: &str = "ctl";
/// The lock file of the server, in [`CTL_DIR`].
pub(crate) const SERVER_LOCK: &str = "server.lock";
/// The lock file of a running mount, in [`CTL_DIR`]: held to the end of its stop.
pub(crate) const MOUNTED_LOCK: &str = "mounted.lock";
/// How often the server and the client look for a file.
pub(crate) const POLL: Duration = Duration::from_millis(200);
/// The largest request body that the server reads.
pub(crate) const MAX_BODY: u64 = 1 << 20;
/// The version of the request and reply JSON.
pub(crate) const SCHEMA: u32 = 1;

/// How long the server tries to take its lock: a client probe holds it
/// shared for a moment.
const LOCK_RETRY: Duration = Duration::from_millis(250);
const LOCK_STEP: Duration = Duration::from_millis(10);

/// One request.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub schema: u32,
    /// The ID of the file name.
    pub id: String,
    pub op: Op,
}

/// What a request asks for. A ref command (`root create`, `clone`, `delete`,
/// `pin add`, `pin rm`, `list`) needs no mount: it is one swap of the engine
/// names, so it runs in the client, also beside a mount. Only a commit needs
/// the mount, which holds the writer of its branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Op {
    /// `root commit` (ROOT-06): commit the ref that `sel` names (`None`: the
    /// mounted branch) with `message`; with `snapshot`, a tag named `name` at
    /// the commit, in the same request.
    Commit { sel: Option<String>, message: Option<String>, snapshot: bool, name: Option<String> },
    /// A later `slicefs mount` of another root of the store (D2 of Phase 60):
    /// the store process mounts `root` at `mountpoint` (canonical) in its own
    /// process. `client_pid` is the process of the later `mount`, which waits
    /// until its mount ends. The answer comes when the mount is made
    /// ([`Reply::Mounted`]), through a [`Responder`] that the store process
    /// keeps until then. `store_options`: the values of the whole store that
    /// the later mount was given (D3; the store process refuses a value that
    /// is not its own). `mnt_ns`: the mount namespace of the client
    /// (`/proc/self/ns/mnt` on Linux), which must be the one of the store
    /// process.
    Mount {
        mountpoint: PathBuf,
        root: MountRoot,
        client_pid: u32,
        #[serde(default)]
        store_options: Vec<StoreOption>,
        #[serde(default)]
        mnt_ns: Option<String>,
    },
    /// `slicefs stats` (EVID-01): read the busy-source counters of the store
    /// process. No gate and no change of the file system; the answer is
    /// [`Reply::Stats`]. Wire form: `"op":"stats"`; the schema stays 1 (an
    /// older store process answers that the request does not parse).
    Stats,
}

/// One value of the whole store in an [`Op::Mount`] (D3 of Phase 60): the
/// flag of the option (`--commit-interval`) and its canonical text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoreOption {
    pub name: String,
    pub value: String,
}

/// The options of one root in an [`Op::Mount`] (D3 of Phase 60): the ref and
/// how it opens. The options of the whole store are those of the store
/// process. A field that a request does not have takes its default, so a
/// request of a later release with fewer fields still parses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct MountRoot {
    /// `--root`: the ref, as a selector.
    pub root: Option<String>,
    /// `--commit`: the full hash of the commit of a temp mount.
    pub commit: Option<String>,
    /// `--temp`.
    pub temp: bool,
    /// `--tar`.
    pub tar: bool,
    /// `--read-only`.
    pub read_only: bool,
    /// `--follow-interval`.
    pub follow_interval_secs: Option<u64>,
    /// `--force-takeover`.
    pub force_takeover: bool,
    /// The branch (`--branch`, or the branch of the client).
    pub branch: Option<String>,
    /// `--hash`: checked against the hash of the store.
    pub hash: Option<String>,
    /// `--chunk-profile`, as the text of the command line.
    pub chunk_profile: Option<String>,
    /// `--json` of the client: the line of a removed temp ref in `.end` is
    /// one JSON line.
    pub json: bool,
}

/// The output stream of a [`Line`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stream {
    Out,
    Err,
}

/// One line that the store process gives to the client of a mount, which
/// prints it on `stream`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Line {
    pub stream: Stream,
    pub text: String,
}

/// The answer to an [`Op`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reply {
    /// The result of [`Op::Commit`]: the fields of the JSON line of `root
    /// commit` (the ref ID, the hash, a new commit object, the tag ID).
    /// `existed`: the tag of the name was there with the same tree (D-6 of
    /// Phase 49).
    Committed {
        r#ref: String,
        commit: String,
        new: bool,
        tag: Option<String>,
        #[serde(default)]
        existed: bool,
    },
    /// The result of [`Op::Mount`]: the ID of the mount (32 hex, the ID of
    /// its files in `ctl/`) and the lines of its start.
    Mounted { mount_id: String, lines: Vec<Line> },
    /// The result of [`Op::Stats`]: the live counters of the store process.
    Stats { live: crate::stats::LiveStats },
}

/// The result of a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Ok(Reply),
    Error(String),
    /// The request gave up on a busy store (`MetaError::Busy`): the text of
    /// the server, which names the stall limit. The client gives an error
    /// with `MetaError::Busy` as its source, so the CLI exits 75 (owner
    /// answer Q2 of Phase 71). An additive value (decision A9): the schema
    /// stays 1. An older client fails to parse it and exits 1, as it exits
    /// 1 for a busy commit.
    Busy(String),
}

/// One response.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Response {
    pub schema: u32,
    pub id: String,
    pub result: Outcome,
    /// Notes for the user (the client prints them on stderr).
    pub notes: Vec<String>,
}

// ── Server ────────────────────────────────────────────────────────────────────

/// The locks of a server that is not started yet (see [`prepare`]). A drop
/// frees them.
pub(crate) struct Prepared {
    /// The `ctl/` folder of the store on this machine.
    dir: PathBuf,
    /// `ctl/server.lock`; `None` on a file system with no `flock` (F4).
    lock: Option<header::Flock>,
    /// `ctl/mounted.lock`; `None` on a file system with no `flock`.
    mounted: Option<header::Flock>,
}

impl Prepared {
    /// The `ctl/` folder (the mount writes its record there).
    #[cfg(test)]
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// `ctl/mounted.lock`, held (`None` on a file system with no `flock`).
    #[cfg(test)]
    pub(crate) fn mounted_lock(&self) -> Option<&header::Flock> {
        self.mounted.as_ref()
    }

    /// The folder, `ctl/server.lock` and `ctl/mounted.lock` (the store
    /// process keeps them, `crate::store_host`).
    pub(crate) fn into_parts(self) -> (PathBuf, Option<header::Flock>, Option<header::Flock>) {
        (self.dir, self.lock, self.mounted)
    }
}

/// The first part of a server start: `ctl/` with mode 0700, every file in
/// it except the regular files `server.lock` and `mounted.lock` removed, then
/// the exclusive locks on both. A `ctl` that is not a directory, or that
/// belongs to another user than the user of the mount, refuses the mount (the
/// spool is private: review WR-03). The open of a lock file follows no symlink.
/// The folder is the `ctl/` folder of `places` for the store (the folder that
/// [`send`] and [`mount_live`] find); the store process serves the same one.
pub(crate) fn prepare(places: &impl HostPlaces, store: &Path) -> Result<Prepared, Box<dyn Error>> {
    let dir = ctl_dir_in(places, store)?;
    make_run_folders(places, store, &dir)?;
    // A live mount of this store on this machine: refuse before the cleanup
    // below, which would remove the requests in flight of its server.
    refuse_live_mount(&dir, store)?;
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() => {
            check_owner(store, m.uid(), euid())?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(_) => return Err(format!("{}/{CTL_DIR} is not a directory; remove it, then mount again", store.display()).into()),
        Err(e) if e.kind() == ErrorKind::NotFound => std::fs::DirBuilder::new().mode(0o700).create(&dir)?,
        Err(e) => return Err(e.into()),
    }
    let entries = std::fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
    // A mount that holds its `mount-<id>.lock` lives (a mount of another
    // process, for example a read-only mount alone): its lock, its record
    // and its ref link stay (B1 of Phase 60, R1 of Phase 61).
    let live: Vec<String> = entries
        .iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| mount_file_id(&e.file_name().to_string_lossy(), MOUNT_LOCK_SUFFIX).map(str::to_owned).filter(|_| probe_file(&e.path()).is_live()))
        .collect();
    let keep = |name: &str| [MOUNT_LOCK_SUFFIX, RECORD_SUFFIX, REF_SUFFIX].iter().any(|suffix| mount_file_id(name, suffix).is_some_and(|id| live.iter().any(|l| l == id)));
    // The `.end` of a joined mount that ended a moment ago: its client may
    // not have read it yet (it looks each `POLL`). Only an old `.end` goes
    // (WR-07 of the Phase 60 review).
    let young_end = |entry: &std::fs::DirEntry| mount_file_id(&entry.file_name().to_string_lossy(), MOUNT_END_SUFFIX).is_some() && entry.metadata().is_ok_and(|m| young(&m));
    for entry in entries {
        // `file_type` does not follow a symlink.
        let is_file = entry.file_type().is_ok_and(|t| t.is_file());
        if (entry.file_name() == SERVER_LOCK || entry.file_name() == MOUNTED_LOCK || keep(&entry.file_name().to_string_lossy()) || young_end(&entry)) && is_file {
            continue;
        }
        let path = entry.path();
        let removed = match entry.file_type() {
            Ok(t) if t.is_dir() => std::fs::remove_dir_all(&path),
            _ => std::fs::remove_file(&path),
        };
        match removed {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot remove {}: {e}", path.display()).into()),
        }
    }
    let lock = take_lock(&dir, SERVER_LOCK, store)?;
    let mounted = take_lock(&dir, MOUNTED_LOCK, store)?;
    // The pid of a mount before this one is not the pid of this mount
    // ([`record_pid`]).
    if let Some(m) = &mounted {
        m.0.set_len(0)?;
    }
    Ok(Prepared { dir, lock, mounted })
}

/// How long [`prepare`] keeps a `ctl/mount-<id>.end`: the client of the mount
/// reads it within one [`POLL`] after the end, so an older file is one that no
/// client will read (its client was killed).
const END_KEEP: Duration = Duration::from_secs(60 * 60);

/// True when the file of `meta` was changed less than [`END_KEEP`] ago, or
/// in the future (a clock that was set back).
fn young(meta: &std::fs::Metadata) -> bool {
    // wall: the age of a file from its modification time; no wait
    let now = SystemTime::now();
    meta.modified().is_ok_and(|t| now.duration_since(t).map_or(true, |age| age < END_KEEP))
}

/// Write `pid` into `ctl/mounted.lock`, which `lock` holds: the pid in
/// decimal and a line end, as the whole content of the file. Only a process
/// that ends when its mount ends records its pid: [`mount_pid`] gives it to
/// `unmount`, which then waits until that process has exited (#433). The
/// content is valid only while the lock is held; [`prepare`] clears it.
pub(crate) fn record_pid(lock: &header::Flock, pid: u32) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    // Clear first: a reader never sees a part of an old pid.
    lock.0.set_len(0)?;
    lock.0.write_all_at(format!("{pid}\n").as_bytes(), 0)
}

/// The pid that the mount of `store` recorded in `ctl/mounted.lock`
/// ([`record_pid`]), while the mount holds that lock. `None` when no mount
/// holds the lock (the content is then old), when the mount recorded no pid,
/// when the content is not complete, or when the file cannot be read. The
/// `ctl/` folder is the one of `places`.
pub(crate) fn mount_pid(places: &impl HostPlaces, store: &Path) -> Option<u32> {
    let path = ctl_dir_in(places, store).ok()?.join(MOUNTED_LOCK);
    let mut text = String::new();
    File::open(&path).ok()?.take(32).read_to_string(&mut text).ok()?;
    let pid = text.strip_suffix('\n')?.parse().ok()?;
    probe_file(&path).is_live().then_some(pid)
}

/// The `ctl/` folder of `store` on this machine, from `places`.
fn ctl_dir_in(places: &impl HostPlaces, store: &Path) -> std::io::Result<PathBuf> {
    let spec = crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?;
    Ok(places.ctl_dir(&spec.location(), None))
}

/// The places of `ctl/` of a store at a URL: the place of now
/// ([`HostPlaces::ctl_dir`]) and the place of v2.7.0 (in the journal folder
/// of `--local-dir`). `None` for a store in a folder. The two are one folder
/// when the config has no run folder.
fn url_ctl_places(places: &impl HostPlaces, store: &Path) -> std::io::Result<Option<(PathBuf, PathBuf)>> {
    let spec = crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?;
    let at = spec.location();
    if matches!(at, crate::Location::Dir(_)) {
        return Ok(None);
    }
    Ok(Some((places.ctl_dir(&at, None), places.journal_dir(&at, None).join(CTL_DIR))))
}

/// The note of a mount of a store at a URL with no run folder: `ctl/` stays
/// in its journal folder in `--local-dir`, as in v2.7.0.
pub(crate) const NO_RUN_DIR_NOTE: &str = "Note: no run folder (no key run_dir, no XDG_STATE_HOME and no HOME): the control files of this store are in its folder in --local-dir, so a mount of this store with another --local-dir starts its own store process.";

/// The read path of the place of `ctl/` of v2.7.0 (R8): before a mount of
/// a store at a URL, a live `server.lock` or `mounted.lock` in the `ctl/`
/// folder of its journal folder in `--local-dir` is a mount of an older
/// release, or of this release with no run folder (IN-04 of the Phase 61
/// review: a service with no `HOME`); it refuses this mount, which would start a second store process
/// beside it. `Ok(true)` when the config has no run folder, so `ctl/` is still
/// in that place (the caller prints [`NO_RUN_DIR_NOTE`]); `Ok(false)` else.
pub(crate) fn check_old_place(places: &impl HostPlaces, store: &Path) -> Result<bool, Box<dyn Error>> {
    let Some((now, old)) = url_ctl_places(places, store)? else {
        return Ok(false);
    };
    if now == old {
        return Ok(true);
    }
    if [SERVER_LOCK, MOUNTED_LOCK].iter().any(|name| probe_file(&old.join(name)).is_live()) {
        return Err(format!("a mount of this store with no run folder (key run_dir) or by an older SliceFS runs on this machine (its control files are in {}); unmount that mount first, then mount again", old.display()).into());
    }
    Ok(false)
}

/// Make the folders above `dir`, the `ctl/` folder of `store`, when `ctl/` is
/// in the run folder (a store at a URL, R8): the run folder and the folder
/// of the store in it, each new folder with mode 0700. Nothing for a store
/// in a folder or a `ctl/` in the journal folder (those folders are there).
fn make_run_folders(places: &impl HostPlaces, store: &Path, dir: &Path) -> Result<(), Box<dyn Error>> {
    let Some((now, old)) = url_ctl_places(places, store)? else {
        return Ok(());
    };
    let Some(parent) = dir.parent().filter(|_| now != old) else {
        return Ok(());
    };
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|e| format!("cannot make the run folder {} (the key run_dir): {e}", parent.display()).into())
}

/// Make and lock the file `name` of `dir` (the `ctl/` folder of `store`),
/// exclusive, with a short retry (a client probe holds it shared for a moment).
/// `None` on a file system with no `flock`.
fn take_lock(dir: &Path, name: &str, store: &Path) -> Result<Option<header::Flock>, Box<dyn Error>> {
    let path = dir.join(name);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let file = header::Flock(file);
    match retry_lock(&file)? {
        Some(true) => Ok(Some(file)),
        Some(false) => Err(Box::new(LiveMount(format!("{}/{CTL_DIR}/{name} is held by another process", store.display())))),
        None => Ok(None),
    }
}

/// Take the exclusive `flock` of `file`, with a short retry (a client probe
/// holds it shared for a moment): `Some(true)` taken, `Some(false)` held by
/// another process after the retry, `None` on a file system with no `flock`.
fn retry_lock(file: &header::Flock) -> std::io::Result<Option<bool>> {
    let t = Instant::now();
    loop {
        match file.0.try_lock() {
            Ok(()) => return Ok(Some(true)),
            Err(std::fs::TryLockError::WouldBlock) if t.elapsed() < LOCK_RETRY => std::thread::sleep(LOCK_STEP),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(Some(false)),
            Err(std::fs::TryLockError::Error(e)) if e.kind() == ErrorKind::Unsupported => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// The error of [`prepare`] when another process holds a lock of `ctl/`
/// (`mounted.lock` or `server.lock`): a store process of the store runs or
/// starts on this machine (PD-13 of Phase 60: the mount that lost the race
/// to be the store process joins it).
#[derive(Debug)]
pub(crate) struct LiveMount(String);

impl std::fmt::Display for LiveMount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for LiveMount {}

/// Refuse when a mount of `store` on this machine holds `mounted.lock` of
/// the `ctl/` folder `dir` ([`mount_live`]). The engine lease fences only the
/// writers of one branch, so this host-local lock is what keeps a second store
/// process of the store off this machine. [`prepare`] looks before it
/// cleans `ctl/`.
fn refuse_live_mount(dir: &Path, store: &Path) -> Result<(), Box<dyn Error>> {
    if probe_file(&dir.join(MOUNTED_LOCK)).is_live() {
        return Err(Box::new(LiveMount(format!("{}/{CTL_DIR}/{MOUNTED_LOCK} is held by another process: another mount of this store runs on this machine", store.display()))));
    }
    Ok(())
}

/// Refuse a `ctl` folder of `store` whose owner `owner` is not `euid`, the
/// user of the mount: another user could read and write the spool.
fn check_owner(store: &Path, owner: u32, euid: u32) -> Result<(), Box<dyn Error>> {
    if owner == euid {
        return Ok(());
    }
    Err(format!("{}/{CTL_DIR} belongs to another user (uid {owner}); remove it, then mount again", store.display()).into())
}

/// The effective user ID of the process.
pub(crate) fn euid() -> u32 {
    // SAFETY: `geteuid` takes no argument, touches no memory of the caller
    // and always succeeds (POSIX).
    unsafe { libc::geteuid() }
}

/// The error of a request on the server: the text for the client, and
/// whether the request gave up on a busy store. A busy failure goes to the
/// client as [`Outcome::Busy`], every other one as [`Outcome::Error`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failed {
    text: String,
    busy: bool,
}

impl Failed {
    /// The failure of the error `e`: its text, and busy when its chain says
    /// that the store is busy (`crate::is_busy_error`).
    pub(crate) fn of(e: &(dyn Error + 'static)) -> Failed {
        Failed { text: e.to_string(), busy: crate::is_busy_error(e) }
    }

    /// The text of this failure.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// The reply value of this failure.
    fn outcome(self) -> Outcome {
        if self.busy { Outcome::Busy(self.text) } else { Outcome::Error(self.text) }
    }
}

impl From<String> for Failed {
    /// A failure that is not busy.
    fn from(text: String) -> Failed {
        Failed { text, busy: false }
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// A commit of `root commit` that did not work: `commit failed: <error>`,
/// with the error of the commit as its source, so a busy give-up
/// (`MetaError::Busy`) stays visible to [`Failed::of`].
#[derive(Debug)]
struct CommitFailed(slicefs_traits::metadata::MetaError);

impl std::fmt::Display for CommitFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "commit failed: {}", self.0)
    }
}

impl Error for CommitFailed {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}

/// Run one request on the mount `fs` of `store`, with the services of `app`.
/// The notes go with the reply and with an error. A request that gave up on
/// a busy store gives a busy [`Failed`] (owner answer Q2 of Phase 71).
pub(crate) fn handle(app: &(impl StoreOpener + HostPlaces + Hashers), fs: &SliceFsFilesystem, store: &Path, op: Op) -> (Result<Reply, Failed>, Vec<String>) {
    match op {
        Op::Commit { sel, message, snapshot, name } => {
            let mut notes = Vec::new();
            let r = commit(app, fs, store, sel.as_deref(), message, snapshot, name.as_deref(), &mut notes);
            (r.map_err(|e| Failed::of(&*e)), notes)
        }
        // This server serves one session (a program that embeds SliceFS
        // through `start()` serves its own): it adds no mount.
        Op::Mount { .. } => (Err(no_more_mounts(store).into()), Vec::new()),
        Op::Stats => (Ok(Reply::Stats { live: crate::stats::LiveStats::of(&fs.busy_counters()) }), Vec::new()),
    }
}

/// The refusal of an [`Op::Mount`] by a server that adds no mount.
pub(crate) fn no_more_mounts(store: &Path) -> String {
    format!("this mount of {} does not add mounts", store.display())
}

/// The reply of a commit request that meets a mount after the start of its
/// shutdown (F2): the final commit of the unmount holds the writes.
pub(crate) const ENDING: &str = "the mount is ending; its final commit holds the writes; run root list after the unmount to see the commit";

/// `root commit` on the mount (ROOT-06, CONTEXT [Online commit]). A
/// refusal in steps 1 to 3 comes before any write. A refusal of the tag in
/// step 5 (a name that is taken, an engine error) comes after the commit of
/// step 4; that commit stays, and the error has no commit hash:
///
/// 1. the length of `message` and the name rules of `name`, again (the
///    server trusts no client);
/// 2. the ref: `sel`, or the mounted branch;
/// 3. the kind: a branch or a temporary branch;
/// 4. the mounted branch: with no change (no uncommitted change and no open
///    file with a write since its last stamp, research F3), its head and no
///    write; else the commit of the commit timer and the unmount on the
///    busy retry ([`commit_timer::commit_retrying`]: a busy store makes it
///    try a whole commit again while the store makes progress), which
///    returns after the sync. The commit runs in the stop rule
///    (`storage_engine::StopEnds`, Phase 73.1): after a stop signal its
///    upload waits end at their next turn, and the reply is the stop error
///    ("the commit was not made: a stop signal came while the store was
///    busy"). `shutdown` runs `stop_ctl`, which waits for this request,
///    before the final commit, so the unmount does not wait behind a slot
///    wait of this commit. Another ref: its head, no write;
/// 5. `snapshot`: the tag at the commit of step 4, in the same request
///    (research F5). The expiry pass runs before step 2, and its notes go
///    with the reply (research F10).
///
/// The request holds the head lock (`SliceFsFilesystem::hold_head`) from its
/// start to its end, so the commit of step 4 is still the head of the branch at
/// step 5, and the tag of a held reader has it.
#[allow(clippy::too_many_arguments, reason = "the services, the mount, the store and the fields of the request")]
fn commit(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    fs: &SliceFsFilesystem,
    store: &Path,
    sel: Option<&str>,
    message: Option<String>,
    snapshot: bool,
    name: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<Reply, Box<dyn Error>> {
    let head = fs.hold_head();
    // After a lost lease no commit can take the changes of the mount (see
    // `SliceFsFilesystem::refuses_changes`).
    if fs.content().is_failed() {
        return Err(crate::lease::LOST_REFUSAL.into());
    }
    crate::roots::check_commit_args(message.as_deref(), name)?;
    let message = message.filter(|m| !m.is_empty());
    let now = crate::roots::Now::read();
    let mine = metadata::names::Props::decode(&fs.meta().note()).ok().map(|p| p.id);
    let refs = crate::roots::changing_with_in(app, store, now, |note| notes.push(note.to_owned()), true)?;
    let info = match (sel, mine) {
        (Some(sel), _) => refs.resolve(sel, |_| true)?,
        (None, Some(id)) => refs.resolve(&id.to_string(), |_| true)?,
        (None, None) => return Err("the branch of this mount has no readable properties, so it has no ID; give the ref".into()),
    };
    crate::roots::committable(&info)?;
    let (commit, new) = if mine == Some(info.id) && (fs.meta().has_uncommitted_changes() || fs.has_open_writes()) {
        // The head lock is the one lock that the retry may hold in a pause
        // (D-03): it keeps the commit the head of the branch up to the tag.
        let opts = crate::handlers::RetryOpts { allow_ranks: &[chunk_store::sync::Rank::Head], ..crate::handlers::RetryOpts::default() };
        // D-15: the cut of each try hands back at once (zero): the
        // sustained-writes test ends with success in 3 of 3 runs with a gate
        // hold of 0 for each try, and `SLOT_YIELD` would block all requests
        // for up to 10 s. The retry keeps the next free slot for its next cut
        // (review WR-01, plan 71-16: `storage_engine::SlotReservation`), so
        // writers that fill the slots again cannot keep the commit busy.
        let hand_back = Some(std::time::Duration::ZERO);
        // Rule 1 of Phase 73.1: the commit runs in the stop rule, so after a
        // stop signal its upload waits end at their next turn and it gives
        // the stop error. The scope covers this call only: the request
        // thread serves other requests too.
        let committed = {
            let _stop_ends = storage_engine::StopEnds::enter();
            commit_timer::commit_retrying(fs, &fs.commit_gate(), message, &head, hand_back, opts)
        };
        match committed.map_err(CommitFailed)? {
            None => return Err(ENDING.into()),
            Some(o) => (o.commit, o.new),
        }
    } else {
        (info.commit_key(), false)
    };
    let mut existed = false;
    let tag = if snapshot {
        fs.run_request_hook();
        // The head moved with the commit: read the ref again for its reader.
        let info = refs.resolve(&info.id.to_string(), |_| true)?;
        let fresh = now.fresh()?;
        let tag = refs.tag(name, commit, &info, fresh)?;
        existed = tag.id != fresh.id();
        if existed {
            notes.push(crate::roots::existed_note(&tag));
        }
        Some(tag.id.to_string())
    } else {
        None
    };
    Ok(Reply::Committed { r#ref: info.id.to_string(), commit: commit.to_hex(), new, tag, existed })
}

/// The ID of a spool name `<id>.req`: only an ID that `RefId` parses and
/// that displays back to the same text (no other spelling, no path).
fn request_id(name: &str) -> Option<RefId> {
    let text = name.strip_suffix(".req")?;
    let id = RefId::parse(text)?;
    (id.to_string() == text).then_some(id)
}

/// The error reply of request `id` whose handler failed with the panic
/// `payload` (review IN-05). The panic hook printed it on the stderr of the
/// mount already.
fn panic_text(id: &RefId, payload: &(dyn std::any::Any + Send)) -> String {
    let what = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("a panic");
    format!("the mount failed while it ran request {id}: {what}; the request may or may not have run; root list shows the refs now")
}

/// The answer to one claimed request (`<id>.running`). [`Responder::answer`]
/// writes `<id>.res`, then removes `<id>.running`, so a client always sees
/// one of the files of its request. A handler can answer at once, or move
/// the `Responder` to another thread and answer later: the request stays
/// `<id>.running` until then. A `Responder` that is dropped with no answer
/// writes an error reply, so a client never waits for a request that nobody
/// serves. A panic of the handler on the thread of [`serve_once`] is the one
/// exception: [`serve_once`] answers it with the text of the panic.
pub(crate) struct Responder {
    dir: PathBuf,
    id: RefId,
    /// The thread of [`serve_once`].
    origin: std::thread::ThreadId,
    /// Set by the first answer: [`serve_once`] (a panic) and the
    /// `Responder` never both write.
    answered: Arc<std::sync::atomic::AtomicBool>,
}

impl Responder {
    /// The ID of the request.
    #[cfg(test)]
    pub(crate) fn id(&self) -> &RefId {
        &self.id
    }

    /// Answer the request with `result` and `notes`.
    pub(crate) fn answer(self, result: Result<Reply, String>, notes: Vec<String>) {
        self.answer_failed(result.map_err(Failed::from), notes);
    }

    /// Answer the request with `result` of [`handle`] and `notes`: a busy
    /// failure is [`Outcome::Busy`].
    pub(crate) fn answer_failed(self, result: Result<Reply, Failed>, notes: Vec<String>) {
        let outcome = match result {
            Ok(reply) => Outcome::Ok(reply),
            Err(e) => e.outcome(),
        };
        self.write(outcome, notes);
    }

    /// Write the reply, unless an answer was written already.
    fn write(&self, result: Outcome, notes: Vec<String>) {
        if !self.answered.swap(true, std::sync::atomic::Ordering::SeqCst) {
            write_reply(&self.dir, &self.id, result, notes);
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        // A panic of the handler on the thread of `serve_once`: it answers
        // with the text of the panic.
        if std::thread::panicking() && std::thread::current().id() == self.origin {
            return;
        }
        self.write(Outcome::Error(dropped_text(&self.id)), Vec::new());
    }
}

/// The error reply of request `id` whose [`Responder`] was dropped with no
/// answer.
fn dropped_text(id: &RefId) -> String {
    format!("the store process failed before it answered request {id}; the request may or may not have run; root list shows the refs now")
}

/// Write the reply of request `id` into `dir` (`<id>.res`), then remove the
/// claim `<id>.running`. A failed write is printed: the client then sees
/// none of the files of its request.
fn write_reply(dir: &Path, id: &RefId, result: Outcome, notes: Vec<String>) {
    let response = Response { schema: SCHEMA, id: id.to_string(), result, notes };
    let written = serde_json::to_vec(&response).map_err(std::io::Error::other).and_then(|body| write_file(dir, &format!("{id}.res"), &body));
    if let Err(e) = written {
        eprintln!("[slicefs-ctl] the reply to request {id} failed: {e}");
    }
    let _ = std::fs::remove_file(dir.join(format!("{id}.running")));
}

/// A handler for [`serve_once`] that answers each request at once with the
/// result of `handle`.
#[cfg(test)]
pub(crate) fn at_once(mut handle: impl FnMut(Op) -> (Result<Reply, String>, Vec<String>)) -> impl FnMut(Op, Responder) {
    move |op, responder| {
        let (result, notes) = handle(op);
        responder.answer(result, notes);
    }
}

/// Serve every request in `dir` once, the oldest first (UUIDv7 names sort
/// by time). `handle` gets each request with its [`Responder`]; it answers
/// at once, or keeps the `Responder` and answers later. A panic in `handle` is caught: the request gets an error reply,
/// and the thread lives on (review IN-05). This is safe enough to go on:
/// the locks of the shim have no poison and the guards drop on the unwind,
/// and each registry change is one record that is written before it is
/// applied in RAM. A std mutex that the panic poisoned (the `StoreIo` lock)
/// fails each later request that needs it, with an error or a caught panic,
/// and the reply says so. `is_shut_down` is checked before each claim: after the start
/// of a shutdown or a stop of the thread, nothing more is claimed. A name that is not a request, or
/// an entry that is not a regular file (a symlink), is left as it is.
pub(crate) fn serve_once(
    dir: &Path,
    is_shut_down: impl Fn() -> bool,
    mut handle: impl FnMut(Op, Responder),
) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut ids: Vec<RefId> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| request_id(&e.file_name().to_string_lossy()))
        .collect();
    ids.sort_by_key(|id| id.to_string());
    for id in ids {
        let req = dir.join(format!("{id}.req"));
        if !std::fs::symlink_metadata(&req).is_ok_and(|m| m.file_type().is_file()) {
            continue;
        }
        if is_shut_down() {
            return;
        }
        let running = dir.join(format!("{id}.running"));
        if std::fs::rename(&req, &running).is_err() {
            continue;
        }
        let answered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let responder = Responder { dir: dir.to_path_buf(), id, origin: std::thread::current().id(), answered: Arc::clone(&answered) };
        match read_request(&running, &id) {
            Ok(op) => {
                if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(op, responder)))
                    && !answered.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    write_reply(dir, &id, Outcome::Error(panic_text(&id, panic.as_ref())), Vec::new());
                }
            }
            Err(e) => responder.answer(Err(e), Vec::new()),
        }
    }
}

/// Write a reply file `name` (`<id>.res`) with `body`:
/// `<name>.tmp` with mode 0600, then a rename to `name`. A stale
/// `<name>.tmp` is removed first, and the new file is made with
/// `create_new` (`O_EXCL`), so a symlink there is never followed (review
/// WR-03).
fn write_file(dir: &Path, name: &str, body: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = dir.join(format!("{name}.tmp"));
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(body)?;
    std::fs::rename(&tmp, dir.join(name))
}

/// Read and check the claimed request `path` of `id`.
fn read_request(path: &Path, id: &RefId) -> Result<Op, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("request {id} cannot be read: {e}"))?;
    let owner = file.metadata().map_err(|e| format!("request {id} cannot be read: {e}"))?.uid();
    let mut body = Vec::new();
    file.take(MAX_BODY + 1).read_to_end(&mut body).map_err(|e| format!("request {id} cannot be read: {e}"))?;
    if body.len() as u64 > MAX_BODY {
        return Err(format!("request {id} is over {MAX_BODY} bytes"));
    }
    let req: Request = serde_json::from_slice(&body).map_err(|e| format!("request {id} does not parse: {e}"))?;
    if req.schema != SCHEMA {
        return Err(format!("request schema {} is not known; this mount takes schema {SCHEMA}", req.schema));
    }
    if req.id != id.to_string() {
        return Err(format!("request {id} names the ID {} in its body", crate::roots::printable(&req.id)));
    }
    if matches!(req.op, Op::Mount { .. }) {
        check_request_owner(id, owner, euid())?;
    }
    Ok(req.op)
}

/// PD-15 (T-60-06): a request `mount` comes only from the user of the store
/// process: the owner `owner` of the request file must be `euid`.
fn check_request_owner(id: &RefId, owner: u32, euid: u32) -> Result<(), String> {
    if owner == euid {
        return Ok(());
    }
    Err(format!("request {id} belongs to another user (uid {owner}); the store process takes a mount request only from its own user (uid {euid})"))
}

// ── Client ────────────────────────────────────────────────────────────────────

/// How a changing root or pin command runs (LIVE-02).
pub(crate) enum Mode {
    /// No mount runs on this machine: the command runs in this process. It
    /// takes the lease of the branch that it writes, so a writer on another
    /// machine makes it fail with `BranchBusy`.
    Offline,
    /// A mount holds the store on this machine, and its request server runs.
    Online,
}

/// Choose how a changing command runs: the store check and the header check
/// (`Want::Write`), then the server lock of a mount ([`probe`]). A live
/// server: online (the mount holds the writer of its branch, and the command
/// asks it). No server: offline. A server lock that cannot be read (review
/// WR-04): an error that names the lock file and the cause, because a retry
/// does not help when the cause stays. The choice reads the lock result only,
/// never the text of an error (IN-10).
pub(crate) fn mode(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path) -> Result<Mode, Box<dyn Error>> {
    crate::content::require_store(app, store)?;
    header::check(app, store, Want::Write)?;
    match probe(app, store) {
        Server::Live => Ok(Mode::Online),
        // A mount that stops has ended its server already, and it still holds
        // its writer until the stop is done: its final commit has the writes.
        Server::Absent if mount_live(app, store) => Err(format!(
            "{} is mounted and the mount is ending now: its final commit holds the writes; retry when the mount has ended",
            store.display()
        )
        .into()),
        Server::Absent => Ok(Mode::Offline),
        Server::Unknown(e) => Err(server_unknown(app, store, &e)),
    }
}

/// The error when `ctl/server.lock` of `store` cannot be read (`e`).
pub(crate) fn server_unknown(places: &impl HostPlaces, store: &Path, e: &std::io::Error) -> Box<dyn Error> {
    match server_lock_path(places, store) {
        Ok(path) => format!(
            "{} cannot be read ({e}), so the command cannot tell whether a mount runs on this store; run it as the user of the mount",
            path.display()
        )
        .into(),
        Err(e) => e.into(),
    }
}

/// What a probe of `ctl/server.lock` found (review WR-04).
pub(crate) enum Server {
    /// A server holds the lock now.
    Live,
    /// No server: the file is not there, the lock is free, or the file
    /// system has no `flock` (F4).
    Absent,
    /// The file cannot be opened or probed, for example with no permission:
    /// the command cannot tell whether a server runs.
    Unknown(std::io::Error),
}

impl Server {
    fn is_live(&self) -> bool {
        matches!(self, Server::Live)
    }
}

/// `ctl/server.lock` of `store`, in the `ctl/` folder of `places`.
fn server_lock_path(places: &impl HostPlaces, store: &Path) -> std::io::Result<PathBuf> {
    Ok(ctl_dir_in(places, store)?.join(SERVER_LOCK))
}

/// Probe `ctl/server.lock` of `store` now. Opens the existing file only and
/// never makes it; one shared try, no retry. A store path that does not
/// parse is [`Server::Unknown`].
pub(crate) fn probe(places: &impl HostPlaces, store: &Path) -> Server {
    match server_lock_path(places, store) {
        Ok(path) => probe_file(&path),
        Err(e) => Server::Unknown(e),
    }
}

/// [`probe`] of the lock file `path`.
fn probe_file(path: &Path) -> Server {
    let file = match File::open(path) {
        Ok(f) => header::Flock(f),
        Err(e) if e.kind() == ErrorKind::NotFound => return Server::Absent,
        Err(e) => return Server::Unknown(e),
    };
    match file.0.try_lock_shared() {
        Err(std::fs::TryLockError::WouldBlock) => Server::Live,
        Ok(()) => Server::Absent,
        Err(std::fs::TryLockError::Error(e)) if e.kind() == ErrorKind::Unsupported => Server::Absent,
        Err(std::fs::TryLockError::Error(e)) => Server::Unknown(e),
    }
}

/// True when a server holds `ctl/server.lock` of `store` now ([`probe`]).
pub(crate) fn server_live(places: &impl HostPlaces, store: &Path) -> bool {
    matches!(probe(places, store), Server::Live)
}

/// True when a mount holds `ctl/mounted.lock` of `store` now: from its start to
/// the end of its stop, after the final commit and after the writer gave back
/// its lease. The probe opens the existing file only and takes one shared try.
/// The `ctl/` folder is the one of `places`. A store path that does not parse
/// has no mount.
pub(crate) fn mount_live(places: &impl HostPlaces, store: &Path) -> bool {
    mount_probe(places, store).is_live()
}

/// Probe `ctl/mounted.lock` of `store` now, as [`mount_live`] does, but keep
/// the case where the lock cannot be read ([`Server::Unknown`]; also a store
/// path that does not parse). `slicefs report` prints that case as
/// `mounts: unknown`, not as no mount.
pub(crate) fn mount_probe(places: &impl HostPlaces, store: &Path) -> Server {
    match ctl_dir_in(places, store) {
        Ok(dir) => probe_file(&dir.join(MOUNTED_LOCK)),
        Err(e) => Server::Unknown(e),
    }
}

// ── Mount records ─────────────────────────────────────────────────────────────

/// The start of the name of a mount record file in `ctl/`.
const RECORD_PREFIX: &str = "mount-";
/// The end of the name of a mount record file.
const RECORD_SUFFIX: &str = ".json";
/// The version of the record JSON.
pub(crate) const RECORD_SCHEMA: u32 = 1;
/// The largest record body that the reader reads.
const MAX_RECORD: u64 = 64 << 10;

/// The access of a mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum AccessWord {
    ReadWrite,
    ReadOnly,
}

/// The kind of the ref that a mount opened (never its name or its id).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RefKindWord {
    Branch,
    Tag,
    Pin,
    Temp,
}

/// The write-log strategy of a mount (`--wal-strategy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum WalWord {
    PerOp,
    FlushOnFsync,
    Periodic,
    NoWal,
}

/// Where the branch of a mount came from: `--branch` (or its key), or the
/// host name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum BranchFrom {
    Given,
    Host,
}

/// Where the journal folder of a mount came from: `--local-dir` (or its
/// key), or the default `local` in the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum LocalDirFrom {
    Given,
    Default,
}

/// The `pools` key: `true`, `false`, or not set (on).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PoolsWord {
    On,
    Off,
    Default,
}

/// Where the worker count of a mount came from: `--workers`, or the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum WorkersFrom {
    Set,
    Default,
}

/// The role of a mount in `ctl/` (R2 of Phase 61): the first mount of a
/// store process (also a bare start of a program that embeds SliceFS), a
/// mount that joined a store process, or a `--read-only` mount alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RoleWord {
    First,
    Joined,
    Alone,
}

/// The FUSE-T backend of a macOS mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum BackendWord {
    Fskit,
}

/// The options of a running mount, in `ctl/mount-<32 hex>.json` (PD-05).
/// Typed values only: numbers, flags and fixed words; the FUSE option words
/// went through [`crate::report::fuse_word`]. No path, no ref name, no host or
/// user name. The typed struct is for the write side only: the reader takes
/// the record as a JSON object ([`RecordRead::Recorded`]), so a record of an
/// older or a newer release with the same `schema` still reads. A field that
/// the reader does not know is left out, a field that the record does not
/// have is left out, and a value that the reader does not know (a new word, a
/// wrong type) is `unknown` for that field only (review WR-05).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MountRecord {
    /// [`RECORD_SCHEMA`].
    pub schema: u32,
    /// The version of the SliceFS that runs the mount.
    pub slicefs_version: String,
    /// The role of the mount ([`RoleWord`]).
    pub role: RoleWord,
    pub ref_kind: RefKindWord,
    pub access: AccessWord,
    /// The FUSE mount options, as words (`fsname=slicefs`, `ro`).
    pub fuse_options: Vec<String>,
    pub allow_other: bool,
    /// The request workers (`run_mount` fills it; `None`: not filled).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workers: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workers_from: Option<WorkersFrom>,
    pub wal_strategy: WalWord,
    pub commit_interval_secs: u64,
    pub gc_interval_secs: u64,
    pub zstd_level: i32,
    pub dirty_budget_bytes: u64,
    pub dirty_limit_bytes: u64,
    pub dirty_idle_secs: u64,
    pub dirty_expire_secs: u64,
    pub meta_cache_bytes: u64,
    pub tar: bool,
    pub temp: bool,
    pub force_takeover: bool,
    pub branch: BranchFrom,
    pub local_dir: LocalDirFrom,
    pub pools: PoolsWord,
    /// macOS: the FUSE-T backend (`run_mount` fills it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<BackendWord>,
    /// macOS: the FUSE-T version `a.b.c` (`run_mount` fills it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fuse_t_version: Option<String>,
}

#[cfg(test)]
impl MountRecord {
    /// A record with every field set, for the tests.
    pub(crate) fn sample() -> Self {
        MountRecord {
            schema: RECORD_SCHEMA,
            slicefs_version: "2.7.0".to_owned(),
            role: RoleWord::First,
            ref_kind: RefKindWord::Branch,
            access: AccessWord::ReadWrite,
            fuse_options: vec!["fsname=slicefs".to_owned(), "default_permissions".to_owned()],
            allow_other: false,
            workers: None,
            workers_from: None,
            wal_strategy: WalWord::PerOp,
            commit_interval_secs: 30,
            gc_interval_secs: 0,
            zstd_level: 3,
            dirty_budget_bytes: 1 << 30,
            dirty_limit_bytes: 256 << 20,
            dirty_idle_secs: 5,
            dirty_expire_secs: 30,
            meta_cache_bytes: 64 << 20,
            tar: false,
            temp: false,
            force_takeover: false,
            branch: BranchFrom::Given,
            local_dir: LocalDirFrom::Default,
            pools: PoolsWord::Default,
            backend: None,
            fuse_t_version: None,
        }
    }
}

/// What [`mount_records_by_id`] found in one record file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordRead {
    /// The record parsed: its JSON object, with `schema`
    /// [`RECORD_SCHEMA`]. The report keeps the keys of
    /// [`crate::report::MOUNT_KEYS`] and checks each value.
    Recorded(serde_json::Map<String, serde_json::Value>),
    /// The file cannot be opened or read, is over 64 KiB, is not a JSON
    /// object, or has no number `schema`.
    Unreadable,
    /// The record has a `schema` that this build does not know.
    UnknownSchema,
}

/// True for a name `mount-<32 lowercase hex>.json`.
fn is_record_name(name: &str) -> bool {
    mount_file_id(name, RECORD_SUFFIX).is_some()
}

/// The ID of a name `mount-<id><suffix>` of `ctl/`, when the ID is a mount
/// ID ([`is_mount_id`]).
fn mount_file_id<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    name.strip_prefix(RECORD_PREFIX).and_then(|r| r.strip_suffix(suffix)).filter(|id| is_mount_id(id))
}

/// True for a mount ID: 32 lowercase hex digits (the ID of the record of a
/// mount, and of its lock and end files).
pub(crate) fn is_mount_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Write `rec` into a new record file of the `ctl/` folder `dir`, named
/// `mount-<32 hex>.json` from 16 random bytes ([`write_file`]: a temp file
/// with mode 0600 and `create_new`, then a rename). Returns its path.
#[cfg(test)]
pub(crate) fn write_mount_record(dir: &Path, rec: &MountRecord) -> std::io::Result<PathBuf> {
    write_mount_record_as(dir, &new_mount_id()?, rec)
}

/// A new mount ID: 32 hex digits of 16 random bytes ([`is_mount_id`]).
pub(crate) fn new_mount_id() -> std::io::Result<String> {
    Ok(crate::content::random_bytes::<16>()?.iter().map(|b| format!("{b:02x}")).collect())
}

/// [`write_mount_record`] with the mount ID `id`.
pub(crate) fn write_mount_record_as(dir: &Path, id: &str, rec: &MountRecord) -> std::io::Result<PathBuf> {
    if !is_mount_id(id) {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "not a mount ID"));
    }
    let name = format!("{RECORD_PREFIX}{id}{RECORD_SUFFIX}");
    write_file(dir, &name, &serde_json::to_vec(rec).map_err(std::io::Error::other)?)?;
    Ok(dir.join(name))
}

/// Replace the body of the record file `path` with `rec`: a new temp file
/// and a rename, so a reader sees the old or the new body, never a part.
pub(crate) fn rewrite_mount_record(path: &Path, rec: &MountRecord) -> std::io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "not a record path"));
    };
    write_file(dir, name, &serde_json::to_vec(rec).map_err(std::io::Error::other)?)
}

/// Remove the record file `path`. An error is not reported: a record that
/// stays is read only while `mounted.lock` is held, and the next mount start
/// removes it ([`prepare`]).
pub(crate) fn remove_mount_record(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// The records of the `ctl/` folder of `store`: the regular files named
/// `mount-<32 hex>.json` (no symlink), in the order of their names. Read
/// them only while [`mount_live`] is true: else they are stale.
///
/// # Errors
///
/// The `ctl/` folder cannot be listed.
#[cfg(test)]
pub(crate) fn mount_records(places: &impl HostPlaces, store: &Path) -> std::io::Result<Vec<RecordRead>> {
    Ok(mount_records_by_id(places, store)?.into_iter().map(|(_, r)| r).collect())
}

/// The records of the `ctl/` folder of `store` with the mount ID of each:
/// the regular files named `mount-<32 hex>.json` (no symlink), in the order
/// of their names. A record counts only with a live lock of its mount, or
/// with no lock file while `mounted.lock` is held (`slicefs report`).
///
/// # Errors
///
/// The `ctl/` folder cannot be listed.
pub(crate) fn mount_records_by_id(places: &impl HostPlaces, store: &Path) -> std::io::Result<Vec<(String, RecordRead)>> {
    let dir = ctl_dir_in(places, store)?;
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        // `file_type` does not follow a symlink.
        if is_record_name(&name) && entry.file_type().is_ok_and(|t| t.is_file()) {
            names.push(name);
        }
    }
    names.sort();
    Ok(names.iter().filter_map(|n| Some((mount_file_id(n, RECORD_SUFFIX)?.to_owned(), read_record(&dir.join(n))))).collect())
}

/// The ID of each `ctl/mount-<id>.lock` file of `store`, held or free
/// (regular files only). No `ctl/` folder: none.
///
/// # Errors
///
/// `ctl/` cannot be listed.
pub(crate) fn mount_lock_ids(places: &impl HostPlaces, store: &Path) -> std::io::Result<Vec<String>> {
    let dir = ctl_dir_in(places, store)?;
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e.collect::<std::io::Result<Vec<_>>>()?,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(entries
        .iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| mount_file_id(&n, MOUNT_LOCK_SUFFIX).map(str::to_owned))
        .collect())
}

/// Read and parse the record file `path`: at most [`MAX_RECORD`] bytes,
/// opened with `O_NOFOLLOW`.
fn read_record(path: &Path) -> RecordRead {
    let Ok(file) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path) else { return RecordRead::Unreadable };
    let mut body = Vec::new();
    if file.take(MAX_RECORD + 1).read_to_end(&mut body).is_err() || body.len() as u64 > MAX_RECORD {
        return RecordRead::Unreadable;
    }
    let Ok(serde_json::Value::Object(record)) = serde_json::from_slice(&body) else { return RecordRead::Unreadable };
    match record.get("schema").and_then(serde_json::Value::as_u64) {
        Some(s) if s == u64::from(RECORD_SCHEMA) => RecordRead::Recorded(record),
        Some(_) => RecordRead::UnknownSchema,
        None => RecordRead::Unreadable,
    }
}

// ── The files of one mount ────────────────────────────────────────────────────
//
// Each mount that a store process serves holds `ctl/mount-<id>.lock` (the ID
// of its record): an exclusive `flock` for the life of the mount, with the
// canonical mount point and a line end as content. At the end of a mount that
// a later `slicefs mount` asked for, the store process writes
// `ctl/mount-<id>.end` (the end lines and the error of the final commit),
// then frees and removes the lock file. The waiting client ([`join`]) sees
// the free lock, reads `.end` and removes it. These files are local to the
// host, as the rest of `ctl/`; nothing goes into the shared store.

/// The end of the name of the lock file of a mount.
const MOUNT_LOCK_SUFFIX: &str = ".lock";
/// The end of the name of the end file of a mount.
const MOUNT_END_SUFFIX: &str = ".end";
/// The version of the end JSON.
const END_SCHEMA: u32 = 1;

/// `ctl/mount-<id>.lock`, held ([`take_mount_lock`]).
pub(crate) struct MountLock {
    path: PathBuf,
    /// `None` on a file system with no `flock`.
    _lock: Option<header::Flock>,
}

impl MountLock {
    /// Remove the ref link ([`MountLock::write_link`]) and the lock file,
    /// then free the lock: a client that waits sees a free lock or no file,
    /// and a reader that sees a live lock finds its link or none.
    pub(crate) fn release(self) {
        let _ = std::fs::remove_file(self.link_path());
        let _ = std::fs::remove_file(&self.path);
    }

    /// Write `ctl/mount-<id>.ref` of this lock: `link` as JSON, in a new temp
    /// file with mode 0600, then a rename ([`write_file`]). R1 of Phase 61.
    ///
    /// # Errors
    ///
    /// The file cannot be written or renamed.
    pub(crate) fn write_link(&self, link: &RefLink) -> std::io::Result<()> {
        let path = self.link_path();
        let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
            return Err(std::io::Error::new(ErrorKind::InvalidInput, "not a lock path"));
        };
        write_file(dir, name, &serde_json::to_vec(link).map_err(std::io::Error::other)?)
    }

    /// `ctl/mount-<id>.ref` beside this lock.
    fn link_path(&self) -> PathBuf {
        self.path.with_extension(&REF_SUFFIX[1..])
    }
}

/// Take `ctl/mount-<id>.lock` of `store` (the `ctl/` folder of `places`)
/// for the mount at `mountpoint` (canonical): made with `O_NOFOLLOW` and mode
/// 0600, then an exclusive `flock` (with the short retry of the other locks),
/// then the mount point and a line end as content. After the lock it checks
/// that the path still names the file that it locked: a [`prepare`] of a new
/// store process can remove a free file between the create and the lock;
/// then it makes the file again (each turn makes a new file, and `prepare`
/// runs once for each store start, so the loop ends).
pub(crate) fn take_mount_lock(places: &impl HostPlaces, store: &Path, id: &str, mountpoint: &Path) -> Result<MountLock, Box<dyn Error>> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::FileExt;
    if !is_mount_id(id) {
        return Err(format!("{} is not a mount ID", crate::roots::printable(id)).into());
    }
    let path = ctl_dir_in(places, store)?.join(format!("{RECORD_PREFIX}{id}{MOUNT_LOCK_SUFFIX}"));
    loop {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let file = header::Flock(file);
        let lock = match retry_lock(&file)? {
            Some(true) => Some(file),
            Some(false) => return Err(format!("{} is held by another process", path.display()).into()),
            None => None,
        };
        if let Some(f) = &lock {
            let open = f.0.metadata()?;
            match std::fs::symlink_metadata(&path) {
                Ok(m) if m.dev() == open.dev() && m.ino() == open.ino() => {}
                Ok(_) => continue,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            }
            f.0.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            let mut text = mountpoint.as_os_str().as_bytes().to_vec();
            text.push(b'\n');
            f.0.set_len(0)?;
            f.0.write_all_at(&text, 0)?;
        }
        return Ok(MountLock { path, _lock: lock });
    }
}

/// The largest content of a `ctl/mount-<id>.lock` that [`mount_lock_of`]
/// reads.
const MAX_MOUNT_LOCK: u64 = 4 << 10;

/// The `ctl/mount-<id>.lock` of `store` (the `ctl/` folder of `places`)
/// whose content is the mount point `mountpoint` (canonical; as given when
/// it does not resolve), or `None`. Only regular files with a mount ID in
/// the name count; each is read with `O_NOFOLLOW`, at most 4 KiB. `unmount
/// --store` waits for this lock: a store process frees it when that one
/// mount has ended (PD-16 of Phase 60).
///
/// A lock that a live mount holds comes first: a killed read-only mount alone
/// can leave a free file with the same mount point, and only `prepare` of a
/// store process removes it (WR-06 of the Phase 60 review). A free file is
/// the answer only when no live one matches.
pub(crate) fn mount_lock_of(places: &impl HostPlaces, store: &Path, mountpoint: &Path) -> Option<PathBuf> {
    let want = mount_lock_body(mountpoint);
    let dir = ctl_dir_in(places, store).ok()?;
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| mount_file_id(n, MOUNT_LOCK_SUFFIX).is_some())
        .collect();
    names.sort();
    let matching: Vec<PathBuf> = names
        .into_iter()
        .map(|n| dir.join(n))
        .filter(|path| is_lock_of(path, &want))
        .collect();
    let live = matching.iter().position(|path| probe_file(path).is_live()).unwrap_or(0);
    matching.into_iter().nth(live)
}

/// The content of the lock file of the mount at `mountpoint`: the canonical
/// mount point (as given when it does not resolve) and a line end.
pub(crate) fn mount_lock_body(mountpoint: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let at = std::fs::canonicalize(mountpoint).unwrap_or_else(|_| mountpoint.to_path_buf());
    let mut body = at.as_os_str().as_bytes().to_vec();
    body.push(b'\n');
    body
}

/// True when `path` has the name of a mount lock (`mount-<id>.lock` with a
/// mount ID) in a folder named `ctl`. Only the name is looked at.
pub(crate) fn is_mount_lock_name(path: &Path) -> bool {
    let in_ctl = path.parent().and_then(Path::file_name).is_some_and(|d| d == "ctl");
    in_ctl && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| mount_file_id(n, MOUNT_LOCK_SUFFIX).is_some())
}

/// True when `path` is the lock file of a mount whose content is `want`
/// ([`mount_lock_body`]): a regular file, opened with `O_NOFOLLOW` (and
/// `O_NONBLOCK`, so a FIFO in its place does not block), and its first
/// 4 KiB are `want`. A symlink, a file that is not regular, a file over the
/// cap or another content is not. The one rule of [`mount_lock_of`] and of
/// the lock that `unmount` finds in the open files of a daemon.
pub(crate) fn is_lock_of(path: &Path, want: &[u8]) -> bool {
    let Ok(file) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) else { return false };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut body = Vec::new();
    file.take(MAX_MOUNT_LOCK).read_to_end(&mut body).is_ok() && body == want
}

/// The probe of a lock file for [`live_mount_locks`]: `Ok(true)`
/// when a process holds it, `Ok(false)` when it is free or not there. Unlike
/// [`probe_file`], each case in which the probe cannot tell is an error that
/// names the file and the reason (WR-02 of the Phase 60 review): a file that
/// cannot be opened or probed, and a file system with no `flock` (there
/// every lock looks free, so no mount would be listed).
fn probe_counted(path: &Path) -> std::io::Result<bool> {
    let file = match File::open(path) {
        Ok(f) => header::Flock(f),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(std::io::Error::new(e.kind(), format!("{} cannot be opened: {e}", path.display()))),
    };
    match file.0.try_lock_shared() {
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::Error(e)) if e.kind() == ErrorKind::Unsupported => {
            Err(std::io::Error::new(ErrorKind::Unsupported, format!("the file system of {} has no flock", path.display())))
        }
        Err(std::fs::TryLockError::Error(e)) => Err(std::io::Error::new(e.kind(), format!("{} cannot be probed: {e}", path.display()))),
    }
}

/// True when no process holds the lock file `path` (or it is gone).
pub(crate) fn lock_free(path: &Path) -> bool {
    !probe_file(path).is_live()
}

// ── The ref of a mount (R1 of Phase 61) ───────────────────────────────────────
//
// Each mount that holds `ctl/mount-<id>.lock` also has `ctl/mount-<id>.ref`:
// the ref that the mount shows, for `slicefs root list` of this machine. It is
// a local file, as the rest of `ctl/`: nothing goes into the shared store, and
// the record `mount-<id>.json` (which `slicefs report` reads) names no ref.

/// The end of the name of the ref link of a mount.
const REF_SUFFIX: &str = ".ref";
/// The version of the ref link JSON.
pub(crate) const REF_SCHEMA: u32 = 1;

/// The body of `ctl/mount-<id>.ref`, as a mount writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct RefLink {
    /// [`REF_SCHEMA`].
    pub schema: u32,
    /// The ID of the ref in its text form (as `root list --json` prints it);
    /// `None` (JSON `null`) when the mount cannot read it (a damaged note).
    pub ref_id: Option<String>,
    /// The name of the ref in the engine.
    pub engine_name: String,
    pub kind: RefKindWord,
    pub access: AccessWord,
}

/// A `ctl/mount-<id>.ref` as read: a value that is missing, of a wrong type
/// or a word that this build does not know is `None` (unknown), for that
/// value only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LinkRead {
    pub ref_id: Option<String>,
    pub engine_name: Option<String>,
    pub kind: Option<RefKindWord>,
    pub access: Option<AccessWord>,
}

/// Read the ref link `path`: opened with `O_NOFOLLOW` and `O_NONBLOCK`, a
/// regular file of at most [`MAX_RECORD`] bytes, a JSON object with `schema`
/// [`REF_SCHEMA`]. Else `None`.
pub(crate) fn read_link(path: &Path) -> Option<LinkRead> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return None;
    }
    let mut body = Vec::new();
    if file.take(MAX_RECORD + 1).read_to_end(&mut body).is_err() || body.len() as u64 > MAX_RECORD {
        return None;
    }
    let Ok(serde_json::Value::Object(link)) = serde_json::from_slice(&body) else { return None };
    if link.get("schema").and_then(serde_json::Value::as_u64) != Some(u64::from(REF_SCHEMA)) {
        return None;
    }
    let text = |key: &str| link.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
    let word = |key: &str| link.get(key).cloned();
    Some(LinkRead {
        ref_id: text("ref_id"),
        engine_name: text("engine_name"),
        kind: word("kind").and_then(|v| serde_json::from_value(v).ok()),
        access: word("access").and_then(|v| serde_json::from_value(v).ok()),
    })
}

/// A live mount of a store on this machine: a held `ctl/mount-<id>.lock`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MountHere {
    /// The mount ID.
    pub id: String,
    /// The mount point: the content of the lock file with no line end
    /// (`None`: the content does not read, see [`lock_body`]).
    pub mountpoint: Option<PathBuf>,
    /// The ref link of the mount (`None`: none yet, or it does not read).
    pub link: Option<LinkRead>,
}

/// The content of the lock file `path` with no line end: opened with
/// `O_NOFOLLOW` and `O_NONBLOCK`, a regular file, at most 4 KiB (the rules of
/// [`is_lock_of`]).
fn lock_body(path: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return None;
    }
    let mut body = Vec::new();
    if file.take(MAX_MOUNT_LOCK + 1).read_to_end(&mut body).is_err() || body.len() as u64 > MAX_MOUNT_LOCK {
        return None;
    }
    let body = body.strip_suffix(b"\n")?;
    (!body.is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(body)))
}

/// Each live mount of `store` on this machine ([`live_mount_locks`]), with
/// its mount point and its ref link, in the order of the mount IDs. A link
/// counts only with a live lock: a `.ref` whose lock is free is not listed.
///
/// # Errors
///
/// As [`live_mount_locks`].
pub(crate) fn live_mounts(places: &impl HostPlaces, store: &Path) -> std::io::Result<Vec<MountHere>> {
    let dir = ctl_dir_in(places, store)?;
    let mut ids = live_mount_locks(places, store)?;
    ids.sort();
    Ok(ids
        .into_iter()
        .map(|id| {
            let mountpoint = lock_body(&dir.join(format!("{RECORD_PREFIX}{id}{MOUNT_LOCK_SUFFIX}")));
            let link = read_link(&dir.join(format!("{RECORD_PREFIX}{id}{REF_SUFFIX}")));
            MountHere { id, mountpoint, link }
        })
        .collect())
}

/// The `ctl/` folder of `store` on this machine, from `places` (the tests
/// look at the mount files there).
#[cfg(test)]
pub(crate) fn ctl_dir_of(places: &impl HostPlaces, store: &Path) -> std::io::Result<PathBuf> {
    ctl_dir_in(places, store)
}

/// The ID of each `ctl/mount-<id>.lock` of `store` that a live mount holds
/// (a shared try gives `WouldBlock`), for `slicefs root list` and `slicefs
/// report` of this machine. No `ctl/` folder: no mount. For a store at a URL,
/// `ctl/` is in the run folder of the user (R8), so a mount with any
/// `--local-dir` is seen; with no run folder it is in the journal folder of
/// `--local-dir`, and a mount with another `--local-dir` is not seen.
///
/// # Errors
///
/// `ctl/` cannot be listed, a lock file cannot be opened or probed, or the
/// file system of `ctl/` has no `flock` ([`probe_counted`]).
pub(crate) fn live_mount_locks(places: &impl HostPlaces, store: &Path) -> std::io::Result<Vec<String>> {
    let dir = ctl_dir_in(places, store)?;
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e.collect::<std::io::Result<Vec<_>>>()?,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(std::io::Error::new(e.kind(), format!("{} cannot be listed: {e}", dir.display()))),
    };
    let ids: Vec<String> = entries
        .iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| mount_file_id(&n, MOUNT_LOCK_SUFFIX).map(str::to_owned))
        .collect();
    let mut live = Vec::new();
    for id in ids {
        if probe_counted(&dir.join(format!("{RECORD_PREFIX}{id}{MOUNT_LOCK_SUFFIX}")))? {
            live.push(id);
        }
    }
    Ok(live)
}

/// Make the `ctl/` folder of `store` with mode 0700 when it is not there,
/// and check it: a directory of the user of this process. No cleanup and no
/// lock (a read-only mount alone, PD-19c: it is no store process). Returns
/// the folder.
///
/// # Errors
///
/// `ctl` is not a directory, belongs to another user, or cannot be made.
pub(crate) fn ensure_dir(places: &impl HostPlaces, store: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let dir = ctl_dir_in(places, store)?;
    make_run_folders(places, store, &dir)?;
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() => check_owner(store, m.uid(), euid())?,
        Ok(_) => return Err(format!("{}/{CTL_DIR} is not a directory", store.display()).into()),
        Err(e) if e.kind() == ErrorKind::NotFound => match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            // Another mount made it in the meantime.
            Err(e) if e.kind() == ErrorKind::AlreadyExists => return ensure_dir(places, store),
            Err(e) => return Err(format!("cannot make {}: {e}", dir.display()).into()),
        },
        Err(e) => return Err(e.into()),
    }
    Ok(dir)
}

/// The content of `ctl/mount-<id>.end`: how the mount ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MountEnd {
    /// [`END_SCHEMA`].
    pub schema: u32,
    /// The error of the end (a failed final commit), `None` for a clean end.
    pub error: Option<String>,
    /// The lines of the end (the line of a removed temp ref).
    pub lines: Vec<Line>,
    /// The error of the end is a final unit that gave up on a busy store and
    /// left the write log (owner answer Q2 of Phase 71: the client exits
    /// 75). An additive field: the schema stays 1, and a record with no
    /// such field (an older store process) reads as not busy.
    #[serde(default)]
    pub busy: bool,
}

impl MountEnd {
    /// An end with the failure `error` and `lines`.
    pub(crate) fn new(error: Option<Failed>, lines: Vec<Line>) -> Self {
        let busy = error.as_ref().is_some_and(|f| f.busy);
        MountEnd { schema: END_SCHEMA, error: error.map(|f| f.text), lines, busy }
    }
}

/// Write `ctl/mount-<id>.end` of `store` with `end` ([`write_file`]: a temp
/// file with mode 0600 and `create_new`, then a rename).
pub(crate) fn write_mount_end(places: &impl HostPlaces, store: &Path, id: &str, end: &MountEnd) -> std::io::Result<()> {
    if !is_mount_id(id) {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "not a mount ID"));
    }
    let dir = ctl_dir_in(places, store)?;
    write_file(&dir, &format!("{RECORD_PREFIX}{id}{MOUNT_END_SUFFIX}"), &serde_json::to_vec(end).map_err(std::io::Error::other)?)
}

/// What [`join`] got at the end of its mount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Joined {
    /// The ID of the mount.
    pub mount_id: String,
    /// The lines of the end.
    pub lines: Vec<Line>,
    /// The error of the end (a failed final commit).
    pub error: Option<String>,
    /// The error of the end is busy ([`MountEnd::busy`]).
    pub busy: bool,
}

/// The client of a later `slicefs mount` (D1, D2 of Phase 60): send
/// [`Op::Mount`] of `root` at `mountpoint` (canonical) to the store process of
/// `store`, with no time limit (as [`send`]). With the answer, `on_mounted`
/// gets the ID and the start lines of the mount (the caller prints them and
/// sets up its signal stop). Then wait: one shared try of
/// `ctl/mount-<id>.lock` every [`POLL`] while `ctl/server.lock` is live. When
/// the mount lock is free or gone, read `ctl/mount-<id>.end` (no symlink is
/// followed), remove it and return what it holds. When the store process
/// ended first, the error says so. `store_options` are the values of the
/// whole store that the mount was given (D3); the request also carries the
/// mount namespace of this process. An older store process that does not
/// know the request gives the text of [`older_release`].
pub(crate) fn join(
    places: &impl HostPlaces,
    store: &Path,
    mountpoint: &Path,
    root: MountRoot,
    store_options: Vec<StoreOption>,
    on_mounted: impl FnOnce(&str, &[Line]),
) -> Result<Joined, Box<dyn Error>> {
    let op = Op::Mount { mountpoint: mountpoint.to_path_buf(), root, client_pid: std::process::id(), store_options, mnt_ns: crate::store_host::own_mnt_ns() };
    let (reply, notes) = send(places, store, op).map_err(|e| no_store_process(store, older_release(store, e)))?;
    for note in notes {
        eprintln!("{note}");
    }
    let Reply::Mounted { mount_id, lines } = reply else {
        return Err("the store process answered the mount request with a reply of another kind".into());
    };
    if !is_mount_id(&mount_id) {
        return Err(format!("the store process answered with the mount ID {}, which is not a mount ID", crate::roots::printable(&mount_id)).into());
    }
    on_mounted(&mount_id, &lines);
    let dir = ctl_dir_in(places, store)?;
    let lock = dir.join(format!("{RECORD_PREFIX}{mount_id}{MOUNT_LOCK_SUFFIX}"));
    let end = dir.join(format!("{RECORD_PREFIX}{mount_id}{MOUNT_END_SUFFIX}"));
    let ended = || -> Box<dyn Error> { format!("the store process of {} ended before this mount ended; the next mount of this root replays its write log", store.display()).into() };
    loop {
        match probe_file(&lock) {
            Server::Live if server_live(places, store) => {}
            // The server lock is free: the store process ended, maybe just
            // after the end of this mount (its `.end` is there), maybe while
            // this mount still ran (no `.end`: the error below).
            Server::Live | Server::Absent => break,
            Server::Unknown(e) => return Err(format!("{} cannot be read ({e})", lock.display()).into()),
        }
        // real time: the store process is another process; its mount ends on the time of the user
        std::thread::sleep(POLL);
    }
    let file = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&end) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(ended()),
        Err(e) => return Err(format!("{} cannot be read ({e})", end.display()).into()),
    };
    let mut body = Vec::new();
    file.take(MAX_RECORD + 1).read_to_end(&mut body)?;
    let _ = std::fs::remove_file(&end);
    if body.len() as u64 > MAX_RECORD {
        return Err(format!("{} is over {MAX_RECORD} bytes", end.display()).into());
    }
    let read: MountEnd = serde_json::from_slice(&body).map_err(|e| format!("{} does not parse: {e}", end.display()))?;
    if read.schema != END_SCHEMA {
        return Err(format!("{} has schema {}; this client takes schema {END_SCHEMA}", end.display(), read.schema).into());
    }
    Ok(Joined { mount_id, lines: read.lines, error: read.error, busy: read.busy })
}

/// The error of [`join`] when the server of the store is not a store process
/// that adds mounts: the private host of a program that embeds SliceFS
/// (`start()`) answers [`no_more_mounts`]. A `--read-only` mount then runs
/// alone, as before Phase 60.
#[derive(Debug)]
pub(crate) struct NoMoreMounts(String);

impl std::fmt::Display for NoMoreMounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for NoMoreMounts {}

/// [`NoMoreMounts`] for the answer [`no_more_mounts`] of `store`; another
/// error stays as it is.
fn no_store_process(store: &Path, e: Box<dyn Error>) -> Box<dyn Error> {
    let text = e.to_string();
    if text == no_more_mounts(store) {
        return Box::new(NoMoreMounts(text));
    }
    e
}

/// True when `e` is the answer of a store process that does not know the
/// request: the parse error of `read_request` (`request <id> does not parse:
/// ...`). The one test of this text, for [`older_release`] and for `stats`.
pub(crate) fn is_unknown_op(e: &dyn Error) -> bool {
    let text = e.to_string();
    text.starts_with("request ") && text.contains(" does not parse:")
}

/// The error that the server gives for a request with an op that it does not
/// know: the real `read_request` reads a request file with an unknown op. For
/// the tests of [`is_unknown_op`] and of `stats`.
#[cfg(test)]
pub(crate) fn unknown_op_error_for_test() -> Box<dyn Error> {
    let tmp = tempfile::TempDir::new().unwrap();
    let id = RefId::new_v7(1_700_000_000_001, [1; 10]);
    let path = tmp.path().join(format!("{id}.running"));
    std::fs::write(&path, format!(r#"{{"schema":1,"id":"{id}","op":"unknown_op"}}"#)).unwrap();
    read_request(&path, &id).unwrap_err().into()
}

/// PD-14 (D2 of Phase 60): a store process of SliceFS 2.7 or older does not
/// know the request `mount`; its answer is the parse error of its
/// `read_request` (`request <id> does not parse: ...`). Such an error becomes
/// a text that says so; another error stays as it is.
fn older_release(store: &Path, e: Box<dyn Error>) -> Box<dyn Error> {
    if is_unknown_op(&*e) {
        return format!(
            "the running store process of {} is an older SliceFS release; it cannot add a mount. Unmount its mount, then mount again with this release",
            store.display()
        )
        .into();
    }
    e
}

/// The error of [`send`] when the mount ended, or the files of the request
/// went away, before an answer. `root list` and `pin list` then read the
/// store (review IN-05).
#[derive(Debug)]
pub(crate) struct Gone(String);

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Gone {}

#[cfg(test)]
impl Gone {
    /// An error with the text `text`, for the tests of the callers.
    pub(crate) fn new(text: &str) -> Gone {
        Gone(text.to_owned())
    }
}

/// The error of [`send_within`] when the poll count ran out with no answer.
#[derive(Debug)]
pub(crate) struct NoAnswer(String);

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for NoAnswer {}

#[cfg(test)]
impl NoAnswer {
    /// An error with the text `text`, for the tests of the callers.
    pub(crate) fn new(text: &str) -> NoAnswer {
        NoAnswer(text.to_owned())
    }
}

/// Send `op` to the mount of `store` and wait for the answer, with no time
/// limit. When the server lock goes free first, the mount ended: the error
/// names the request file. When none of the files of the request (`.req`,
/// `.running`, `.res`) is there, the error names the request file and the
/// two causes: an unmount and a new mount start inside one poll (the new
/// start removed the request), or a reply that the server could not write
/// (review IN-01). Both errors are [`Gone`].
/// Ctrl-C ends the client and leaves the request; the next mount start
/// removes it.
pub(crate) fn send(places: &impl HostPlaces, store: &Path, op: Op) -> Result<(Reply, Vec<String>), Box<dyn Error>> {
    send_within(places, store, op, None)
}

/// [`send`] with a bound: `max_polls` is the number of polls of [`POLL`]
/// after which the client gives up (`None`: no bound). The bound is a poll
/// count, not a clock read. At the end the client removes its request file
/// when the server did not claim it, and the error is a [`NoAnswer`]. A
/// request that the server already claimed leaves its reply, which the next
/// mount start removes, as for a client that Ctrl-C ended.
pub(crate) fn send_within(places: &impl HostPlaces, store: &Path, op: Op, max_polls: Option<u32>) -> Result<(Reply, Vec<String>), Box<dyn Error>> {
    let dir = ctl_dir_in(places, store)?;
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let id = RefId::new_v7(ms, crate::content::random_bytes::<10>()?);
    let req = dir.join(format!("{id}.req"));
    let tmp = dir.join(format!("{id}.req.tmp"));
    let body = serde_json::to_vec(&Request { schema: SCHEMA, id: id.to_string(), op })?;
    {
        use std::io::Write;
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(&body)?;
    }
    std::fs::rename(&tmp, &req)?;
    let res = dir.join(format!("{id}.res"));
    let running = dir.join(format!("{id}.running"));
    let ended = || -> Answer {
        Err(Box::new(Gone(format!(
            "the mount of {} ended before it answered request {}; the request may or may not have run; root list shows the refs now",
            store.display(),
            req.display()
        ))))
    };
    // The mount can still run here (review IN-01): a new mount start, or a
    // reply that the server could not write (for example on a full disk).
    let files_gone = || -> Answer {
        Err(Box::new(Gone(format!(
            "the files of request {} are gone with no answer: a new mount start removed them, or the mount could not write its reply; the request may or may not have run; root list shows the refs now",
            req.display()
        ))))
    };
    let mut polls = 0u32;
    loop {
        if let Some(answer) = take_response(&res, &id)? {
            return answer;
        }
        if !server_live(places, store) {
            if let Some(answer) = take_response(&res, &id)? {
                return answer;
            }
            return ended();
        }
        // The server moves a request from `.req` to `.running` to `.res`,
        // and each step makes the next file before the last one goes. So a
        // look in that order sees one of them while the request lives.
        if !req.exists() && !running.exists() && !res.exists() {
            return files_gone();
        }
        if max_polls.is_some_and(|max| polls >= max) {
            give_up_request(&req, &res)?;
            return Err(Box::new(NoAnswer(format!(
                "the mount of {} did not answer request {} in {polls} polls of {} ms; the request file is removed",
                store.display(),
                req.display(),
                POLL.as_millis()
            ))));
        }
        polls += 1;
        std::thread::sleep(POLL);
    }
}

/// The end of a request that the client gives up: remove the request file if
/// the server did not claim it (the server may have claimed it just now: no
/// error then), and a reply that the server wrote after the last poll (the
/// client reads no more). A reply that the server writes after this stays in
/// `ctl/`; the next mount start removes it. The client does not wait for it.
fn give_up_request(req: &Path, res: &Path) -> Result<(), Box<dyn Error>> {
    match std::fs::remove_file(req) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    // Best effort: a missing file is the usual case; the reply is not needed.
    let _ = std::fs::remove_file(res);
    Ok(())
}

/// The answer type of [`send_within`].
type Answer = Result<(Reply, Vec<String>), Box<dyn Error>>;

/// Read and remove the response `path` of `id` (`None`: not there yet).
fn take_response(path: &Path, id: &RefId) -> Result<Option<Answer>, Box<dyn Error>> {
    let body = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let _ = std::fs::remove_file(path);
    let r = parse_response(&body, id)?;
    Ok(Some(match r.result {
        Outcome::Ok(reply) => Ok((reply, r.notes)),
        Outcome::Error(e) => {
            for note in &r.notes {
                eprintln!("{note}");
            }
            Err(e.into())
        }
        Outcome::Busy(text) => {
            for note in &r.notes {
                eprintln!("{note}");
            }
            Err(Box::new(BusyReply { text, busy: slicefs_traits::metadata::MetaError::busy_unknown() }))
        }
    }))
}

/// The error of a busy reply ([`Outcome::Busy`]): it prints the text of the
/// server (it names the stall limit), and its source is `MetaError::Busy`,
/// so the CLI exits 75 for it (owner answer Q2 of Phase 71).
#[derive(Debug)]
struct BusyReply {
    text: String,
    busy: slicefs_traits::metadata::MetaError,
}

/// A busy error with the text `text` ([`BusyReply`]): its source is
/// `MetaError::Busy`. The end of a mount that gave up on a busy store
/// (`mount::end_result`, the `.end` record of a joined mount) uses it.
pub(crate) fn busy_error(text: String) -> Box<dyn Error + Send + Sync> {
    Box::new(BusyReply { text, busy: slicefs_traits::metadata::MetaError::busy_unknown() })
}

impl std::fmt::Display for BusyReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl Error for BusyReply {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.busy)
    }
}

/// Parse and check the reply `body` of `id`.
fn parse_response(body: &[u8], id: &RefId) -> Result<Response, Box<dyn Error>> {
    let r: Response = serde_json::from_slice(body).map_err(|e| format!("the reply to request {id} does not parse: {e}"))?;
    if r.schema != SCHEMA || r.id != id.to_string() {
        return Err(format!("the reply to request {id} has schema {} and ID {}; this client takes schema {SCHEMA}", r.schema, crate::roots::printable(&r.id)).into());
    }
    Ok(r)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// The services of a test: the defaults.
    fn app() -> crate::App {
        crate::App::new(crate::Config::default()).unwrap()
    }

    /// A commit request with no field set.
    fn commit_op() -> Op {
        Op::Commit { sel: None, message: None, snapshot: false, name: None }
    }

    /// A reply of the kind that a commit request gets.
    fn ok_reply() -> Reply {
        Reply::Committed { r#ref: String::new(), commit: String::new(), new: false, tag: None, existed: false }
    }

    fn id(n: u8) -> RefId {
        RefId::new_v7(1_700_000_000_000 + u64::from(n), [n; 10])
    }

    /// A list request of `id`.
    fn body(id: &RefId) -> String {
        format!(r#"{{"schema":1,"id":"{id}","op":{{"commit":{{"sel":null,"message":null,"snapshot":false,"name":null}}}}}}"#)
    }

    /// The names in `dir`, each with true for a symlink.
    fn listing(dir: &Path) -> Vec<(String, bool)> {
        let mut v: Vec<(String, bool)> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.file_name().to_string_lossy().into_owned(), e.file_type().unwrap().is_symlink())
            })
            .collect();
        v.sort();
        v
    }

    fn response(dir: &Path, id: &RefId) -> Response {
        let r: Response = serde_json::from_slice(&std::fs::read(dir.join(format!("{id}.res"))).unwrap()).unwrap();
        assert_eq!((r.schema, r.id.as_str()), (SCHEMA, id.to_string().as_str()));
        r
    }

    fn error_of(dir: &Path, id: &RefId) -> String {
        match response(dir, id).result {
            Outcome::Error(e) => e,
            r => panic!("an error reply, not {r:?}"),
        }
    }

    /// T-35-07: only `<id>.req` names whose ID displays back to the name,
    /// and only regular files: every other name, spelling and a symlink stay
    /// unclaimed and unchanged.
    #[test]
    fn serve_once_takes_only_request_names_and_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("ctl");
        std::fs::create_dir(&dir).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::write(&outside, body(&id(9))).unwrap();
        let a = id(1);
        let upper = a.to_string().to_uppercase();
        assert!(RefId::parse(&upper).is_some() && RefId::parse(&a.hex()).is_some(), "both spellings parse");
        let names = ["x".to_string(), "abc.req".to_string(), "..x.req".to_string(), format!("{upper}.req"), format!("{}.req", a.hex()), format!("{a}.req.tmp"), format!("{a}.REQ")];
        for name in &names {
            std::fs::write(dir.join(name), body(&a)).unwrap();
        }
        symlink(&outside, dir.join(format!("{}.req", id(2)))).unwrap();
        let before = listing(&dir);
        serve_once(&dir, || false, at_once(|_| panic!("no request may run")));
        assert_eq!(listing(&dir), before, "nothing was claimed or written");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), body(&id(9)), "the target of the link is unchanged");
    }

    /// The error that `read_request` gives for an op it does not know (the
    /// text that a store process of an older release gives for a new op) is
    /// the one that `is_unknown_op` finds; another error is not (review W3).
    #[test]
    fn is_unknown_op_matches_the_error_of_read_request() {
        let tmp = tempfile::TempDir::new().unwrap();
        let over = id(2);
        let path = tmp.path().join(format!("{over}.running"));
        let e = unknown_op_error_for_test();
        assert!(is_unknown_op(&*e), "{e}");
        // Other errors of the same function are not it.
        let schema = id(3);
        std::fs::write(&path, format!(r#"{{"schema":2,"id":"{schema}","op":{{"commit":{{"sel":null,"message":null,"snapshot":false,"name":null}}}}}}"#)).unwrap();
        let e: Box<dyn Error> = read_request(&path, &schema).unwrap_err().into();
        assert!(!is_unknown_op(&*e), "{e}");
        File::create(&path).unwrap().set_len(MAX_BODY + 1).unwrap();
        let e: Box<dyn Error> = read_request(&path, &over).unwrap_err().into();
        assert!(!is_unknown_op(&*e), "{e}");
        let e: Box<dyn Error> = "the reply to request x does not parse: bad".into();
        assert!(!is_unknown_op(&*e), "the error of the client reading a reply is not it");
    }

    /// T-35-08: a body over `MAX_BODY`, bad JSON and an unknown schema each
    /// get an error reply; the handler never runs.
    #[test]
    fn bad_requests_get_an_error_reply() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let (big, bad, schema) = (id(1), id(2), id(3));
        File::create(dir.join(format!("{big}.req"))).unwrap().set_len(MAX_BODY + 1).unwrap();
        std::fs::write(dir.join(format!("{bad}.req")), b"{not json").unwrap();
        std::fs::write(dir.join(format!("{schema}.req")), format!(r#"{{"schema":2,"id":"{schema}","op":{{"commit":{{"sel":null,"message":null,"snapshot":false,"name":null}}}}}}"#)).unwrap();
        serve_once(dir, || false, at_once(|_| panic!("no request may run")));
        assert_eq!(error_of(dir, &big), format!("request {big} is over 1048576 bytes"));
        let e = error_of(dir, &bad);
        assert!(e.starts_with(&format!("request {bad} does not parse: ")), "{e}");
        assert_eq!(error_of(dir, &schema), "request schema 2 is not known; this mount takes schema 1");
        let mut want = vec![(format!("{big}.res"), false), (format!("{bad}.res"), false), (format!("{schema}.res"), false)];
        want.sort();
        assert_eq!(listing(dir), want, "only the replies stay");
    }

    /// Two requests are answered one at a time, the oldest ID first; each
    /// is claimed (`.running`) while it runs.
    #[test]
    fn requests_are_answered_in_id_order() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let (first, second) = (id(1), id(2));
        for r in [&second, &first] {
            std::fs::write(dir.join(format!("{r}.req")), body(r)).unwrap();
        }
        let mut order = Vec::new();
        serve_once(dir, || false, at_once(|op| {
            assert_eq!(op, commit_op());
            order.push(listing(dir).into_iter().filter(|(n, _)| n.ends_with(".running")).map(|(n, _)| n).collect::<Vec<_>>());
            (Ok(ok_reply()), vec!["note".to_string()])
        }));
        assert_eq!(order, vec![vec![format!("{first}.running")], vec![format!("{second}.running")]]);
        for r in [&first, &second] {
            let res = response(dir, r);
            assert_eq!(res.result, Outcome::Ok(ok_reply()));
            assert_eq!(res.notes, vec!["note".to_string()]);
            assert!(!dir.join(format!("{r}.running")).exists());
        }
    }

    /// Review IN-05: a panic in the handler of a request does not end the
    /// server. The request gets an error reply, and the next request runs.
    #[test]
    fn a_panic_in_a_handler_gets_an_error_reply() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let (first, second) = (id(1), id(2));
        for r in [&first, &second] {
            std::fs::write(dir.join(format!("{r}.req")), body(r)).unwrap();
        }
        let mut n = 0;
        serve_once(dir, || false, at_once(|_| {
            n += 1;
            assert!(n > 1, "a test panic");
            (Ok(ok_reply()), Vec::new())
        }));
        assert_eq!(
            error_of(dir, &first),
            format!("the mount failed while it ran request {first}: a test panic; the request may or may not have run; root list shows the refs now")
        );
        assert_eq!(response(dir, &second).result, Outcome::Ok(ok_reply()));
    }

    /// F2: after the start of a shutdown, nothing is claimed.
    #[test]
    fn nothing_is_claimed_after_the_shutdown() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let a = id(1);
        std::fs::write(dir.join(format!("{a}.req")), body(&a)).unwrap();
        serve_once(dir, || true, at_once(|_| panic!("no request may run")));
        assert_eq!(listing(dir), vec![(format!("{a}.req"), false)]);
    }

    /// [Client wait]: with no server lock, `send` stops at its first look,
    /// with the text that names the request file.
    #[test]
    fn send_with_no_server_stops_with_the_request_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = tmp.path();
        std::fs::create_dir(store.join(CTL_DIR)).unwrap();
        let err = send(&app(), store, commit_op()).unwrap_err().to_string();
        let prefix = format!("the mount of {} ended before it answered request {}/", store.display(), store.join(CTL_DIR).display());
        assert!(err.starts_with(&prefix), "{err}");
        assert!(err.ends_with(".req; the request may or may not have run; root list shows the refs now"), "{err}");
        assert!(!store.join(CTL_DIR).join(SERVER_LOCK).exists(), "the client never makes server.lock");
    }

    /// 35-03 handoff: an unmount and a new mount start inside one poll
    /// remove the request, and the lock of the new server looks live. With
    /// none of the files of its request there, `send` stops with the text
    /// that names the request file and the two causes (review IN-01: a
    /// failed reply write also leaves no file).
    #[test]
    fn send_stops_when_its_request_is_gone() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = tmp.path().to_path_buf();
        let ctl = store.join(CTL_DIR);
        std::fs::create_dir(&ctl).unwrap();
        // A live server that takes no request: the test holds the lock.
        let lock = File::create(ctl.join(SERVER_LOCK)).unwrap();
        lock.try_lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let s = store.clone();
        std::thread::spawn(move || {
            let _ = tx.send(send(&app(), &s, commit_op()).map(|_| ()).map_err(|e| e.to_string()));
        });
        let t = Instant::now();
        let req = loop {
            if let Some(req) = std::fs::read_dir(&ctl).unwrap().map(|e| e.unwrap().path()).find(|p| p.extension().is_some_and(|x| x == "req")) {
                break req;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "the client wrote no request");
            // real time: event poll: the in-process ctl client writes its request file on real time
            std::thread::sleep(Duration::from_millis(5));
        };
        // The cleanup of a new mount start.
        std::fs::remove_file(req).unwrap();
        let err = rx.recv_timeout(Duration::from_secs(5)).expect("send stopped").unwrap_err();
        let prefix = format!("the files of request {}/", ctl.display());
        assert!(err.starts_with(&prefix), "{err}");
        assert!(
            err.ends_with(".req are gone with no answer: a new mount start removed them, or the mount could not write its reply; the request may or may not have run; root list shows the refs now"),
            "{err}"
        );
        drop(lock);
    }

    /// A mount request of the client of `pid`, with a few root fields.
    fn mount_op(pid: u32) -> Op {
        Op::Mount { mountpoint: PathBuf::from("/m/b"), root: MountRoot { branch: Some("b2".into()), read_only: true, ..MountRoot::default() }, client_pid: pid, store_options: Vec::new(), mnt_ns: None }
    }

    /// D2: the op `mount` and the reply `mounted` have snake_case names
    /// under schema 1; a request of 2.7 (a commit) still parses, and a mount
    /// request with fewer root fields takes the defaults.
    #[test]
    fn the_mount_op_and_its_reply_have_snake_case_names() {
        let a = id(1);
        let req = Request { schema: SCHEMA, id: a.to_string(), op: mount_op(7) };
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["op"]["mount"]["mountpoint"], "/m/b");
        assert_eq!(v["op"]["mount"]["client_pid"], 7);
        assert_eq!(v["op"]["mount"]["root"]["branch"], "b2");
        assert_eq!(v["op"]["mount"]["root"]["read_only"], true);
        assert_eq!(v["op"]["mount"]["root"]["follow_interval_secs"], serde_json::Value::Null);
        let back: Request = serde_json::from_value(v).unwrap();
        assert_eq!(back.op, mount_op(7));
        let old: Request = serde_json::from_str(&body(&a)).unwrap();
        assert_eq!(old.op, commit_op(), "a request of 2.7 parses as before");
        let short: Request = serde_json::from_str(&format!(r#"{{"schema":1,"id":"{a}","op":{{"mount":{{"mountpoint":"/m","root":{{}},"client_pid":1}}}}}}"#)).unwrap();
        assert_eq!(short.op, Op::Mount { mountpoint: PathBuf::from("/m"), root: MountRoot::default(), client_pid: 1, store_options: Vec::new(), mnt_ns: None });
        let reply = Reply::Mounted { mount_id: "0".repeat(32), lines: vec![Line { stream: Stream::Out, text: "o".into() }, Line { stream: Stream::Err, text: "e".into() }] };
        let v = serde_json::to_value(&reply).unwrap();
        assert_eq!(v, serde_json::json!({"mounted": {"mount_id": "0".repeat(32), "lines": [{"stream": "out", "text": "o"}, {"stream": "err", "text": "e"}]}}));
        assert_eq!(serde_json::from_value::<Reply>(v).unwrap(), reply);
    }

    /// A store with a `ctl/` folder whose `server.lock` the test holds (a
    /// live server that serves only when the test calls `serve_once`).
    pub(crate) fn held_server() -> (tempfile::TempDir, PathBuf, File) {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctl = tmp.path().join(CTL_DIR);
        std::fs::create_dir(&ctl).unwrap();
        let lock = File::create(ctl.join(SERVER_LOCK)).unwrap();
        lock.try_lock().unwrap();
        (tmp, ctl, lock)
    }

    /// `send` of `op` to the store `store` on a new thread; its result as
    /// text comes on the channel.
    fn send_in_thread(store: &Path, op: Op) -> std::sync::mpsc::Receiver<Result<Reply, String>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let s = store.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(send(&app(), &s, op).map(|(r, _)| r).map_err(|e| e.to_string()));
        });
        rx
    }

    /// Wait until `ctl` has a request file; fail after 10 s.
    pub(crate) fn wait_for_request(ctl: &Path) {
        let t = Instant::now();
        while !std::fs::read_dir(ctl).unwrap().any(|e| e.unwrap().path().extension().is_some_and(|x| x == "req")) {
            assert!(t.elapsed() < Duration::from_secs(10), "the client wrote no request");
            // real time: event poll: the in-process ctl client writes its request file on real time
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The names in `ctl` that end with `ext`.
    fn with_ext(ctl: &Path, ext: &str) -> usize {
        listing(ctl).iter().filter(|(n, _)| n.ends_with(ext)).count()
    }

    /// EVID-01, T-67-01: with a live server lock and no server thread,
    /// `send_within` with no poll gives up at once with a `NoAnswer` and
    /// removes its request file. The op `stats` has the wire form
    /// `"op":"stats"` and parses back.
    #[test]
    fn send_within_gives_up_after_its_polls_and_removes_the_request() {
        let (tmp, ctl, lock) = held_server();
        let err = send_within(&app(), tmp.path(), Op::Stats, Some(0)).expect_err("no server thread answers");
        assert!(err.is::<NoAnswer>(), "the error is a NoAnswer: {err}");
        assert_eq!(with_ext(&ctl, ".req"), 0, "the unclaimed request file is removed");
        assert_eq!(listing(&ctl), vec![(SERVER_LOCK.to_owned(), false)]);
        let req = Request { schema: SCHEMA, id: id(3).to_string(), op: Op::Stats };
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["op"], "stats");
        assert_eq!(serde_json::from_value::<Request>(v).unwrap().op, Op::Stats);
        drop(lock);
    }

    /// A client that gives up removes its unclaimed request and a reply that
    /// came after its last poll; a missing file is no error; a claimed
    /// request (`.running`) is left to the server (review W4).
    #[test]
    fn giving_up_removes_the_request_and_a_late_reply_of_its_own_id() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let (mine, other) = (id(1), id(2));
        let (req, res) = (dir.join(format!("{mine}.req")), dir.join(format!("{mine}.res")));
        std::fs::write(&req, b"x").unwrap();
        std::fs::write(&res, b"x").unwrap();
        std::fs::write(dir.join(format!("{other}.res")), b"x").unwrap();
        std::fs::write(dir.join(format!("{mine}.running")), b"x").unwrap();
        give_up_request(&req, &res).unwrap();
        assert_eq!(listing(dir), vec![(format!("{mine}.running"), false), (format!("{other}.res"), false)], "only the running request of the server and the reply of another request stay");
        // Nothing left to remove: no error.
        give_up_request(&req, &res).unwrap();
    }

    /// PD-04: a handler that keeps the `Responder` answers later. The request
    /// stays `.running` with no `.res` until then, and `send` gets the
    /// answer that came later.
    #[test]
    fn a_deferred_answer_keeps_the_request_running_until_it_comes() {
        let (tmp, ctl, lock) = held_server();
        let rx = send_in_thread(tmp.path(), mount_op(1));
        wait_for_request(&ctl);
        let mut kept = None;
        serve_once(&ctl, || false, |op, r| {
            assert_eq!(op, mount_op(1));
            kept = Some(r);
        });
        let r = kept.expect("the handler got the request");
        assert_eq!((with_ext(&ctl, ".running"), with_ext(&ctl, ".res"), with_ext(&ctl, ".req")), (1, 0, 0), "the request is claimed and not answered");
        let reply = Reply::Mounted { mount_id: "a".repeat(32), lines: vec![Line { stream: Stream::Out, text: "SliceFS mounted at /m/b".into() }] };
        let answer = reply.clone();
        std::thread::spawn(move || r.answer(Ok(answer), Vec::new())).join().unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).expect("send ended"), Ok(reply));
        assert_eq!(listing(&ctl), vec![(SERVER_LOCK.to_owned(), false)], "the client took the reply; no claim stays");
        drop(lock);
    }

    /// PD-04, T-60-05: a `Responder` that is dropped with no answer writes an
    /// error reply, also on another thread, so the client does not wait for
    /// ever.
    #[test]
    fn a_dropped_responder_writes_an_error_reply() {
        let (tmp, ctl, lock) = held_server();
        let rx = send_in_thread(tmp.path(), mount_op(2));
        wait_for_request(&ctl);
        let mut ids = Vec::new();
        serve_once(&ctl, || false, |_, r| {
            ids.push(*r.id());
            std::thread::spawn(move || drop(r)).join().unwrap();
        });
        let err = rx.recv_timeout(Duration::from_secs(10)).expect("send ended").unwrap_err();
        assert_eq!(err, dropped_text(&ids[0]));
        assert_eq!(listing(&ctl), vec![(SERVER_LOCK.to_owned(), false)]);
        drop(lock);
    }

    /// A handler that neither answers nor keeps the `Responder` gets the same
    /// error reply on the thread of `serve_once`.
    #[test]
    fn a_handler_that_does_not_answer_gets_an_error_reply() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let a = id(1);
        std::fs::write(dir.join(format!("{a}.req")), body(&a)).unwrap();
        serve_once(dir, || false, |_, _| {});
        assert_eq!(error_of(dir, &a), dropped_text(&a));
        assert_eq!(listing(dir), vec![(format!("{a}.res"), false)]);
    }

    /// PD-04: the server of one mount (`start()`) answers a request `mount`
    /// with an error and mounts nothing: no new record, no new file in
    /// `ctl/`.
    #[test]
    fn the_server_of_one_mount_refuses_a_mount_request() {
        let dir = tempfile::tempdir().unwrap();
        let (src, store) = (dir.path().join("src"), dir.path().join("store"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"hello").unwrap();
        let app = app();
        crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
        let started = crate::mount::start(&app, &store, &crate::mount::StartArgs::default(), None).expect("start");
        let before = listing(&store.join(CTL_DIR));
        let err = send(&app, &store, mount_op(3)).unwrap_err().to_string();
        assert_eq!(err, no_more_mounts(&store));
        assert_eq!(no_more_mounts(Path::new("/s")), "this mount of /s does not add mounts");
        assert_eq!(listing(&store.join(CTL_DIR)), before, "no file of a new mount");
        assert_eq!(mount_records(&app, &store).unwrap().len(), 1, "one record: the mount itself");
        assert!(started.fs.shutdown(), "the final commit works");
        started.stop();
    }

    /// A mount ID made of the digit `c`.
    pub(crate) fn mid(c: char) -> String {
        c.to_string().repeat(32)
    }

    /// PD-05, T-60-02: the lock file of a mount has mode 0600 and the mount
    /// point with a line end as content; a symlink at its path is refused and
    /// not followed; the release removes the file and frees the lock.
    #[test]
    fn the_lock_of_a_mount_is_private_and_holds_the_mount_point() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prepared = prepare(&app(), tmp.path()).unwrap();
        let dir = prepared.dir().to_path_buf();
        let path = dir.join(format!("mount-{}.lock", mid('1')));
        let lock = take_mount_lock(&app(), tmp.path(), &mid('1'), Path::new("/m/a")).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"/m/a\n");
        assert!(probe_file(&path).is_live(), "the lock is held");
        lock.release();
        assert!(!path.exists(), "the release removes the file");
        let outside = tmp.path().join("outside");
        std::fs::write(&outside, b"keep").unwrap();
        symlink(&outside, dir.join(format!("mount-{}.lock", mid('2')))).unwrap();
        assert!(take_mount_lock(&app(), tmp.path(), &mid('2'), Path::new("/m/b")).is_err(), "O_NOFOLLOW refuses the link");
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep", "the target of the link is unchanged");
        assert!(take_mount_lock(&app(), tmp.path(), "../x", Path::new("/m/c")).is_err(), "not a mount ID");
        drop(prepared);
    }

    /// PD-05b, B1, T-60-25: a new `prepare` keeps the lock of a live mount and
    /// its record; it removes a free mount lock with its record and its end
    /// file, and every other stray file, as before.
    #[test]
    fn prepare_keeps_the_lock_and_the_record_of_a_live_mount() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = prepare(&app(), tmp.path()).unwrap().dir().to_path_buf();
        let live = take_mount_lock(&app(), tmp.path(), &mid('a'), Path::new("/m/a")).unwrap();
        std::fs::write(dir.join(format!("mount-{}.json", mid('a'))), b"{}").unwrap();
        let free = take_mount_lock(&app(), tmp.path(), &mid('b'), Path::new("/m/b")).unwrap();
        // The lock of `b` is freed, its file stays (a crash).
        drop(free);
        for name in [format!("mount-{}.lock", mid('b')), format!("mount-{}.json", mid('b')), format!("mount-{}.end", mid('b')), "stray.req".into(), format!("mount-{}.end", mid('a'))] {
            std::fs::write(dir.join(name), b"{}").unwrap();
        }
        // The two `.end` files are old: no client reads them any more.
        let old = SystemTime::now() - END_KEEP - Duration::from_secs(60);
        for id in [mid('a'), mid('b')] {
            File::options().write(true).open(dir.join(format!("mount-{id}.end"))).unwrap().set_modified(old).unwrap();
        }
        let again = prepare(&app(), tmp.path()).unwrap();
        let mut want = vec![(format!("mount-{}.json", mid('a')), false), (format!("mount-{}.lock", mid('a')), false), (MOUNTED_LOCK.to_owned(), false), (SERVER_LOCK.to_owned(), false)];
        want.sort();
        assert_eq!(listing(&dir), want, "only the files of the live mount and the two locks stay");
        drop(again);
        live.release();
    }

    /// WR-07 of the Phase 60 review: the `.end` of a joined mount that ended a
    /// moment ago stays through a `prepare` of a new store process (its client
    /// reads it at its next poll); an old one goes.
    #[test]
    fn prepare_keeps_a_young_end_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = prepare(&app(), tmp.path()).unwrap().dir().to_path_buf();
        let (young_end, old_end) = (dir.join(format!("mount-{}.end", mid('c'))), dir.join(format!("mount-{}.end", mid('d'))));
        write_mount_end(&app(), tmp.path(), &mid('c'), &MountEnd::new(None, Vec::new())).unwrap();
        write_mount_end(&app(), tmp.path(), &mid('d'), &MountEnd::new(None, Vec::new())).unwrap();
        File::options().write(true).open(&old_end).unwrap().set_modified(SystemTime::now() - END_KEEP - Duration::from_secs(1)).unwrap();
        let again = prepare(&app(), tmp.path()).unwrap();
        assert!(young_end.exists(), "the young end stays for its client");
        assert!(!old_end.exists(), "the old end goes");
        drop(again);
    }

    /// PD-05: `join` against a server of the test. The server takes the lock
    /// of the mount and answers; `on_mounted` gets the start lines; then the
    /// server writes `.end` and frees the lock; `join` returns the end lines
    /// and the error of `.end`, and `.end` is gone.
    #[test]
    fn join_returns_the_end_of_its_mount() {
        let (tmp, ctl, server) = held_server();
        let store = tmp.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let s = store.clone();
        std::thread::spawn(move || {
            let r = join(&app(), &s, Path::new("/m/b"), MountRoot::default(), Vec::new(), |id, lines| {
                let _ = started_tx.send((id.to_owned(), lines.to_vec()));
            });
            let _ = tx.send(r.map_err(|e| e.to_string()));
        });
        wait_for_request(&ctl);
        let start = vec![Line { stream: Stream::Out, text: "SliceFS mounted at /m/b".into() }];
        let mut lock = None;
        serve_once(&ctl, || false, |op, r| {
            assert!(matches!(op, Op::Mount { client_pid, .. } if client_pid == std::process::id()));
            lock = Some(take_mount_lock(&app(), &store, &mid('c'), Path::new("/m/b")).unwrap());
            r.answer(Ok(Reply::Mounted { mount_id: mid('c'), lines: start.clone() }), Vec::new());
        });
        assert_eq!(started_rx.recv_timeout(Duration::from_secs(10)).expect("the mount started"), (mid('c'), start));
        let end = vec![Line { stream: Stream::Out, text: "temp branch x removed".into() }];
        write_mount_end(&app(), &store, &mid('c'), &MountEnd::new(Some(Failed::from("the final commit failed".to_owned())), end.clone())).unwrap();
        lock.unwrap().release();
        let joined = rx.recv_timeout(Duration::from_secs(10)).expect("join ended").unwrap();
        assert_eq!(joined, Joined { mount_id: mid('c'), lines: end, error: Some("the final commit failed".into()), busy: false });
        assert_eq!(listing(&ctl), vec![(SERVER_LOCK.to_owned(), false)], "join removed .end");
        drop(server);
    }

    /// Owner answer Q2 (Plan 71-12): the `.end` record of a joined mount
    /// carries the busy fact. A busy failure writes `busy: true`, and the
    /// record round-trips. A record of the old shape (schema 1 with no
    /// `busy` field) parses as not busy. The client (`join`) gives the busy
    /// fact of the record it reads.
    #[test]
    fn a_mount_end_record_carries_the_busy_fact() {
        let text = "the store is busy: it made no progress for 7 s (no pack upload ended); the final commit at the unmount failed";
        let busy = Failed::of(&slicefs_traits::metadata::MetaError::busy(Some(Duration::from_secs(7)), None));
        let end = MountEnd::new(Some(Failed { text: text.to_owned(), busy: busy.busy }), Vec::new());
        assert!(end.busy, "a busy failure must give a busy record: {end:?}");
        assert_eq!(end.error.as_deref(), Some(text));
        let body = serde_json::to_vec(&end).unwrap();
        assert_eq!(serde_json::from_slice::<MountEnd>(&body).unwrap(), end, "the busy record round-trips");
        let plain = MountEnd::new(Some(Failed::from(text.to_owned())), Vec::new());
        assert!(!plain.busy, "a failure that is not busy gives no busy record");
        let old = br#"{"schema":1,"error":"the final commit failed","lines":[]}"#;
        let read: MountEnd = serde_json::from_slice(old).expect("a record of the old shape (no busy field) must parse");
        assert_eq!(read, MountEnd { schema: END_SCHEMA, error: Some("the final commit failed".to_owned()), lines: Vec::new(), busy: false });

        // The client reads the busy fact from the `.end` of its mount.
        let (tmp, ctl, server) = held_server();
        let store = tmp.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let s = store.clone();
        std::thread::spawn(move || {
            let _ = tx.send(join(&app(), &s, Path::new("/m/b"), MountRoot::default(), Vec::new(), |_, _| {}).map_err(|e| e.to_string()));
        });
        wait_for_request(&ctl);
        let mut lock = None;
        serve_once(&ctl, || false, |_, r| {
            lock = Some(take_mount_lock(&app(), &store, &mid('f'), Path::new("/m/b")).unwrap());
            r.answer(Ok(Reply::Mounted { mount_id: mid('f'), lines: Vec::new() }), Vec::new());
        });
        write_mount_end(&app(), &store, &mid('f'), &end).unwrap();
        lock.unwrap().release();
        let joined = rx.recv_timeout(Duration::from_secs(10)).expect("join ended").unwrap();
        assert_eq!(joined, Joined { mount_id: mid('f'), lines: Vec::new(), error: Some(text.to_owned()), busy: true });
        drop(server);
    }

    /// The store process writes `.end` and ends between the two probes of
    /// `join` (the mount lock still looks held, the server lock is free):
    /// `join` returns the end, not the error of an early end.
    #[test]
    fn join_reads_the_end_when_the_store_process_ends_after_it() {
        let (tmp, ctl, server) = held_server();
        let store = tmp.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let s = store.clone();
        let (seen_tx, seen_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(join(&app(), &s, Path::new("/m/b"), MountRoot::default(), Vec::new(), |_, _| {
                let _ = seen_tx.send(());
            }).map_err(|e| e.to_string()));
        });
        wait_for_request(&ctl);
        let mut lock = None;
        serve_once(&ctl, || false, |_, r| {
            lock = Some(take_mount_lock(&app(), &store, &mid('e'), Path::new("/m/b")).unwrap());
            r.answer(Ok(Reply::Mounted { mount_id: mid('e'), lines: Vec::new() }), Vec::new());
        });
        seen_rx.recv_timeout(Duration::from_secs(10)).expect("the mount started");
        write_mount_end(&app(), &store, &mid('e'), &MountEnd::new(None, Vec::new())).unwrap();
        drop(server);
        let joined = rx.recv_timeout(Duration::from_secs(10)).expect("join ended").unwrap();
        assert_eq!(joined, Joined { mount_id: mid('e'), lines: Vec::new(), error: None, busy: false });
        drop(lock);
    }

    /// PD-05: when the server lock goes free while the mount lock is still
    /// held, `join` ends with the error that the store process ended first.
    #[test]
    fn join_ends_when_the_store_process_ends_first() {
        let (tmp, ctl, server) = held_server();
        let store = tmp.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let s = store.clone();
        std::thread::spawn(move || {
            let _ = tx.send(join(&app(), &s, Path::new("/m/b"), MountRoot::default(), Vec::new(), |_, _| {}).map_err(|e| e.to_string()));
        });
        wait_for_request(&ctl);
        let mut lock = None;
        serve_once(&ctl, || false, |_, r| {
            lock = Some(take_mount_lock(&app(), &store, &mid('d'), Path::new("/m/b")).unwrap());
            r.answer(Ok(Reply::Mounted { mount_id: mid('d'), lines: Vec::new() }), Vec::new());
        });
        drop(server);
        let err = rx.recv_timeout(Duration::from_secs(10)).expect("join ended").unwrap_err();
        assert_eq!(err, format!("the store process of {} ended before this mount ended; the next mount of this root replays its write log", store.display()));
        drop(lock);
    }

    /// A ref link of a mount (R1).
    fn link(name: &str, kind: RefKindWord, access: AccessWord) -> RefLink {
        RefLink { schema: REF_SCHEMA, ref_id: Some(format!("id-of-{name}")), engine_name: name.to_owned(), kind, access }
    }

    /// The link as the reader gives it back.
    fn read_back(l: &RefLink) -> LinkRead {
        LinkRead { ref_id: l.ref_id.clone(), engine_name: Some(l.engine_name.clone()), kind: Some(l.kind), access: Some(l.access) }
    }

    /// R1: the ref link of a mount reads back with the values that the mount
    /// wrote; the file has mode 0600 and no temp file stays (a new file,
    /// then a rename). A ref ID that the mount cannot read stays unknown.
    /// The release removes the link and the lock.
    #[test]
    fn the_ref_link_of_a_mount_reads_back() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = tmp.path();
        let (dir, _server, mounted) = prepare(&app(), store).unwrap().into_parts();
        let lock = take_mount_lock(&app(), store, &mid('1'), Path::new("/m/a")).unwrap();
        let l = link("main", RefKindWord::Branch, AccessWord::ReadWrite);
        lock.write_link(&l).unwrap();
        let path = dir.join(format!("mount-{}.ref", mid('1')));
        assert_eq!(read_link(&path), Some(read_back(&l)));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!dir.join(format!("mount-{}.ref.tmp", mid('1'))).exists(), "no temp file stays");
        let unknown = RefLink { ref_id: None, ..link("tag1", RefKindWord::Tag, AccessWord::ReadOnly) };
        lock.write_link(&unknown).unwrap();
        assert_eq!(read_link(&path), Some(read_back(&unknown)), "the second write replaces the first");
        assert_eq!(read_link(&path).unwrap().ref_id, None, "an ID that the mount cannot read stays unknown");
        lock.release();
        assert!(!path.exists() && !dir.join(format!("mount-{}.lock", mid('1'))).exists(), "the release removes the link and the lock");
        drop(mounted);
    }

    /// R1, T-61-13: the reader of a ref link gives none for a symlink, a file
    /// over the cap, another `schema`, no `schema` and a body that is not a
    /// JSON object; a word that it does not know, or a value of a wrong
    /// type, is unknown for that value only.
    #[test]
    fn a_bad_ref_link_reads_as_none_or_unknown() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let at = |name: &str, body: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, body).unwrap();
            p
        };
        let good = at("good.ref", br#"{"schema":1,"ref_id":"r","engine_name":"main","kind":"branch","access":"read-write"}"#);
        std::os::unix::fs::symlink(&good, dir.join("link.ref")).unwrap();
        assert!(read_link(&dir.join("link.ref")).is_none(), "a symlink is not followed");
        let big = serde_json::to_vec(&serde_json::json!({"schema": 1, "engine_name": "x".repeat(MAX_RECORD as usize)})).unwrap();
        assert!(read_link(&at("big.ref", &big)).is_none(), "over the cap");
        assert!(read_link(&at("s2.ref", br#"{"schema":2,"engine_name":"main"}"#)).is_none(), "another schema");
        assert!(read_link(&at("s0.ref", br#"{"engine_name":"main"}"#)).is_none(), "no schema");
        assert!(read_link(&at("bad.ref", b"not json")).is_none(), "no JSON");
        assert!(read_link(&at("arr.ref", b"[1]")).is_none(), "no JSON object");
        let odd = read_link(&at("odd.ref", br#"{"schema":1,"ref_id":7,"engine_name":"main","kind":"shelf","access":"sometimes","extra":true}"#)).unwrap();
        assert_eq!(odd, LinkRead { ref_id: None, engine_name: Some("main".to_owned()), kind: None, access: None });
    }

    /// R1: `prepare` of a new store process keeps the ref link of a live
    /// mount and removes the link of a free lock and a link with no lock.
    /// The list of live mounts has the mount point and the link of each live
    /// lock; a link whose lock is free is not listed.
    #[test]
    fn a_ref_link_lives_with_its_lock() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = tmp.path();
        let (dir, server, mounted) = prepare(&app(), store).unwrap().into_parts();
        let live = take_mount_lock(&app(), store, &mid('1'), Path::new("/m/a\u{1b}b")).unwrap();
        let l = link("main", RefKindWord::Branch, AccessWord::ReadWrite);
        live.write_link(&l).unwrap();
        let ended = take_mount_lock(&app(), store, &mid('2'), Path::new("/m/b")).unwrap();
        ended.write_link(&link("b2", RefKindWord::Branch, AccessWord::ReadWrite)).unwrap();
        // The lock of mount 2 is free (its process ended with no release).
        drop(ended);
        // A link with no lock file.
        std::fs::write(dir.join(format!("mount-{}.ref", mid('3'))), br#"{"schema":1,"engine_name":"x"}"#).unwrap();
        let mounts = live_mounts(&app(), store).unwrap();
        assert_eq!(mounts, vec![MountHere { id: mid('1'), mountpoint: Some(PathBuf::from("/m/a\u{1b}b")), link: Some(read_back(&l)) }]);
        drop((server, mounted));
        let (_dir, _server, _mounted) = prepare(&app(), store).unwrap().into_parts();
        assert!(dir.join(format!("mount-{}.ref", mid('1'))).exists(), "the link of a live mount stays");
        for gone in [mid('2'), mid('3')] {
            assert!(!dir.join(format!("mount-{gone}.ref")).exists(), "the link of a free or missing lock goes");
        }
        // A live lock with no link yet: listed with no link.
        let bare = take_mount_lock(&app(), store, &mid('4'), Path::new("/m/c")).unwrap();
        let mounts = live_mounts(&app(), store).unwrap();
        assert_eq!(mounts.len(), 2);
        assert_eq!((mounts[1].mountpoint.as_deref(), &mounts[1].link), (Some(Path::new("/m/c")), &None));
        bare.release();
        live.release();
    }

    /// The live mount locks of a store: a held lock is listed; a lock file
    /// that no process holds and a record with no lock file are not. No
    /// `ctl/` folder: no mount.
    #[test]
    fn live_mount_locks_lists_only_held_locks() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = tmp.path();
        assert!(live_mount_locks(&app(), store).unwrap().is_empty(), "no ctl/: no mount");
        // A store process (`mounted.lock` held) with a record that has no
        // lock file (the root of a bare start).
        let (dir, _server, mounted) = prepare_keeping(store, &[&mid('a')]);
        let l1 = take_mount_lock(&app(), store, &mid('1'), Path::new("/m/1")).unwrap();
        let l2 = take_mount_lock(&app(), store, &mid('2'), Path::new("/m/2")).unwrap();
        // A lock file that no process holds.
        std::fs::write(dir.join(format!("mount-{}.lock", mid('3'))), b"/m/3\n").unwrap();
        let mut live = live_mount_locks(&app(), store).unwrap();
        live.sort();
        assert_eq!(live, vec![mid('1'), mid('2')]);
        l2.release();
        assert_eq!(live_mount_locks(&app(), store).unwrap(), vec![mid('1')], "a released lock is not listed");
        l1.release();
        assert!(live_mount_locks(&app(), store).unwrap().is_empty());
        drop(mounted);
    }

    /// WR-02 of the Phase 60 review: a lock file that cannot be opened (no
    /// permission) is no free lock. The list is an error that names the
    /// file; it does not show a mount as gone when it cannot tell.
    #[test]
    fn a_lock_that_cannot_be_probed_fails_the_list() {
        if euid() == 0 {
            // root opens a file of mode 0 too: nothing to check here.
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let store = tmp.path();
        std::fs::create_dir(store.join(CTL_DIR)).unwrap();
        let lock = store.join(CTL_DIR).join(format!("mount-{}.lock", mid('7')));
        std::fs::write(&lock, b"/m/7\n").unwrap();
        std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o000)).unwrap();
        let e = live_mount_locks(&app(), store).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::PermissionDenied, "{e}");
        assert!(e.to_string().contains(&lock.display().to_string()), "the error names the file: {e}");
        std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(live_mount_locks(&app(), store).unwrap().is_empty(), "readable and free: no mount");
    }

    /// `prepare` of `store` that keeps the records of `ids` (it removes the
    /// records of free mounts: write them back after it).
    fn prepare_keeping(store: &Path, ids: &[&str]) -> (PathBuf, Option<header::Flock>, Option<header::Flock>) {
        let parts = prepare(&app(), store).unwrap().into_parts();
        for id in ids {
            write_mount_record_as(&parts.0, id, &MountRecord::sample()).unwrap();
        }
        parts
    }

    /// PD-14 (D2): a store process of 2.7 or older does not know the request
    /// `mount` and answers with the parse error of its `read_request`. The
    /// client says that the store process is an older release.
    #[test]
    fn an_older_store_process_gives_the_older_release_text() {
        let (tmp, ctl, server) = held_server();
        let store = tmp.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let s = store.clone();
        std::thread::spawn(move || {
            let _ = tx.send(join(&app(), &s, Path::new("/m/b"), MountRoot::default(), Vec::new(), |_, _| {}).map_err(|e| e.to_string()));
        });
        wait_for_request(&ctl);
        serve_once(&ctl, || false, |_, r| {
            let id = r.id().to_string();
            r.answer(Err(format!("request {id} does not parse: unknown variant `mount`, expected `commit` at line 1 column 40")), Vec::new());
        });
        let err = rx.recv_timeout(Duration::from_secs(10)).expect("join ended").unwrap_err();
        assert_eq!(err, older_release(&store, "request x does not parse: unknown variant".into()).to_string());
        assert_eq!(
            older_release(Path::new("/s"), "request x does not parse: unknown variant".into()).to_string(),
            "the running store process of /s is an older SliceFS release; it cannot add a mount. Unmount its mount, then mount again with this release"
        );
        // Another error stays as it is.
        let other: Box<dyn Error> = "request x is over 1048576 bytes".into();
        assert_eq!(older_release(&store, other).to_string(), "request x is over 1048576 bytes");
        drop(server);
    }

    /// PD-15 (T-60-06): a request `mount` of another user is refused; the
    /// owner of the request file must be the user of the store process.
    #[test]
    fn a_mount_request_of_another_user_is_refused() {
        let id = id(9);
        assert_eq!(check_request_owner(&id, 501, 501), Ok(()));
        let err = check_request_owner(&id, 502, 501).unwrap_err();
        assert_eq!(err, format!("request {id} belongs to another user (uid 502); the store process takes a mount request only from its own user (uid 501)"));
    }

    /// A copy of the handle of the server lock (a child process that
    /// another thread starts holds one until its exec ends) does not keep
    /// the lock after the drop: the next server start takes it at once.
    #[test]
    fn a_copy_of_the_handle_does_not_keep_the_server_lock() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prepared = prepare(&app(), tmp.path()).unwrap();
        let path = prepared.dir.join(SERVER_LOCK);
        let copy = prepared.lock.as_ref().unwrap().0.try_clone().unwrap();
        drop(prepared);
        // One try on a new open: the lock is free at once, with no retry.
        let probe = File::open(&path).unwrap();
        probe.try_lock().expect("the server lock is free at once after the drop");
        probe.unlock().unwrap();
        drop(probe);
        assert!(!server_live(&app(), tmp.path()), "no server after the drop");
        prepare(&app(), tmp.path()).expect("the lock is free");
        drop(copy);
    }

    /// Review WR-03: a `ctl` folder of another user refuses the mount, with
    /// a text that names the folder and the owner.
    #[test]
    fn a_ctl_folder_of_another_user_is_refused() {
        let store = Path::new("/s");
        assert!(check_owner(store, 501, 501).is_ok());
        assert_eq!(check_owner(store, 0, 501).unwrap_err().to_string(), "/s/ctl belongs to another user (uid 0); remove it, then mount again");
    }

    /// Review WR-03: a `server.lock` that is a symlink is removed at the
    /// start, and the server makes no file at the target of the link.
    #[test]
    fn a_symlink_server_lock_is_removed_and_not_followed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctl = tmp.path().join(CTL_DIR);
        std::fs::DirBuilder::new().mode(0o700).create(&ctl).unwrap();
        let outside = tmp.path().join("outside");
        symlink(&outside, ctl.join(SERVER_LOCK)).unwrap();
        let prepared = prepare(&app(), tmp.path()).unwrap();
        assert!(!outside.exists(), "no file at the target of the link");
        assert!(std::fs::symlink_metadata(ctl.join(SERVER_LOCK)).unwrap().file_type().is_file(), "server.lock is a regular file now");
        drop(prepared);
    }

    /// Review WR-03: a `server.lock` that is a folder is removed at the
    /// start, and the server takes a new lock file.
    #[test]
    fn a_folder_server_lock_is_removed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctl = tmp.path().join(CTL_DIR);
        std::fs::create_dir_all(ctl.join(SERVER_LOCK).join("x")).unwrap();
        let prepared = prepare(&app(), tmp.path()).unwrap();
        assert!(std::fs::symlink_metadata(ctl.join(SERVER_LOCK)).unwrap().file_type().is_file());
        drop(prepared);
    }

    /// Review WR-03: a symlink at `<id>.res.tmp` is not followed. The reply
    /// goes to a new file, and the target of the link stays as it was.
    #[test]
    fn the_reply_does_not_follow_a_symlink() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("ctl");
        std::fs::create_dir(&dir).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::write(&outside, b"keep").unwrap();
        let a = id(1);
        std::fs::write(dir.join(format!("{a}.req")), body(&a)).unwrap();
        symlink(&outside, dir.join(format!("{a}.res.tmp"))).unwrap();
        serve_once(&dir, || false, at_once(|_| (Ok(ok_reply()), Vec::new())));
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep", "the target of the link is unchanged");
        assert!(std::fs::symlink_metadata(dir.join(format!("{a}.res"))).unwrap().file_type().is_file());
        assert_eq!(response(&dir, &a).result, Outcome::Ok(ok_reply()));
        assert_eq!(listing(&dir), vec![(format!("{a}.res"), false)], "only the reply stays");
    }

    /// Review WR-03: a `<id>.res.tmp` that is a folder is not removed, and
    /// the reply fails: no `.res` comes, and the claim goes.
    #[test]
    fn a_folder_at_the_reply_path_fails_the_reply() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let a = id(1);
        std::fs::write(dir.join(format!("{a}.req")), body(&a)).unwrap();
        std::fs::create_dir_all(dir.join(format!("{a}.res.tmp")).join("x")).unwrap();
        serve_once(dir, || false, at_once(|_| (Ok(ok_reply()), Vec::new())));
        assert_eq!(listing(dir), vec![(format!("{a}.res.tmp"), false)], "no reply, no claim");
    }

    /// The names of the record files in `dir`.
    fn record_names(dir: &Path) -> Vec<String> {
        listing(dir).into_iter().map(|(n, _)| n).filter(|n| is_record_name(n)).collect()
    }

    /// PD-05: two record files give two entries in the order of their
    /// names; the reader takes only regular files with a record name.
    #[test]
    fn mount_records_lists_every_record_in_name_order() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prepared = prepare(&app(), tmp.path()).unwrap();
        let dir = prepared.dir().to_path_buf();
        let one = MountRecord { workers: Some(1), ..MountRecord::sample() };
        let two = MountRecord { workers: Some(2), ..MountRecord::sample() };
        let mut pairs = [(write_mount_record(&dir, &one).unwrap(), one), (write_mount_record(&dir, &two).unwrap(), two)];
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(record_names(&dir).len(), 2);
        let want: Vec<RecordRead> = pairs.iter().map(|(_, r)| RecordRead::Recorded(object(r))).collect();
        assert_eq!(mount_records(&app(), tmp.path()).unwrap(), want);
        // Names and entries that are not records are skipped.
        std::fs::write(dir.join("mount-xyz.json"), b"{}").unwrap();
        std::fs::write(dir.join(format!("mount-{}.json", "A".repeat(32))), b"{}").unwrap();
        symlink(&pairs[0].0, dir.join(format!("mount-{}.json", "f".repeat(32)))).unwrap();
        std::fs::create_dir(dir.join(format!("mount-{}.json", "e".repeat(32)))).unwrap();
        assert_eq!(mount_records(&app(), tmp.path()).unwrap().len(), 2, "only the two regular record files");
        drop(prepared);
    }

    /// The JSON object of `rec`, as the reader gives it.
    fn object(rec: &MountRecord) -> serde_json::Map<String, serde_json::Value> {
        match serde_json::to_value(rec).unwrap() {
            serde_json::Value::Object(m) => m,
            other => panic!("not an object: {other}"),
        }
    }

    /// PD-05, T-58-14: a record over 64 KiB, a record that does not parse
    /// and a record with no number `schema` are unreadable; a record of
    /// another schema is unknown-schema; a record with a field that this
    /// build does not know, or with fewer fields (review WR-05), still reads.
    #[test]
    fn a_bad_record_file_is_named_not_an_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prepared = prepare(&app(), tmp.path()).unwrap();
        let dir = prepared.dir().to_path_buf();
        let name = |c: char| dir.join(format!("mount-{}.json", c.to_string().repeat(32)));
        std::fs::write(name('1'), vec![b' '; 70 << 10]).unwrap();
        std::fs::write(name('2'), br#"{"schema":2}"#).unwrap();
        let mut newer = serde_json::to_value(MountRecord::sample()).unwrap();
        newer["a_field_of_a_newer_release"] = serde_json::json!(7);
        std::fs::write(name('3'), serde_json::to_vec(&newer).unwrap()).unwrap();
        std::fs::write(name('4'), b"{").unwrap();
        std::fs::write(name('5'), br#"{"schema":1}"#).unwrap();
        std::fs::write(name('6'), br#"{"schema":"1","access":"read-write"}"#).unwrap();
        std::fs::write(name('7'), br#"[1]"#).unwrap();
        let got = mount_records(&app(), tmp.path()).unwrap();
        let only_schema = object(&MountRecord::sample()).into_iter().filter(|(k, _)| k == "schema").collect();
        let newer = match newer {
            serde_json::Value::Object(m) => m,
            _ => unreachable!(),
        };
        assert_eq!(got, [RecordRead::Unreadable, RecordRead::UnknownSchema, RecordRead::Recorded(newer), RecordRead::Unreadable, RecordRead::Recorded(only_schema), RecordRead::Unreadable, RecordRead::Unreadable]);
        drop(prepared);
    }

    /// The rewrite replaces the whole body through a temp file and a rename;
    /// the remove takes the file away, and a second remove is no error.
    #[test]
    fn a_record_is_rewritten_whole_and_removed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = write_mount_record(tmp.path(), &MountRecord::sample()).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600, "the record is private");
        let run = MountRecord { workers: Some(4), workers_from: Some(WorkersFrom::Set), backend: Some(BackendWord::Fskit), fuse_t_version: Some("1.2.9".to_owned()), ..MountRecord::sample() };
        rewrite_mount_record(&path, &run).unwrap();
        assert_eq!(read_record(&path), RecordRead::Recorded(object(&run)));
        assert_eq!(listing(tmp.path()).len(), 1, "no temp file stays");
        remove_mount_record(&path);
        remove_mount_record(&path);
        assert!(listing(tmp.path()).is_empty());
        assert!(mount_records(&app(), Path::new("s3://")).is_err(), "a store path that does not parse");
    }

    /// #433: `unmount` gets the recorded pid only while the mount holds
    /// `mounted.lock`. A free lock means an old pid, and a new mount clears
    /// the pid of the mount before it.
    #[test]
    fn the_recorded_pid_is_read_only_while_the_mount_holds_its_lock() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prepared = prepare(&app(), tmp.path()).unwrap();
        assert_eq!(mount_pid(&app(), tmp.path()), None, "no pid recorded");
        record_pid(prepared.mounted.as_ref().unwrap(), 4242).unwrap();
        assert_eq!(mount_pid(&app(), tmp.path()), Some(4242));
        record_pid(prepared.mounted.as_ref().unwrap(), 77).unwrap();
        assert_eq!(mount_pid(&app(), tmp.path()), Some(77), "a shorter pid replaces all of the longer one");
        drop(prepared);
        assert_eq!(mount_pid(&app(), tmp.path()), None, "the lock is free: the pid is old");
        let again = prepare(&app(), tmp.path()).unwrap();
        assert_eq!(mount_pid(&app(), tmp.path()), None, "the new mount cleared the old pid");
        drop(again);
    }

    /// #433: a pid with no line end (a write that is not complete) is not
    /// used.
    #[test]
    fn a_pid_with_no_line_end_is_not_used() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prepared = prepare(&app(), tmp.path()).unwrap();
        prepared.mounted.as_ref().unwrap().0.set_len(0).unwrap();
        std::os::unix::fs::FileExt::write_all_at(&prepared.mounted.as_ref().unwrap().0, b"4242", 0).unwrap();
        assert_eq!(mount_pid(&app(), tmp.path()), None);
        drop(prepared);
    }

    /// Owner answer Q2, A9: a busy reply of the server (`"busy"` on the
    /// wire, schema 1) gives an error whose text is the text of the server
    /// (the line that the CLI prints names the stall limit) and whose source
    /// is `MetaError::Busy`, so the CLI exits 75. The notes of the reply do
    /// not go into the error.
    #[test]
    fn a_busy_reply_keeps_the_text_of_the_server() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let a = id(41);
        let text = "commit failed: the store is busy: it made no progress for 60 s (no pack upload ended); try the call again";
        write_reply(dir, &a, Outcome::Busy(text.to_owned()), vec!["note: an ended ref was removed".to_owned()]);
        let body = std::fs::read_to_string(dir.join(format!("{a}.res"))).unwrap();
        assert!(body.contains(r#""busy":"#) && body.contains(r#""schema":1"#), "the wire form: {body}");
        let e = match take_response(&dir.join(format!("{a}.res")), &a).unwrap() {
            Some(Err(e)) => e,
            Some(Ok(r)) => panic!("an error, not {r:?}"),
            None => panic!("no reply"),
        };
        assert_eq!(e.to_string(), text, "the error prints the text of the server");
        assert!(crate::is_busy_error(&*e), "the error has no MetaError::Busy in its chain: {e:?}");
        let source = e.source().expect("the busy error has a source");
        assert!(
            matches!(source.downcast_ref::<slicefs_traits::metadata::MetaError>(), Some(slicefs_traits::metadata::MetaError::Busy { .. })),
            "the source is not MetaError::Busy: {source:?}"
        );
        // An error reply stays a plain text with no busy fact.
        let b = id(42);
        write_reply(dir, &b, Outcome::Error("commit failed: no such ref".to_owned()), Vec::new());
        let plain = match take_response(&dir.join(format!("{b}.res")), &b).unwrap() {
            Some(Err(e)) => e,
            other => panic!("an error, not {:?}", other.map(|r| r.map(|(reply, _)| reply))),
        };
        assert_eq!(plain.to_string(), "commit failed: no such ref");
        assert!(!crate::is_busy_error(&*plain), "a plain error reply is not busy");
    }
}
