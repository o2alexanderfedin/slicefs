//! The request spool of a mount (D17, LIVE-01): the root and pin commands
//! ask a live mount through files in `<store>/ctl/`.
//!
//! A request is one file, named by a UUIDv7:
//! 1. the client writes `<id>.req.tmp` and renames it to `<id>.req`;
//! 2. the server claims it with a rename to `<id>.running` (one server, so
//!    the rename is the claim), runs it, writes `<id>.res.tmp`, renames it
//!    to `<id>.res`, and removes `<id>.running`;
//! 3. the client reads `<id>.res` and removes it.
//!
//! The reply to a list request (`root list`, `pin list`) has a second file:
//! the raw registry checkpoint in `<id>.res.bin` (`<id>.res.bin.tmp`, then a
//! rename), written before `<id>.res`. The JSON reply holds only its length,
//! so neither side holds a hex copy (Phase 35 review IN-06).
//!
//! The body is JSON with `schema` 1. Both sides look every [`POLL`]. No
//! reply is synced: a reply is not durable state.
//!
//! One thread (`slicefs-ctl`) serves the requests, one at a time. The thread holds an
//! exclusive `flock` on `ctl/server.lock` for its whole life; that lock is
//! the sign of a live server. The kernel frees it when the process ends,
//! also at a crash. A client sends only when the lock is held, and on each
//! poll it probes the lock again: a free lock means that the mount ended.
//!
//! A mount start (a writable mount, and a tag or pin mount of a writable
//! store) does three steps in this order, after the root lock and before
//! the flusher and the commit timer start ([`prepare`]):
//! make `ctl/` with mode 0700 (or set that mode; a `ctl/` of another user
//! refuses the mount), remove every file in it except a regular
//! `server.lock`, then take the lock. The thread starts last
//! ([`start_server`]). The cleanup comes before the lock, so it never
//! removes the request of a client that saw the lock (Pitfall 5); a stale
//! request of a crashed mount never runs. A mount of a store that this
//! release can only read writes nothing, so it makes no `ctl/` and starts no
//! server (F7).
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
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use metadata::registry::RefId;
use metadata::store::DictMetadataStore;
use serde::{Deserialize, Serialize};
use slicefs_traits::key::ObjectKey;

use crate::commit_timer;
use crate::expiry;
use crate::filesystem::SliceFsFilesystem;
use crate::header::{self, StoreLock, Want};
use crate::stop::StopSignal;

/// The spool folder in the store.
pub(crate) const CTL_DIR: &str = "ctl";
/// The lock file of the server, in [`CTL_DIR`].
pub(crate) const SERVER_LOCK: &str = "server.lock";
/// How often the server and the client look for a file.
pub(crate) const POLL: Duration = Duration::from_millis(200);
/// The largest request body that the server reads.
pub(crate) const MAX_BODY: u64 = 1 << 20;
/// The version of the request and reply JSON.
pub(crate) const SCHEMA: u32 = 1;

/// How long the server tries to take its lock: a client probe holds it
/// shared for a moment (as `header::try_store_lock`).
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

/// What a request asks for. Later plans add one kind each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Op {
    /// The registry of the mount (`root list`, `pin list`).
    List,
    /// `root commit` (ROOT-06): commit the ref that `sel` names (`None`: the
    /// mounted ref) with `message`; with `snapshot`, a tag named `name` at
    /// the commit, in the same request.
    Commit { sel: Option<String>, message: Option<String>, snapshot: bool, name: Option<String> },
    /// `root set`: set the property `key` of the ref that `sel` names.
    Set { sel: String, key: String, value: Option<String> },
    /// `root unset`: remove the property `key` of the ref that `sel` names.
    Unset { sel: String, key: String },
    /// `root clone`: a ref of `kind` at the last commit of `source`.
    Clone { source: String, name: Option<String>, kind: crate::cli::CloneKind },
    /// `root create`: a branch named `name` at a new commit of an empty
    /// tree.
    Create { name: Option<String> },
    /// `root delete` of the ref that `sel` names.
    Delete { sel: String, force: bool },
    /// `pin add`: a pin at the commit `hash` or at the target of the ref
    /// `from_ref`, with `name` and the TTL `ttl`.
    PinAdd { hash: Option<String>, from_ref: Option<String>, name: Option<String>, ttl: Option<String> },
    /// `pin rm` of the pin that `sel` names.
    PinRm { sel: String },
}

/// The answer to an [`Op`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reply {
    /// The registry. The bytes of `Registry::encode_checkpoint` go in the
    /// file `<id>.res.bin`, not in the JSON: the JSON has only their length
    /// `len`. `checkpoint` holds the bytes in RAM on each side (the server
    /// before the write, the client after the read).
    Registry {
        len: u64,
        #[serde(skip)]
        checkpoint: Vec<u8>,
    },
    /// The result of [`Op::Commit`]: the fields of the JSON line of `root
    /// commit` (the ref ID, the hash, a new commit object, the tag ID).
    Committed { r#ref: String, commit: String, new: bool, tag: Option<String> },
    /// The result of [`Op::Set`] and [`Op::Unset`]: the JSON line of the
    /// command.
    PropChanged(crate::roots::PropChanged),
    /// The result of [`Op::Clone`] and [`Op::Create`]: the JSON line of the
    /// command.
    Created(crate::roots::Created),
    /// The result of [`Op::Delete`]: the removed ref.
    Deleted(crate::roots::DeletedRef),
    /// The result of [`Op::PinAdd`]: the JSON line of the command.
    Pinned(crate::pins::Pinned),
    /// The result of [`Op::PinRm`]: the JSON line of the command.
    Removed(crate::pins::Removed),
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

/// The lock of a server that is not started yet (see [`prepare`]). A drop
/// frees the lock.
pub(crate) struct Prepared {
    /// `None` on a file system with no `flock` (F4).
    lock: Option<header::Flock>,
}

/// The first part of a server start: `ctl/` with mode 0700, every file in
/// it except a regular `server.lock` removed, then the exclusive lock on
/// `server.lock`. A `ctl` that is not a directory, or that belongs to
/// another user than the user of the mount, refuses the mount (the spool
/// is private: review WR-03). The open of `server.lock` follows no symlink.
pub(crate) fn prepare(store: &Path) -> Result<Prepared, Box<dyn Error>> {
    let dir = store.join(CTL_DIR);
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
        if entry.file_name() == SERVER_LOCK && entry.file_type().is_ok_and(|t| t.is_file()) {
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
    let path = dir.join(SERVER_LOCK);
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
            Ok(()) => return Ok(Prepared { lock: Some(file) }),
            Err(std::fs::TryLockError::WouldBlock) if t.elapsed() < LOCK_RETRY => std::thread::sleep(LOCK_STEP),
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!("{}/{CTL_DIR}/{SERVER_LOCK} is held by another process", store.display()).into());
            }
            Err(std::fs::TryLockError::Error(e)) if e.kind() == ErrorKind::Unsupported => return Ok(Prepared { lock: None }),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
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
fn euid() -> u32 {
    // SAFETY: `geteuid` takes no argument, touches no memory of the caller
    // and always succeeds (POSIX).
    unsafe { libc::geteuid() }
}

/// The last part of a server start: spawn the thread `slicefs-ctl`. It owns
/// the lock of `prepared`, so the lock ends with the thread. The handle and
/// the stop signal go to the file system ([`SliceFsFilesystem::stop_ctl`]).
/// The node ID of the store (for the commit of `root create`) is read here,
/// once.
pub(crate) fn start_server(fs: &Arc<SliceFsFilesystem>, store: &Path, prepared: Prepared) -> std::io::Result<()> {
    let node_id = crate::mount::node_of(header::check(store, Want::Read)?.header.as_ref()).map_err(|e| std::io::Error::other(e.to_string()))?;
    let weak: Weak<SliceFsFilesystem> = Arc::downgrade(fs);
    let store = store.to_path_buf();
    let dir = store.join(CTL_DIR);
    let stop = StopSignal::new();
    let signal = Arc::clone(&stop);
    let h = std::thread::Builder::new().name("slicefs-ctl".into()).spawn(move || {
        let lock = prepared.lock;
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
            serve_once(&dir, || fs.is_shut_down() || signal.is_stopped(), |op| handle(&fs, &store, node_id, op));
        }
        // The lock goes last, after the last reply.
        drop(lock);
    })?;
    fs.set_ctl_thread(h, stop);
    Ok(())
}

/// Run one request on the mount `fs` of `store` (whose node ID is
/// `node_id`). The notes go with the reply and with an error.
fn handle(fs: &SliceFsFilesystem, store: &Path, node_id: [u8; 16], op: Op) -> (Result<Reply, String>, Vec<String>) {
    match op {
        // The clone of the registry is dropped at the end of the statement,
        // so the checkpoint bytes are the only copy while they are written.
        Op::List => (Ok(registry_reply(fs.meta().registry().encode_checkpoint())), Vec::new()),
        Op::Commit { sel, message, snapshot, name } => {
            let mut notes = Vec::new();
            let r = commit(fs, store, sel.as_deref(), message, snapshot, name.as_deref(), &mut notes);
            (r.map_err(|e| e.to_string()), notes)
        }
        Op::Set { sel, key, value } => {
            let mut notes = Vec::new();
            let r = change(
                fs,
                store,
                &mut notes,
                |view| crate::roots::decide_set(view, &sel, &key, value.as_deref()),
                |meta, id| crate::roots::act_set(meta, id, &key, value.as_deref()),
            );
            (r.map(Reply::PropChanged).map_err(|e| e.to_string()), notes)
        }
        Op::Unset { sel, key } => {
            let mut notes = Vec::new();
            let r = change(fs, store, &mut notes, |view| crate::roots::decide_unset(view, &sel, &key), |meta, id| crate::roots::act_unset(meta, id, &key));
            (r.map(Reply::PropChanged).map_err(|e| e.to_string()), notes)
        }
        Op::Clone { source, name, kind } => {
            let mut notes = Vec::new();
            // The head lock from the read of the source to the write of the
            // clone (review WR-02): the source can be the mounted ref.
            let _head = fs.hold_head();
            let r = change(
                fs,
                store,
                &mut notes,
                |view| crate::roots::decide_clone(view, &source, name.as_deref()),
                |meta, decided| crate::roots::act_clone(meta, name.as_deref(), kind, decided),
            );
            (r.map(Reply::Created).map_err(|e| e.to_string()), notes)
        }
        Op::Create { name } => {
            let mut notes = Vec::new();
            let r = change(
                fs,
                store,
                &mut notes,
                |view| crate::roots::decide_create(view, name.as_deref()),
                |meta, now| crate::roots::act_create(&crate::roots::Ctx { meta, store, node_id }, name.as_deref(), now),
            );
            (r.map(Reply::Created).map_err(|e| e.to_string()), notes)
        }
        Op::Delete { sel, force } => {
            let mut notes = Vec::new();
            let r = change(
                fs,
                store,
                &mut notes,
                |view| crate::roots::decide_delete(view, store, &sel, force),
                |meta, plan| crate::roots::act_delete(&crate::roots::Ctx { meta, store, node_id }, &plan, |_| Ok(())),
            );
            (r.map(Reply::Deleted).map_err(|e| e.to_string()), notes)
        }
        Op::PinAdd { hash, from_ref, name, ttl } => {
            let mut notes = Vec::new();
            // `--ref`: the head lock from the read of the target to the
            // write of the pin (review WR-02). A hash can need a verify of
            // its whole state, so it runs with no head lock.
            let _head = from_ref.is_some().then(|| fs.hold_head());
            let r = change(
                fs,
                store,
                &mut notes,
                |view| crate::pins::decide_add(view, hash.as_deref(), from_ref.as_deref(), name.as_deref(), ttl.as_deref()),
                crate::pins::act_add,
            );
            (r.map(Reply::Pinned).map_err(|e| e.to_string()), notes)
        }
        Op::PinRm { sel } => {
            let mut notes = Vec::new();
            let r = change(
                fs,
                store,
                &mut notes,
                |view| crate::pins::decide_rm(view, store, &sel),
                |meta, entry| crate::pins::act_rm(&crate::roots::Ctx { meta, store, node_id }, entry),
            );
            (r.map(Reply::Removed).map_err(|e| e.to_string()), notes)
        }
    }
}

/// The reply to a list request with the checkpoint bytes `checkpoint`.
pub(crate) fn registry_reply(checkpoint: Vec<u8>) -> Reply {
    Reply::Registry { len: checkpoint.len() as u64, checkpoint }
}

/// The one driver of a registry change on the mount (research Pattern 3),
/// with the shape of the offline driver `roots::run_locked`:
///
/// 1. a tag or a pin mount: the read-only refusal, and nothing is written;
/// 2. the clock, once for the command;
/// 3. `decide` on the registry of the mount (a refusal returns before any
///    write). The write log of the mount is live, not the log of a crash, so
///    the view has `log_is_empty` true, and `mounted` true (its `owner` is
///    the mounted ref);
/// 4. the expiry pass, with its notes in `notes` before any error (they go
///    with the reply and with an error, research F10). When it removed refs,
///    `decide` again on the registry that is left: a refusal then returns
///    the error, and the removals stay, as offline;
/// 5. `act` on the store of the mount. Each change is one synced record
///    before the reply, under every `--wal-strategy`; the mount commits on
///    its own schedule.
fn change<D, T>(
    fs: &SliceFsFilesystem,
    store: &Path,
    notes: &mut Vec<String>,
    decide: impl Fn(&crate::roots::View) -> Result<D, Box<dyn Error>>,
    act: impl FnOnce(&DictMetadataStore, D) -> Result<T, Box<dyn Error>>,
) -> Result<T, Box<dyn Error>> {
    if fs.is_read_only() {
        return Err(read_only_refusal(fs, store));
    }
    // A change is one record of the write log, so it would look done. After
    // a lost lease no commit can take it (see `SliceFsFilesystem::refuses_changes`).
    if fs.content().is_failed() {
        return Err(crate::lease::LOST_REFUSAL.into());
    }
    let now = crate::roots::Now::read();
    let decide_now = || {
        let registry = fs.meta().registry();
        decide(&crate::roots::View { registry: &registry, owner: fs.meta().owner(), log_is_empty: true, now, mounted: true })
    };
    let mut decided = decide_now()?;
    let pass = expiry::run_pass(fs.meta(), store, now.secs);
    notes.extend_from_slice(expiry::notes(&pass));
    let report = pass.map_err(|failed| failed.error)?;
    if !report.removed.is_empty() {
        decided = decide_now()?;
    }
    fs.run_request_hook();
    act(fs.meta(), decided)
}

/// The reply of a commit request that meets a mount after the start of its
/// shutdown (F2): the final commit of the unmount holds the writes.
const ENDING: &str = "the mount is ending; its final commit holds the writes; run root list after the unmount to see the commit";

/// The refusal of a change on a tag or a pin mount (CONTEXT [Read-only
/// mount]): it names the mounted ref and its kind.
pub(crate) fn read_only_refusal(fs: &SliceFsFilesystem, store: &Path) -> Box<dyn Error> {
    let owner = fs.meta().owner();
    let registry = fs.meta().registry();
    let kind = registry.get(&owner).map_or("ref", |e| e.kind.name());
    format!(
        "{} is mounted read-only (ref {owner}, a {kind}); a read-only mount changes no ref; unmount it, then run the command again",
        store.display()
    )
    .into()
}

/// `root commit` on the mount (ROOT-06, CONTEXT [Online commit]). A
/// refusal in steps 1 to 4 comes before any write. A refusal of the tag in
/// step 7 (registry limits, a write-log error) comes after the commit of
/// step 6; that commit stays, and the error has no commit hash:
///
/// 1. the length of `message` and the name rules of `name`, again (the
///    server trusts no client);
/// 2. the ref: `sel`, or the mounted ref;
/// 3. the kind: a branch or a temporary branch;
/// 4. `snapshot` on a tag or a pin mount: the read-only refusal;
/// 5. on a writable mount, with `snapshot` or when a ref has ended: the
///    expiry pass, with its notes in `notes` (they go with the reply and
///    with an error, research F10);
/// 6. the mounted ref on a writable mount: with no change (no uncommitted
///    change and no open file with a write since its last stamp, research
///    F3), its target and no write; else the commit of the commit timer and
///    the unmount ([`commit_timer::commit_now`]), which returns after the
///    sync. Another ref, or a read-only mount: the target, no write;
/// 7. `snapshot`: the tag at the commit of step 6, in the same request
///    (research F5).
///
/// The request holds the head lock (`SliceFsFilesystem::hold_head`) from
/// its start to its end, so the commit of step 6 is still the head or the
/// target of the ref at step 7, and the tag needs no verify of the state.
fn commit(
    fs: &SliceFsFilesystem,
    store: &Path,
    sel: Option<&str>,
    message: Option<String>,
    snapshot: bool,
    name: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<Reply, Box<dyn Error>> {
    // The head lock for the whole request (review WR-02): no other commit
    // moves the head between the commit (or the read of the target) and the
    // tag of `--snapshot`.
    let head = fs.hold_head();
    crate::roots::check_commit_args(message.as_deref(), name)?;
    let message = message.filter(|m| !m.is_empty());
    let owner = fs.meta().owner();
    let registry = fs.meta().registry();
    let entry = match sel {
        Some(sel) => registry.resolve(sel, |_| true)?,
        None => registry
            .get(&owner)
            .ok_or_else(|| format!("the mount has no ref; give the ref: slicefs root commit {} <ref>", store.display()))?,
    };
    crate::roots::committable(entry)?;
    let id = entry.id;
    let writable = !fs.is_read_only();
    if snapshot && !writable {
        return Err(read_only_refusal(fs, store));
    }
    let now = crate::roots::Now::read();
    if writable && (snapshot || expiry::has_ended_ref(&registry, Some(owner), now.secs)) {
        let pass = expiry::run_pass(fs.meta(), store, now.secs);
        notes.extend_from_slice(expiry::notes(&pass));
        pass.map_err(|failed| failed.error)?;
    }
    let target = || -> Result<ObjectKey, Box<dyn Error>> {
        Ok(fs.meta().registry().get(&id).ok_or_else(|| crate::roots::ended_text(&id))?.target)
    };
    let (commit, new) = if id == owner && writable && (fs.meta().has_uncommitted_changes() || fs.has_open_writes()) {
        match commit_timer::commit_now(fs, &fs.commit_gate(), message, &head).map_err(|e| format!("commit failed: {e}"))? {
            None => return Err(ENDING.into()),
            Some(o) => (o.commit, o.new),
        }
    } else {
        (target()?, false)
    };
    let tag = if snapshot {
        fs.run_request_hook();
        Some(crate::roots::snapshot_tag(fs.meta(), commit, name, now)?.to_string())
    } else {
        None
    };
    Ok(Reply::Committed { r#ref: id.to_string(), commit: commit.to_hex(), new, tag })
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
        let (mut result, notes) = match read_request(&running, &id) {
            Ok(op) => match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(op))) {
                Ok((Ok(reply), notes)) => (Outcome::Ok(reply), notes),
                Ok((Err(e), notes)) => (Outcome::Error(e), notes),
                Err(panic) => (Outcome::Error(panic_text(&id, panic.as_ref())), Vec::new()),
            },
            Err(e) => (Outcome::Error(e), Vec::new()),
        };
        // The registry bytes go to `<id>.res.bin` before the JSON reply, so
        // a client that sees `<id>.res` finds them. A failed write is an
        // error reply.
        let bin = dir.join(format!("{id}.res.bin"));
        if let Outcome::Ok(Reply::Registry { checkpoint, .. }) = &mut result {
            let bytes = std::mem::take(checkpoint);
            if let Err(e) = write_file(dir, &format!("{id}.res.bin"), &bytes) {
                result = Outcome::Error(format!("the registry of request {id} cannot be written: {e}"));
            }
        }
        let response = Response { schema: SCHEMA, id: id.to_string(), result, notes };
        let written = serde_json::to_vec(&response).map_err(std::io::Error::other).and_then(|body| write_file(dir, &format!("{id}.res"), &body));
        if let Err(e) = written {
            eprintln!("[slicefs-ctl] the reply to request {id} failed: {e}");
            let _ = std::fs::remove_file(&bin);
        }
        let _ = std::fs::remove_file(&running);
    }
}

/// Write a reply file `name` (`<id>.res` or `<id>.res.bin`) with `body`:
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
    /// The command runs on the store, with this offline store lock.
    Offline(StoreLock),
    /// A mount holds the store, and its request server runs.
    Online,
}

/// Choose how a changing command runs: the store check and the header check
/// (`Want::Write`), then the offline store lock. A free lock: offline. A busy
/// lock and a live server ([`probe`]): online. A busy lock and no server: the
/// store is in use (an offline command runs, or a mount starts or stops). A
/// busy lock and a server lock that cannot be read (review WR-04): an error
/// that names the lock file and the cause, because a retry does not help
/// when the cause stays. The choice reads the lock results only: never
/// `mount.lock`, which a crash leaves, and never the text of an error
/// (IN-10).
pub(crate) fn mode(store: &Path) -> Result<Mode, Box<dyn Error>> {
    crate::content::require_store(store)?;
    header::check(store, Want::Write)?;
    match header::try_lock_offline(store)? {
        Some(lock) => Ok(Mode::Offline(lock)),
        None => match probe(store) {
            Server::Live => Ok(Mode::Online),
            Server::Absent => Err(format!(
                "{} is in use: another command (gc, seed, rehash, root or pin) runs now, or a mount starts or stops now; retry when it ends",
                store.display()
            )
            .into()),
            Server::Unknown(e) => Err(format!(
                "{} is in use, and {} cannot be read ({e}), so the command cannot ask a mount; run it as the user of the mount, or retry when the store is free",
                store.display(),
                server_lock_path(store).display()
            )
            .into()),
        },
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

/// `ctl/server.lock` of `store`.
pub(crate) fn server_lock_path(store: &Path) -> std::path::PathBuf {
    store.join(CTL_DIR).join(SERVER_LOCK)
}

/// Probe `ctl/server.lock` of `store` now. Opens the existing file only and
/// never makes it; one shared try, no retry.
pub(crate) fn probe(store: &Path) -> Server {
    let file = match File::open(server_lock_path(store)) {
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
pub(crate) fn server_live(store: &Path) -> bool {
    matches!(probe(store), Server::Live)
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
pub(crate) fn send(store: &Path, op: Op) -> Result<(Reply, Vec<String>), Box<dyn Error>> {
    let dir = store.join(CTL_DIR);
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
        if !server_live(store) {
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
/// The registry bytes of a list reply come from `<path>.bin`
/// ([`read_checkpoint`]); that file is removed on every path.
fn take_response(path: &Path, id: &RefId) -> Result<Option<Answer>, Box<dyn Error>> {
    let body = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let _ = std::fs::remove_file(path);
    let bin = path.with_extension("res.bin");
    let parsed = parse_response(&body, id).and_then(|mut r| {
        if let Outcome::Ok(Reply::Registry { len, checkpoint }) = &mut r.result {
            *checkpoint = read_checkpoint(&bin, *len).map_err(|e| format!("the registry of the reply to request {id} cannot be read: {e}"))?;
        }
        Ok(r)
    });
    let _ = std::fs::remove_file(&bin);
    let r = parsed?;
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

/// Read the registry bytes `path` of a list reply that says they are `len`
/// bytes. The open follows no symlink; the file must be a regular file of
/// exactly `len` bytes, and `len` is at most `MAX_CHECKPOINT_BYTES`. One
/// buffer of `len` bytes, read once.
fn read_checkpoint(path: &Path, len: u64) -> Result<Vec<u8>, Box<dyn Error>> {
    let max = metadata::registry::MAX_CHECKPOINT_BYTES as u64;
    if len > max {
        return Err(format!("the reply names {len} bytes, more than {max}").into());
    }
    let mut file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != len {
        return Err(format!("{} is not a regular file of {len} bytes", path.display()).into());
    }
    let mut bytes = vec![0; len as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The registry of the mount of `store`, and the notes of the reply.
pub(crate) fn registry(store: &Path) -> Result<(metadata::registry::Registry, Vec<String>), Box<dyn Error>> {
    let (Reply::Registry { checkpoint, .. }, notes) = send(store, Op::List)? else {
        return Err("the mount gave a reply that is not a registry".into());
    };
    let registry = metadata::registry::Registry::decode_checkpoint(&checkpoint).map_err(|e| format!("the registry of the reply does not decode: {e}"))?;
    Ok((registry, notes))
}

/// A server for tests that answers each request with a reply of the wrong
/// kind: a commit for a list, a registry for every other request. It
/// holds the store lock and the server lock of `store`, so each root and
/// pin command goes to it. The drop stops and joins its thread.
#[cfg(test)]
pub(crate) struct WrongServer {
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    _locks: (StoreLock, Prepared),
}

#[cfg(test)]
impl WrongServer {
    pub(crate) fn start(store: &Path) -> WrongServer {
        let locks = (header::lock_offline(store).unwrap(), prepare(store).unwrap());
        let dir = store.join(CTL_DIR);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !seen.load(std::sync::atomic::Ordering::SeqCst) {
                serve_once(&dir, || false, |op| {
                    let reply = match op {
                        Op::List => Reply::Committed { r#ref: String::new(), commit: String::new(), new: false, tag: None },
                        _ => registry_reply(Vec::new()),
                    };
                    (Ok(reply), Vec::new())
                });
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        WrongServer { stop, thread: Some(thread), _locks: locks }
    }
}

#[cfg(test)]
impl Drop for WrongServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn id(n: u8) -> RefId {
        RefId::new_v7(1_700_000_000_000 + u64::from(n), [n; 10])
    }

    /// A list request of `id`.
    fn body(id: &RefId) -> String {
        format!(r#"{{"schema":1,"id":"{id}","op":"list"}}"#)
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
        std::fs::write(dir.join(format!("{schema}.req")), format!(r#"{{"schema":2,"id":"{schema}","op":"list"}}"#)).unwrap();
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
            assert_eq!(op, Op::List);
            order.push(listing(dir).into_iter().filter(|(n, _)| n.ends_with(".running")).map(|(n, _)| n).collect::<Vec<_>>());
            (Ok(registry_reply(Vec::new())), vec!["note".to_string()])
        });
        assert_eq!(order, vec![vec![format!("{first}.running")], vec![format!("{second}.running")]]);
        for r in [&first, &second] {
            let res = response(dir, r);
            assert_eq!(res.result, Outcome::Ok(registry_reply(Vec::new())));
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
            (Ok(registry_reply(Vec::new())), Vec::new())
        });
        assert_eq!(
            error_of(dir, &first),
            format!("the mount failed while it ran request {first}: a test panic; the request may or may not have run; root list shows the refs now")
        );
        assert_eq!(response(dir, &second).result, Outcome::Ok(registry_reply(Vec::new())));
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
        let err = send(store, Op::List).unwrap_err().to_string();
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
            let _ = tx.send(send(&s, Op::List).map(|_| ()).map_err(|e| e.to_string()));
        });
        let t = Instant::now();
        loop {
            let req = std::fs::read_dir(&ctl).unwrap().map(|e| e.unwrap().path()).find(|p| p.extension().is_some_and(|x| x == "req"));
            if let Some(req) = req {
                // The cleanup of a new mount start.
                std::fs::remove_file(req).unwrap();
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "the client wrote no request");
            std::thread::sleep(Duration::from_millis(5));
        }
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
        let prepared = prepare(tmp.path()).unwrap();
        let copy = prepared.lock.as_ref().unwrap().0.try_clone().unwrap();
        drop(prepared);
        assert!(!server_live(tmp.path()), "no server after the drop");
        let t = Instant::now();
        prepare(tmp.path()).expect("the lock is free");
        assert!(t.elapsed() < Duration::from_millis(100), "no retry: {:?}", t.elapsed());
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
        let prepared = prepare(tmp.path()).unwrap();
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
        let prepared = prepare(tmp.path()).unwrap();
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
        serve_once(&dir, || false, |_| (Ok(registry_reply(Vec::new())), Vec::new()));
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep", "the target of the link is unchanged");
        assert!(std::fs::symlink_metadata(dir.join(format!("{a}.res"))).unwrap().file_type().is_file());
        assert_eq!(response(&dir, &a).result, Outcome::Ok(registry_reply(Vec::new())));
        assert_eq!(listing(&dir), vec![(format!("{a}.res"), false), (format!("{a}.res.bin"), false)], "only the reply stays");
    }

    /// Phase 35 review IN-06: the registry of a list reply goes as raw bytes
    /// to `<id>.res.bin` (mode 0600); the JSON has only the length and no
    /// copy of the bytes. The client reads both files, removes both, and
    /// gets the bytes back.
    #[test]
    fn a_list_reply_carries_the_registry_in_a_bin_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let a = id(1);
        let bytes: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
        std::fs::write(dir.join(format!("{a}.req")), body(&a)).unwrap();
        let sent = bytes.clone();
        serve_once(dir, || false, |_| (Ok(registry_reply(sent.clone())), vec!["n".to_string()]));
        let bin = dir.join(format!("{a}.res.bin"));
        assert_eq!(std::fs::read(&bin).unwrap(), bytes);
        assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o600);
        let json = std::fs::read_to_string(dir.join(format!("{a}.res"))).unwrap();
        assert!(json.contains(r#""registry":{"len":5000}"#) && !json.contains("checkpoint"), "{json}");

        let (reply, notes) = take_response(&dir.join(format!("{a}.res")), &a).unwrap().unwrap().unwrap();
        assert_eq!(reply, Reply::Registry { len: 5000, checkpoint: bytes });
        assert_eq!(notes, vec!["n".to_string()]);
        assert_eq!(listing(dir), Vec::new(), "the client removes both files");
    }

    /// Put a list reply of `len` bytes for `a` in `dir` (JSON only).
    fn list_reply(dir: &Path, a: &RefId, len: u64) -> std::path::PathBuf {
        let res = dir.join(format!("{a}.res"));
        std::fs::write(&res, format!(r#"{{"schema":1,"id":"{a}","result":{{"ok":{{"registry":{{"len":{len}}}}}}},"notes":[]}}"#)).unwrap();
        res
    }

    /// The client refuses a `.res.bin` that is missing, a symlink, of
    /// another size than the reply says, or a length over the registry cap;
    /// it removes both files in each case.
    #[test]
    fn a_bad_bin_file_is_refused_and_removed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctl = tmp.path().join("ctl");
        std::fs::create_dir(&ctl).unwrap();
        let dir = ctl.as_path();
        let a = id(1);
        let bin = dir.join(format!("{a}.res.bin"));
        let take = |len: u64| take_response(&list_reply(dir, &a, len), &a).unwrap_err().to_string();
        let prefix = format!("the registry of the reply to request {a} cannot be read: ");

        let e = take(3);
        assert!(e.starts_with(&prefix), "a missing file: {e}");

        let outside = tmp.path().join("outside");
        std::fs::write(&outside, b"abc").unwrap();
        symlink(&outside, &bin).unwrap();
        let e = take(3);
        assert!(e.starts_with(&prefix), "a symlink: {e}");
        assert_eq!(std::fs::read(&outside).unwrap(), b"abc");
        std::fs::remove_file(&outside).unwrap();
        assert_eq!(listing(dir), Vec::new(), "both files removed");

        std::fs::write(&bin, b"abcd").unwrap();
        assert_eq!(take(3), format!("{prefix}{} is not a regular file of 3 bytes", bin.display()));
        assert_eq!(listing(dir), Vec::new());

        let over = metadata::registry::MAX_CHECKPOINT_BYTES as u64 + 1;
        std::fs::write(&bin, b"").unwrap();
        assert_eq!(take(over), format!("{prefix}the reply names {over} bytes, more than {}", over - 1));
        assert_eq!(listing(dir), Vec::new());

        // An error reply with a stale `.res.bin`: the client removes it too.
        std::fs::write(&bin, b"x").unwrap();
        std::fs::write(dir.join(format!("{a}.res")), format!(r#"{{"schema":1,"id":"{a}","result":{{"error":"no"}},"notes":[]}}"#)).unwrap();
        let e = take_response(&dir.join(format!("{a}.res")), &a).unwrap().unwrap().unwrap_err();
        assert_eq!(e.to_string(), "no");
        assert_eq!(listing(dir), Vec::new());
    }

    /// The server does not follow a symlink at `<id>.res.bin.tmp`. A
    /// folder there fails the write of the bytes: the reply is an error, and
    /// no `.res.bin` is left.
    #[test]
    fn the_bin_file_follows_no_symlink_and_a_failed_write_is_an_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("ctl");
        std::fs::create_dir(&dir).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::write(&outside, b"keep").unwrap();
        let (a, b) = (id(1), id(2));
        for r in [&a, &b] {
            std::fs::write(dir.join(format!("{r}.req")), body(r)).unwrap();
        }
        symlink(&outside, dir.join(format!("{a}.res.bin.tmp"))).unwrap();
        std::fs::create_dir_all(dir.join(format!("{b}.res.bin.tmp")).join("x")).unwrap();
        serve_once(&dir, || false, |_| (Ok(registry_reply(b"new".to_vec())), Vec::new()));
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep", "the target of the link is unchanged");
        assert_eq!(std::fs::read(dir.join(format!("{a}.res.bin"))).unwrap(), b"new");
        let e = error_of(&dir, &b);
        assert!(e.starts_with(&format!("the registry of request {b} cannot be written: ")), "{e}");
        assert!(!dir.join(format!("{b}.res.bin")).exists());
    }

    /// A failed write of the JSON reply removes the `.res.bin` of the
    /// request, so no bytes stay with no reply.
    #[test]
    fn a_failed_reply_removes_the_bin_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        let a = id(1);
        std::fs::write(dir.join(format!("{a}.req")), body(&a)).unwrap();
        std::fs::create_dir_all(dir.join(format!("{a}.res.tmp")).join("x")).unwrap();
        serve_once(dir, || false, |_| (Ok(registry_reply(b"x".to_vec())), Vec::new()));
        assert_eq!(listing(dir), vec![(format!("{a}.res.tmp"), false)], "no reply, no bytes, no claim");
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
        serve_once(dir, || false, |_| (Ok(registry_reply(Vec::new())), Vec::new()));
        assert_eq!(listing(dir), vec![(format!("{a}.res.tmp"), false)], "no reply, no claim");
    }

}
