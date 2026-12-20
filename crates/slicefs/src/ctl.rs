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
//! on this machine, and it keeps a second mount of another branch off the
//! store on this machine. The mount clears the content of `mounted.lock` when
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
//! thread starts last ([`start_server`]). The cleanup comes before the locks,
//! so it never removes the request of a client that saw the lock (Pitfall 5); a
//! stale request of a crashed mount never runs. A mount of a store that this
//! release can only read writes no data, so it makes no `ctl/` and starts no
//! server (F7).
//!
//! A mount that holds `mounted.lock` also writes one record file
//! `ctl/mount-<32 hex>.json` (PD-05, [`MountRecord`]): its options as typed
//! values (numbers, flags, fixed words), with no path, no ref name and no host
//! or user name. `slicefs report` lists the records ([`mount_records`]), and
//! only while `mounted.lock` is held. The mount start writes the record after
//! [`prepare`] ([`write_mount_record`]); `Started::stop` removes it before it
//! frees the lock ([`remove_mount_record`]); [`prepare`] removes a stale one
//! of a crashed mount with the other files. [`serve_once`] takes only
//! `<id>.req` names, so it never reads a record.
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
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use metadata::names::RefId;
use serde::{Deserialize, Serialize};
use crate::{Hashers, HostPlaces, MountServices, StoreOpener};

use crate::commit_timer;
use crate::filesystem::SliceFsFilesystem;
use crate::header::{self, Want};
use crate::stop::StopSignal;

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
}

/// The result of a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Ok(Reply),
    Error(String),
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
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// `ctl/mounted.lock`, held (`None` on a file system with no `flock`).
    #[cfg(test)]
    pub(crate) fn mounted_lock(&self) -> Option<&header::Flock> {
        self.mounted.as_ref()
    }
}

/// The first part of a server start: `ctl/` with mode 0700, every file in
/// it except the regular files `server.lock` and `mounted.lock` removed, then
/// the exclusive locks on both. A `ctl` that is not a directory, or that
/// belongs to another user than the user of the mount, refuses the mount (the
/// spool is private: review WR-03). The open of a lock file follows no symlink.
/// The folder is the `ctl/` folder of `places` for the store (the folder that
/// [`send`] and [`mount_live`] find); [`start_server`] serves the same one.
pub(crate) fn prepare(places: &impl HostPlaces, store: &Path) -> Result<Prepared, Box<dyn Error>> {
    let dir = ctl_dir_in(places, store)?;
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
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        // `file_type` does not follow a symlink.
        if (entry.file_name() == SERVER_LOCK || entry.file_name() == MOUNTED_LOCK) && entry.file_type().is_ok_and(|t| t.is_file()) {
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
    let t = Instant::now();
    loop {
        match file.0.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) if t.elapsed() < LOCK_RETRY => std::thread::sleep(LOCK_STEP),
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!("{}/{CTL_DIR}/{name} is held by another process", store.display()).into());
            }
            Err(std::fs::TryLockError::Error(e)) if e.kind() == ErrorKind::Unsupported => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

/// Refuse when a mount of `store` on this machine holds `mounted.lock` of
/// the `ctl/` folder `dir` ([`mount_live`]). The engine lease fences only the
/// writers of one branch, so this host-local lock is what keeps a second mount
/// of another branch off the store on this machine. [`prepare`] looks before it
/// cleans `ctl/`.
fn refuse_live_mount(dir: &Path, store: &Path) -> Result<(), Box<dyn Error>> {
    if probe_file(&dir.join(MOUNTED_LOCK)).is_live() {
        return Err(format!("{}/{CTL_DIR}/{MOUNTED_LOCK} is held by another process: another mount of this store runs on this machine", store.display()).into());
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

/// The last part of a server start: spawn the thread `slicefs-ctl`. The
/// handle and the stop signal go to the file system
/// ([`SliceFsFilesystem::stop_ctl`]). The thread owns the server lock, as
/// before: the lock ends with the thread. The lock `mounted.lock` is returned
/// (`None` on a file system with no `flock`): the caller keeps it until the
/// mount has ended, also after the thread. A failed spawn drops the locks.
pub(crate) fn start_server<A: MountServices>(app: &A, fs: &Arc<SliceFsFilesystem>, store: &Path, prepared: Prepared) -> std::io::Result<Option<header::Flock>> {
    let Prepared { dir, lock, mounted } = prepared;
    let weak: Weak<SliceFsFilesystem> = Arc::downgrade(fs);
    let store = store.to_path_buf();
    let app = app.clone();
    // real time: real client processes (slicefs root ...) write this spool; a manual clock would never serve them
    let stop = StopSignal::new();
    let signal = Arc::clone(&stop);
    let h = std::thread::Builder::new().name("slicefs-ctl".into()).spawn(move || {
        // The thread owns the server lock: it ends with the thread.
        let _lock = lock;
        loop {
            if signal.wait(POLL) {
                break;
            }
            let Some(fs) = weak.upgrade() else { break };
            if fs.is_shut_down() {
                continue;
            }
            // A stop with no shutdown first (a crash, `Started::stop`) also
            // ends the claims: the stop waits for at most one request.
            serve_once(&dir, || fs.is_shut_down() || signal.is_stopped(), |op| handle(&app, &fs, &store, op));
        }
    })?;
    fs.set_ctl_thread(h, stop);
    Ok(mounted)
}

/// Run one request on the mount `fs` of `store`, with the services of `app`.
/// The notes go with the reply and with an error.
fn handle(app: &(impl StoreOpener + HostPlaces + Hashers), fs: &SliceFsFilesystem, store: &Path, op: Op) -> (Result<Reply, String>, Vec<String>) {
    match op {
        Op::Commit { sel, message, snapshot, name } => {
            let mut notes = Vec::new();
            let r = commit(app, fs, store, sel.as_deref(), message, snapshot, name.as_deref(), &mut notes);
            (r.map_err(|e| e.to_string()), notes)
        }
    }
}

/// The reply of a commit request that meets a mount after the start of its
/// shutdown (F2): the final commit of the unmount holds the writes.
const ENDING: &str = "the mount is ending; its final commit holds the writes; run root list after the unmount to see the commit";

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
///    write; else the commit of the commit timer and the unmount
///    ([`commit_timer::commit_now`]), which returns after the sync. Another
///    ref: its head, no write;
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
        match commit_timer::commit_now(fs, &fs.commit_gate(), message, &head).map_err(|e| format!("commit failed: {e}"))? {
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

/// Serve every request in `dir` once, the oldest first (UUIDv7 names sort
/// by time). A panic in `handle` is caught: the request gets an error reply,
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
    mut handle: impl FnMut(Op) -> (Result<Reply, String>, Vec<String>),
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
        let (result, notes) = match read_request(&running, &id) {
            Ok(op) => match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(op))) {
                Ok((Ok(reply), notes)) => (Outcome::Ok(reply), notes),
                Ok((Err(e), notes)) => (Outcome::Error(e), notes),
                Err(panic) => (Outcome::Error(panic_text(&id, panic.as_ref())), Vec::new()),
            },
            Err(e) => (Outcome::Error(e), Vec::new()),
        };
        let response = Response { schema: SCHEMA, id: id.to_string(), result, notes };
        let written = serde_json::to_vec(&response).map_err(std::io::Error::other).and_then(|body| write_file(dir, &format!("{id}.res"), &body));
        if let Err(e) = written {
            eprintln!("[slicefs-ctl] the reply to request {id} failed: {e}");
        }
        let _ = std::fs::remove_file(&running);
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
    Ok(req.op)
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
        Server::Unknown(e) => Err(format!(
            "{} cannot be read ({e}), so the command cannot tell whether a mount runs on this store; run it as the user of the mount",
            server_lock_path(app, store)?.display()
        )
        .into()),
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

/// What [`mount_records`] found in one record file.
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
    name.strip_prefix(RECORD_PREFIX)
        .and_then(|r| r.strip_suffix(RECORD_SUFFIX))
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// Write `rec` into a new record file of the `ctl/` folder `dir`, named
/// `mount-<32 hex>.json` from 16 random bytes ([`write_file`]: a temp file
/// with mode 0600 and `create_new`, then a rename). Returns its path.
pub(crate) fn write_mount_record(dir: &Path, rec: &MountRecord) -> std::io::Result<PathBuf> {
    let id = crate::content::random_bytes::<16>()?;
    let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
    let name = format!("{RECORD_PREFIX}{hex}{RECORD_SUFFIX}");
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
pub(crate) fn mount_records(places: &impl HostPlaces, store: &Path) -> std::io::Result<Vec<RecordRead>> {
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
    Ok(names.iter().map(|n| read_record(&dir.join(n))).collect())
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
        std::thread::sleep(POLL);
    }
}

/// The answer type of [`send`].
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
    }))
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
mod tests {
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
        serve_once(&dir, || false, |_| panic!("no request may run"));
        assert_eq!(listing(&dir), before, "nothing was claimed or written");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), body(&id(9)), "the target of the link is unchanged");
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
        serve_once(dir, || false, |_| panic!("no request may run"));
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
        serve_once(dir, || false, |op| {
            assert_eq!(op, commit_op());
            order.push(listing(dir).into_iter().filter(|(n, _)| n.ends_with(".running")).map(|(n, _)| n).collect::<Vec<_>>());
            (Ok(ok_reply()), vec!["note".to_string()])
        });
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
        serve_once(dir, || false, |_| {
            n += 1;
            assert!(n > 1, "a test panic");
            (Ok(ok_reply()), Vec::new())
        });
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
        serve_once(dir, || true, |_| panic!("no request may run"));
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
        serve_once(&dir, || false, |_| (Ok(ok_reply()), Vec::new()));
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
        serve_once(dir, || false, |_| (Ok(ok_reply()), Vec::new()));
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
}
