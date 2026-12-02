//! The `root` commands: `list`, `create`, `set`, `unset`, `clone`, `delete`,
//! `log` and `commit` of the refs of a store.
//!
//! Read-only commands take no lock, so they run while a mount holds the
//! store. `root list` asks the mount when its request server runs
//! ([`list_registry`], `crate::ctl`). Else they replay the committed
//! segments the way `stats` does. A mount may remove or start a segment
//! while the scan runs, and the scan is retried a few times for that (see
//! [`scan_with_retry`]).
//!
//! "Mounted" is decided by one thing only: the `flock` on
//! `roots/<id>.lock` (MNT-02, D11). A lock file that nobody holds, and a
//! crash marker (`mount.lock`) left by a crash, never say mounted.

use std::error::Error;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use metadata::commit::{read_commit, Commit, CommitError, MAX_MESSAGE};
use metadata::registry::{validate_name, RefEntry, RefId, RefKind, Registry, MAX_PROP_KEY, MAX_PROP_VALUE, PROP_DEFAULT, PROP_EXPIRES};
use metadata::segment::{scan_store, SegmentError, StoreState};
use metadata::store::{DictMetadataStore, RefChangeError, RefsInit};
use metadata::store_io::{to_id, NodeReader, StoreIo};
use metadata::wal::{create_wal, WalConfig};
use serde::{Deserialize, Serialize};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;

use crate::cli::{CloneKind, RootCmd};
use crate::content;
use crate::expiry;
use crate::header::{self, StoreLock, Want};
use crate::mount;

/// How long a lock that another process holds is polled before it counts as
/// held (as `header::try_store_lock`).
const LOCK_RETRY: Duration = Duration::from_millis(250);
const LOCK_POLL: Duration = Duration::from_millis(10);

/// The version of the JSON that `root list` and `pin list` print.
const JSON_SCHEMA: u32 = 1;

// ── The per-root lock ─────────────────────────────────────────────────────────

/// A `flock` on `roots/<id>.lock`, held until the drop. A mount holds the
/// lock of the ref it mounts for its whole life; a command that deletes a
/// ref takes it first and refuses when it is held.
#[derive(Debug)]
pub struct RootLock {
    /// `None` when the file system has no `flock` (no lock, as for the store
    /// lock).
    _file: Option<header::Flock>,
    path: PathBuf,
}

/// Try a lock of `file` until it is free or `LOCK_RETRY` has passed.
fn try_with_retry(file: &File, shared: bool) -> Result<(), std::fs::TryLockError> {
    let start = Instant::now();
    loop {
        let r = if shared { file.try_lock_shared() } else { file.try_lock() };
        match r {
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_RETRY => std::thread::sleep(LOCK_POLL),
            r => return r,
        }
    }
}

impl RootLock {
    /// `<store>/roots/<id>.lock`. The name comes from the parsed ID, never
    /// from user text.
    pub fn path(store: &Path, id: &RefId) -> PathBuf {
        store.join("roots").join(format!("{id}.lock"))
    }

    /// Take the lock of `id`, shared or exclusive, without blocking: makes
    /// `roots/` and the file when they are missing. `Ok(None)` when another
    /// holder keeps it for more than a short retry.
    pub fn try_acquire(store: &Path, id: &RefId, shared: bool) -> io::Result<Option<RootLock>> {
        std::fs::create_dir_all(store.join("roots"))?;
        let path = Self::path(store, id);
        let file = header::Flock(OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?);
        match try_with_retry(&file.0, shared) {
            Ok(()) => Ok(Some(RootLock { _file: Some(file), path })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => Ok(Some(RootLock { _file: None, path })),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// Take the lock of `id` only when its file already exists: a read-only
    /// mount writes nothing, so it must not make `roots/` or the file. A file
    /// that is absent or cannot be opened gives a lock with no file (no lock,
    /// nothing written). A holder that keeps the lock for more than a short
    /// retry gives `Ok(None)`.
    pub fn try_acquire_existing(store: &Path, id: &RefId, shared: bool) -> io::Result<Option<RootLock>> {
        let path = Self::path(store, id);
        let Ok(file) = File::open(&path).map(header::Flock) else {
            return Ok(Some(RootLock { _file: None, path }));
        };
        match try_with_retry(&file.0, shared) {
            Ok(()) => Ok(Some(RootLock { _file: Some(file), path })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => Ok(Some(RootLock { _file: None, path })),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// True when a process holds the lock of `id` now. Opens the existing
    /// file and never makes it: no file means no mount. Takes the lock and
    /// drops it at once.
    pub fn is_held(store: &Path, id: &RefId) -> bool {
        let Ok(file) = File::open(Self::path(store, id)).map(header::Flock) else {
            return false;
        };
        matches!(try_with_retry(&file.0, false), Err(std::fs::TryLockError::WouldBlock))
    }

    /// Remove the lock file (best effort) while the lock is held, then
    /// release it.
    pub fn remove(self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

// ── Reading the registry ──────────────────────────────────────────────────────

/// The committed state of `store`: the header check, then the replay of the
/// segments, retried when a segment moves under the scan. Takes no lock.
pub fn read_registry(store: &Path) -> Result<StoreState, Box<dyn Error>> {
    content::require_store(store)?;
    header::check(store, Want::Read)?;
    let segments = store.join("segments");
    Ok(scan_with_retry(|| scan_store(&segments))?)
}

/// The registry for `root list` and `pin list`, with no store lock (F8):
/// when a mount serves requests (`ctl::probe`), the registry of the mount in
/// RAM, and its notes go to stderr; else the committed state of the
/// segments ([`read_registry`]). When the server lock cannot be read
/// (review WR-04), or the mount ends before it answers (review IN-05), a
/// note on stderr says so, and the list is the committed state.
pub(crate) fn list_registry(store: &Path) -> Result<Registry, Box<dyn Error>> {
    match crate::ctl::probe(store) {
        crate::ctl::Server::Live => match crate::ctl::registry(store) {
            Ok((registry, notes)) => {
                for note in notes {
                    eprintln!("{note}");
                }
                return Ok(registry);
            }
            // The mount ended first, or its reply did not come (reviews
            // IN-05, IN-01): the store has its committed state.
            Err(e) if e.is::<crate::ctl::Gone>() => {
                eprintln!("note: the mount of {} gave no answer; the list shows the last committed state of the store", store.display());
            }
            Err(e) => return Err(e),
        },
        crate::ctl::Server::Absent => {}
        crate::ctl::Server::Unknown(e) => {
            eprintln!("note: {} cannot be read ({e}); the list shows the last committed state of the store", crate::ctl::server_lock_path(store).display());
        }
    }
    Ok(read_registry(store)?.registry)
}

/// Run `f` up to 3 times, 50 ms apart, while it fails because a segment
/// vanished between the listing and the open (`NotFound`), or a new segment
/// has no header yet (`UnexpectedEof`, `InvalidData`). Any other error is
/// returned at once: a retry cannot fix it.
fn scan_with_retry<T>(mut f: impl FnMut() -> Result<T, SegmentError>) -> Result<T, SegmentError> {
    const TRIES: usize = 3;
    const PAUSE: Duration = Duration::from_millis(50);
    let mut tries = 0;
    loop {
        tries += 1;
        match f() {
            Err(SegmentError::Io(e))
                if tries < TRIES && matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData) =>
            {
                std::thread::sleep(PAUSE);
            }
            r => return r,
        }
    }
}

// ── Output ────────────────────────────────────────────────────────────────────

/// Write `text` and a newline to stdout, and flush. A closed stdout (`root
/// list | head -1`) is an `io::Error` of kind `BrokenPipe` that the caller
/// returns; `main` ends such a command with exit code 0. `println!` would
/// panic (exit code 101) instead.
pub(crate) fn print_line(text: std::fmt::Arguments<'_>) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_fmt(text)?;
    out.write_all(b"\n")?;
    out.flush()
}

/// True when `e` is a write to a closed stdout (see [`print_line`]).
pub fn is_broken_pipe(e: &(dyn Error + 'static)) -> bool {
    e.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
}

/// `YYYY-MM-DDTHH:MM:SSZ` for Unix seconds (UTC, proleptic Gregorian).
pub(crate) fn utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rem / 3_600, rem % 3_600 / 60, rem % 60)
}

/// `s` with each control character written as an escape (`\u{1b}`), so a
/// name or a value cannot drive the terminal. Other text is unchanged.
pub(crate) fn printable(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// One ref in the JSON of `root list`.
#[derive(Serialize)]
struct RefRow<'a> {
    id: String,
    id_short: String,
    kind: &'static str,
    name: Option<&'a str>,
    target: String,
    parent: Option<String>,
    created_at: u64,
    expires_at: Option<u64>,
    default: bool,
    mounted: bool,
    props: &'a std::collections::BTreeMap<String, String>,
}

#[derive(Serialize)]
struct RefList<'a> {
    schema: u32,
    refs: Vec<RefRow<'a>>,
}

/// Print the refs of `registry` for which `keep` is true, in ID order. The
/// shortest prefix is over ALL refs, before the filter, so a prefix that is
/// shown always picks one ref.
pub(crate) fn print_refs(store: &Path, registry: &Registry, keep: impl Fn(&RefEntry) -> bool, json: bool) -> Result<(), Box<dyn Error>> {
    let lens = registry.short_prefix_lens();
    let default = registry.default_ref();
    let shown: Vec<(&RefEntry, usize)> = registry.iter().zip(lens).filter(|(e, _)| keep(e)).collect();
    let mounted: Vec<bool> = shown.iter().map(|(e, _)| RootLock::is_held(store, &e.id)).collect();

    if json {
        let refs = shown
            .iter()
            .zip(&mounted)
            .map(|((e, len), &mounted)| RefRow {
                id: e.id.to_string(),
                id_short: e.id.hex()[..*len].to_owned(),
                kind: e.kind.name(),
                name: e.props.get("name").map(String::as_str),
                target: e.target.to_hex(),
                parent: e.parent.map(|p| p.to_hex()),
                created_at: e.created_at,
                expires_at: e.expires_at(),
                default: default == Some(e.id),
                mounted,
                props: &e.props,
            })
            .collect();
        print_line(format_args!("{}", serde_json::to_string_pretty(&RefList { schema: JSON_SCHEMA, refs })?))?;
        return Ok(());
    }

    let mut rows: Vec<[String; 9]> = vec![["ID", "KIND", "NAME", "TARGET", "PARENT", "CREATED", "EXPIRES", "FLAGS", "PROPS"].map(str::to_owned)];
    for ((e, len), &mounted) in shown.iter().zip(&mounted) {
        let mut flags = Vec::new();
        if default == Some(e.id) {
            flags.push("default");
        }
        if mounted {
            flags.push("mounted");
        }
        // `name`, `default` and `expires` have their own columns (NAME, FLAGS,
        // EXPIRES). A bad `expires` value is no time, so EXPIRES shows `-`
        // and PROPS shows the value.
        let bad_expires = e.has_bad_expires();
        let props: Vec<String> = e
            .props
            .iter()
            .filter(|(k, _)| match k.as_str() {
                "name" | PROP_DEFAULT => false,
                PROP_EXPIRES => bad_expires,
                _ => true,
            })
            .map(|(k, v)| format!("{}={}", printable(k), printable(v)))
            .collect();
        let dash = |s: String| if s.is_empty() { "-".to_owned() } else { s };
        rows.push([
            e.id.hex()[..*len].to_owned(),
            e.kind.name().to_owned(),
            e.props.get("name").map_or_else(|| "-".to_owned(), |n| printable(n)),
            e.target.to_hex()[2..14].to_owned(),
            e.parent.map_or_else(|| "-".to_owned(), |p| p.to_hex()[2..14].to_owned()),
            utc(e.created_at),
            e.expires_at().map_or_else(|| "-".to_owned(), utc),
            dash(flags.join(" ")),
            dash(props.join(" ")),
        ]);
    }
    let mut widths = [0usize; 9];
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    for row in &rows {
        let mut line = String::new();
        for (i, cell) in row.iter().enumerate() {
            line.push_str(cell);
            if i + 1 < row.len() {
                let pad = widths[i] - cell.chars().count() + 2;
                line.extend(std::iter::repeat_n(' ', pad));
            }
        }
        print_line(format_args!("{line}"))?;
    }
    Ok(())
}

// ── Changing commands: the offline driver ─────────────────────────────────────

/// The clock of one command: read once, so every record of the command
/// carries the same time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Now {
    pub ms: u64,
    pub secs: u64,
}

impl Now {
    /// The system clock now (a clock before 1970 reads as 0).
    pub(crate) fn read() -> Now {
        let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        Now { ms, secs: ms / 1000 }
    }
}

/// A store that a changing command has open: writable, attached to the
/// owner of its head, with a write log that drops request records (`NoWal`)
/// and still writes and syncs every ref record.
pub(crate) struct Offline {
    pub(crate) meta: DictMetadataStore,
    pub(crate) io: Arc<Mutex<StoreIo>>,
    pub(crate) node_id: [u8; 16],
    /// `(commit, root)` of the head at the open.
    pub(crate) head: (ObjectKey, ObjectKey),
    /// True when the scan found no write-log record after the last root.
    pub(crate) log_is_empty: bool,
}

/// Open `store` for a changing command. The held `_lock` (the offline store
/// lock) is the proof that no mount runs. This is the loader of a mount
/// (`mount::load_store_with`) without its locks, its crash marker
/// (`mount.lock`) and its write hash change: a command that crashes must not
/// leave a marker that makes `gc` think the store is mounted.
pub(crate) fn open_offline(store: &Path, _lock: &StoreLock, state: &StoreState) -> Result<Offline, Box<dyn Error>> {
    let segs_dir = store.join("segments");
    let head = state.head.ok_or_else(|| format!("no committed state found in segments at {}", segs_dir.display()))?;
    let node_io = content::store_io(store)?;
    let io = Arc::new(Mutex::new(node_io));
    let mut meta = DictMetadataStore::load_from_root(io.clone(), &head.root).map_err(|e| format!("failed to reconstruct metadata store: {e}"))?;
    mount::check_head(&io, &head, &state.registry)?;
    let opened = header::check(store, Want::Read)?;
    let node_id = mount::node_of(opened.header.as_ref())?;
    meta.attach_refs(RefsInit { owner: head.owner, node_id, head: Some((head.commit, head.root)), registry: state.registry.clone() });
    let wal = create_wal(WalConfig::NoWal, store, mount::next_segment_id(&segs_dir)).map_err(|e| format!("failed to create the write log: {e}"))?;
    // The new segment file exists now: sync the directory once, so the first
    // ref record, which lands in it, survives a power loss.
    File::open(&segs_dir)?.sync_all()?;
    meta.set_wal(wal);
    Ok(Offline { meta, io, node_id, head: (head.commit, head.root), log_is_empty: state.log.is_empty() })
}

impl Offline {
    /// End the command: commit, then close the write log and the chunk store.
    ///
    /// The commit rule: a commit installs a new root and deletes EVERY older
    /// segment, also when the tree did not change. A mount that crashed left
    /// its un-replayed write log in those segments. So the commit runs only
    /// when the scan found no log record; otherwise the synced ref records
    /// stay as they are and the next mount replays them with the log.
    pub(crate) fn finish(self) -> Result<(), Box<dyn Error>> {
        let committed = if self.log_is_empty { MetadataStore::commit(&self.meta).map(|_| ()).map_err(|e| format!("commit failed: {e}")) } else { Ok(()) };
        self.close_with(committed)
    }

    /// End the command with no commit (a failed command, or a command that
    /// changed nothing).
    pub(crate) fn abort(self) -> Result<(), Box<dyn Error>> {
        self.close_with(Ok(()))
    }

    /// Make the store a detached one: owner NIL, with the head and the
    /// registry it has now. No I/O. The next commit (with an unchanged tree)
    /// writes a `RootUpdate` with owner NIL, and the head commit stays. A
    /// delete of the owner ref needs this: the owner ref cannot be deleted
    /// while the store is attached to it, and `check_head` accepts a head with
    /// owner NIL.
    fn detach_owner(&self) {
        self.meta.attach_refs(RefsInit { owner: RefId::NIL, node_id: self.node_id, head: Some(self.head), registry: self.meta.registry() });
    }

    /// Close the write log, then the chunk store; then report `first`, else
    /// the first close error. Both closes run even after an earlier error.
    fn close_with(self, first: Result<(), String>) -> Result<(), Box<dyn Error>> {
        let shut = self.meta.shutdown_wal().map_err(|e| format!("closing the write log failed: {e}"));
        let cs = Arc::clone(self.io.lock().unwrap().store());
        let closed = cs.close().map_err(|e| format!("closing the chunk store failed: {e}"));
        first?;
        shut?;
        closed?;
        Ok(())
    }
}

/// What a command sees before it changes anything (see [`run_locked`]).
pub(crate) struct View<'a> {
    pub registry: &'a Registry,
    pub owner: RefId,
    pub log_is_empty: bool,
    pub now: Now,
    /// True when a mount decides: `owner` is then the mounted ref.
    pub mounted: bool,
}

/// The one offline driver of every changing root and pin command, after
/// `ctl::mode` gave the offline store lock `lock` (the store check, the
/// header check and the lock are in `ctl::mode`): the clock, the scan,
/// `decide` (an error returns before any write, so a refused command writes
/// nothing), the writable open, the expiry pass, `act`, then the commit rule
/// of [`Offline::finish`]. It never calls a loader of `mount.rs`. `root
/// commit` holds the lock before its replay of a crash log, then calls it.
///
/// `decide` is `Fn`: the expiry pass ([`expiry::run_pass`], with the `now` of
/// the command) runs right after the open. When it removed a ref, the driver
/// calls `decide` again on the registry that is left, and `act` gets that
/// result. If the second call refuses, the removals stay (each is a synced
/// record), the store closes with `finish`, and the command fails with the
/// refusal. The read-only commands never run the pass. `decide` copies what
/// `act` needs (such as `now`) into `D`.
pub(crate) fn run_locked<D, T>(
    store: &Path,
    lock: &StoreLock,
    decide: impl Fn(&View) -> Result<D, Box<dyn Error>>,
    act: impl FnOnce(&Offline, D) -> Result<T, Box<dyn Error>>,
) -> Result<T, Box<dyn Error>> {
    let now = Now::read();
    let state = scan_store(&store.join("segments")).map_err(|e| format!("failed to load segments: {e}"))?;
    let head = state.head.ok_or_else(|| format!("no committed state found in segments at {}", store.join("segments").display()))?;
    let mut decided = decide(&View { registry: &state.registry, owner: head.owner, log_is_empty: state.log.is_empty(), now, mounted: false })?;
    let off = open_offline(store, lock, &state)?;
    // The expiry pass (PIN-02): one `now` for the command and for the pass.
    // Its notes go to stderr first, also when the pass or `decide` fails.
    let pass = expiry::run_pass(&off.meta, store, now.secs);
    for note in expiry::notes(&pass) {
        eprintln!("{note}");
    }
    match pass {
        Ok(report) if !report.removed.is_empty() => {
            // Refs went: decide again on the registry that is left. The
            // removals are durable, so a refusal still closes the store the
            // normal way (`finish`), and the command error is reported.
            let registry = off.meta.registry();
            match decide(&View { registry: &registry, owner: head.owner, log_is_empty: state.log.is_empty(), now, mounted: false }) {
                Ok(d) => decided = d,
                Err(e) => {
                    let _ = off.finish();
                    return Err(e);
                }
            }
        }
        Ok(_) => {}
        Err(failed) => {
            let _ = off.abort();
            return Err(failed.error);
        }
    }
    match act(&off, decided) {
        Ok(v) => {
            off.finish()?;
            Ok(v)
        }
        Err(e) => {
            // The command error is the one to report; a close error is not.
            let _ = off.abort();
            Err(e)
        }
    }
}

// ── root create ───────────────────────────────────────────────────────────────

/// The JSON of `root create` and `root clone`. The reply of the mount, too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Created {
    pub id: String,
    pub target: String,
}

/// Print the output of `root create` and `root clone`: the ID, or with
/// `json` the JSON line.
fn print_created(c: &Created, json: bool) -> Result<(), Box<dyn Error>> {
    if json {
        print_line(format_args!("{}", serde_json::to_string(c)?))?;
    } else {
        print_line(format_args!("{}", c.id))?;
    }
    Ok(())
}

/// What the `act` of `root create` reads, offline and on the mount: the
/// open store (the store of [`Offline`], or `fs.meta()` of the mount), the
/// store folder and the node ID of the store.
pub(crate) struct Ctx<'a> {
    pub meta: &'a DictMetadataStore,
    pub store: &'a Path,
    pub node_id: [u8; 16],
}

impl Offline {
    /// The [`Ctx`] of this open store of `store`.
    pub(crate) fn ctx<'a>(&'a self, store: &'a Path) -> Ctx<'a> {
        Ctx { meta: &self.meta, store, node_id: self.node_id }
    }
}

/// The `decide` of `root create`, offline and on the mount: the name rules,
/// and the clock.
pub(crate) fn decide_create(view: &View, name: Option<&str>) -> Result<Now, Box<dyn Error>> {
    if let Some(n) = name {
        validate_name(n).map_err(|e| format!("the name {} is refused: {e}", printable(n)))?;
    }
    Ok(view.now)
}

/// The `act` of `root create`, offline and on the mount: the commit of an
/// empty tree (the root directory only, no parent), then one synced `RefPut`
/// of a branch at it.
///
/// The publish is `put_ref_fresh` with the GC state `s0` that is read before
/// the first put of the commit (research F1): so the command works during a
/// GC. When a GC began after `s0` (`GcRunning` or `GcChangedDuringVerify`),
/// nothing is written, and the command makes the commit again once, with a
/// new `s0` and a new scratch store, so that each object is put again (a
/// new write or a dedup hit). The error of the second try is the error of
/// the command.
///
/// The commit is made on a scratch store with its own `StoreIo` over the
/// chunk store of `ctx.meta` (research F14). A `StoreIo` keeps the first put
/// error of its users, and the next commit on it takes that error. On the
/// `StoreIo` of a mount, the scratch commit could take the put error of a
/// FUSE request, and the next commit of the mount would then log a root over
/// a failed put. The scratch store has the tree salt of the store, so its
/// trees are the trees that the store makes. No write log, no owner, no
/// parent.
pub(crate) fn act_create(ctx: &Ctx, name: Option<&str>, now: Now) -> Result<Created, Box<dyn Error>> {
    let (cs, salt) = {
        let io = ctx.meta.io().lock().unwrap();
        (Arc::clone(io.store()), io.tree_config().salt().copied())
    };
    let id = RefId::new_v7(now.ms, content::random_bytes::<10>()?);
    let props: std::collections::BTreeMap<String, String> = name.iter().map(|n| ("name".to_owned(), (*n).to_owned())).collect();
    let mut tries = 0;
    loop {
        tries += 1;
        // Before the first put: `DictMetadataStore::new` puts the nodes of
        // the empty root.
        let s0 = cs.gc_state();
        let io = Arc::new(Mutex::new(StoreIo::new(ctx.store, Arc::clone(&cs)).with_tree_salt(salt)));
        let scratch = DictMetadataStore::new(io);
        scratch.attach_refs(RefsInit { owner: RefId::NIL, node_id: ctx.node_id, head: None, registry: Registry::new() });
        MetadataStore::commit(&scratch)?;
        let target = scratch.head_commit().ok_or("the commit of the empty tree wrote no commit object")?;
        let entry = RefEntry { id, kind: RefKind::Branch, target, created_at: now.secs, parent: None, props: props.clone() };
        match ctx.meta.put_ref_fresh(entry, s0) {
            Ok(()) => return Ok(Created { id: id.to_string(), target: target.to_hex() }),
            Err(RefChangeError::GcRunning { .. } | RefChangeError::GcChangedDuringVerify { .. }) if tries == 1 => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// ROOT-01: make a branch at a new commit of an empty tree and print its ID
/// ([`act_create`]). The ref is durable when this returns: `put_ref` syncs
/// its record. On a mounted store the mount runs it (`ctl::Op::Create`).
fn run_create(store: &Path, name: Option<String>, json: bool) -> Result<(), Box<dyn Error>> {
    let name = name.as_deref();
    let created = match crate::ctl::mode(store)? {
        crate::ctl::Mode::Offline(lock) => {
            run_locked(store, &lock, |view| decide_create(view, name), |off, now| act_create(&off.ctx(store), name, now))?
        }
        crate::ctl::Mode::Online => {
            let crate::ctl::Reply::Created(created) = ask(store, crate::ctl::Op::Create { name: name.map(str::to_owned) })? else {
                return Err("the mount gave a reply that is not a new ref".into());
            };
            created
        }
    };
    print_created(&created, json)
}

// ── root set, root unset ──────────────────────────────────────────────────────

/// One property change in the JSON of `root set` and `root unset`
/// (`value` is null for an unset). The reply of the mount, too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PropChanged {
    pub id: String,
    pub key: String,
    pub value: Option<String>,
}

/// Send `op` to the mount of `store`, print the notes of the reply on
/// stderr, and return the reply.
pub(crate) fn ask(store: &Path, op: crate::ctl::Op) -> Result<crate::ctl::Reply, Box<dyn Error>> {
    let (reply, notes) = crate::ctl::send(store, op)?;
    for note in notes {
        eprintln!("{note}");
    }
    Ok(reply)
}

/// The key rules of `root set` on `entry` (see [`run_set`]), then the
/// validate of the changed entry.
fn apply_set(entry: &mut RefEntry, key: &str, value: Option<&str>) -> Result<(), String> {
    match key {
        "name" => {
            let v = value.ok_or("the property name needs a value: root set <store> <ref> name <new name>")?;
            validate_name(v).map_err(|e| format!("the name {} is refused: {e}", printable(v)))?;
            entry.props.insert(key.to_owned(), v.to_owned());
        }
        PROP_DEFAULT => {
            if value.is_some() {
                return Err("the property default takes no value: root set <store> <ref> default".into());
            }
            if entry.kind != RefKind::Branch {
                return Err(format!("ref {} is a {}: only a branch can be the default branch", entry.id, entry.kind.name()));
            }
            entry.props.insert(key.to_owned(), "1".to_owned());
        }
        // `kind` is the kind of the ref, not a property. Only a temp ref can
        // change it, and only to a branch (the promote). The one `RefPut`
        // changes the kind and removes the end time, so the ref never has the
        // kind of a branch with a TTL. Without this arm the key would be
        // stored as a free property.
        "kind" => {
            let v = value.ok_or("the property kind needs a value: root set <store> <ref> kind branch")?;
            if v != "branch" || entry.kind != RefKind::Temp {
                return Err(format!(
                    "ref {} is a {}: only a temporary branch can change its kind, and only to branch: root set <store> <ref> kind branch",
                    entry.id,
                    entry.kind.name()
                ));
            }
            entry.kind = RefKind::Branch;
            entry.props.remove(PROP_EXPIRES);
        }
        PROP_EXPIRES => {
            return Err("the property expires is not set with root set: use pin add --ttl to make a pin that ends, and root unset <store> <ref> expires to remove an end time".into());
        }
        _ => {
            if key.is_empty() || key.len() > MAX_PROP_KEY {
                return Err(format!("a property key must be 1 to {MAX_PROP_KEY} bytes, this one is {} bytes", key.len()));
            }
            let v = value.ok_or_else(|| format!("the property {} needs a value: root set <store> <ref> {} <value>", printable(key), printable(key)))?;
            if v.len() > MAX_PROP_VALUE {
                return Err(format!("a property value must be at most {MAX_PROP_VALUE} bytes, this one is {} bytes", v.len()));
            }
            entry.props.insert(key.to_owned(), v.to_owned());
        }
    }
    entry.validate().map_err(|e| format!("ref {}: the change is refused: {e}", entry.id))
}

/// The `decide` of `root set`, offline and on the mount: the ref that `sel`
/// names, after the key rules ran on a copy of it (a refusal writes
/// nothing).
pub(crate) fn decide_set(view: &View, sel: &str, key: &str, value: Option<&str>) -> Result<RefId, Box<dyn Error>> {
    let entry = view.registry.resolve(sel, |_| true)?;
    apply_set(&mut entry.clone(), key, value)?;
    Ok(entry.id)
}

/// The `act` of `root set`, offline and on the mount: the key rules on the
/// entry of the registry at the write ([`DictMetadataStore::update_ref`],
/// research F12), one synced `RefPut`.
pub(crate) fn act_set(meta: &DictMetadataStore, id: RefId, key: &str, value: Option<&str>) -> Result<PropChanged, Box<dyn Error>> {
    let entry = meta.update_ref(&id, |e| apply_set(e, key, value))?;
    // The kind is not in `props`: the JSON value of a promote is the new kind.
    let shown = if key == "kind" { Some(entry.kind.name().to_owned()) } else { entry.props.get(key).cloned() };
    Ok(PropChanged { id: entry.id.to_string(), key: key.to_owned(), value: shown })
}

/// ROOT-03: set one property of the ref that `sel` names, with one synced
/// `RefPut` at the same target (no commit hash and no ref target changes,
/// and no object is written). `name` is checked by the name rules;
/// `default` takes no value and only a branch can have it (the registry
/// takes it from the old default); `expires` is not set here (`pin add
/// --ttl` writes it); `kind branch` makes a temporary branch a branch and
/// removes its end time (TMP-03); any other key is free text within the
/// registry limits. On a mounted store the mount runs it (`ctl::Op::Set`).
fn run_set(store: &Path, sel: &str, key: &str, value: Option<&str>, json: bool) -> Result<(), Box<dyn Error>> {
    let changed = match crate::ctl::mode(store)? {
        crate::ctl::Mode::Offline(lock) => {
            run_locked(store, &lock, |view| decide_set(view, sel, key, value), |off, id| act_set(&off.meta, id, key, value))?
        }
        crate::ctl::Mode::Online => {
            let op = crate::ctl::Op::Set { sel: sel.to_owned(), key: key.to_owned(), value: value.map(str::to_owned) };
            let crate::ctl::Reply::PropChanged(changed) = ask(store, op)? else {
                return Err("the mount gave a reply that is not a property change".into());
            };
            changed
        }
    };
    if json {
        print_line(format_args!("{}", serde_json::to_string(&changed)?))?;
    } else {
        print_line(format_args!("ref {}: {} set", changed.id, printable(&changed.key)))?;
    }
    Ok(())
}

/// The rules of `root unset` on `entry` (see [`run_unset`]), then the
/// validate of the changed entry.
fn apply_unset(entry: &mut RefEntry, key: &str) -> Result<(), String> {
    if key == "kind" {
        return Err("kind is the kind of the ref, not a property; a temporary branch becomes a branch with: root set <store> <ref> kind branch".into());
    }
    if entry.props.remove(key).is_none() {
        return Err(format!("ref {} has no property {}", entry.id, printable(key)));
    }
    entry.validate().map_err(|e| format!("ref {}: the change is refused: {e}", entry.id))
}

/// The `decide` of `root unset`, offline and on the mount (see
/// [`decide_set`]).
pub(crate) fn decide_unset(view: &View, sel: &str, key: &str) -> Result<RefId, Box<dyn Error>> {
    let entry = view.registry.resolve(sel, |_| true)?;
    apply_unset(&mut entry.clone(), key)?;
    Ok(entry.id)
}

/// The `act` of `root unset`, offline and on the mount (see [`act_set`]).
pub(crate) fn act_unset(meta: &DictMetadataStore, id: RefId, key: &str) -> Result<PropChanged, Box<dyn Error>> {
    let entry = meta.update_ref(&id, |e| apply_unset(e, key))?;
    Ok(PropChanged { id: entry.id.to_string(), key: key.to_owned(), value: None })
}

/// ROOT-03: remove one property of the ref that `sel` names, with one synced
/// `RefPut` at the same target. A ref that lacks the property is an error
/// that writes nothing. `unset <ref> default` leaves the store with no
/// default branch; `unset <ref> expires` removes the end time; `unset <ref>
/// kind` is refused (the kind is not a property). On a mounted store the
/// mount runs it (`ctl::Op::Unset`); the client prints the output.
fn run_unset(store: &Path, sel: &str, key: &str, json: bool) -> Result<(), Box<dyn Error>> {
    let changed = match crate::ctl::mode(store)? {
        crate::ctl::Mode::Offline(lock) => run_locked(store, &lock, |view| decide_unset(view, sel, key), |off, id| act_unset(&off.meta, id, key))?,
        crate::ctl::Mode::Online => {
            let crate::ctl::Reply::PropChanged(changed) = ask(store, crate::ctl::Op::Unset { sel: sel.to_owned(), key: key.to_owned() })? else {
                return Err("the mount gave a reply that is not a property change".into());
            };
            changed
        }
    };
    if json {
        print_line(format_args!("{}", serde_json::to_string(&changed)?))?;
    } else {
        print_line(format_args!("ref {}: {} removed", changed.id, printable(&changed.key)))?;
        if changed.key == PROP_DEFAULT {
            print_line(format_args!("the store has no default branch now; set one with: root set <store> <ref> default"))?;
        }
    }
    Ok(())
}

// ── root clone ────────────────────────────────────────────────────────────────

/// The `decide` of `root clone`, offline and on the mount: the name rules,
/// then the target of the source in the registry (its last commit, D18),
/// and the clock.
pub(crate) fn decide_clone(view: &View, source: &str, name: Option<&str>) -> Result<(ObjectKey, Now), Box<dyn Error>> {
    if let Some(n) = name {
        validate_name(n).map_err(|e| format!("the name {} is refused: {e}", printable(n)))?;
    }
    let src = view.registry.resolve(source, |_| true)?;
    Ok((src.target, view.now))
}

/// The `act` of `root clone`, offline and on the mount: one synced `RefPut`
/// of the new ref at `target`, with `target` as its parent.
pub(crate) fn act_clone(meta: &DictMetadataStore, name: Option<&str>, kind: CloneKind, (target, now): (ObjectKey, Now)) -> Result<Created, Box<dyn Error>> {
    let id = RefId::new_v7(now.ms, content::random_bytes::<10>()?);
    let props = name.iter().map(|n| ("name".to_owned(), (*n).to_owned())).collect();
    meta.put_ref(RefEntry { id, kind: kind.kind(), target, created_at: now.secs, parent: Some(target), props })?;
    Ok(Created { id: id.to_string(), target: target.to_hex() })
}

/// ROOT-04: make a ref at the commit of the ref that `source` names, with
/// that commit as `parent`. The target is the target of a ref, so `put_ref`
/// walks no closure (O(1)) and no object is copied. No property of the
/// source is copied, so the clone is never the default and never expires; it
/// has only `name` when `--name` is given. A source with a crash's write log
/// gives its last committed state (its registry target). On a mounted store
/// the mount runs it (`ctl::Op::Clone`): a clone of the mounted ref takes its
/// last commit.
fn run_clone(store: &Path, source: &str, name: Option<&str>, kind: CloneKind, json: bool) -> Result<(), Box<dyn Error>> {
    let created = match crate::ctl::mode(store)? {
        crate::ctl::Mode::Offline(lock) => {
            run_locked(store, &lock, |view| decide_clone(view, source, name), |off, decided| act_clone(&off.meta, name, kind, decided))?
        }
        crate::ctl::Mode::Online => {
            let op = crate::ctl::Op::Clone { source: source.to_owned(), name: name.map(str::to_owned), kind };
            let crate::ctl::Reply::Created(created) = ask(store, op)? else {
                return Err("the mount gave a reply that is not a new ref".into());
            };
            created
        }
    };
    print_created(&created, json)
}

/// Make a tag at `commit`, with `commit` as its parent (the shape of a tag
/// of `root clone --kind tag`), and the property `name` when `name` is
/// given. One synced `RefPut`; the name rules are the caller's check. The
/// tag of `root commit --snapshot`.
pub(crate) fn snapshot_tag(meta: &DictMetadataStore, commit: ObjectKey, name: Option<&str>, now: Now) -> Result<RefId, Box<dyn Error>> {
    let id = RefId::new_v7(now.ms, content::random_bytes::<10>()?);
    let props = name.iter().map(|n| ("name".to_owned(), (*n).to_owned())).collect();
    meta.put_ref(RefEntry { id, kind: RefKind::Tag, target: commit, created_at: now.secs, parent: Some(commit), props })?;
    Ok(id)
}

// ── root delete ───────────────────────────────────────────────────────────────

/// What `decide` of `root delete` hands to `act`.
pub(crate) struct DeletePlan {
    entry: RefEntry,
    is_default: bool,
    is_owner: bool,
}

/// The JSON of `root delete`.
#[derive(Serialize)]
struct Deleted {
    deleted: String,
    last_commit: String,
    gc: Option<String>,
}

/// The ref that `root delete` removed: the reply of the mount, too. The
/// name is for the text line only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DeletedRef {
    pub id: String,
    pub name: Option<String>,
    pub last_commit: String,
}

/// The text of a ref that a mount holds.
fn mounted_text(id: &RefId) -> String {
    format!("ref {id} is mounted; unmount it first")
}

/// The `decide` of `root delete`, offline and on the mount (see
/// [`run_delete`]). On a mount (`view.mounted`), the mounted ref is refused
/// first by its ID, so `--force` cannot pass it (CONTEXT [Delete online]).
/// The rules that read the write log are offline rules: on a mount the log
/// is live, and the owner is refused before them. `gc` is false on a mount:
/// the mount never runs the GC of a delete.
pub(crate) fn decide_delete(view: &View, store: &Path, sel: &str, force: bool, gc: bool) -> Result<DeletePlan, Box<dyn Error>> {
    let entry = view.registry.resolve(sel, |_| true)?.clone();
    let id = entry.id;
    let is_owner = id == view.owner;
    if view.mounted && is_owner {
        return Err(mounted_text(&id).into());
    }
    let is_default = view.registry.default_ref() == Some(id);
    let is_last_branch = entry.kind == RefKind::Branch && view.registry.iter().filter(|e| e.kind == RefKind::Branch).count() == 1;
    if (is_default || is_last_branch) && !force {
        let what = match (is_default, is_last_branch) {
            (true, true) => "the default branch and the last branch",
            (true, false) => "the default branch",
            _ => "the last branch",
        };
        return Err(format!("ref {id} is {what}; add --force to delete it").into());
    }
    if is_owner && !view.log_is_empty {
        return Err(format!(
            "ref {id} is the branch that the store head belongs to, and the store has a write log that a crash left; mount the store once so the log is replayed, then retry"
        )
        .into());
    }
    if gc && !view.log_is_empty {
        return Err("--gc is refused: the store has a write log that a crash left; mount the store once so the log is replayed, then retry".into());
    }
    // A held lock is a mount. This look writes nothing; `act` takes the lock
    // itself, so a mount that starts now is still refused.
    if RootLock::is_held(store, &id) {
        return Err(mounted_text(&id).into());
    }
    // The delete of the default writes the ref without `default` first:
    // check that write here, before anything is written (a stored bad
    // `expires` value makes it fail).
    if is_default {
        let mut cleared = entry.clone();
        cleared.props.remove(PROP_DEFAULT);
        cleared.validate().map_err(|e| format!("ref {id}: the change is refused: {e}"))?;
    }
    Ok(DeletePlan { entry, is_default, is_owner })
}

/// The `act` of `root delete`, offline and on the mount, in the order of
/// [`run_delete`]: the ref lock (held: refused), `before` (offline: the
/// owner detach and its commit; on a mount: nothing), the ref without
/// `default` for the default branch ([`DictMetadataStore::update_ref`]),
/// the removal record, then the lock file is removed. The detach and the
/// GC are in the offline path only, so the request thread of a mount has no
/// way to call them.
pub(crate) fn act_delete(
    ctx: &Ctx,
    plan: &DeletePlan,
    before: impl FnOnce(&DeletePlan) -> Result<(), Box<dyn Error>>,
) -> Result<DeletedRef, Box<dyn Error>> {
    let id = plan.entry.id;
    let lock = RootLock::try_acquire(ctx.store, &id, false)?.ok_or_else(|| mounted_text(&id))?;
    before(plan)?;
    if plan.is_default {
        ctx.meta.update_ref(&id, |e| {
            e.props.remove(PROP_DEFAULT);
            Ok(())
        })?;
    }
    ctx.meta.del_ref(&id)?;
    lock.remove();
    Ok(DeletedRef { id: id.to_string(), name: plan.entry.props.get("name").cloned(), last_commit: plan.entry.target.to_hex() })
}

/// The error of a GC after a delete: the ref is gone by now, so the text
/// names it and its last commit, and the command does not hide what it did.
fn gc_after_delete_failed(d: &DeletedRef, reason: &str) -> String {
    format!("deleted {}; last commit {}; but the GC failed: {reason}", d.id, d.last_commit)
}

/// The `GC:` text of `--gc` on a mounted store from the answer of the GC of
/// the mount (`online_gc::request_gc`): an outcome that starts with `ok`, or
/// the failure text with the outcome or the error.
fn online_gc_line(d: &DeletedRef, answer: Result<String, String>) -> Result<String, Box<dyn Error>> {
    match answer {
        Ok(outcome) if outcome.starts_with("ok") => Ok(outcome),
        Ok(outcome) | Err(outcome) => Err(gc_after_delete_failed(d, &outcome).into()),
    }
}

/// ROOT-05: delete the ref that `sel` names and print its last commit. The
/// command frees no object: the next GC does, or `--gc` runs one after the
/// delete.
///
/// The order is chosen so that every crash state scans, lists and can be
/// repaired (research OQ1). Each step is durable before the next one:
///
/// 1. the root lock of the ref (a held lock is a mount: refused, nothing is
///    written);
/// 2. for the owner ref (offline only): a commit with owner NIL (the head
///    commit stays); `check_head` accepts that head at every later step;
/// 3. for the default: the ref without its `default` property (a store with
///    no default branch is a valid store, a mount of it names the repair);
/// 4. the removal record (`del_ref`), then the lock file is removed.
///
/// Offline, the owner delete and `--gc` need an empty write log: a commit
/// installs a new root and deletes every older segment, and a log that a
/// crash left must be replayed by a mount first. Both are refused before
/// anything is written. `--gc` runs a GC on the open store.
///
/// On a mounted store the mount runs the delete (`ctl::Op::Delete`), and
/// the mounted ref is refused, also with `--force`. With `--gc` the client
/// then asks the GC thread of the mount for a GC (`online_gc::request_gc`)
/// and waits for it; the request thread never runs a GC (research F9).
fn run_delete(store: &Path, sel: &str, force: bool, gc: bool, json: bool) -> Result<(), Box<dyn Error>> {
    let (deleted, gc_line) = match crate::ctl::mode(store)? {
        crate::ctl::Mode::Offline(lock) => run_locked(
            store,
            &lock,
            |view| decide_delete(view, store, sel, force, gc),
            |off, plan| {
                let deleted = act_delete(&off.ctx(store), &plan, |plan| {
                    if plan.is_owner {
                        off.detach_owner();
                        MetadataStore::commit(&off.meta).map_err(|e| format!("commit failed: {e}"))?;
                    }
                    Ok(())
                })?;
                let gc_line = if gc {
                    MetadataStore::commit(&off.meta).map_err(|e| format!("commit failed: {e}"))?;
                    let roots = off.meta.gc_roots().map_err(|e| gc_after_delete_failed(&deleted, &format!("GC refused: {e}")))?;
                    let cs = Arc::clone(off.io.lock().unwrap().store());
                    let stats = crate::gc::gc_on_open_store(&cs, &roots, false).map_err(|e| gc_after_delete_failed(&deleted, &e.to_string()))?;
                    Some(crate::gc::stats_line(&stats))
                } else {
                    None
                };
                Ok((deleted, gc_line))
            },
        )?,
        crate::ctl::Mode::Online => {
            let crate::ctl::Reply::Deleted(deleted) = ask(store, crate::ctl::Op::Delete { sel: sel.to_owned(), force })? else {
                return Err("the mount gave a reply that is not a deleted ref".into());
            };
            let gc_line = if gc { Some(online_gc_line(&deleted, crate::online_gc::request_gc(store))?) } else { None };
            (deleted, gc_line)
        }
    };
    if json {
        let row = Deleted { deleted: deleted.id, last_commit: deleted.last_commit, gc: gc_line };
        print_line(format_args!("{}", serde_json::to_string(&row)?))?;
    } else {
        match &deleted.name {
            Some(n) => print_line(format_args!("deleted {} ({}); last commit {}", deleted.id, printable(n), deleted.last_commit))?,
            None => print_line(format_args!("deleted {}; last commit {}", deleted.id, deleted.last_commit))?,
        }
        if let Some(line) = gc_line {
            print_line(format_args!("GC: {line}"))?;
        }
    }
    Ok(())
}

// ── root log ──────────────────────────────────────────────────────────────────

/// One step of the history of a ref.
enum LogItem {
    /// A commit that was read.
    Commit(ObjectKey, Commit),
    /// A parent that is gone, in whole or in part: the end of the chain.
    Pruned(ObjectKey),
}

/// Walk the first-parent chain from `start`, newest first, and hand each step
/// to `emit`. Parents are weak links: a GC frees a parent that no ref holds,
/// so a parent that is gone is the normal end of a chain (`Pruned`). The GC
/// frees the objects of a dead value one by one, so a parent can also be gone
/// in part: its top node is in the store, and the chunk that the node names
/// is not (`CommitError::Missing`). That is `Pruned` too. A parent whose
/// objects are there and do not read (damaged data, an unknown hash, an I/O
/// error, bytes that are not a commit) is an error, never `Pruned`.
///
/// The start is the target of a ref, which the GC keeps whole: a start that
/// is not in the store (`contains` says so) or that does not read, also in
/// part, is an error. The same holds for a parent that `live` names (the
/// target of a ref, or the head commit; review WR-03): the GC keeps it whole
/// too, so if it is gone, in whole or in part, that is damage. Only the key
/// of the next step is kept: no visited set (a content-addressed chain
/// cannot cycle) and no list of commits.
///
/// `live` is the state at the start of the walk. On a mounted store, a ref
/// delete and a GC during the walk can free a commit that was live then
/// (Phase 36 review WR-03 limit). So before a kept key that is gone (in
/// whole or in part) gives an error, `recheck(key, first)` reads the state
/// again, once: true when the key is still kept (for the start: the ref
/// still names it). A parent that is no longer live is `Pruned`; a start
/// that the ref no longer names is an error that says the ref changed. The
/// re-read runs only on this failure path.
fn walk_log(
    start: ObjectKey,
    live: impl Fn(&ObjectKey) -> bool,
    contains: impl Fn(&ObjectKey) -> bool,
    mut read: impl FnMut(&ObjectKey) -> Result<Commit, CommitError>,
    mut recheck: impl FnMut(&ObjectKey, bool) -> Result<bool, Box<dyn Error>>,
    mut emit: impl FnMut(LogItem) -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    let mut key = start;
    let mut first = true;
    loop {
        // A key that the GC keeps whole: the start, or a live parent.
        let kept = first || live(&key);
        // The error of a kept key that is gone, in whole or in part.
        let lost = if !contains(&key) {
            if !kept {
                return emit(LogItem::Pruned(key));
            }
            if first {
                format!("the target commit {} is not in the store; run slicefs scrub", key.to_hex())
            } else {
                format!("commit {} is not in the store, but a ref or the head names it; run slicefs scrub", key.to_hex())
            }
        } else {
            match read(&key) {
                Ok(commit) => {
                    let next = commit.parents.first().copied();
                    emit(LogItem::Commit(key, commit))?;
                    match next {
                        Some(parent) => key = parent,
                        None => return Ok(()),
                    }
                    first = false;
                    continue;
                }
                Err(CommitError::Missing { .. }) if !kept => return emit(LogItem::Pruned(key)),
                Err(e @ CommitError::Missing { .. }) => format!("commit {} is in the store but does not read: {e}", key.to_hex()),
                Err(e) => return Err(format!("commit {} is in the store but does not read: {e}", key.to_hex()).into()),
            }
        };
        // The state can have changed since the walk started: read it again.
        if recheck(&key, first)? {
            return Err(lost.into());
        }
        if first {
            return Err(format!(
                "the target commit {} is gone, and the ref no longer names it: the ref changed or was deleted while the log ran; run the command again",
                key.to_hex()
            )
            .into());
        }
        return emit(LogItem::Pruned(key));
    }
}

/// The short hash of a commit: hex digits 2..14 (the first two are the tag).
fn short_hash(key: &ObjectKey) -> String {
    key.to_hex()[2..14].to_owned()
}

/// ROOT-07: print the first-parent chain of the ref that `sel` names. Takes no
/// lock: the registry is read as `root list` reads it and the commits are read
/// from a read-only open of the chunk store. Each line is written when the
/// commit is read, so the memory does not depend on the length of the chain.
/// The live commits (every ref target and the head commit, at most
/// `MAX_REFS` + 1 keys) are kept in a set: a parent among them is never
/// pruned (review WR-03). A kept commit that is gone makes the command read
/// the registry again, once ([`recheck_in`]).
fn run_log(store: &Path, sel: &str, json: bool) -> Result<(), Box<dyn Error>> {
    let state = read_registry(store)?;
    let entry = state.registry.resolve(sel, |_| true)?;
    let (id, target) = (entry.id, entry.target);
    let live: std::collections::HashSet<ObjectKey> =
        state.registry.iter().map(|e| e.target).chain(state.head.as_ref().map(|h| h.commit)).collect();
    let cs = content::open_read_only(store)?;
    let mut reader = NodeReader(Arc::clone(&cs));
    let walk = Walk { live: |k: &ObjectKey| live.contains(k), contains: |k: &ObjectKey| cs.contains(&to_id(k)), recheck: recheck_in(store, id) };
    write_log(&mut io::stdout().lock(), id, target, walk, |k| read_commit(&mut reader, k), json)
}

/// The `recheck` of [`walk_log`] for `root log` of the ref `id` in `store`:
/// read the committed registry again, then [`still_kept`].
fn recheck_in(store: &Path, id: RefId) -> impl FnMut(&ObjectKey, bool) -> Result<bool, Box<dyn Error>> + '_ {
    move |key, start| {
        let fresh = read_registry(store)?;
        Ok(still_kept(&fresh.registry, fresh.head.map(|h| h.commit), id, key, start))
    }
}

/// True when `key` is kept whole in the state of `registry` and the head
/// commit `head`: for the start, the ref `id` still names it; for a parent,
/// a ref or the head names it.
fn still_kept(registry: &Registry, head: Option<ObjectKey>, id: RefId, key: &ObjectKey, start: bool) -> bool {
    if start {
        return registry.get(&id).is_some_and(|e| e.target == *key);
    }
    head == Some(*key) || registry.iter().any(|e| e.target == *key)
}

/// The views of the store that [`walk_log`] takes, besides `read`.
struct Walk<L, C, R> {
    live: L,
    contains: C,
    recheck: R,
}

/// The output of `root log` for the ref `id` at `target`, written to `out`
/// as the walk goes (see [`walk_log`] for the parts of `walk` and `read`).
fn write_log<L, C, R>(
    out: &mut impl Write,
    id: RefId,
    target: ObjectKey,
    walk: Walk<L, C, R>,
    read: impl FnMut(&ObjectKey) -> Result<Commit, CommitError>,
    json: bool,
) -> Result<(), Box<dyn Error>>
where
    L: Fn(&ObjectKey) -> bool,
    C: Fn(&ObjectKey) -> bool,
    R: FnMut(&ObjectKey, bool) -> Result<bool, Box<dyn Error>>,
{
    let mut count = 0usize;
    let mut pruned: Option<ObjectKey> = None;
    let walked = walk_log(target, walk.live, walk.contains, read, walk.recheck, |item| {
        match item {
            LogItem::Commit(key, c) => {
                if json {
                    // The head of the object is written with the first
                    // commit, so an error before it leaves stdout empty.
                    if count == 0 {
                        write!(out, "{{\"schema\":{JSON_SCHEMA},\"ref\":{},\"commits\":[", serde_json::to_string(&id.to_string())?)?;
                    } else {
                        write!(out, ",")?;
                    }
                    let node: String = c.node.iter().map(|b| format!("{b:02x}")).collect();
                    let row = serde_json::json!({ "commit": key.to_hex(), "time": c.time, "node": node, "message": c.message });
                    write!(out, "{}", serde_json::to_string(&row)?)?;
                } else {
                    let node: String = c.node[..4].iter().map(|b| format!("{b:02x}")).collect();
                    let msg = c.message.as_deref().map_or_else(|| "-".to_owned(), printable);
                    writeln!(out, "{}  {}  {node}  {msg}", short_hash(&key), utc(c.time))?;
                }
                count += 1;
            }
            LogItem::Pruned(key) => {
                if !json {
                    writeln!(out, "(pruned) {}", short_hash(&key))?;
                }
                pruned = Some(key);
            }
        }
        Ok(())
    });
    if let Err(e) = walked {
        // JSON whose head is out: close the object with the error, so stdout
        // stays one JSON object (IN-06). The command still fails. A write
        // error of stdout itself (a closed pipe) gets no tail.
        if json && count > 0 && !is_broken_pipe(&*e) {
            let _ = writeln!(out, "],\"pruned\":null,\"error\":{}}}", serde_json::to_string(&e.to_string())?);
            let _ = out.flush();
        }
        return Err(e);
    }
    if json {
        let tail = pruned.map_or_else(|| "null".to_owned(), |k| format!("\"{}\"", k.to_hex()));
        writeln!(out, "],\"pruned\":{tail}}}")?;
    }
    out.flush()?;
    Ok(())
}

// ── root commit ───────────────────────────────────────────────────────────────

/// The JSON of `root commit`.
#[derive(Serialize)]
struct Committed {
    #[serde(rename = "ref")]
    id: String,
    commit: String,
    /// True when this command wrote a commit object for the ref.
    new: bool,
    /// The ID of the tag of `--snapshot` (none without it).
    tag: Option<String>,
}

/// The checks of the arguments of `root commit`, before any write: the
/// length of `message` (the encoder asserts the limit) and the name rules of
/// `name`. The client runs them, and the request server of a mount runs them
/// again (it trusts no client).
pub(crate) fn check_commit_args(message: Option<&str>, name: Option<&str>) -> Result<(), Box<dyn Error>> {
    if let Some(m) = message
        && m.len() > MAX_MESSAGE
    {
        return Err(format!("the message is {} bytes; a commit message is at most {MAX_MESSAGE} bytes", m.len()).into());
    }
    if let Some(n) = name {
        validate_name(n).map_err(|e| format!("the name {} is refused: {e}", printable(n)))?;
    }
    Ok(())
}

/// The kind rule of `root commit`: a branch or a temporary branch.
pub(crate) fn committable(entry: &RefEntry) -> Result<(), Box<dyn Error>> {
    if matches!(entry.kind, RefKind::Branch | RefKind::Temp) {
        return Ok(());
    }
    Err(format!(
        "ref {} is a {}: a tag or a pin names a fixed commit and takes no commit; commit a branch or a temporary branch",
        entry.id,
        entry.kind.name()
    )
    .into())
}

/// The refusal of `root commit` when the expiry pass removed its ref.
pub(crate) fn ended_text(id: &RefId) -> String {
    format!("ref {id} has ended; the expiry pass removed it")
}

/// The output of `root commit`, offline and online: the no-change note on
/// stderr when a message was given and no commit object was written, then
/// the hash (and the tag ID of `--snapshot`), or one JSON line.
fn print_committed(c: &Committed, message_given: bool, json: bool) -> Result<(), Box<dyn Error>> {
    if message_given && !c.new {
        eprintln!("note: ref {} has no change since commit {}; the message is not stored", c.id, c.commit);
    }
    if json {
        print_line(format_args!("{}", serde_json::to_string(c)?))?;
    } else {
        print_line(format_args!("{}", c.commit))?;
        if let Some(tag) = &c.tag {
            print_line(format_args!("{tag}"))?;
        }
    }
    Ok(())
}

/// ROOT-06: commit the ref that `sel` names and print its commit hash.
///
/// On a mounted store (`ctl::Mode::Online`) the mount runs the command
/// (`ctl::Op::Commit`): without `sel` it commits the mounted ref with the
/// commit of the commit timer and the unmount, and it replies after the
/// sync. The client prints the notes of the reply on stderr, then the same
/// output as offline.
///
/// Offline (default: the default branch), on a store that no mount holds.
/// Every refusal comes before any write. An unmounted ref has no
/// uncommitted state except a write log that a crash left: the recovery of a
/// mount start (`recover_pending_log`) replays it onto its owner and commits
/// it, with `message` only when the owner is the selected ref. The expiry
/// pass runs only when a ref has ended. With no log, no ended ref and no
/// `snapshot` the store is not opened to write (`open_offline` makes a
/// segment file and `finish` writes a root record), so nothing is written.
/// The hash is printed after the commit is synced.
///
/// `snapshot` (CONTEXT [--snapshot]): after the replay, the driver
/// [`run_locked`] runs with the held lock (the expiry pass first, as for
/// each command that makes a ref) and makes a tag at the target of the ref
/// ([`snapshot_tag`]); the tag ID is printed after the hash. The name is
/// checked before the replay.
fn run_commit(store: &Path, sel: Option<&str>, message: Option<&str>, snapshot: bool, name: Option<&str>, json: bool) -> Result<(), Box<dyn Error>> {
    check_commit_args(message, name)?;
    let message = message.filter(|m| !m.is_empty());
    let lock = match crate::ctl::mode(store)? {
        crate::ctl::Mode::Offline(lock) => lock,
        crate::ctl::Mode::Online => {
            let op = crate::ctl::Op::Commit { sel: sel.map(str::to_owned), message: message.map(str::to_owned), snapshot, name: name.map(str::to_owned) };
            let (reply, notes) = crate::ctl::send(store, op)?;
            for note in notes {
                eprintln!("{note}");
            }
            let crate::ctl::Reply::Committed { r#ref, commit, new, tag } = reply else {
                return Err("the mount gave a reply that is not a commit".into());
            };
            return print_committed(&Committed { id: r#ref, commit, new, tag }, message.is_some(), json);
        }
    };
    // The header for the recovery (`ctl::mode` checked it for a write).
    let opened = header::check(store, Want::Read)?;
    let segs = store.join("segments");
    let scan = || scan_store(&segs).map_err(|e| format!("failed to load segments: {e}"));
    let mut state = scan()?;
    let owner = state.head.ok_or_else(|| format!("no committed state found in segments at {}", segs.display()))?.owner;
    let entry = match sel {
        Some(sel) => state.registry.resolve(sel, |_| true)?,
        None => state
            .registry
            .default_ref()
            .and_then(|id| state.registry.get(&id))
            .ok_or_else(|| format!("the store has no default branch; give the ref: slicefs root commit {} <ref>", store.display()))?,
    };
    committable(entry)?;
    let id = entry.id;

    // A write log that a crash left: replay it onto its owner and commit it.
    let mut new = false;
    let dirty = crate::filesystem::DirtyConfig::default();
    let opts = crate::mount_target::RecoverOpts {
        hash: None,
        wal_config: mount::parse_wal_config(None),
        meta_cache_size: metadata::store_io::NODE_CACHE_BYTES,
        zstd_level: content::parse_compression(crate::cli::DEFAULT_COMPRESSION)?,
        dirty: &dirty,
        header: opened.header.as_ref(),
        message: if owner == id { message } else { None },
    };
    if let Some(recovered) = crate::mount_target::recover_pending_log(store, &lock, &state, &opts)? {
        eprintln!("{}", recovered.line);
        if owner == id {
            new = recovered.outcome.new;
        } else if message.is_some() {
            eprintln!("note: the write log of {} was replayed and committed with no message", crate::mount_target::owner_words(&owner));
        }
        state = scan()?;
    }

    let ended = || ended_text(&id);
    let (target, tag) = if snapshot {
        // The driver: the expiry pass, then the tag at the target that the
        // ref has after the pass (a ref that the pass removed is refused).
        run_locked(
            store,
            &lock,
            |view| Ok((view.registry.get(&id).ok_or_else(ended)?.target, view.now)),
            |off, (target, now)| Ok((target, Some(snapshot_tag(&off.meta, target, name, now)?))),
        )?
    } else {
        // The expiry pass, only when it has a ref to remove.
        let now = Now::read().secs;
        if expiry::has_ended_ref(&state.registry, state.head.map(|h| h.owner), now) {
            let off = open_offline(store, &lock, &state)?;
            let pass = expiry::run_pass(&off.meta, store, now);
            for note in expiry::notes(&pass) {
                eprintln!("{note}");
            }
            match pass {
                Ok(_) => off.finish()?,
                Err(failed) => {
                    let _ = off.abort();
                    return Err(failed.error);
                }
            }
            state = scan()?;
        }
        (state.registry.get(&id).ok_or_else(ended)?.target, None)
    };

    print_committed(&Committed { id: id.to_string(), commit: target.to_hex(), new, tag: tag.map(|t| t.to_string()) }, message.is_some(), json)
}

// ── Commands ──────────────────────────────────────────────────────────────────

/// Run one `slicefs root` command.
pub fn run_root(cmd: RootCmd, json: bool) -> Result<(), Box<dyn Error>> {
    match cmd {
        RootCmd::Create { store, name } => run_create(&store, name, json),
        RootCmd::Set { store, target, key, value } => run_set(&store, &target, &key, value.as_deref(), json),
        RootCmd::Unset { store, target, key } => run_unset(&store, &target, &key, json),
        RootCmd::Clone { store, source, name, kind } => run_clone(&store, &source, name.as_deref(), kind, json),
        RootCmd::Delete { store, target, force, gc } => run_delete(&store, &target, force, gc, json),
        RootCmd::Log { store, target } => run_log(&store, &target, json),
        RootCmd::Commit { store, target, message, snapshot, name } => run_commit(&store, target.as_deref(), message.as_deref(), snapshot, name.as_deref(), json),
        RootCmd::List { store, kind } => {
            let registry = list_registry(&store)?;
            let kind = kind.map(|k| k.kind());
            print_refs(&store, &registry, |e| kind.is_none_or(|k| e.kind == k), json)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A seeded store with one file, in `dir`.
    pub(crate) fn seeded_store(dir: &Path) -> PathBuf {
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"hello").unwrap();
        let store = dir.join("store");
        crate::seed::run_seed(&store, &src, None).unwrap();
        store
    }

    /// Each command on a mounted store refuses a reply of the wrong kind
    /// from the mount, with the text that names the kind it waited for.
    #[test]
    fn a_reply_of_the_wrong_kind_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = seeded_store(dir.path());
        let _server = crate::ctl::WrongServer::start(&store);
        let text = |r: Result<(), Box<dyn Error>>| r.unwrap_err().to_string();
        let not = |kind: &str| format!("the mount gave a reply that is not {kind}");
        assert_eq!(crate::ctl::registry(&store).unwrap_err().to_string(), not("a registry"));
        assert_eq!(text(run_create(&store, None, false)), not("a new ref"));
        assert_eq!(text(run_set(&store, "main", "color", Some("blue"), false)), not("a property change"));
        assert_eq!(text(run_unset(&store, "main", "color", false)), not("a property change"));
        assert_eq!(text(run_clone(&store, "main", None, CloneKind::Branch, false)), not("a new ref"));
        assert_eq!(text(run_delete(&store, "main", false, false, false)), not("a deleted ref"));
        assert_eq!(text(run_commit(&store, None, None, false, None, false)), not("a commit"));
    }

    /// A copy of the handle of a root lock (a child process that another
    /// thread starts holds one until its exec ends) does not keep the lock
    /// after the drop, and the probe `is_held` leaves no lock either.
    #[test]
    fn a_copy_of_the_handle_does_not_keep_the_root_lock() {
        let dir = tempfile::tempdir().unwrap();
        let id = RefId::new_v7(1_000, [4; 10]);
        let lock = RootLock::try_acquire(dir.path(), &id, false).unwrap().expect("free");
        let copy = lock._file.as_ref().unwrap().0.try_clone().unwrap();
        drop(lock);
        assert!(!RootLock::is_held(dir.path(), &id), "the lock is free after the drop");
        RootLock::try_acquire(dir.path(), &id, false).unwrap().expect("free after the probe");
        drop(copy);
    }

    #[test]
    fn utc_text() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(utc(4_102_444_800), "2100-01-01T00:00:00Z");
    }

    /// Research F9: the `GC:` text of `--gc` on a mounted store. An outcome
    /// that starts with `ok` is the text; another outcome, or an error of
    /// the request, gives the failure text that names the deleted ref.
    #[test]
    fn online_gc_line_maps_the_answer_of_the_mount() {
        let d = DeletedRef { id: "01ab".to_owned(), name: Some("c".to_owned()), last_commit: "ff00".to_owned() };
        assert_eq!(online_gc_line(&d, Ok("ok: 3 objects".to_owned())).unwrap(), "ok: 3 objects");
        let failed = |answer| online_gc_line(&d, answer).unwrap_err().to_string();
        assert_eq!(failed(Ok("GC failed: no space".to_owned())), "deleted 01ab; last commit ff00; but the GC failed: GC failed: no space");
        assert_eq!(failed(Err("the mount ended before the GC finished".to_owned())), "deleted 01ab; last commit ff00; but the GC failed: the mount ended before the GC finished");
    }

    #[test]
    fn printable_escapes_control_chars() {
        let p = printable("a\u{1b}[2Jb");
        assert!(!p.contains('\u{1b}'), "{p:?}");
        assert!(p.contains('a') && p.contains('b'), "{p:?}");
        assert!(!printable("a\nb\r\u{7}").chars().any(char::is_control));
        assert_eq!(printable("Grüße"), "Grüße");
    }

    /// MNT-02: the lock for a read-only mount makes nothing. With no `roots/`
    /// it gives a lock with no file and does not make the folder; a file that
    /// another handle holds exclusive gives `None`.
    #[test]
    fn try_acquire_existing_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let id = RefId::new_v7(1_000, [3; 10]);
        let lock = RootLock::try_acquire_existing(store, &id, true).unwrap().expect("a lock with no file");
        assert!(lock._file.is_none(), "no file, so no flock");
        assert!(!store.join("roots").exists(), "roots/ was made");
        drop(lock);

        // The folder exists, the file does not: still nothing is made.
        std::fs::create_dir_all(store.join("roots")).unwrap();
        let lock = RootLock::try_acquire_existing(store, &id, true).unwrap().expect("a lock with no file");
        assert!(lock._file.is_none());
        assert!(!RootLock::path(store, &id).exists(), "the lock file was made");
        drop(lock);

        // A file that is free: the shared lock takes it; two shared locks work together.
        std::fs::write(RootLock::path(store, &id), b"").unwrap();
        let a = RootLock::try_acquire_existing(store, &id, true).unwrap().expect("free");
        assert!(a._file.is_some(), "a real lock");
        let b = RootLock::try_acquire_existing(store, &id, true).unwrap().expect("shared with shared");
        assert!(b._file.is_some());
        drop((a, b));

        // A file that another handle holds exclusive: `None`.
        let held = RootLock::try_acquire(store, &id, false).unwrap().expect("free");
        assert!(RootLock::try_acquire_existing(store, &id, true).unwrap().is_none());
        drop(held);
        assert!(RootLock::try_acquire_existing(store, &id, true).unwrap().is_some());
    }

    /// The driver runs `decide` again after an expiry pass that removed a
    /// ref, and `act` gets the second result (PIN-02). The `D` of the
    /// second call is built from the registry that is left.
    #[test]
    fn the_driver_decides_again_after_a_removal() {
        let dir = tempfile::TempDir::new().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let store = dir.path().join("store");
        crate::seed::run_seed(&store, &src, None).unwrap();

        // A store with no ended ref: one call of `decide`, and its result.
        let calls = std::cell::Cell::new(0u32);
        let count = |view: &View| {
            calls.set(calls.get() + 1);
            Ok(view.registry.len())
        };
        let before = run_locked(&store, &header::lock_offline(&store).unwrap(), count, |_, n| Ok(n)).unwrap();
        assert_eq!((before, calls.get()), (1, 1));

        // Plant a pin that ended at time 1 (the pass of this call comes
        // before `act`, so the pin is still there for the next call).
        run_locked(
            &store,
            &header::lock_offline(&store).unwrap(),
            |view| Ok(view.now.secs),
            |off, secs| {
                let target = off.head.0;
                let props = [("expires".to_owned(), "1".to_owned())].into_iter().collect();
                off.meta.put_ref(RefEntry { id: RefId::new_v7(secs * 1000, [9; 10]), kind: RefKind::Pin, target, created_at: secs, parent: None, props })?;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(read_registry(&store).unwrap().registry.len(), 2);

        calls.set(0);
        let after = run_locked(&store, &header::lock_offline(&store).unwrap(), count, |_, n| Ok(n)).unwrap();
        assert_eq!(calls.get(), 2, "decide ran again after the removal");
        assert_eq!(after, 1, "act got the result of the second decide");
        assert_eq!(read_registry(&store).unwrap().registry.len(), 1);

        // Nothing ended: no second call.
        calls.set(0);
        run_locked(&store, &header::lock_offline(&store).unwrap(), count, |_, n| Ok(n)).unwrap();
        assert_eq!(calls.get(), 1);
    }

    /// A fake store for `walk_log`: the commits it holds, the keys that are
    /// present but do not read (damage), the keys whose top node is present
    /// but whose chunk is not (freed in part), and the live keys (the ref
    /// targets and the head commit, which a GC keeps whole). `fresh` is the
    /// state that a re-read of the registry finds (`None`: no change since
    /// the start, so every kept key is still kept); `rechecks` counts the
    /// re-reads.
    #[derive(Default)]
    struct Fake {
        commits: std::collections::HashMap<ObjectKey, Commit>,
        unreadable: Vec<ObjectKey>,
        partial: Vec<ObjectKey>,
        live: Vec<ObjectKey>,
        fresh: Option<Vec<ObjectKey>>,
        rechecks: std::cell::Cell<usize>,
    }

    impl Fake {
        fn contains(&self, k: &ObjectKey) -> bool {
            self.commits.contains_key(k) || self.unreadable.contains(k) || self.partial.contains(k)
        }

        fn read(&self, k: &ObjectKey) -> Result<Commit, CommitError> {
            match self.commits.get(k) {
                Some(c) => Ok(c.clone()),
                None if self.partial.contains(k) => Err(CommitError::Missing { key: *k, reason: "no chunk".to_owned() }),
                None => Err(CommitError::Unreadable { key: *k, reason: "damaged".to_owned() }),
            }
        }

        fn recheck(&self, k: &ObjectKey, _first: bool) -> Result<bool, Box<dyn Error>> {
            self.rechecks.set(self.rechecks.get() + 1);
            Ok(self.fresh.as_ref().is_none_or(|f| f.contains(k)))
        }

        fn walk(&self, start: ObjectKey) -> (Vec<LogItem>, Result<(), String>) {
            let mut items = Vec::new();
            let r = walk_log(
                start,
                |k| self.live.contains(k),
                |k| self.contains(k),
                |k| self.read(k),
                |k, first| self.recheck(k, first),
                |item| {
                    items.push(item);
                    Ok(())
                },
            );
            (items, r.map_err(|e| e.to_string()))
        }
    }

    /// IN-06: `root --json log` stays one JSON object when the walk fails
    /// after the first commit: the object ends with `"error"`, and the
    /// command still fails. An error before the first commit prints nothing.
    #[test]
    fn json_log_is_whole_after_an_error() {
        let (a, b, d) = (ObjectKey::example(1), ObjectKey::example(2), ObjectKey::example(4));
        let mut fake = Fake { commits: Default::default(), unreadable: vec![b], partial: Vec::new(), live: Vec::new(), ..Default::default() };
        fake.commits.insert(a, commit_of(&[b], 3));
        let id = RefId::new_v7(1_000, [5; 10]);
        let log = |fake: &Fake, start: ObjectKey, json: bool| {
            let mut out = Vec::new();
            let walk = Walk { live: |_: &ObjectKey| false, contains: |k: &ObjectKey| fake.contains(k), recheck: |k: &ObjectKey, f| fake.recheck(k, f) };
            let r = write_log(&mut out, id, start, walk, |k| fake.read(k), json);
            (String::from_utf8(out).unwrap(), r.map_err(|e| e.to_string()))
        };

        let (text, r) = log(&fake, a, true);
        let e = r.expect_err("a damaged parent fails the command");
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|err| panic!("{err}: {text}"));
        assert_eq!(v["commits"].as_array().unwrap().len(), 1, "{v}");
        assert_eq!(v["commits"][0]["commit"], a.to_hex());
        assert!(v["pruned"].is_null(), "{v}");
        assert_eq!(v["error"].as_str(), Some(e.as_str()), "{v}");
        assert!(text.ends_with("}\n"), "{text:?}");

        // The text output is unchanged: the lines that were printed stay.
        let (text, r) = log(&fake, a, false);
        assert!(r.is_err());
        assert_eq!(text.lines().count(), 1, "{text}");

        // An absent start: nothing on stdout, also in JSON.
        let (text, r) = log(&fake, d, true);
        assert!(r.is_err() && text.is_empty(), "{text}");

        // A whole chain has no `error`.
        fake.unreadable.clear();
        fake.commits.insert(b, commit_of(&[], 2));
        let (text, r) = log(&fake, a, true);
        assert_eq!(r, Ok(()));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(v.get("error").is_none(), "{v}");
        assert_eq!(v["commits"].as_array().unwrap().len(), 2);
    }

    fn commit_of(parents: &[ObjectKey], time: u64) -> Commit {
        Commit { tree: ObjectKey::example(99), parents: parents.to_vec(), time, node: [1; 16], message: None }
    }

    fn shown(items: &[LogItem]) -> Vec<(char, ObjectKey)> {
        items
            .iter()
            .map(|i| match i {
                LogItem::Commit(k, _) => ('c', *k),
                LogItem::Pruned(k) => ('p', *k),
            })
            .collect()
    }

    #[test]
    fn walk_log_tells_pruned_from_unreadable() {
        let (a, b, c, d) = (ObjectKey::example(1), ObjectKey::example(2), ObjectKey::example(3), ObjectKey::example(4));
        let mut fake = Fake { commits: Default::default(), unreadable: Vec::new(), partial: Vec::new(), live: Vec::new(), ..Default::default() };
        fake.commits.insert(a, commit_of(&[b], 3));
        fake.commits.insert(b, commit_of(&[c], 2));
        fake.commits.insert(c, commit_of(&[], 1));

        // A chain A -> B -> C: all three, newest first, then the end.
        let (items, r) = fake.walk(a);
        assert_eq!(r, Ok(()));
        assert_eq!(shown(&items), vec![('c', a), ('c', b), ('c', c)]);

        // B is not in the store: A, then Pruned(B).
        fake.commits.remove(&b);
        let (items, r) = fake.walk(a);
        assert_eq!(r, Ok(()));
        assert_eq!(shown(&items), vec![('c', a), ('p', b)]);

        // B is in the store but does not read: an error, and no Pruned.
        fake.unreadable.push(b);
        let (items, r) = fake.walk(a);
        let e = r.expect_err("a damaged parent is an error");
        assert!(e.contains(&b.to_hex()) && e.contains("does not read"), "{e}");
        assert_eq!(shown(&items), vec![('c', a)], "no Pruned for a damaged parent");

        // A GC freed B in part (its top node stays, its chunk is gone): A,
        // then Pruned(B). As a start (a ref target), that is an error.
        fake.unreadable.clear();
        fake.partial.push(b);
        let (items, r) = fake.walk(a);
        assert_eq!(r, Ok(()));
        assert_eq!(shown(&items), vec![('c', a), ('p', b)]);
        let (items, r) = fake.walk(b);
        let e = r.expect_err("a target freed in part is an error");
        assert!(e.contains(&b.to_hex()) && e.contains("does not read"), "{e}");
        assert!(items.is_empty());

        // A start that is absent is an error with no output.
        let (items, r) = fake.walk(d);
        let e = r.expect_err("an absent start is an error");
        assert!(e.contains(&d.to_hex()) && e.contains("not in the store"), "{e}");
        assert!(items.is_empty());

        // Phase 36 review WR-03: a parent that a ref names, or the head, is
        // never pruned. Absent, or freed in part, it is an error.
        fake.live.push(b);
        let (items, r) = fake.walk(a);
        let e = r.expect_err("a live parent freed in part is an error");
        assert!(e.contains(&b.to_hex()) && e.contains("does not read"), "{e}");
        assert_eq!(shown(&items), vec![('c', a)], "no Pruned for a live parent");
        fake.partial.clear();
        let (items, r) = fake.walk(a);
        let e = r.expect_err("an absent live parent is an error");
        assert!(e.contains(&b.to_hex()) && e.contains("names it") && e.contains("not in the store"), "{e}");
        assert_eq!(shown(&items), vec![('c', a)], "no Pruned for a live parent");
        fake.live.clear();

        // Two parents: only the first is followed.
        let mut fake = Fake { commits: Default::default(), unreadable: Vec::new(), partial: Vec::new(), live: Vec::new(), ..Default::default() };
        fake.commits.insert(a, commit_of(&[b, d], 3));
        fake.commits.insert(b, commit_of(&[], 2));
        fake.commits.insert(d, commit_of(&[], 1));
        let (items, r) = fake.walk(a);
        assert_eq!(r, Ok(()));
        assert_eq!(shown(&items), vec![('c', a), ('c', b)]);
    }

    /// Phase 36 review WR-03 limit: on a mounted store, a ref delete and a GC
    /// during the walk can free a commit that was live at the start. A kept
    /// key that is gone makes the walk read the state again, once; the
    /// normal path never reads it again.
    #[test]
    fn walk_log_reads_the_state_again_before_a_kept_key_fails() {
        let (a, b, c) = (ObjectKey::example(1), ObjectKey::example(2), ObjectKey::example(3));
        let mut fake = Fake { live: vec![b], ..Default::default() };
        fake.commits.insert(a, commit_of(&[b], 3));
        fake.commits.insert(b, commit_of(&[c], 2));
        fake.commits.insert(c, commit_of(&[], 1));

        // The normal path: no re-read, also with a live parent.
        let (items, r) = fake.walk(a);
        assert_eq!(r, Ok(()));
        assert_eq!(shown(&items), vec![('c', a), ('c', b), ('c', c)]);
        assert_eq!(fake.rechecks.get(), 0, "no re-read on the normal path");
        // A parent that is not live and is gone: Pruned, no re-read.
        fake.commits.remove(&c);
        let (items, r) = fake.walk(a);
        assert_eq!((shown(&items), r), (vec![('c', a), ('c', b), ('p', c)], Ok(())));
        assert_eq!(fake.rechecks.get(), 0);

        // The live parent B is gone, and a fresh read has no ref at B: the
        // ref was deleted and a GC freed B during the walk. Pruned.
        fake.commits.remove(&b);
        fake.fresh = Some(Vec::new());
        let (items, r) = fake.walk(a);
        assert_eq!((shown(&items), r), (vec![('c', a), ('p', b)], Ok(())));
        assert_eq!(fake.rechecks.get(), 1, "one re-read");
        // The same when B is gone only in part.
        fake.partial.push(b);
        let (items, r) = fake.walk(a);
        assert_eq!((shown(&items), r), (vec![('c', a), ('p', b)], Ok(())));
        assert_eq!(fake.rechecks.get(), 2);

        // B is still live in the fresh read: the old error (damage).
        fake.fresh = Some(vec![b]);
        let (items, r) = fake.walk(a);
        let e = r.expect_err("a parent that is still live is an error");
        assert!(e.contains(&b.to_hex()) && e.contains("does not read"), "{e}");
        assert_eq!(shown(&items), vec![('c', a)]);
        fake.partial.clear();
        let (_, r) = fake.walk(a);
        let e = r.expect_err("an absent parent that is still live is an error");
        assert!(e.contains("names it") && e.contains("run slicefs scrub"), "{e}");
        assert_eq!(fake.rechecks.get(), 4);

        // Damage (bytes that do not read) is an error with no re-read.
        fake.unreadable.push(b);
        fake.fresh = Some(Vec::new());
        let (_, r) = fake.walk(a);
        assert!(r.expect_err("damage").contains("does not read"));
        assert_eq!(fake.rechecks.get(), 4, "no re-read for damage");
    }

    /// The start that is gone: when the ref no longer names it in a fresh
    /// read, the error says that the ref changed while the log ran; when the
    /// ref still names it, the old error that asks for a scrub.
    #[test]
    fn walk_log_tells_a_changed_ref_from_a_lost_target() {
        let (a, d) = (ObjectKey::example(1), ObjectKey::example(4));
        let mut fake = Fake { partial: vec![a], ..Default::default() };
        let (_, r) = fake.walk(d);
        assert_eq!(r.unwrap_err(), format!("the target commit {} is not in the store; run slicefs scrub", d.to_hex()));
        let (_, r) = fake.walk(a);
        assert!(r.unwrap_err().contains("does not read"));
        assert_eq!(fake.rechecks.get(), 2);

        fake.fresh = Some(Vec::new());
        let changed = |k: &ObjectKey| {
            format!(
                "the target commit {} is gone, and the ref no longer names it: the ref changed or was deleted while the log ran; run the command again",
                k.to_hex()
            )
        };
        let (items, r) = fake.walk(d);
        assert_eq!((items.len(), r), (0, Err(changed(&d))));
        let (items, r) = fake.walk(a);
        assert_eq!((items.len(), r), (0, Err(changed(&a))));
        assert_eq!(fake.rechecks.get(), 4);
    }

    /// A re-read that fails gives its own error.
    #[test]
    fn walk_log_returns_the_error_of_a_failed_re_read() {
        let d = ObjectKey::example(4);
        let r = walk_log(d, |_| false, |_| false, |k| Err(CommitError::Missing { key: *k, reason: String::new() }), |_, _| Err("no registry".into()), |_| Ok(()));
        assert_eq!(r.unwrap_err().to_string(), "no registry");
    }

    /// `recheck_in` reads the committed registry of the store: the start is
    /// kept while the ref names it, a parent while a ref or the head names
    /// it. A store that does not read is an error.
    #[test]
    fn recheck_in_reads_the_registry_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = seeded_store(dir.path());
        let state = read_registry(&store).unwrap();
        let main = state.registry.resolve("main", |_| true).unwrap().clone();
        let other = ObjectKey::example(7);
        let mut recheck = recheck_in(&store, main.id);
        assert!(recheck(&main.target, true).unwrap(), "main still names its target");
        assert!(!recheck(&other, true).unwrap(), "main does not name another commit");
        assert!(recheck(&main.target, false).unwrap(), "a ref names it");
        assert!(!recheck(&other, false).unwrap(), "no ref and not the head");
        let gone = RefId::new_v7(1, [1; 10]);
        assert!(!recheck_in(&store, gone)(&main.target, true).unwrap(), "a deleted ref names nothing");
        assert!(recheck_in(&dir.path().join("none"), main.id)(&main.target, true).is_err());

        // The head alone keeps a parent.
        let empty = Registry::new();
        assert!(still_kept(&empty, Some(other), main.id, &other, false));
        assert!(!still_kept(&empty, None, main.id, &other, false));
    }

    /// Bytes that do not compress and do not repeat (a filler of a pack).
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// The 36-04 crash fault. A commit object is two store objects: a chunk
    /// with the commit bytes and the manifest node that names it (its key).
    /// A GC frees the dead objects of a mostly live pack one by one: it
    /// punches the whole blocks between kept records, and a dead record that
    /// holds no such block stays. So a GC can free the chunk of an unnamed
    /// parent and keep its manifest node. That parent is pruned (CMT-03), not
    /// damaged: `root log` must end the chain there. A named commit is marked
    /// whole, so it reads.
    ///
    /// The layout of the one pack (14-byte header; a record is a 42-byte head,
    /// the data and a 4-byte CRC): a live value to 4096, a dead filler to 8
    /// bytes before 8192, the parent's chunk across 8192, its manifest node,
    /// the child commit (named), a live value. The GC punches [4096, 8192):
    /// the filler and the parent's chunk go, the parent's node stays.
    #[test]
    fn a_parent_that_a_gc_freed_in_part_is_pruned() {
        use chunk_store::{mem::MemIo, ChunkStore, Options};
        use metadata::commit::write_commit;
        use metadata::gc::GcRoots;
        use metadata::store_io::{put_value, NodeWriter};

        const HEAD: usize = 14;
        const REC: usize = 42 + 4;
        const NODE_REC: usize = REC + 9 + 41;
        const BLOCK: usize = 4096;
        let tmp = tempfile::tempdir().unwrap();
        let opts = Options {
            pack_limit: 64 << 10,
            zstd_level: 0,
            index_background_merge: false,
            index_idle_merge_after: None,
            gc_tmp_dir: Some(tmp.path().join("gc-tmp")),
            ..Options::default()
        };
        let cs = Arc::new(ChunkStore::open_with(Arc::new(MemIo::new()), opts).unwrap());
        let live1 = put_value(&cs, &noise(BLOCK - HEAD - REC - NODE_REC, 1)).unwrap();
        cs.put(&noise(BLOCK - REC - 8, 2)).unwrap();
        let mut w = NodeWriter::new(Arc::clone(&cs));
        let parent = write_commit(&mut w, &commit_of(&[], 1));
        let child = write_commit(&mut w, &commit_of(&[parent], 2));
        w.result().unwrap();
        let live2 = put_value(&cs, &noise(2000, 3)).unwrap();
        let parts = chunk_store::file::file_objects(&cs, to_id(&parent)).unwrap();
        assert_eq!(parts.len(), 2, "the parent is one node and one chunk: {parts:?}");
        let parent_chunk = parts[1];

        // The offline GC (`slicefs gc`): the child is the only named commit
        // (a file root, as `Registry::gc_roots` gives it).
        let roots = GcRoots { meta_roots: Vec::new(), file_roots: vec![child, live1, live2] };
        let st = crate::gc::gc_on_open_store(&cs, &roots, false).unwrap();
        assert_eq!((st.packs_punched, st.packs_compacted, st.packs_deleted), (1, 0, 0), "{st:?}");
        assert!(cs.contains(&to_id(&parent)), "the parent's manifest node stays");
        assert!(!cs.contains(&parent_chunk), "the parent's chunk is gone");
        let mut reader = NodeReader(Arc::clone(&cs));
        assert_eq!(read_commit(&mut reader, &child).unwrap(), commit_of(&[parent], 2), "the named commit reads whole");

        let id = RefId::new_v7(1_000, [5; 10]);
        let log = |start: ObjectKey, json: bool, live: &[ObjectKey]| {
            let mut out = Vec::new();
            let mut reader = NodeReader(Arc::clone(&cs));
            let walk = Walk { live: |k: &ObjectKey| live.contains(k), contains: |k: &ObjectKey| cs.contains(&to_id(k)), recheck: |_: &ObjectKey, _| Ok(true) };
            let r = write_log(&mut out, id, start, walk, |k| read_commit(&mut reader, k), json);
            (String::from_utf8(out).unwrap(), r.map_err(|e| e.to_string()))
        };
        let (text, r) = log(child, false, &[]);
        assert_eq!(r, Ok(()), "{text}");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].starts_with(&short_hash(&child)), "{text}");
        assert_eq!(lines[1], format!("(pruned) {}", short_hash(&parent)));
        let (text, r) = log(child, true, &[]);
        assert_eq!(r, Ok(()), "{text}");
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["pruned"], parent.to_hex(), "{v}");
        assert!(v.get("error").is_none(), "{v}");

        // A ref target is not a weak link: a target freed in part is an error.
        let (text, r) = log(parent, false, &[]);
        let e = r.expect_err("a target freed in part is an error");
        assert!(e.contains(&parent.to_hex()) && e.contains("does not read"), "{e}");
        assert!(text.is_empty(), "{text}");

        // Phase 36 review WR-03: a parent that a ref names (or the head) is
        // kept whole by every GC, so its lost chunk is damage, not pruned.
        let (text, r) = log(child, false, &[parent]);
        let e = r.expect_err("a live parent freed in part is an error");
        assert!(e.contains(&parent.to_hex()) && e.contains("does not read"), "{e}");
        assert_eq!(text.lines().count(), 1, "the child is printed, no (pruned): {text}");
        assert!(!text.contains("(pruned)"), "{text}");
    }

    fn io_err(kind: io::ErrorKind) -> SegmentError {
        SegmentError::Io(io::Error::from(kind))
    }

    #[test]
    fn scan_retry_is_bounded() {
        // A segment that vanishes, then a header that is not written yet,
        // then success: three calls.
        let mut calls = 0;
        let r = scan_with_retry(|| {
            calls += 1;
            match calls {
                1 => Err(io_err(io::ErrorKind::NotFound)),
                2 => Err(io_err(io::ErrorKind::UnexpectedEof)),
                _ => Ok(calls),
            }
        });
        assert_eq!((r.unwrap(), calls), (3, 3));

        // A cause that stays: exactly three calls, then the error.
        let mut calls = 0;
        let r = scan_with_retry::<()>(|| {
            calls += 1;
            Err(io_err(io::ErrorKind::InvalidData))
        });
        assert!(matches!(r, Err(SegmentError::Io(_))));
        assert_eq!(calls, 3);

        // A damaged store, or an error that a retry cannot fix: one call.
        let mut calls = 0;
        let r = scan_with_retry::<()>(|| {
            calls += 1;
            Err(SegmentError::Corrupt("bad".to_owned()))
        });
        assert!(matches!(r, Err(SegmentError::Corrupt(_))));
        assert_eq!(calls, 1);
        let mut calls = 0;
        let r = scan_with_retry::<()>(|| {
            calls += 1;
            Err(io_err(io::ErrorKind::PermissionDenied))
        });
        assert!(r.is_err());
        assert_eq!(calls, 1);
    }
}
