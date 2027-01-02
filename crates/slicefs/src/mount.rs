//! `mount` subcommand — loads a seeded SliceFS store and starts a FUSE session.
//!
//! ## Store layout
//!
//! ```text
//! <store>/
//!   pack/ name/ branch/ ...  # The engine store (objects, tags, branches)
//!   local/                   # This machine: the journal of each branch
//!     <branch>.journal/      # The write log of the branch
//! ```
//!
//! A writable mount writes one branch of the store: the branch named after the
//! host name, or `--branch NAME`. The head of the store is the root of the
//! last commit of that branch (a commit object, `metadata::commit::read_head`), and the write
//! log is the journal of the branch on this machine (`--local-dir`). The only
//! writer fence of a branch is its lease (and the lock of its journal on this
//! machine): a second writer of the branch gets `BranchBusy`, and no file in
//! the store says that a mount runs.
//!
//! ## Usage
//!
//! ```text
//! slicefs mount <mountpoint> --store <store> [--noatime] [--cache-size <bytes>] [--wal-strategy <strategy>] [--branch <name>] [--local-dir <dir>]
//! ```
//!
//! The command blocks until the FUSE session ends (SIGTERM, Ctrl+C, or `slicefs unmount`).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuser::{Config, MountOption, SessionACL, SessionStop};
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::{StoreIo, NODE_CACHE_BYTES};
use metadata::wal::{WalConfig, create_wal};
use slicefs_traits::metadata::MetaError;
use crate::filesystem::{DirtyConfig, SliceFsFilesystem};
use crate::header;
use crate::lease::{LeaseSetup, RenewThread};
use crate::util::ts;
use chunk_store::ChunkProfile;
use crate::store_host::{Joiner, StoreHost};
use crate::ctl::{Line, Stream};
use crate::{Hashers, HostPlaces, MountServices, StoreOpener};

// ── Store loading ─────────────────────────────────────────────────────────────

/// The node store of a writable mount on its branch, and the journal of the branch.
pub(crate) type BranchIo = (Arc<Mutex<StoreIo>>, Arc<storage_engine::BranchLog>);

/// The node store of a read-only mount, and what it read of the branch.
type ReadOnlyBranch = (Arc<Mutex<StoreIo>>, BranchState);

/// The store of a writable mount: the metadata, its node store and the journal
/// of its branch. The writer lease of the branch lives as long as the node
/// store does: a second load of the branch is `BranchBusy` until both are dropped.
type LoadedStore = (DictMetadataStore, Arc<Mutex<StoreIo>>, Arc<storage_engine::BranchLog>);

/// What a mount reads of its branch: the head, the note, and the journal.
pub struct BranchState {
    /// The head commit of the branch: the commit object that is the root of its
    /// last engine commit. `None`: the branch has no commit yet.
    pub head: Option<metadata::commit::Head>,
    /// The note of the last engine commit: the properties of the branch
    /// (`metadata::names::Props`), copied into each commit.
    pub note: Vec<u8>,
    /// The requests (`Op` records) of the journal that no commit covers.
    pub pending: usize,
    /// The journal position of the last record that was read, or `None`.
    pub last: Option<metadata::wal::JournalLsn>,
}

/// Reads the head of a branch, and the journal that the branch has on this
/// machine. `commit` is the head commit of the branch (`None`: no commit).
/// With `log`, the requests that no commit covers are counted: they are
/// replayed by the mount, one at a time, so memory does not grow with the log.
pub(crate) fn read_branch_state(
    cs: &chunk_store::ChunkStore,
    commit: Option<&storage_engine::Commit>,
    log: Option<&storage_engine::BranchLog>,
) -> Result<BranchState, Box<dyn std::error::Error>> {
    use metadata::wal::Record;
    let head = commit.map(|c| metadata::commit::read_head(cs, c)).transpose().map_err(|e| format!("the head of the branch cannot be read: {e}"))?;
    let note = commit.map(|c| c.note.clone()).unwrap_or_default();
    let (mut pending, mut last) = (0, None);
    if let Some(log) = log {
        last = metadata::wal::replay(log, &mut |rec| {
            match rec {
                Record::Op(_) => pending += 1,
            }
            Ok(())
        })
        .map_err(|e| format!("failed to read the write log: {e}"))?;
    }
    Ok(BranchState { head, note, pending, last })
}

/// The branch that a mount writes: `--branch`, else the branch of `app`
/// (its `branch` key, else the name of this host).
fn branch_of(app: &impl HostPlaces, args_branch: Option<&str>) -> Result<String, Box<dyn std::error::Error>> {
    match args_branch {
        Some(b) => Ok(b.to_owned()),
        None => Ok(app.branch()?),
    }
}

/// The location of the store path `store`.
fn location(store: &Path) -> std::io::Result<crate::Location> {
    Ok(crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?.location())
}

/// Load a seeded store from disk, returning `(DictMetadataStore, Arc<Mutex<StoreIo>>, Arc<BranchLog>)`.
///
/// The branch is the branch of this host, with its journal in `local` of the
/// store directory ([`load_store_on`] gives others). The writer lease of the
/// branch is held until the node store and the journal are dropped.
///
/// Steps:
/// 1. Check the store header ([`check_writable`]).
/// 2. Open the branch (the writer lease and the journal): a live writer of the
///    same branch makes this fail with `BranchBusy`. The write log of the
///    branch still holds every request that was durably written before a
///    crash; the caller replays it.
/// 3. Read the head record of the branch.
/// 4. Reconstruct `DictMetadataStore` via `load_from_root`.
/// 5. Create the write log with `wal_config` on the journal and attach it.
///
/// `hash` is `--hash`: the write hash, checked against the store before it
/// opens (`None` keeps the recorded one). The opens come from `app`.
pub fn load_store(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    wal_config: WalConfig,
    hash: Option<&str>,
) -> Result<LoadedStore, Box<dyn std::error::Error>> {
    load_store_with(app, store_path, wal_config, hash, NODE_CACHE_BYTES)
}

/// [`load_store`] with the byte cap of the metadata node cache
/// (`--meta-cache-size`). It opens the head as it is.
pub fn load_store_with(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    wal_config: WalConfig,
    hash: Option<&str>,
    meta_cache_size: usize,
) -> Result<LoadedStore, Box<dyn std::error::Error>> {
    load_store_on(app, store_path, wal_config, hash, meta_cache_size, None, None)
}

/// [`load_store_with`] on the branch `branch` (`None`: the branch of `app`)
/// with its journal in `local` (`None`: the journal folder of `app`).
pub fn load_store_on(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    wal_config: WalConfig,
    hash: Option<&str>,
    meta_cache_size: usize,
    branch: Option<&str>,
    local: Option<&Path>,
) -> Result<LoadedStore, Box<dyn std::error::Error>> {
    let opened = check_writable(app, store_path)?;
    let branch = branch_of(app, branch)?;
    let (io, log) = open_branch_io(app, store_path, &branch, local, hash, meta_cache_size, None)?;
    let cs = Arc::clone(io.lock().unwrap().store());
    let state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log))?;
    if state.head.is_none() {
        return Err(format!("no committed state found on the branch {branch} of {}", store_path.display()).into());
    }
    // A request in the journal is replayed by the caller (`oplog::replay_log`).
    let replayed = if state.pending == 0 { state.last } else { None };
    let meta = open_meta(store_path, &io, &log, state.head, state.note, opened.header.as_ref(), wal_config, replayed)?;
    Ok((meta, io, log))
}

/// The steps of a writable mount before any state is read: the refusals of
/// the header. Returns the open decision of the header. The mount takes no
/// lock of the store: its branch lease is the only fence of a writer.
///
/// A store that this build may only read is refused ([`start`] chooses the
/// read-only mode for it). A store with no header is not a store.
fn check_writable(app: &impl StoreOpener, store_path: &Path) -> Result<header::Opened, Box<dyn std::error::Error>> {
    // The store header. The read-only mode is `load_store_read_only`, chosen
    // by `start`: refuse it here.
    let opened = header::check(app, store_path, header::Want::Mount)?;
    if opened.header.is_none() {
        return Err(format!(
            "store not found at {}: it has no header (the tag sys/format); make one with: slicefs store create",
            store_path.display()
        ).into());
    }
    if let header::Access::ReadOnly(flag) = &opened.access {
        return Err(header::msg_ro_write(store_path, flag).into());
    }
    Ok(opened)
}

/// The node store (the front on the branch, with the node cache) of a
/// writable mount, with the write hash of `--hash` (checked against the
/// store: another hash is refused; `None` keeps the recorded one), and the
/// journal of the branch on this machine. The cache cap is set before the store loads: the store keeps the
/// cache it is given. The writer holds the lease of the branch from here: a
/// live writer of the same branch is `BranchBusy`.
pub(crate) fn open_branch_io(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    branch: &str,
    local: Option<&Path>,
    hash: Option<&str>,
    meta_cache_size: usize,
    zstd_level: Option<i32>,
) -> Result<BranchIo, Box<dyn std::error::Error>> {
    open_branch_io_with(app, store_path, branch, local, hash, meta_cache_size, zstd_level, &LeaseSetup::default(), false, &print_sink())
}

/// [`open_branch_io`] with the lease setup of the caller and `force`
/// (`--force-takeover`). The note of a journal that was set aside goes to
/// `out`.
#[allow(clippy::too_many_arguments, reason = "the arguments of open_branch_io, the lease and the line sink")]
pub(crate) fn open_branch_io_with(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    branch: &str,
    local: Option<&Path>,
    hash: Option<&str>,
    meta_cache_size: usize,
    zstd_level: Option<i32>,
    lease: &LeaseSetup,
    force: bool,
    out: &LineSink,
) -> Result<BranchIo, Box<dyn std::error::Error>> {
    crate::content::select_hash(app, store_path, hash)?;
    let (mut node_io, log) = crate::open::store_io_on_branch_with(app, store_path, branch, local, zstd_level, lease, force)?;
    node_io.set_node_cache_bytes(meta_cache_size);
    if let Some(kept_at) = log.set_aside() {
        out(Stream::Err, &set_aside_message(branch, kept_at));
    }
    Ok((Arc::new(Mutex::new(node_io)), log))
}

/// The message of a mount whose journal was set aside: another machine wrote
/// the branch after this journal's last commit, so its records must not go onto
/// the branch. The records can be read with `storage_engine::read_aside`.
pub fn set_aside_message(branch: &str, kept_at: &Path) -> String {
    format!(
        "the write log of branch {branch} was set aside at {}: another machine wrote the branch since; the records are not replayed",
        kept_at.display()
    )
}

/// Build the metadata store at `head` (`None`: a new empty store, for a
/// branch with no commit): reconstruct it with `load_from_root`, attach the
/// head commit and the note of the branch (each commit copies the note), then
/// create the write log on the journal `log` and attach it. `replayed` is the
/// last record of the journal that the caller applied (see
/// `DictMetadataStore::note_replayed`). `header` is the header of the store
/// (every commit object of the store carries its node ID).
#[allow(clippy::too_many_arguments, reason = "the parts of one open; a struct would only move them")]
pub(crate) fn open_meta(
    store_path: &Path,
    io: &Arc<Mutex<StoreIo>>,
    log: &Arc<storage_engine::BranchLog>,
    head: Option<metadata::commit::Head>,
    note: Vec<u8>,
    header: Option<&header::Header>,
    wal_config: WalConfig,
    replayed: Option<metadata::wal::JournalLsn>,
) -> Result<DictMetadataStore, Box<dyn std::error::Error>> {
    let node_id = node_of(header)?;
    let mut meta = match head {
        Some(head) => {
            let meta = DictMetadataStore::load_from_root(io.clone(), &head.root)
                .map_err(|e| load_error(store_path, "failed to reconstruct metadata store", e))?;
            meta.attach_refs(RefsInit { node_id, head: Some((head.commit, head.root)), note });
            meta
        }
        None => {
            let meta = DictMetadataStore::new(io.clone());
            meta.attach_refs(RefsInit { node_id, head: None, note });
            meta
        }
    };
    let wal = create_wal(wal_config, Arc::clone(log)).map_err(|e| format!("failed to create WAL: {}", e))?;
    meta.set_wal(wal);
    meta.note_replayed(replayed);
    Ok(meta)
}

/// The file system of a write-log recovery: the compression level, the
/// dirty limits, the stall limit and the step policy of `opts` (review WR-05:
/// a test holds that the stall limit reaches it; Phase 72: the same for the
/// step policy).
fn recovery_fs(meta: DictMetadataStore, io: &Arc<Mutex<StoreIo>>, store_path: &Path, opts: &crate::mount_target::RecoverOpts) -> SliceFsFilesystem {
    let mut fs = SliceFsFilesystem::with_stall_limit(meta, io.clone(), Some(store_path.to_path_buf()), opts.stall_limit);
    fs.set_step_policy(Arc::clone(&opts.step_policy));
    fs.content().set_zstd_level(opts.zstd_level);
    fs.set_dirty_config(opts.dirty);
    fs
}

/// Replay the pending write log of the branch onto its head and commit it
/// (MNT-03). The requests apply to the tree they were made on. No record
/// leaves the journal before it is replayed and committed: the commit is the
/// first write that covers the log.
///
/// It streams the journal (`oplog::replay_log_typed`, bounded memory) and always
/// commits when it runs, also when the replay applied nothing: the commit
/// covers the log, so the log is closed. The commit carries `opts.message`.
/// It returns the `Replayed` line and the outcome of the commit, and prints
/// nothing. The front and the journal stay open: the caller goes on with
/// them (the mount), and a failed replay or commit returns the error with the
/// journal as it was, for the next start. The commit runs on the busy retry
/// (D-14): on a busy store it waits while the store makes progress, and it
/// fails with `MetaError::Busy` after the stall limit with no progress. A
/// busy give-up of the replay or of the commit keeps `MetaError::Busy` in
/// the chain of the error (owner answer Q2: exit code 75).
pub(crate) fn recover_pending(
    store_path: &Path,
    io: &Arc<Mutex<StoreIo>>,
    log: &Arc<storage_engine::BranchLog>,
    state: &BranchState,
    opts: &crate::mount_target::RecoverOpts,
) -> Result<crate::mount_target::Recovered, Box<dyn std::error::Error>> {
    if let Some(hook) = &opts.hook {
        let cs = Arc::clone(io.lock().unwrap().store());
        hook(crate::RecoveryPoint::BeforeReplay, &cs);
    }
    let meta = open_meta(store_path, io, log, state.head, state.note.clone(), opts.header, opts.wal_config.clone(), None)?;
    let fs = recovery_fs(meta, io, store_path, opts);
    let stop = |fs: &SliceFsFilesystem| {
        let _ = fs.meta().shutdown_wal();
    };
    // A replay or a commit that fails leaves the log for the next mount:
    // the lease stays too, as after a crash (#846 review IN-05).
    let keep = |fs: &SliceFsFilesystem| {
        stop(fs);
        fs.content().keep_lease_at_drop(true);
    };
    // A failed replay or commit keeps its error as the source of the error
    // of the recovery: a busy give-up (`MetaError::Busy`) stays visible to
    // the caller (owner answer Q2: exit code 75).
    let stats = match crate::oplog::replay_log_typed(&fs, log) {
        Ok(stats) => stats,
        Err(e) => {
            keep(&fs);
            // Plan 73.1-09: a replay that a stop ended in an upload wait (a
            // joined root runs in `StopEnds`) names the stop with the words
            // of the stop error of a commit, not the errno of the stopped
            // store call. A busy give-up keeps its text.
            let why = if crate::commit_timer::stopped_not_busy(&fs, &e) { crate::commit_timer::STOP_WHY.to_owned() } else { e.to_string() };
            let text = format!("write log replay failed: {why}; the write log stays as it was, and the next mount replays it again; {}", crate::filesystem::LEASE_STAYS);
            return Err(Box::new(RecoveryFailed { text, source: Box::new(e) }));
        }
    };
    let meta = fs.meta();
    // D-14: the commit after the replay is one try of the busy retry. A
    // busy try (also after its commit was prepared: the dropped
    // `PreparedCommit` gives its trees back) is followed by a new whole
    // commit while the store makes progress. A stop of the store ends it at
    // once (D-12). Each error, a busy give-up too, keeps the log and the
    // lease (#849).
    let commit = || {
        let prepared = meta.begin_commit_with(opts.message.map(str::to_owned))?;
        meta.finish_commit_outcome(prepared)
    };
    let retry = crate::handlers::RetryOpts { busy_by_result: true, ..crate::handlers::RetryOpts::default() };
    let outcome = match crate::commit_timer::retried_unit(&fs, "commit after replay", retry, commit) {
        Ok(outcome) => outcome,
        Err(e) => {
            keep(&fs);
            // Plan 73.1-09: a commit that a stop ended in an upload wait
            // gives the stop error of the unit, as its retry does at a stop.
            let e = crate::commit_timer::stop_or_unit(&fs, "commit after replay", e);
            let text = format!("commit after replay failed: {e}; {}", crate::filesystem::LEASE_STAYS);
            return Err(Box::new(RecoveryFailed { text, source: Box::new(e) }));
        }
    };
    let synced = meta.flush_wal();
    stop(&fs);
    synced.map_err(|e| format!("sync after replay failed: {e}"))?;
    Ok(crate::mount_target::Recovered { line: crate::mount_target::recovery_line(&stats, &branch_label(&state.note)), outcome })
}

/// A replay or a commit after it that failed in [`recover_pending`]: the
/// text of the recovery (it names the kept log and the lease), with the
/// error of the replay or of the commit as its source.
#[derive(Debug)]
struct RecoveryFailed {
    text: String,
    source: Box<dyn std::error::Error + Send + Sync>,
}

impl std::fmt::Display for RecoveryFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for RecoveryFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.source)
    }
}

/// The name of the branch for a message: the name in its note, else none.
fn branch_label(note: &[u8]) -> String {
    metadata::names::Props::decode(note).ok().and_then(|p| p.name).unwrap_or_else(|| "the branch".to_owned())
}

/// The store of a read-only mount: the metadata and its node store.
type ReadOnlyStore = (DictMetadataStore, Arc<Mutex<StoreIo>>);
/// [`ReadOnlyStore`] and the branch that its hold is on (`None`: no hold).
type HeldReadOnlyStore = (DictMetadataStore, Arc<Mutex<StoreIo>>, Option<String>);

/// Load a store for the read-only daemon mode (a store with the unknown
/// ro_compat flag `flag`): the head of the branch of this host, a reader of its
/// head commit, no write hash change, no write log. Nothing in the store
/// changes. Refuses a store whose write log has requests that only a writer can
/// replay.
pub fn load_store_read_only(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    flag: &header::Flag,
) -> Result<ReadOnlyStore, Box<dyn std::error::Error>> {
    load_store_read_only_with(app, store_path, flag, NODE_CACHE_BYTES)
}

/// [`load_store_read_only`] with the byte cap of the metadata node cache
/// (`--meta-cache-size`).
pub fn load_store_read_only_with(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    flag: &header::Flag,
    meta_cache_size: usize,
) -> Result<ReadOnlyStore, Box<dyn std::error::Error>> {
    let (io, state) = open_read_only_branch(app, store_path, flag, meta_cache_size, None, None, false)?;
    load_read_only_at(app, store_path, io, &state)
}

fn no_head(store_path: &Path) -> String {
    format!("no committed state found on the branch of {}", store_path.display())
}

/// The refusals of a mount of a store that this release can only read
/// (a write log that has requests), then
/// a reader of the head commit of the branch `branch` (`None`: this host).
/// With `hold` the reader writes its hold lease, the only record that a
/// read-only open writes (the mount, which renews it). The write log of the
/// branch is not read: this release cannot replay it.
fn open_read_only_branch(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    flag: &header::Flag,
    meta_cache_size: usize,
    branch: Option<&str>,
    local: Option<&Path>,
    hold: bool,
) -> Result<ReadOnlyBranch, Box<dyn std::error::Error>> {
    let branch = branch_of(app, branch)?;
    let (mut node_io, commit) = if hold {
        crate::open::store_io_read_branch_holding(app, store_path, &branch)?
    } else {
        crate::open::store_io_read_branch(app, store_path, &branch)?
    };
    node_io.set_node_cache_bytes(meta_cache_size);
    let cs = Arc::clone(node_io.store());
    let mut state = read_branch_state(&cs, commit.as_ref(), None)?;
    // A write log that a crash left has requests that this release cannot
    // replay. The journal is read with no lease and no change.
    if let Some(commit) = &commit {
        let local = app.journal_dir(&location(store_path)?, local);
        let dir = storage_engine::DirHome::new(&local).journal_path(&branch).map_err(|e| format!("the journal of the branch {branch}: {e}"))?;
        if dir.is_dir() {
            let from = commit.cover.map_or(0, |(_, lsn)| lsn);
            let mut pending = 0;
            storage_engine::read_records(&dir, from, &mut |rec| {
                if matches!(metadata::wal::decode_record(rec), Ok(metadata::wal::Record::Op(_))) {
                    pending += 1;
                }
                Ok(())
            })
            .map_err(|e| format!("the write log of the branch {branch} cannot be read: {e}"))?;
            state.pending = pending;
            if pending > 0 {
                return Err(header::msg_log_pending(store_path, pending, flag).into());
            }
        }
    }
    Ok((Arc::new(Mutex::new(node_io)), state))
}

/// The mount of a store with the unknown ro_compat flag `flag` on the branch
/// `branch` (`None`: this host). It loads the head commit of the branch,
/// read-only: no write log, no data written. The reader holds its commit with
/// a hold lease (lease records only), so the collector of any host keeps it.
/// The third value is the branch that the hold is on, for the renew thread:
/// `None` when the branch has no commit (nothing to hold).
fn load_store_read_only_on(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    flag: &header::Flag,
    meta_cache_size: usize,
    branch: Option<&str>,
    local: Option<&Path>,
) -> Result<HeldReadOnlyStore, Box<dyn std::error::Error>> {
    let (io, state) = open_read_only_branch(app, store_path, flag, meta_cache_size, branch, local, true)?;
    let held = state.head.is_some().then(|| branch_of(app, branch)).transpose()?;
    let (meta, io) = load_read_only_at(app, store_path, io, &state)?;
    Ok((meta, io, held))
}

/// Load the head commit of `state` on the node store `io`, with no write log
/// (nothing is written, none is made). No commit runs on this store.
pub(crate) fn load_read_only_at(
    app: &impl StoreOpener,
    store_path: &Path,
    io: Arc<Mutex<StoreIo>>,
    state: &BranchState,
) -> Result<ReadOnlyStore, Box<dyn std::error::Error>> {
    let head = state.head.as_ref().ok_or_else(|| no_head(store_path))?;
    let meta = DictMetadataStore::load_from_root(io.clone(), &head.root)
        .map_err(|e| load_error(store_path, "failed to reconstruct metadata store", e))?;
    let node_id = node_of(header::check(app, store_path, header::Want::Read)?.header.as_ref())?;
    meta.attach_refs(RefsInit { node_id, head: Some((head.commit, head.root)), note: state.note.clone() });
    Ok((meta, io))
}

/// The file system of the tar view of the commit of the held ref `info`
/// (`--tar`, OBJ-07): read through `cs`, the front of the hold. The file is
/// owned by the owner of the root directory of the commit. `Ok(None)` when
/// the commit has no stored view.
fn tar_view_of(
    meta: &DictMetadataStore,
    cs: &Arc<chunk_store::ChunkStore>,
    info: &metadata::names::RefInfo,
    head: Option<&metadata::commit::Head>,
) -> Result<Option<crate::tar::mount::TarViewFs>, Box<dyn std::error::Error>> {
    use slicefs_traits::metadata::MetadataStore;
    let head = head.ok_or("the ref has no commit")?;
    let root = meta.get_inode(meta.root_ino())?;
    let name = crate::tar::mount::file_name(info.name(), &info.id.to_string());
    Ok(crate::tar::mount::TarViewFs::of_commit(Arc::clone(cs), &head.commit, &name, (root.uid, root.gid))?)
}

/// The node ID of a store header: every commit object of the store carries
/// it. A header always has one (the parse refuses a format 9 header with no
/// node line); `None` is a store with no header at all.
pub(crate) fn node_of(header: Option<&header::Header>) -> Result<[u8; 16], Box<dyn std::error::Error>> {
    header.and_then(header::Header::node).ok_or_else(|| "the store header has no node line".into())
}

/// The note of a new branch, made by a mount of a branch that has no commit:
/// the properties of a branch of that name (`metadata::names::Props`), which
/// each commit of the branch copies. A reserved prefix in the name is refused.
fn new_branch_note(name: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use metadata::names::{check_user_name, Props, RefId, RefKind};
    check_user_name(name).map_err(|e| format!("the branch name {} is refused: {e}", crate::roots::printable(name)))?;
    let now = crate::roots::Now::read();
    let mut props = Props::new(RefId::new_v7(now.ms, crate::content::random_bytes::<10>()?), RefKind::Branch, now.secs);
    props.name = Some(name.to_owned());
    Ok(props.encode()?)
}

/// The text of a failed `load_from_root` of the store `store_path`: M19
/// for a root record whose maps are not prolly trees (a store of an interim
/// build), else `what: <error>`.
fn load_error(store_path: &Path, what: &str, e: MetaError) -> String {
    match &e {
        MetaError::Corrupted(s) if s.starts_with(metadata::store::FLAT_MAPS_REFUSED) => {
            header::msg_interim_flat_maps(store_path)
        }
        _ => format!("{what}: {e}"),
    }
}

// ── Mount options ─────────────────────────────────────────────────────────────

/// Build the FUSE mount configuration.
///
/// Always includes: `FSName("slicefs")`, `DefaultPermissions`.
/// Adds `NoAtime` when `noatime` is true.
/// Sets the ACL to `SessionACL::All` when `allow_other` is true.
/// On macOS, adds `CUSTOM("backend=<name>")` when a backend is provided.
/// ACL defaults to `Owner` (only the mounting user can access the filesystem).
pub fn build_mount_options(
    noatime: bool,
    allow_other: bool,
    #[cfg(target_os = "macos")] backend: Option<&crate::fuset_backend::FuseTBackend>,
    #[cfg(not(target_os = "macos"))] _backend: Option<()>,
) -> Config {
    let mut mount_options = vec![
        MountOption::FSName("slicefs".to_string()),
        MountOption::DefaultPermissions,
    ];
    if noatime {
        mount_options.push(MountOption::NoAtime);
    }
    // macOS FUSE-T: pass the backend as `backend=<name>`; libfuse-t turns it into
    // `go-nfsv4 --backend <name>`. (The earlier "Invalid request" on FUSE-T 1.2.x
    // was not caused by this option but by fuser's INIT reply size — fixed in
    // vendor/fuser, see PATCHES.md.)
    #[cfg(target_os = "macos")]
    if let Some(b) = backend {
        mount_options.push(MountOption::CUSTOM(b.as_mount_option().to_string()));
    }

    let mut cfg = Config::default();
    cfg.mount_options = mount_options;
    // fuser 0.17 uses SessionACL to control allow_other: SessionACL::All
    // passes `allow_other` to the kernel, SessionACL::Owner restricts access
    // to the mounting user only.
    cfg.acl = if allow_other { SessionACL::All } else { SessionACL::Owner };
    cfg
}

// ── Mount record ──────────────────────────────────────────────────────────────

/// The record of the options of a mount (PD-05): typed values only. The
/// run fields (`workers`, `backend`, `fuse_t_version`) are `None`:
/// [`Started::record_run_facts`] fills them.
fn mount_record(args: &StartArgs, writable: bool, ref_kind: crate::ctl::RefKindWord, role: crate::ctl::RoleWord, config: &Config) -> crate::ctl::MountRecord {
    use crate::ctl::{AccessWord, BranchFrom, LocalDirFrom, PoolsWord, WalWord};
    let wal_strategy = match parse_wal_config(args.wal_strategy.as_deref()) {
        WalConfig::PerOp => WalWord::PerOp,
        WalConfig::FlushOnFsync => WalWord::FlushOnFsync,
        WalConfig::Periodic { .. } => WalWord::Periodic,
        WalConfig::NoWal => WalWord::NoWal,
    };
    crate::ctl::MountRecord {
        schema: crate::ctl::RECORD_SCHEMA,
        slicefs_version: env!("CARGO_PKG_VERSION").to_owned(),
        role,
        ref_kind,
        access: if writable { AccessWord::ReadWrite } else { AccessWord::ReadOnly },
        fuse_options: fuse_option_words(config),
        allow_other: args.allow_other,
        workers: None,
        workers_from: None,
        wal_strategy,
        commit_interval_secs: args.commit_interval_secs,
        gc_interval_secs: args.gc_interval_secs,
        zstd_level: args.zstd_level,
        dirty_budget_bytes: args.dirty.budget as u64,
        dirty_limit_bytes: args.dirty.limit as u64,
        dirty_idle_secs: args.dirty.idle_secs,
        dirty_expire_secs: args.dirty.expire_secs,
        meta_cache_bytes: args.meta_cache_size.unwrap_or(NODE_CACHE_BYTES) as u64,
        tar: args.tar,
        temp: args.temp,
        force_takeover: args.force_takeover,
        branch: if args.branch.is_some() { BranchFrom::Given } else { BranchFrom::Host },
        local_dir: if args.local_dir.is_some() { LocalDirFrom::Given } else { LocalDirFrom::Default },
        pools: match args.pools {
            Some(true) => PoolsWord::On,
            Some(false) => PoolsWord::Off,
            None => PoolsWord::Default,
        },
        backend: None,
        fuse_t_version: None,
    }
}

/// The FUSE options of `config` as words: the fuser name of each option
/// (`fsname=slicefs`, `default_permissions`, `ro`), then `allow_other` or
/// `allow_root` from the ACL. A value that is not a token gives `custom`
/// ([`crate::report::fuse_word`]).
fn fuse_option_words(config: &Config) -> Vec<String> {
    let mut words: Vec<String> = config.mount_options.iter().map(|o| crate::report::fuse_word(&option_word(o))).collect();
    match config.acl {
        SessionACL::All => words.push("allow_other".to_owned()),
        SessionACL::RootAndOwner => words.push("allow_root".to_owned()),
        SessionACL::Owner => {}
    }
    words
}

/// The fuser name of the mount option `o`.
fn option_word(o: &MountOption) -> String {
    let word = match o {
        MountOption::FSName(v) => return format!("fsname={v}"),
        MountOption::Subtype(v) => return format!("subtype={v}"),
        MountOption::CUSTOM(v) => return v.clone(),
        MountOption::AutoUnmount => "auto_unmount",
        MountOption::DefaultPermissions => "default_permissions",
        MountOption::Dev => "dev",
        MountOption::NoDev => "nodev",
        MountOption::Suid => "suid",
        MountOption::NoSuid => "nosuid",
        MountOption::RO => "ro",
        MountOption::RW => "rw",
        MountOption::Exec => "exec",
        MountOption::NoExec => "noexec",
        MountOption::Atime => "atime",
        MountOption::NoAtime => "noatime",
        MountOption::DirSync => "dirsync",
        MountOption::Sync => "sync",
        MountOption::Async => "async",
    };
    word.to_owned()
}

// ── WAL config parsing ────────────────────────────────────────────────────────

/// Parse a WAL strategy string to a `WalConfig`.
///
/// Accepted values: "per-op" (default), "flush-on-fsync", "periodic", "no-wal".
pub fn parse_wal_config(strategy: Option<&str>) -> WalConfig {
    match strategy.unwrap_or("per-op") {
        "flush-on-fsync" => WalConfig::FlushOnFsync,
        "periodic" => WalConfig::Periodic { interval_secs: 5 },
        "no-wal" => WalConfig::NoWal,
        _ => WalConfig::PerOp,
    }
}

// ── Mountpoint guard ──────────────────────────────────────────────────────────

/// Check if a mountpoint is already mounted.
///
/// Uses `mount` command output to detect existing FUSE mounts at the given path.
/// Returns an error if the mountpoint is already in use, preventing stale process
/// accumulation when `slicefs mount` is invoked multiple times on the same path.
fn check_mountpoint_not_in_use(mountpoint: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let canonical = mountpoint.canonicalize().unwrap_or_else(|_| mountpoint.to_path_buf());
    let output = std::process::Command::new("mount")
        .output()
        .map_err(|e| format!("failed to run `mount`: {}", e))?;
    let mount_table = String::from_utf8_lossy(&output.stdout);
    let mount_str = canonical.to_string_lossy();
    for line in mount_table.lines() {
        // mount output format: "<device> on <path> (<options>)"
        if let Some(on_idx) = line.find(" on ") {
            let rest = &line[on_idx + 4..];
            let mount_path = rest.split(" (").next().unwrap_or(rest);
            if mount_path == mount_str.as_ref() {
                return Err(format!(
                    "mountpoint {} is already in use:\n  {}\nRun `slicefs unmount {}` or `umount {}` first.",
                    mountpoint.display(),
                    line,
                    mountpoint.display(),
                    mountpoint.display(),
                ).into());
            }
        }
    }
    Ok(())
}

/// Debug builds only (POOL-03 live check): with `k` (`--test-panic-create K`,
/// a number of 1 or more), the k-th new entry of this mount panics at its
/// half-done point (linked, its record not appended). Creates, mknods,
/// symlinks and mkdirs count together. `None`: no test panic.
#[cfg(debug_assertions)]
fn set_test_panic_create(fs: &SliceFsFilesystem, k: Option<u64>) {
    let Some(k) = k else { return };
    eprintln!(
        "[{}] WARNING: test panic set: new entry number {k} panics (creates, mknods, symlinks and mkdirs count together)",
        ts()
    );
    let seen = std::sync::atomic::AtomicU64::new(0);
    fs.test_set_mkdir_hook(Some(Arc::new(move || {
        if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 == k {
            panic!("--test-panic-create: test panic in new entry number {k}");
        }
    })));
}

// ── start / stop ──────────────────────────────────────────────────────────────

/// Where the start of a root puts its lines (the target line, the replay
/// line, the compression line, the read-only lines, the notes): each line
/// with its stream. A mount of its own prints them ([`print_sink`]); the
/// store process collects the lines of a joined root and gives them to the
/// client of that mount, which prints them (Pitfall 3 of Phase 60).
pub(crate) type LineSink = Arc<dyn Fn(Stream, &str) + Send + Sync>;

/// The sink that prints each line on its stream: stdout or stderr.
pub(crate) fn print_sink() -> LineSink {
    Arc::new(|stream, text| match stream {
        Stream::Out => println!("{text}"),
        Stream::Err => eprintln!("{text}"),
    })
}

/// A sink that keeps the lines in order, and the lines that it kept.
pub(crate) fn collect_sink() -> (LineSink, Arc<Mutex<Vec<Line>>>) {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&kept);
    let sink: LineSink = Arc::new(move |stream, text: &str| {
        into.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Line { stream, text: text.to_owned() });
    });
    (sink, kept)
}

/// Take the lines that a [`collect_sink`] kept so far.
fn take_lines(kept: &Mutex<Vec<Line>>) -> Vec<Line> {
    std::mem::take(&mut *kept.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// The setup values of a mount: the `mount` flags that [`start`] uses.
/// `Default` gives zero and off values (not the defaults of the command
/// line): a test sets the fields it needs and takes the rest.
#[derive(Debug, Clone, Default)]
pub struct StartArgs {
    /// Add the `noatime` FUSE option.
    pub noatime: bool,
    /// Add the `allow_other` FUSE option (multi-user access).
    pub allow_other: bool,
    /// `--wal-strategy` (`None`: per-op).
    pub wal_strategy: Option<String>,
    /// The interval of the commit timer in seconds (0: no commit timer).
    pub commit_interval_secs: u64,
    /// `--gc-interval` in seconds: a writable mount runs a round of the engine
    /// collector this often, in a thread (0: no collector thread). A mount
    /// that only reads (a tag, a pin, a store that this release can only
    /// read) runs none.
    pub gc_interval_secs: u64,
    /// The zstd level of new data (0: the default level of zstd; the engine has no "none").
    pub zstd_level: i32,
    /// `--hash`: the write hash, which must be the hash of the store (a new
    /// store gets it; `None` keeps the recorded one).
    pub hash: Option<String>,
    /// `--chunk-profile`: the profile the store must have (`None` takes
    /// the recorded one).
    pub chunk_profile: Option<ChunkProfile>,
    /// The dirty-data values (checked by the caller before any side effect).
    pub dirty: DirtyConfig,
    /// `--meta-cache-size`: the byte cap of the metadata node cache (`None`:
    /// the default of 64 MiB, `NODE_CACHE_BYTES`).
    pub meta_cache_size: Option<usize>,
    /// `--root`: the ref to mount, as a selector (`None`: the branch of this
    /// host, or `branch`). A branch mounts writable, a tag or a pin read-only.
    pub root: Option<String>,
    /// `--commit`: the full hash of the commit that a temp mount opens.
    /// Needs `temp`; not with `root`.
    pub commit: Option<String>,
    /// `--temp`: mount `commit` through a new temporary branch.
    pub temp: bool,
    /// `--branch`: the branch that a writable mount writes (`None`: the host
    /// name, see [`crate::host::default_branch`]).
    pub branch: Option<String>,
    /// `--local-dir`: the directory that holds the write log of the branch
    /// (`None`: `local` in the store directory).
    pub local_dir: Option<std::path::PathBuf>,
    /// The `pools` key of the config (`None`: not set, on). Only the record
    /// of the mount uses it ([`crate::ctl::MountRecord`]); the services of
    /// the `App` apply the key.
    pub pools: Option<bool>,
    /// `--force-takeover`: take the branch at once from the writer that has
    /// its lease. That writer loses the data that no commit has.
    pub force_takeover: bool,
    /// `--read-only`: mount the branch (`branch`, else the host branch)
    /// read-only, through a reader that holds its head commit. It takes no
    /// lease, no journal and no `ctl/` lock, so a writer of the branch (on
    /// another machine, or beside it on this one) is not in its way.
    pub read_only: bool,
    /// `--follow-interval`: with `read_only`, how often the mount looks at the
    /// head of the branch, in seconds (`None`: [`crate::follow::DEFAULT_INTERVAL_SECS`];
    /// 0: the mount shows the commit that it opened, for ever). Refused with no
    /// `read_only`, and with a store that this release can only read.
    pub follow_interval_secs: Option<u64>,
    /// `--tar` (OBJ-07, plan 49-19): with `root` naming a tag or a pin, the
    /// mount shows one read-only file, the stored tar view of the commit
    /// ([`crate::tar::mount::TarViewFs`], in [`Started::tar`]). A commit with
    /// no view, a branch and every other ref mix are refused.
    pub tar: bool,
    /// The times and the printer of the lease. The default is what a mount
    /// uses; a test gives short times and a sink that it reads.
    #[doc(hidden)]
    pub lease: LeaseSetup,
    /// `--test-panic-create K` (debug builds only, POOL-03 live check): the
    /// K-th new entry of the mount panics at its half-done point. Only
    /// [`run_mount`] uses it.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub test_panic_create: Option<u64>,
}

/// The options of `slicefs mount`: the setup of the mount ([`StartArgs`]),
/// and the values that only [`run_mount`] uses. `Default` gives empty paths
/// and the zero values of [`StartArgs::default`]: a caller sets the fields
/// that it needs.
#[derive(Debug, Clone, Default)]
pub struct MountOptions {
    /// `--store`: the store to mount.
    pub store: std::path::PathBuf,
    /// The mount point (made when it is not there).
    pub mountpoint: std::path::PathBuf,
    /// The setup of the mount that [`start`] uses.
    pub start: StartArgs,
    /// `--workers`: the request worker threads (`None`: the default of
    /// `pool::default_workers`; 1: no pool). 0 is refused.
    pub workers: Option<usize>,
    /// `--backend`: the FUSE-T backend (macOS only; `fskit` is the only one).
    pub backend: Option<String>,
    /// `--force`: accepted, no effect.
    pub force: bool,
    /// `--cache-size`: accepted, no effect; a value other than 0 prints
    /// [`CACHE_SIZE_NOTE`].
    pub cache_size: usize,
    /// `--json`: the line of a removed temp ref is one JSON line.
    pub json: bool,
    /// The process ends when the mount ends (the `slicefs` program, and a
    /// program that embeds SliceFS through `slicefs_cli::run_main`): the
    /// mount records the pid of the process in `ctl/mounted.lock`, so
    /// `unmount --store` waits until the process has exited (#433). A program
    /// that runs on after the mount (a test, a host of mounts) keeps it
    /// false: an `unmount` in another process would wait for it to exit.
    pub record_pid: bool,
    /// The configuration of the run (flag > variable > file; the CLI gives
    /// the one `Config` of the command). A later mount of a store sends the
    /// values of the whole store that this configuration sets (D3 of Phase
    /// 60, [`store_options`]); the store process compares them with its own.
    pub config: crate::Config,
}

/// One option of the whole store and its value in a mount (D3 of Phase 60).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreValue {
    /// The flag of the option, for example `--commit-interval`.
    pub name: &'static str,
    /// The value that the mount runs with, as one canonical text: a parsed
    /// number (bytes or seconds), `true` or `false`, a word, or an absolute
    /// path. The same value has the same text, however it was given.
    pub value: String,
    /// The mount was given the value: by a flag, by a variable `SLICEFS_*`
    /// or by a key of its configuration file. Else the value is a default.
    pub given: bool,
}

/// The options of the whole store of the mount `opts`, each with its value
/// and whether the mount was given it (D3 of Phase 60, PD-11 of plan 60-03).
/// The options of one root are not here: the ref selection (`--root`,
/// `--branch`, `--commit`, `--temp`, `--tar`, `--force-takeover`),
/// `--read-only`, `--follow-interval` and the mount point; nor the checks of
/// the store (`--hash`, `--chunk-profile`), nor the values that act only in
/// the client or have no effect (`--json`, `--force`, `--cache-size`), nor the
/// path of `--config` (the keys of the file are here one by one). A later
/// mount sends the given ones; the store process compares them with its own
/// list from the same function, so the two sides cannot drift. The values of
/// `s3.path_style` and `s3.allow_http` count as given when they are on (the
/// `Config` has no unset state for them).
pub fn store_options(opts: &MountOptions) -> Vec<StoreValue> {
    let (a, c) = (&opts.start, &opts.config);
    let path = |p: Option<&Path>, none: &str| p.map_or_else(|| none.to_owned(), |p| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string());
    let v = |name: &'static str, value: String, given: bool| StoreValue { name, value, given };
    vec![
        v("--local-dir", path(a.local_dir.as_deref(), "local in the store"), c.host.local_dir.is_some()),
        v("--machine-id-file", path(c.host.machine_id_file.as_deref(), "none"), c.host.machine_id_file.is_some()),
        v("--pools", a.pools.unwrap_or(true).to_string(), c.host.pools.is_some()),
        v("--s3-endpoint", c.s3.endpoint.clone().unwrap_or_else(|| "none".to_owned()), c.s3.endpoint.is_some()),
        v("--s3-region", c.s3.region.clone().unwrap_or_else(|| "none".to_owned()), c.s3.region.is_some()),
        v("--s3-path-style", c.s3.path_style.to_string(), c.s3.path_style),
        v("--s3-allow-http", c.s3.allow_http.to_string(), c.s3.allow_http),
        v("--s3-ca-file", path(c.s3.ca_file.as_deref(), "none"), c.s3.ca_file.is_some()),
        v("--noatime", a.noatime.to_string(), c.mount.noatime.is_some()),
        v("--allow-other", a.allow_other.to_string(), c.mount.allow_other.is_some()),
        v("--wal-strategy", a.wal_strategy.clone().unwrap_or_else(|| "per-op".to_owned()), c.mount.wal_strategy.is_some()),
        v("--backend", opts.backend.clone().unwrap_or_else(|| "fskit".to_owned()), c.mount.backend.is_some()),
        v("--commit-interval", a.commit_interval_secs.to_string(), c.mount.commit_interval.is_some()),
        v("--gc-interval", a.gc_interval_secs.to_string(), c.mount.gc_interval.is_some()),
        v("--compression", a.zstd_level.to_string(), c.mount.compression.is_some()),
        v("--dirty-budget", a.dirty.budget.to_string(), c.mount.dirty_budget.is_some()),
        v("--dirty-limit", a.dirty.limit.to_string(), c.mount.dirty_limit.is_some()),
        v("--dirty-idle", a.dirty.idle_secs.to_string(), c.mount.dirty_idle.is_some()),
        v("--dirty-expire", a.dirty.expire_secs.to_string(), c.mount.dirty_expire.is_some()),
        v("--meta-cache-size", a.meta_cache_size.unwrap_or(NODE_CACHE_BYTES).to_string(), c.mount.meta_cache_size.is_some()),
        v("--workers", opts.workers.unwrap_or_else(crate::pool::default_workers).to_string(), c.mount.workers.is_some()),
        // Phase 68: a value of the whole store; named by its flag.
        v("--stall-limit", stall_limit(c).as_secs().to_string(), c.mount.stall_limit.is_some()),
        // Phase 72: a value of the whole store (the policy of the first
        // mount's `App` serves every root of the store process); named by its
        // flag.
        v("--step-fallback", step_fallback(c).to_string(), c.write.step_fallback.is_some()),
        // Phase 64: the store process stops every mount of the store with its
        // own limit, so a later mount that gives another one is refused (it
        // has no flag: the name is the key).
        v("mount.unmount_limit", unmount_limit(c).as_secs().to_string(), c.mount.unmount_limit.is_some()),
    ]
}

/// `store_options` with the step policy that the `App` really runs (WR-02 of
/// the Phase 72 review): a store process whose policy was injected
/// (`AppBuilder::step_policy`) runs that policy, not the key, so a join that
/// gives `--step-fallback` cannot get the value it gives; a joining `App`
/// with an injected policy cannot get it from the store process either.
/// Both use this list.
///
/// The policy that runs is compared with the policy of the key by its debug
/// text (`StepPolicy` requires `Debug`; `Off` and `After(k)` derive it): an
/// injected policy that is the same rule as the key (for example `After(3)`
/// with the default key) keeps the value of the key.
pub(crate) fn store_values<A: crate::app::HostPlaces>(app: &A, opts: &MountOptions) -> Vec<StoreValue> {
    let mut values = store_options(opts);
    let runs = app.step_policy();
    let key = crate::step_policy::policy_of(step_fallback(&opts.config));
    if format!("{runs:?}") != format!("{key:?}")
        && let Some(v) = values.iter_mut().find(|v| v.name == "--step-fallback")
    {
        v.value = format!("{INJECTED_STEP_POLICY} ({runs:?})");
        v.given = true;
    }
    values
}

/// The value of `--step-fallback` in [`store_values`] when the `App` runs an
/// injected step policy. No value of the flag can be this text.
pub(crate) const INJECTED_STEP_POLICY: &str = "an injected policy";

/// The wire form of `values` (each value, or only the given ones).
fn wire(values: Vec<StoreValue>, given_only: bool) -> Vec<crate::ctl::StoreOption> {
    values.into_iter().filter(|v| v.given || !given_only).map(|v| crate::ctl::StoreOption { name: v.name.to_owned(), value: v.value }).collect()
}

/// The end of a temp mount ([`crate::mount_target::finish_temp`]) with the
/// services of the mount in it: `(shut_down, committed, final_commit)`. A box,
/// so [`Started`] has no type parameter for the services.
type TempFinish = Box<dyn FnOnce(bool, bool, Option<slicefs_traits::key::ObjectKey>) -> TempEnd + Send + Sync>;

/// A mount after its setup: the file system, its FUSE configuration, and
/// the threads and the lock that [`Started::stop`] ends.
pub struct Started {
    /// The file system to give to the FUSE session.
    pub fs: Arc<SliceFsFilesystem>,
    /// The FUSE configuration (mount options and ACL).
    pub config: Config,
    /// The open decision of the store header.
    pub access: header::Access,
    /// The file system of a `--tar` mount: one file, the stored tar view of
    /// the commit, read through the front of `fs` (one hold). [`run_mount`]
    /// serves it in place of `fs`; its `destroy` shuts `fs` down. `None` for
    /// every other mount.
    pub tar: Option<crate::tar::mount::TarViewFs>,
    /// The clone of `fs` that stops the flusher (`None`: no flusher started).
    flusher_fs: Option<Arc<SliceFsFilesystem>>,
    /// The commit timer thread (`None`: not started) and its stop flag.
    commit_timer: Option<std::thread::JoinHandle<()>>,
    commit_shutdown: Arc<crate::stop::StopSignal>,
    /// The collector of the root (`None`: `--gc-interval 0`, or a mount that
    /// does not write): the use of the one collector of its store process
    /// (R3). [`Started::stop`] gives it back before the renew thread stops;
    /// the last writable root of the host thus stops the collector first.
    collector: Option<RootCollector>,
    /// The thread that renews the lease of the branch (`None` for a store
    /// that this release can only read). [`Started::stop`] joins it before the
    /// file system is dropped, so it ends before the writer gives the lease back.
    renew: Option<RenewThread>,
    /// The thread that follows the branch of a read-only mount with a poll
    /// interval (`None`: every other mount). [`Started::stop`] joins it first.
    follower: Option<crate::follow::Follower>,
    /// The end of the temporary branch of `--commit --temp` (`None` for every
    /// other mount): [`Started::stop`] calls it. It holds a clone of the
    /// services of the mount, the store path and the temporary branch.
    temp_end: Option<TempFinish>,
    /// The shared store lock of a mount of a store that this release can only
    /// read (`None`: every mount of a store that it can write). The mount has
    /// a hold lease for a collector of another machine (lease records only,
    /// never data); this lock keeps `slicefs gc` and a collector thread of
    /// this machine off the store while the mount runs.
    reader_lock: Option<header::StoreLock>,
    /// The store process of the root and the key of its entry (`None` for a
    /// mount that takes no `ctl/` lock: a store that this release can only
    /// read, a `--read-only` mount). The host holds `ctl/mounted.lock` until
    /// the very end of the stop of its last root, after the writer has given
    /// back its lease. `unmount` and `stats` read it to see a mount that is
    /// still ending.
    host: Option<HostLink>,
    /// The ID of the mount (`ctl/mount-<id>.*`), with `host`.
    mount_id: Option<String>,
    /// The record of the options of the mount, `ctl/mount-<32 hex>.json`
    /// (PD-05; `slicefs report` lists it). `None` when the mount took no
    /// `ctl/` lock or the write failed. [`Started::stop`] removes it before the
    /// root leaves its host.
    mount_record: Option<(std::path::PathBuf, crate::ctl::MountRecord)>,
    /// The ref of the root for its link `ctl/mount-<id>.ref` (R1 of Phase
    /// 61): the engine name, the kind and the access. `None` for a mount of a
    /// store that this release can only read (it takes no `ctl/` lock).
    link_root: Option<(String, crate::ctl::RefKindWord, crate::ctl::AccessWord)>,
}

/// What [`Started::stop`] did. The caller may ignore it: a mount that is not
/// a temp mount has nothing to report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopReport {
    /// The end of the temp ref of a temp mount (`None`: not a temp mount).
    pub temp: Option<TempEnd>,
    /// True when the file system shut down (a clean unmount) but its final
    /// commit failed (WR-01), or an open file was not stored (#846). A stop
    /// with no shutdown (a crash) is false.
    pub final_commit_failed: bool,
    /// What the unmount kept and what it lost, true for the WAL strategy of
    /// the mount (`SliceFsFilesystem::final_failure`). `None`: the text of
    /// a failed final commit with a write log that the next mount replays.
    pub failure: Option<String>,
}

impl StopReport {
    /// The result of the mount process after the unmount (owner decision
    /// (a)): an error when the final commit failed, so the process exits
    /// with code 1. `run_mount` prints the unmount line first.
    pub fn result(&self) -> Result<(), Box<dyn std::error::Error>> {
        if self.final_commit_failed {
            if let Some(text) = &self.failure {
                return Err(text.clone().into());
            }
            return Err(format!("{}; {}", crate::filesystem::FINAL_COMMIT_FAILED, crate::filesystem::LEASE_STAYS).into());
        }
        Ok(())
    }
}

/// The result of a mount process after its unmount: [`StopReport::result`],
/// and with `busy` (the final unit gave up on a busy store and left the
/// write log, `SliceFsFilesystem::final_failure_is_busy`) an error with the
/// same text whose source is `MetaError::Busy`, so the CLI exits 75 (owner
/// answer Q2 of Phase 71, D-17). `StopReport` keeps its v2.9.2 shape.
#[doc(hidden)]
pub fn end_result(report: &StopReport, busy: bool) -> Result<(), Box<dyn std::error::Error>> {
    match report.result() {
        Err(e) if busy => Err(crate::ctl::busy_error(e.to_string())),
        other => other,
    }
}

/// The end of the temp ref of a temp mount (TMP-01).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TempEnd {
    /// A clean unmount: the temporary branch was deleted. `commit` is the final
    /// commit of the temp ref.
    Removed {
        /// The temp ref.
        id: metadata::names::RefId,
        /// The last commit of the temp ref.
        commit: slicefs_traits::key::ObjectKey,
    },
    /// Not a clean unmount, or the delete failed: the temporary branch stays,
    /// and the expiry pass removes it when it ends. The note is on stderr.
    Kept {
        /// The temp ref.
        id: metadata::names::RefId,
    },
}

/// The stdout line of the end of a temp ref (CONTEXT [Unmount output]):
/// `temp branch <id> removed; final commit <hash>`, or with `json` one JSON
/// line with `temp_branch`, `removed` and `final_commit`. `None` for a kept
/// temp ref: its note goes to stderr.
pub fn temp_end_line(end: &TempEnd, json: bool) -> Option<String> {
    Some(match end {
        TempEnd::Removed { id, commit } if json => {
            serde_json::json!({ "temp_branch": id.to_string(), "removed": true, "final_commit": commit.to_hex() }).to_string()
        }
        TempEnd::Removed { id, commit } => format!("temp branch {id} removed; final commit {}", commit.to_hex()),
        TempEnd::Kept { .. } => return None,
    })
}

/// The check of the collector thread of a root of `store`: only the readers check ([`header::refuse_beside_readers`]).
fn readers_check<A: MountServices>(app: &A, store: &Path) -> crate::collector::ReaderCheck {
    let (app, store) = (app.clone(), store.to_path_buf());
    Box::new(move || header::refuse_beside_readers(&app, &store))
}

/// The setup of a mount, from the store load to the commit timer: check the
/// header and open the branch (its lease); replay a write log that a crash left onto its own
/// owner and commit it (`recover_pending_log`, before the ref is resolved);
/// resolve the ref to open. A branch: keep a head that no ref names, write the
/// switch record, load the store, make the file system, and start the
/// flusher, the commit timer and, last, the request thread
/// of the root and pin commands (`ctl`). A tag or a pin: no switch, a
/// read-only chunk store, the tree of its commit, no write log, and only the
/// request thread, which serves `root list` and `pin list` (a change is
/// refused). A store that this release can only read opens the ref read-only
/// too ([`load_store_read_only_at`]), with no request thread and no `ctl/`.
/// Nothing here is
/// process-wide (no signal handler, no panic hook), so a test can run it in
/// the test process, then [`Started::stop`].
///
/// `backend` is the FUSE-T backend (macOS).
///
/// Every open of the store goes through `app`. `args.branch` names the branch
/// (`None`: the branch of `app`), and `args.local_dir` is the journal folder of
/// this mount (`None`: the one of `app`).
pub fn start<A: MountServices>(
    app: &A,
    store_path: &Path,
    args: &StartArgs,
    #[cfg(target_os = "macos")] backend: Option<&crate::fuset_backend::FuseTBackend>,
    #[cfg(not(target_os = "macos"))] backend: Option<()>,
) -> Result<Started, Box<dyn std::error::Error>> {
    start_in(app, store_path, args, backend, HostRole::Own(None), &print_sink())
}

/// [`start`] that gives each line of the start (of stdout and of stderr) to
/// `out` and prints nothing: a caller that keeps the lines of a mount, for
/// example the `Replayed` line of a write log replay.
pub fn start_with_lines<A: MountServices>(
    app: &A,
    store_path: &Path,
    args: &StartArgs,
    #[cfg(target_os = "macos")] backend: Option<&crate::fuset_backend::FuseTBackend>,
    #[cfg(not(target_os = "macos"))] backend: Option<()>,
    out: crate::lease::Sink,
) -> Result<Started, Box<dyn std::error::Error>> {
    start_in(app, store_path, args, backend, HostRole::Own(None), &(Arc::new(move |_: Stream, line: &str| out(line)) as LineSink))
}

/// How a root of [`start_in`] meets the store process ([`StoreHost`]).
pub(crate) enum HostRole<'a> {
    /// The root opens its own host where a mount took its `ctl/` locks
    /// before (a store that this release can write, a mount that is not
    /// `--read-only`). With a [`Joiner`], the host adds the roots of later
    /// mounts (`run_mount`); with none, it refuses a mount request
    /// ([`start`]).
    Own(Option<Arc<dyn Joiner>>),
    /// The root joins a host that runs (a later `slicefs mount`): no
    /// `ctl::prepare`, no new request thread.
    Joined(&'a StoreHost),
}

/// [`start`] with the store process `host` (PD-02 of Phase 60). Each root
/// writes its own record into the `ctl/` folder of the host and gets an entry
/// in the host; [`Started::stop`] removes it. The lines of the start go to
/// `out`, also the note of a temp branch that its stop keeps.
pub(crate) fn start_in<A: MountServices>(
    app: &A,
    store_path: &Path,
    args: &StartArgs,
    #[cfg(target_os = "macos")] backend: Option<&crate::fuset_backend::FuseTBackend>,
    #[cfg(not(target_os = "macos"))] backend: Option<()>,
    host: HostRole<'_>,
    out: &LineSink,
) -> Result<Started, Box<dyn std::error::Error>> {
    // WR-01 of the Phase 70 review: the stall limit of the slot wait that the
    // stores of this mount get, before anything is read or written. A value
    // that the program set in its `Tuning` stays in `open_store`, so the
    // bound of the request pool is checked here, once for each root (also
    // each root of `run_mount`, through `start_first`, and each joined root
    // in the store process that opens its stores).
    crate::config::check_slot_stall(app.slot_stall())?;
    // `--tar`, `--read-only` and `--follow-interval`: the flag mix is checked
    // before the store is read. The command line refuses the same mixes
    // (clap); these guards are for a caller of the library. `--tar` mounts
    // one fixed commit, a tag or a pin that `--root` names.
    if args.tar && (args.root.is_none() || args.commit.is_some() || args.temp || args.read_only || args.follow_interval_secs.is_some() || args.force_takeover) {
        return Err("--tar needs --root TAG (a tag or a pin); it cannot be used with --commit, --temp, --read-only, --follow-interval or --force-takeover".into());
    }
    if args.follow_interval_secs.is_some() && !args.read_only {
        return Err("--follow-interval needs --read-only: a mount that writes does not follow another commit".into());
    }
    if args.read_only && (args.root.is_some() || args.commit.is_some() || args.temp || args.force_takeover) {
        return Err("--read-only mounts a branch (--branch NAME); it cannot be used with --root, --commit, --temp or --force-takeover".into());
    }
    // `--commit` and `--temp` (TMP-01): the flag mix and the hash text are
    // checked before the store is read, so a refusal writes nothing. The
    // command line refuses the same mixes; these guards are for a caller of
    // the library.
    let temp_commit = match (&args.commit, args.temp) {
        (None, false) => None,
        (None, true) => return Err("--temp needs --commit".into()),
        (Some(_), false) => return Err("--commit needs --temp".into()),
        (Some(_), true) if args.root.is_some() => return Err("--commit and --root cannot be used together".into()),
        (Some(h), true) => Some(slicefs_traits::key::ObjectKey::from_hex(h).ok_or_else(|| {
            format!(
                "{} is not a commit hash: a commit hash is 66 hex digits; slicefs root log --json shows full hashes",
                crate::roots::printable(h)
            )
        })?),
    };
    // The store header first, before anything writes to the store. Then
    // `--chunk-profile` against the recorded profile, before the read-only
    // option refusals and before any load. With no header (no store yet; a
    // mount does not make one) there is nothing to compare: `load_store`
    // refuses the path.
    let opened = header::check(app, store_path, header::Want::Mount)?;
    if opened.header.is_some() {
        crate::content::check_profile(store_path, opened.header.as_ref(), args.chunk_profile)?;
    }
    let access = opened.access;
    if (temp_commit.is_some() || args.root.is_some()) && matches!(access, header::Access::ReadOnly(_)) {
        return Err("a mount of a ref (--root) or of a temporary branch (--commit --temp) needs a store that this release can write; mount a branch with --branch NAME".into());
    }
    // A read-only mount writes no data (lease records only): refuse the options that write.
    if let header::Access::ReadOnly(flag) = &access
        && args.hash.is_some()
    {
        return Err(header::msg_ro_hash(store_path, flag).into());
    }
    let wal_config = parse_wal_config(args.wal_strategy.as_deref());

    // A store that this release can write: the branch (the writer lease and
    // the journal) is the only fence of a writer. A store that it can only
    // read: no write log, a read-only store; the shared store lock first, so
    // `slicefs gc` and the collector of another mount stay off the store (no
    // file is written for it).
    // The lock is declared before everything else of the mount, so on an
    // error below (`?`) it drops after it.
    let reader_lock: Option<header::StoreLock>;
    // D4(d): the name of the branch that this join opens writable, reserved in
    // the host to the end of the start (after `register`).
    let mut reserved: Option<crate::store_host::Reservation> = None;
    let meta_cache_size = args.meta_cache_size.unwrap_or(NODE_CACHE_BYTES);
    let mut held_ref: Option<String> = None;
    // A mount of one fixed commit (a tag or a pin): the kernel may keep all
    // that it read (OBJ-05, `SliceFsFilesystem::set_fixed`).
    let mut fixed = false;
    // The kind of the ref that the mount opens, for its record (PD-05).
    let mut ref_kind = crate::ctl::RefKindWord::Branch;
    // E4 of Phase 61: the branch of this mount has no commit yet; the
    // start makes its first commit below.
    let mut new_branch = false;
    // `--tar`: the file system of the tar view (no tree file system is served).
    let mut tar: Option<crate::tar::mount::TarViewFs> = None;
    let mut temp: Option<metadata::names::RefInfo> = None;
    // A read-only mount of a branch: where its views come from, and the views.
    let mut follow_setup: Option<(crate::follow::Source, Arc<crate::follow::Following>)> = None;
    let (meta, io, mount_writable, lease_branch) = match &access {
        header::Access::ReadWrite if args.read_only => {
            check_writable(app, store_path)?;
            // `--hash` is checked against the hash of the store, as for a tag.
            crate::content::select_hash(app, store_path, args.hash.as_deref())?;
            // The branch has no lease and no journal here: a reader of its
            // head commit with a hold, and nothing else.
            let branch = branch_of(app, args.branch.as_deref())?;
            let src = crate::follow::Source::new(app, store_path, &branch, meta_cache_size)?;
            let first = src.open_view()?;
            let interval = Duration::from_secs(args.follow_interval_secs.unwrap_or(crate::follow::DEFAULT_INTERVAL_SECS));
            let following = crate::follow::Following::new(first, interval);
            let (meta, io) = crate::follow::placeholder(store_path)?;
            follow_setup = Some((src, following));
            reader_lock = None;
            (meta, io, false, None)
        }
        header::Access::ReadWrite => {
            check_writable(app, store_path)?;
            let target = crate::mount_target::resolve(app, store_path, args, temp_commit)?;
            if let Some(line) = target.line() {
                out(Stream::Out, &line);
            }
            ref_kind = match &target {
                crate::mount_target::Target::Held(info) if info.kind == metadata::names::RefKind::Pin => crate::ctl::RefKindWord::Pin,
                crate::mount_target::Target::Held(_) => crate::ctl::RefKindWord::Tag,
                crate::mount_target::Target::Temp(_) => crate::ctl::RefKindWord::Temp,
                crate::mount_target::Target::Host | crate::mount_target::Target::Branch(_) => crate::ctl::RefKindWord::Branch,
            };
            // A tag or a pin: a reader of its commit (`Reader::open_tag` with a
            // hold, in `store_io_read_tag`) that the renew thread keeps. No
            // writer, no journal and no write log.
            if let crate::mount_target::Target::Held(info) = &target {
                // `--hash` is checked against the hash of the store, as for a branch.
                crate::content::select_hash(app, store_path, args.hash.as_deref())?;
                let (mut node_io, commit) = crate::open::store_io_read_tag(app, store_path, &info.engine_name, true)?;
                node_io.set_node_cache_bytes(meta_cache_size);
                let cs = Arc::clone(node_io.store());
                let state = read_branch_state(&cs, Some(&commit), None)?;
                let (meta, io) = load_read_only_at(app, store_path, Arc::new(Mutex::new(node_io)), &state)?;
                if args.tar {
                    // The view of the commit, after the hold is in place. A
                    // commit with no view is refused (the mount never builds a
                    // view); the front gives its hold back first.
                    let sel = args.root.as_deref().unwrap_or_default();
                    let made = tar_view_of(&meta, &cs, info, state.head.as_ref());
                    match made {
                        Ok(Some(view)) => {
                            out(Stream::Out, &format!("Tar view: {} ({} bytes), read-only.", crate::roots::printable(&view.file_name().to_string_lossy()), view.size()));
                            tar = Some(view);
                        }
                        Ok(None) => {
                            let _ = cs.close();
                            return Err(format!("{} has no stored tar view; make one with slicefs seed --tar-view or slicefs import --tar-view", crate::roots::printable(sel)).into());
                        }
                        Err(e) => {
                            let _ = cs.close();
                            return Err(format!("cannot mount the tar view of {}: {e}", crate::roots::printable(sel)).into());
                        }
                    }
                }
                held_ref = Some(info.engine_name.clone());
                fixed = true;
                reader_lock = None;
                (meta, io, false, None)
            } else {
                // `--tar` shows one fixed commit: a branch changes. Refused
                // before the branch is opened (no lease, no record).
                if args.tar {
                    return Err(format!(
                        "--tar mounts a tag or a pin (a fixed commit); {} is a branch",
                        crate::roots::printable(args.root.as_deref().unwrap_or_default())
                    )
                    .into());
                }
                let branch = match &target {
                    crate::mount_target::Target::Branch(name) => name.clone(),
                    crate::mount_target::Target::Temp(info) => info.engine_name.clone(),
                    crate::mount_target::Target::Held(_) => unreachable!("handled above"),
                    crate::mount_target::Target::Host => branch_of(app, args.branch.as_deref())?,
                };
                if let crate::mount_target::Target::Temp(info) = &target {
                    temp = Some(info.clone());
                }
                // D4(d) (PD-17): one writable mount per root. A branch that the
                // store process serves writable, or that another join starts
                // writable now, is refused here, before the branch open, so the
                // refusal changes nothing in the store; also with
                // `--force-takeover` (the process never takes the lease from
                // itself). The name stays reserved to the end of this start.
                // The lease stays the fence of other machines.
                if let HostRole::Joined(h) = &host {
                    reserved = Some(h.reserve_writable(&branch)?);
                }
                // A branch that is not in the store is made by this mount: its name
                // must not have a reserved prefix, and is refused before the open
                // makes any record.
                let bare = location(store_path).ok().and_then(|at| app.open_store(&at, &crate::OpenMode::bare()).ok());
                if bare.is_some_and(|es| es.branch(&branch).is_err()) {
                    new_branch_note(&branch)?;
                }
                // The branch of this host: the writer lease and the journal. A
                // live writer of the same branch makes the mount fail here, with
                // nothing changed. The recorded write hash is checked here too.
                let opened_branch = open_branch_io_with(
                    app,
                    store_path,
                    &branch,
                    args.local_dir.as_deref(),
                    args.hash.as_deref(),
                    meta_cache_size,
                    Some(args.zstd_level),
                    &args.lease,
                    args.force_takeover,
                    out,
                );
                let (io, log) = match opened_branch {
                    Ok(opened) => opened,
                    Err(e) => {
                        // A temporary branch that no mount holds is removed at once.
                        if let Some(t) = &temp {
                            crate::mount_target::drop_temp(app, store_path, t);
                        }
                        return Err(e);
                    }
                };
                let cs = Arc::clone(io.lock().unwrap().store());
                // R4 (Pitfall 1): the lease of the branch is renewed from the
                // open on, so a replay longer than `expire` keeps it beside
                // the collector of the store process. The thread is the renew
                // thread of the root (no second one starts below); an early
                // return drops it, and the drop ends it.
                let renew = if matches!(location(store_path), Ok(crate::Location::Dir(_))) {
                    // A store in a folder: the thread also answers a collector
                    // round at once (#741), so `slicefs gc` beside this mount
                    // does not wait for its renew time; a look at `gc/state`
                    // there costs no paid request.
                    RenewThread::start_answering(Arc::clone(&cs), branch.clone(), args.lease.sink.clone())
                } else {
                    RenewThread::start(Arc::clone(&cs), branch.clone(), args.lease.sink.clone())
                };
                let mut state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log))?;
                // MNT-03: a pending write log is replayed onto its head and
                // committed first, so no write is lost. The commit covers the log;
                // the read after it shows the new head.
                if state.pending > 0 {
                    let opts = crate::mount_target::RecoverOpts {
                        wal_config: wal_config.clone(),
                        meta_cache_size,
                        zstd_level: args.zstd_level,
                        ..crate::mount_target::RecoverOpts::of_app(app, &args.dirty, opened.header.as_ref(), None)
                    };
                    // W17 of Phase 73.1: the replay of a joined root (a later
                    // mount in a store process that runs, on its
                    // `slicefs-join-N` thread) and its commit run in the stop
                    // rule. After the first signal an upload wait of the
                    // replay ends at once, and the replay fails as a failed
                    // replay does (the write log and the lease stay), so the
                    // store process does not wait up to the slot stall for it
                    // (`StoreHost::wait_end`). The first root replays before
                    // its signal handler is installed: its rule stays.
                    let recovered = {
                        let _stop_ends = matches!(host, HostRole::Joined(_)).then(storage_engine::StopEnds::enter);
                        recover_pending(store_path, &io, &log, &state, &opts)?
                    };
                    out(Stream::Out, &recovered.line);
                    state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log))?;
                }
                // A branch with no commit is new: it gets the note of a new
                // branch, which each of its commits copies.
                new_branch = state.head.is_none();
                let note = if new_branch { new_branch_note(&branch)? } else { state.note.clone() };
                let meta = open_meta(store_path, &io, &log, state.head, note, opened.header.as_ref(), wal_config, state.last)?;
                reader_lock = None;
                (meta, io, true, Some((branch, renew)))
            }
        }
        header::Access::ReadOnly(flag) => {
            if args.follow_interval_secs.is_some_and(|n| n != 0) {
                return Err(format!(
                    "--follow-interval needs a store that this release can write; the store at {} is read-only for this release (unknown flag {})",
                    store_path.display(),
                    flag.name
                )
                .into());
            }
            let lock = header::lock_read_mount(app, store_path)?;
            let (meta, io, held) = load_store_read_only_on(app, store_path, flag, meta_cache_size, args.branch.as_deref(), args.local_dir.as_deref())?;
            out(Stream::Out, &header::msg_mount_read_only(store_path, flag));
            // The hold of the commit: the renew thread below keeps it alive.
            held_ref = held;
            reader_lock = Some(lock);
            (meta, io, false, None)
        }
    };
    // The request server, first part (LIVE-01): `ctl/`, the cleanup and the
    // server lock, before any thread starts, so a refusal here leaves no
    // thread. A store that this release can only read gets no server (F7):
    // the mount writes no data (its hold lease only). The thread starts last, below.
    // A read-only mount of a branch alone takes no `ctl/` lock either: it
    // serves no request, it fences no writer, and a writer of the same store
    // may run beside it on this machine. In a store process it is one more
    // root of the host (PD-12 of Phase 60).
    let (ctl, own_host) = match (&access, host) {
        (header::Access::ReadWrite, HostRole::Own(joiner)) if follow_setup.is_none() => (Some(StoreHost::prepare(app, store_path, joiner)?), true),
        (header::Access::ReadWrite, HostRole::Joined(h)) => (Some(h.clone()), false),
        (_, HostRole::Own(_)) => (None, false),
        (_, HostRole::Joined(_)) => return Err("this root cannot join the store process: the store is read-only for this release".into()),
    };

    // Expiry pass, sweep, flusher and commit timer: only a writable mount.

    let mut config = build_mount_options(args.noatime, args.allow_other, backend);
    if !mount_writable {
        config.mount_options.push(MountOption::RO);
    }
    // The record of the mount options goes into `ctl/` as soon as the
    // options are known (PD-05, review WR-06): the time in which a report
    // sees the lock of this mount and no record stays short. A start that
    // fails after this leaves the record with a free lock: a report does not
    // read it, and the next start removes it.
    // The ID of the mount: the name of its record and of its files in `ctl/`.
    let mount_id = ctl.as_ref().map(|_| crate::ctl::new_mount_id()).transpose()?;
    let record = ctl.as_ref().zip(mount_id.as_deref()).and_then(|(host, id)| {
        // R2 of Phase 61: the root that opens its own host is the first
        // mount of its store process (also a bare start); else it joined.
        let role = if own_host { crate::ctl::RoleWord::First } else { crate::ctl::RoleWord::Joined };
        let rec = mount_record(args, mount_writable, ref_kind, role, &config);
        match crate::ctl::write_mount_record_as(host.dir(), id, &rec) {
            Ok(path) => Some((path, rec)),
            Err(e) => {
                out(Stream::Err, &format!("[{}] WARNING: cannot write the mount record into ctl/ ({}); slicefs report shows this mount with no options", ts(), e.kind()));
                None
            }
        }
    });
    // A start that fails below removes the record: the host of a joined
    // root lives on, and a report reads the records while it lives.
    let mut record_guard = RecordGuard(record.as_ref().map(|(p, _)| p.clone()));

    let mut fs = SliceFsFilesystem::with_stall_limit(meta, io, Some(store_path.to_path_buf()), app.stall_limit());
    fs.set_step_policy(app.step_policy());
    fs.set_read_only(!mount_writable);
    if mount_writable && matches!(location(store_path), Ok(crate::Location::Dir(_)))
        && matches!(parse_wal_config(args.wal_strategy.as_deref()), WalConfig::PerOp)
        && std::env::var("SLICEFS_CHECKPOINT_FSYNC").as_deref() == Ok("1")
        && let Some(log) = fs.meta().branch_log()
    {
        log.enable_checkpoints();
        fs.checkpoint_log = Some(Arc::downgrade(&log));
        out(Stream::Out, "Local checkpoint mode: large file fsyncs can publish the branch.");
    }
    if fixed {
        fs.set_fixed();
    }
    if !mount_writable {
        out(Stream::Out, "Chunk store: read-only.");
    }
    if let Some((src, following)) = &follow_setup {
        fs.set_follow(Arc::clone(following));
        if following.interval().is_zero() {
            out(Stream::Out, &format!("Read-only mount of branch {}: it shows the commit that it opened.", src.branch()));
        } else {
            out(Stream::Out, &format!("Read-only mount of branch {}: it looks for a new commit every {} s.", src.branch(), following.interval().as_secs()));
        }
    }
    // The store of the collector thread, made here so that a refusal leaves no
    // thread. The thread starts below, after the renew thread.
    let collector_store = if mount_writable && args.gc_interval_secs != 0 { Some(crate::open::collector_store(app, store_path)?) } else { None };
    fs.content().set_zstd_level(args.zstd_level);
    if args.zstd_level > 0 {
        out(Stream::Out, &format!("Compression of new data: zstd level {}.", args.zstd_level));
    } else {
        // The engine has no setting for "no compression": level 0 is the
        // default level of zstd.
        out(Stream::Out, "Compression of new data: zstd default level (the engine has no setting for none).");
    }

    fs.set_dirty_config(&args.dirty);

    // The write log of a crash was replayed and committed before the switch
    // (`recover_pending_log`), so the log of this mount is empty here. Not on a
    // read-only mount (the log stays for the next normal mount).
    if mount_writable {
        // The expiry pass (PIN-02), after the recovery: each pin and each
        // temporary branch whose end time is over is deleted by name. A
        // failure is a note on stderr: the mount goes on.
        let now = crate::roots::Now::read().secs;
        match crate::open::ref_map(app, store_path).map_err(|e| e.to_string()).and_then(|refs| crate::expiry::sweep(&refs, now).map_err(|e| e.to_string())) {
            Ok(report) => {
                for note in crate::expiry::notes(&report) {
                    out(Stream::Err, note);
                }
            }
            Err(e) => out(Stream::Err, &format!("note: expiry at mount start failed: {e}")),
        }
    }
    let fs = Arc::new(fs);

    // E4 of Phase 61: a branch with no commit gets its first commit
    // now, with the empty root directory that the mount shows and the note of
    // a new branch, before any thread, the entry in the host or the answer to
    // a join: from here on the branch is a ref, so `root list` shows it and
    // `root commit` finds it. The commit runs after the lease of the branch
    // is taken (the open above). A start that fails after this commit leaves
    // the branch with this one commit. No line goes to `out`.
    if new_branch {
        let head = fs.hold_head();
        crate::commit_timer::commit_now(&fs, &fs.commit_gate(), None, &head).map_err(|e| format!("the first commit of the new branch failed: {e}"))?;
    }

    // The dirty-data flusher (Phase 20). Not on a read-only mount.
    // The clone is for the stop after mount() returns.
    let flusher_fs = mount_writable.then(|| {
        fs.start_flusher();
        Arc::clone(&fs)
    });

    // Commit metadata periodically, so a crash does not lose everything since mount (#18).
    // On the clock of the mount: a clock that a test moves wakes the timer.
    let commit_shutdown = crate::stop::StopSignal::with_clock(fs.clock());
    let commit_timer = (mount_writable && args.commit_interval_secs > 0).then(|| {
        crate::commit_timer::spawn_commit_timer(
            Arc::downgrade(&fs),
            fs.commit_gate(),
            Duration::from_secs(args.commit_interval_secs),
            Arc::clone(&commit_shutdown),
        )
    });

    // The renew thread: the one of the branch writer of this mount runs from
    // the branch open on (R4); here it starts with the reader of a tag or a
    // pin (it renews the hold of the commit). It holds no lock of SliceFS.
    // The engine name of the ref of the root, for its entry in the host.
    let root_name = lease_branch.as_ref().map(|(branch, _)| branch.clone()).or_else(|| held_ref.clone());
    let renew = match (lease_branch, held_ref, &follow_setup) {
        (Some((_, renew)), _, _) => Some(renew),
        (None, Some(tag), _) => Some(RenewThread::start_hold(Arc::clone(fs.content()), tag, args.lease.sink.clone())),
        // Each live view of a following mount has its own hold.
        (None, None, Some((src, following))) => Some(RenewThread::start_views(Arc::clone(following), src.branch().to_owned(), args.lease.sink.clone())),
        (None, None, None) => None,
    };
    // The follower: after the renew thread, so a view that it makes is renewed.
    // The ref of the root for its link in `ctl/` (R1): also the branch of a
    // read-only mount, which has no lease and no hold of its own here.
    let link_root = matches!(access, header::Access::ReadWrite)
        .then(|| root_name.clone().or_else(|| follow_setup.as_ref().map(|(src, _)| src.branch().to_owned())))
        .flatten()
        .map(|name| (name, ref_kind, if mount_writable { crate::ctl::AccessWord::ReadWrite } else { crate::ctl::AccessWord::ReadOnly }));
    let follower = match follow_setup {
        Some((src, following)) if !following.interval().is_zero() => Some(crate::follow::Follower::start(src, following, args.lease.sink.clone())?),
        _ => None,
    };

    // The collector thread (`--gc-interval`): own engine store, no lock of
    // SliceFS; each round runs through the collector of the app. A round waits for the lease of this mount to see it, so the
    // renew thread above is what lets a round end. One thread per store
    // process (R3): the first writable root of the host starts it, a later
    // one only uses it (its store is dropped).
    // IN-03 of the Phase 61 review: the collector of the host serves every
    // root of the store process, so a joined root does not give it its own
    // sink (that one tags each line with the mount point of the root).
    let gc_sink = if ctl.is_some() && !own_host { crate::lease::stderr_sink() } else { args.lease.sink.clone() };
    let collector = collector_store.map(|store| {
        let start = || crate::collector::CollectorThread::start_with(app.collector(), store, Duration::from_secs(args.gc_interval_secs), storage_engine::CollectOptions::default(), gc_sink, Some(readers_check(app, store_path)));
        match &ctl {
            Some(host) => RootCollector::Host(host.use_collector(start)),
            None => RootCollector::Own(start()),
        }
    });

    // The end of the session of a `--tar` mount shuts the tree file system
    // down, as the `destroy` of a tree session does.
    if let Some(view) = tar.as_mut() {
        view.set_on_destroy(tar_destroy_hook(Arc::clone(&fs)));
    }
    let mut started = Started {
        fs,
        config,
        access,
        tar,
        flusher_fs,
        commit_timer,
        commit_shutdown,
        collector,
        renew,
        follower,
        temp_end: temp.map(|t| {
            let (app, store, out) = (app.clone(), store_path.to_path_buf(), Arc::clone(out));
            Box::new(move |shut_down, committed, final_commit| crate::mount_target::finish_temp(&app, &store, &t, shut_down, committed, final_commit, &|note: &str| out(Stream::Err, note))) as TempFinish
        }),
        reader_lock,
        host: None,
        mount_id,
        mount_record: record,
        link_root,
    };
    record_guard.0 = None;
    // The entry of the root in the host, then the request thread of the root
    // and pin commands (a host of its own), last. A failed spawn stops the
    // threads above, so a failed start leaves no thread.
    if let Some(host) = ctl {
        match host.register(&started.fs, root_name, !own_host, mount_writable) {
            Ok(key) => started.host = Some(HostLink { host: host.clone(), key }),
            Err(e) => {
                started.stop();
                return Err(e.into());
            }
        }
        if own_host && let Err(e) = host.start_server(app) {
            started.stop();
            return Err(format!("cannot start the request thread: {e}").into());
        }
    }
    // The root is in the registry: its entry now refuses a second writable
    // mount of the branch.
    drop(reserved);
    Ok(started)
}

/// Removes the record file of a start that fails (see [`start_in`]).
struct RecordGuard(Option<std::path::PathBuf>);

impl Drop for RecordGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            crate::ctl::remove_mount_record(&path);
        }
    }
}

/// The collector of a writable root: the use of the one collector of its
/// store process, or (a root with no host) a thread of its own.
enum RootCollector {
    Host(#[allow(dead_code, reason = "kept only for its drop")] crate::store_host::CollectorUse),
    Own(#[allow(dead_code, reason = "kept only for its drop")] crate::collector::CollectorThread),
}

/// The entry of a root in its store process.
struct HostLink {
    host: StoreHost,
    key: u64,
}

impl Started {
    /// Add the facts of the run to the record of the mount (PD-05): the
    /// worker count and whether `--workers` set it, and on macOS the FUSE-T
    /// version `(a, b, c)` with the backend `fskit`. `run_mount` calls it after
    /// [`start`]; a program that embeds SliceFS and serves the session itself
    /// may call it too. A mount with no record does nothing.
    ///
    /// # Errors
    ///
    /// The record cannot be written again.
    pub fn record_run_facts(&mut self, workers: usize, workers_set: bool, fuse_t: Option<(u32, u32, u32)>) -> std::io::Result<()> {
        let Some((path, rec)) = self.mount_record.as_mut() else { return Ok(()) };
        rec.workers = Some(workers);
        rec.workers_from = Some(if workers_set { crate::ctl::WorkersFrom::Set } else { crate::ctl::WorkersFrom::Default });
        if let Some((a, b, c)) = fuse_t {
            rec.backend = Some(crate::ctl::BackendWord::Fskit);
            rec.fuse_t_version = Some(format!("{a}.{b}.{c}"));
        }
        crate::ctl::rewrite_mount_record(path, rec)
    }

    /// The store process of this root (`None`: a mount that takes no `ctl/`
    /// lock).
    pub(crate) fn host(&self) -> Option<&StoreHost> {
        self.host.as_ref().map(|l| &l.host)
    }

    /// The key of the entry of this root in its store process.
    pub(crate) fn host_key(&self) -> Option<u64> {
        self.host.as_ref().map(|l| l.key)
    }

    /// The ID of the mount (`ctl/mount-<id>.*`; `None` with no host).
    pub(crate) fn mount_id(&self) -> Option<&str> {
        self.mount_id.as_deref()
    }

    /// The follower of a read-only mount that polls for new commits (`None`:
    /// every other mount). A test calls [`crate::follow::Follower::poll_now`].
    pub fn follower(&self) -> Option<&crate::follow::Follower> {
        self.follower.as_ref()
    }

    /// Stop what [`start`] started, in this order: the requests of the root
    /// (and the request thread, when no other root of its store process is
    /// open), the flusher, the commit timer; then drop the file system (it
    /// gives the lease of the branch back, unless the shutdown left the write
    /// log for the next mount: then the lease stays, as after a crash, see
    /// `ChunkStore::keep_lease_at_drop`); for a temp mount, end the
    /// temporary branch ([`crate::mount_target::finish_temp`]); then the
    /// record and the entry of the root in its store process, whose last root
    /// frees the locks of the mount, so `unmount` and `stats` see the mount
    /// until all of this ended. Run it
    /// after the FUSE session ended (`destroy` ran), also when the mount
    /// failed. A stop with no shutdown of the file system before it is a crash.
    pub fn stop(self) -> StopReport {
        self.stop_with_busy().0
    }

    /// [`Started::stop`], and the busy kind of the final failure
    /// (`SliceFsFilesystem::final_failure_is_busy`, read before the drop of
    /// the file system): true when the final unit gave up on a busy store
    /// and left the write log. `run_mount` and the joined end give it to
    /// [`end_result`].
    pub(crate) fn stop_with_busy(self) -> (StopReport, bool) {
        let Started {
            fs,
            config: _,
            access: _,
            tar,
            flusher_fs,
            commit_timer,
            commit_shutdown,
            collector,
            renew,
            follower,
            temp_end,
            reader_lock,
            host,
            mount_id: _,
            mount_record,
            link_root: _,
        } = self;
        // A mount whose start failed ends here with no `destroy`, so the own
        // stop flag is set here: its waits end now. After a clean `destroy`
        // the flag is already set (it is idempotent). Only the own part: the
        // other mounts of the store process go on.
        fs.stop_flag().stop_own();
        // A stop with no shutdown (a crash) joins the request thread here;
        // after a clean unmount destroy() did it already. Then the flusher:
        // after a clean unmount destroy() stopped it already; a second stop
        // does nothing.
        fs.stop_ctl();
        if let Some(fs) = flusher_fs {
            fs.stop_flusher();
        }
        commit_shutdown.stop();
        if let Some(h) = commit_timer {
            let _ = h.join();
        }
        // The collector ends first: a round that runs ends at its next beat, and
        // while it runs the lease is still renewed. A root of a store process
        // gives its use back; the last writable root stops the thread here.
        drop(collector);
        // The follower swaps views: it ends before the renew thread and before
        // the file system, which holds the views, is dropped.
        if let Some(f) = follower {
            f.stop();
        }
        // The lease is renewed up to here, also through the final commit of
        // the unmount; the thread ends before the writer is closed.
        if let Some(r) = renew {
            r.stop();
        }
        // A `--tar` file system that no session took holds the front of `fs`
        // and a clone of `fs`: it goes before `fs`.
        drop(tar);
        // Read before the drop: a clean unmount set the flag and made the
        // final commit, and the head commit moves only on a commit that
        // worked. A shutdown whose final commit failed is not clean (WR-01).
        let shut_down = fs.is_shut_down();
        let committed = fs.final_commit_ok();
        let failure = if shut_down && !committed { fs.final_failure() } else { None };
        let busy = shut_down && !committed && fs.final_failure_is_busy();
        let final_commit = fs.meta().head_commit();
        drop(fs);
        // The temporary branch ends after the writer gave the lease back, while
        // the locks of the mount are still held.
        let temp = temp_end.map(|end| end(shut_down, committed, final_commit));
        // The locks of the mount go last.
        drop(reader_lock);
        // The record goes while the lock is still held: a report never sees
        // the record of a mount that ended.
        if let Some((path, _)) = mount_record {
            crate::ctl::remove_mount_record(&path);
        }
        // The last root of its host frees `ctl/mounted.lock` here.
        if let Some(link) = host {
            link.host.leave(link.key);
        }
        (StopReport { temp, final_commit_failed: shut_down && !committed, failure }, busy)
    }
}

// ── run_mount ─────────────────────────────────────────────────────────────────

/// The last line of a mount that ended with its session.
const UNMOUNTED_LINE: &str = "SliceFS unmounted.";

/// The note that `--cache-size` prints when it is not the default.
pub const CACHE_SIZE_NOTE: &str = "--cache-size has no effect: the store keeps no object cache";

/// Run the `mount` subcommand.
///
/// Loads the store, constructs the FUSE filesystem, and starts a blocking
/// FUSE session ([`serve`]). Blocks until the session ends (SIGTERM, Ctrl+C,
/// or `slicefs unmount`). The steps: pre-flight, [`start`], the signal
/// handlers and the panic hook, [`serve`], [`Started::stop`].
///
/// The fields of `opts` are the flags of the command ([`MountOptions`]):
/// `cache_size` (`--cache-size`) is accepted and has no effect (the store keeps
/// no object cache); a value other than the default 0 prints a note.
/// `start.meta_cache_size` (`--meta-cache-size`) is the byte cap of the
/// metadata node cache. `start.allow_other` passes the `allow_other` FUSE mount
/// option (multi-user access). `backend` is the FUSE-T backend (macOS only):
/// "fskit", the default and only one. `force` is accepted but currently unused.
/// `start.dirty` holds the dirty-data values; they are checked before any side
/// effect and set before the write-log replay. `workers` is the number of
/// request worker threads (`None`: the default of `pool::default_workers`);
/// with 1 there is no pool. `json` (`--json`) prints the line of a removed temp
/// ref as one JSON line. `start.read_only` and `start.follow_interval_secs`
/// (`--read-only`, `--follow-interval`) mount a branch read-only and set how
/// often it looks for a new commit (see [`crate::follow`]). The store opens go
/// through `app`.
pub fn run_mount<A: MountServices>(app: &A, opts: &MountOptions) -> Result<(), Box<dyn std::error::Error>> {
    let MountOptions { store, mountpoint, start: args, workers, backend, force, cache_size, json, record_pid, config } = opts;
    let (store_path, mountpoint, json) = (store.as_path(), mountpoint.as_path(), *json);
    // The allocator first, before any thread of the mount starts (Phase 21 [Allocator]).
    let mmap_threshold = crate::alloc_tune::tune_at_start();
    if *cache_size != 0 {
        eprintln!("{CACHE_SIZE_NOTE}");
    }
    // Pre-flight: refuse bad dirty-data values before anything changes.
    args.dirty.check()?;

    // The request worker count, read once (Phase 21).
    let (n_workers, how) = match workers {
        Some(n) => (*n, "set"),
        None => (crate::pool::default_workers(), "default"),
    };
    if n_workers == 0 {
        return Err("--workers must be at least 1".into());
    }
    // R8: for a store at a URL, a mount of an older release in the place of
    // `ctl/` of v2.7.0 refuses this mount; with no run folder, `ctl/` is still
    // in that place and a note says so.
    if crate::ctl::check_old_place(app, store_path)? {
        eprintln!("{}", crate::ctl::NO_RUN_DIR_NOTE);
    }
    // The role (D1, PD-06 of Phase 60): a store process of this store runs on
    // this machine, so this mount joins it; else this process becomes the
    // store process (a `--read-only` mount runs alone in its own process).
    if choose_role(app, store_path, args.read_only)? == Role::Join {
        match run_joined(app, opts) {
            // The server is the private host of a program that embeds
            // SliceFS: a `--read-only` mount runs alone, as before Phase 60.
            Err(e) if args.read_only && e.is::<crate::ctl::NoMoreMounts>() => {}
            joined => return joined,
        }
    }
    println!("Workers: {n_workers} ({how})");
    match mmap_threshold {
        Some(b) => println!("Allocator: mmap threshold {b} bytes (fixed)"),
        None => println!("Allocator: system default"),
    }

    prepare_mountpoint(mountpoint)?;

    // Pre-flight: the store header (an early refusal, before the backend choice).
    header::check(app, store_path, header::Want::Mount)?;

    // ── macOS: Backend selection ──────────────────────────────────────────────
    //
    // Detect FUSE-T version and select the best available backend before
    // touching the store. Errors here abort before any state is modified.
    #[cfg(target_os = "macos")]
    let (selected_backend, fuse_t_version) = {
        use crate::fuset_backend::{parse_backend_flag, select_backend_auto};
        let requested: Option<crate::fuset_backend::FuseTBackend> = backend
            .as_deref()
            .map(parse_backend_flag)
            .transpose()
            .map_err(|e: String| -> Box<dyn std::error::Error> { e.into() })?;
        select_backend_auto(requested, *force)
            .map_err(|e: String| -> Box<dyn std::error::Error> { e.into() })?
    };

    // Suppress "unused variable" warnings on non-macOS for the parameters that
    // exist but are not used without the macos cfg.
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (backend, force);
    }

    // The stop of the session (#606), made before anything starts: a signal
    // sets it after its unmount (see below).
    let session_stop = SessionStop::new().map_err(|e| format!("cannot make the stop of the FUSE session: {e}"))?;

    // Only the mount daemon logs its pack syncs (`[t=..][pack] ...` on
    // stderr), also for the replay of its start. An offline command that
    // replays a write log (`root commit`) prints no such line.
    chunk_store::LOG_SYNCS.store(true, std::sync::atomic::Ordering::Relaxed);
    // The store process adds the roots of later mounts of this store (D1).
    let joiner: Arc<dyn Joiner> = Arc::new(MountJoiner {
        app: app.clone(),
        store: store_path.to_path_buf(),
        base: args.clone(),
        n_workers,
        workers_set: workers.is_some(),
        #[cfg(target_os = "macos")]
        backend: selected_backend,
        #[cfg(target_os = "macos")]
        fuse_t_version,
        #[cfg(target_os = "macos")]
        appear_within: Some(APPEAR_WITHIN),
        serve: serve_step,
        own: wire(store_values(app, opts), false),
        unmount_limit: unmount_limit(config),
    });
    #[cfg(target_os = "macos")]
    let first = start_first(app, store_path, args, Some(&selected_backend), joiner, &print_sink(), unmount_limit(config))?;
    #[cfg(not(target_os = "macos"))]
    let first = start_first(app, store_path, args, None, joiner, &print_sink(), unmount_limit(config))?;
    // PD-13 (a): another first mount of the store took the `ctl/` locks
    // while this one started: join it, or say that it ends.
    let Some(mut started) = first else {
        return match crate::ctl::probe(app, store_path) {
            crate::ctl::Server::Live => run_joined(app, opts),
            _ => Err(crate::store_host::ending_text(store_path).into()),
        };
    };
    // #433: the pid of the process, for the wait of `unmount --store`. The
    // process can hold more after the stop (the services of `app`), until it
    // exits. With no pid, `unmount` waits until the lock is free.
    if *record_pid
        && let Some(host) = started.host()
        && let Err(e) = host.record_pid(std::process::id())
    {
        eprintln!("[{}] WARNING: cannot write the pid into ctl/mounted.lock ({e}); `unmount --store` waits only until the mount has released the lock", ts());
    }
    // PD-05: the facts of the run in the record of the mount (slicefs report).
    #[cfg(target_os = "macos")]
    let fuse_t = Some(fuse_t_version);
    #[cfg(not(target_os = "macos"))]
    let fuse_t = None;
    if let Err(e) = started.record_run_facts(n_workers, workers.is_some(), fuse_t) {
        eprintln!("{}", run_facts_warning(e.kind()));
    }
    // PD-19c (B1): a read-only mount alone holds its own lock and record in
    // `ctl/`, so `slicefs root list` and `slicefs report` of this machine see it.
    let alone = (started.host().is_none() && args.read_only && started.access == header::Access::ReadWrite)
        .then(|| count_read_only_alone(app, store_path, mountpoint, &mount_record(args, false, crate::ctl::RefKindWord::Branch, crate::ctl::RoleWord::Alone, &started.config), &print_sink()))
        .flatten();
    // The lock of this mount in `ctl/` (PD-05 of Phase 60), with the mount
    // point as content. The first mount writes no `.end`: its own process
    // prints its end.
    if let (Some(host), Some(key)) = (started.host(), started.host_key()) {
        host.set_mountpoint(key, std::fs::canonicalize(mountpoint).unwrap_or_else(|_| mountpoint.to_path_buf()));
    }
    let own_lock = match (started.host(), started.mount_id()) {
        (Some(_), Some(id)) => match crate::ctl::take_mount_lock(app, store_path, id, &std::fs::canonicalize(mountpoint).unwrap_or_else(|_| mountpoint.to_path_buf())) {
            Ok(lock) => Some(lock),
            Err(e) => {
                started.stop();
                return Err(format!("cannot take the lock of the mount in ctl/: {e}").into());
            }
        },
        _ => None,
    };
    // R1 of Phase 61: the ref link of the mount beside its lock.
    if let Some(lock) = own_lock.as_ref().or(alone.as_ref().map(|m| &m.lock)) {
        link_ref(app, store_path, &started, lock, &print_sink());
    }

    // ── Mount + startup log ────────────────────────────────────────────────────

    // macOS: the unmount watcher prints this when the mount really appears.
    #[cfg(target_os = "macos")]
    let mounted_msg = fskit_mounted_line(mountpoint, selected_backend, fuse_t_version);

    // Linux: `serve` prints this after `Session::new` returns, when the
    // kernel mount exists; a command that runs after the line sees the mount.
    #[cfg(not(target_os = "macos"))]
    let ready_line = Some(mounted_line(mountpoint));
    #[cfg(target_os = "macos")]
    let ready_line: Option<String> = None;

    // serve blocks until the FUSE session ends. SIGTERM, SIGINT and SIGHUP
    // unmount the mount point, then set the stop of the session, so the
    // session ends and destroy() runs (the vendored fuser registers no signal
    // handlers). The unmount removes the mount only from the mount namespace
    // of this process. A copy of the mount in another namespace (a process
    // that ran `unshare -m`, or a container runtime that holds the mounts of
    // a new container) keeps the FUSE connection open, so without the stop
    // the session would wait for it forever: no final commit, and the lease
    // stays (#606). The store process does the same for each joined root
    // (PD-09 of Phase 60).
    // Phase 64 (D-01, in place of E3 of Phase 61): each mount unmounts on
    // its own thread; a mount that is still busy at the limit of the Config
    // (`mount.unmount_limit`, default 5 s) is named on a line of its own,
    // then the step after the limit runs, then its session is stopped. Each
    // unmount program has the time left to the deadline of its step and is
    // killed at it. The step after the limit: on Linux the lazy unmount, so
    // no dead mount point stays; on macOS the forced unmount, which makes
    // the unmount watcher end the FUSE-T server (the session stop does not
    // reach a FUSE-T session), and when the volume is not gone after it
    // (macOS: the fsid rule of `is_gone`), the end of that server here. The
    // own mount point counts as done when its session has ended (the store
    // process then serves only joined mounts), or when it is gone. Each line
    // and the step
    // after the limit come before the session stop that can end the
    // process: nothing waits for the stop thread.
    let own_ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        // Canonical, as the mount points of the joined roots and the mount
        // table (the mount does not exist yet, so this reads no FUSE mount).
        let mp = std::fs::canonicalize(mountpoint).unwrap_or_else(|_| mountpoint.to_path_buf());
        let stop = session_stop.clone();
        let host = started.host().cloned();
        let own_ended = Arc::clone(&own_ended);
        let clock = started.fs.clock();
        let stop_flag = started.fs.stop_flag();
        let limit = unmount_limit(config);
        let on_stop = move |sig| {
            eprintln!("{}", crate::signals::stop_text(sig, &[]));
            // WR-04: no root joins after the signal; a join that is still in
            // its start ends when its start ends.
            let own = (!own_ended.load(std::sync::atomic::Ordering::SeqCst)).then(|| (mp.clone(), stop.clone()));
            // CR-01 of the review: what the stop knows of each mount point
            // (on macOS the id of its volume), for its unmount and its force.
            let memories = Arc::new(StopMemories::default());
            let (m1, m2) = (Arc::clone(&memories), memories);
            let ops = crate::store_host::StopOps {
                unmount: Arc::new(move |mp, left| m1.with(mp, |m| unmount_or_gone_within(mp, left, m, &StopEnv::real()))),
                force: Arc::new(move |mp, left| {
                    m2.with(mp, |m| force_after_limit(mp, left, m, &StopEnv::real()));
                }),
                late: Arc::new(move |mp| eprintln!("{}", crate::signals::late_text(sig, mp, limit))),
            };
            let times = crate::store_host::StopTimes::with_limit(limit);
            let stopped = crate::store_host::signal_stop(host.as_ref(), own, &stop_flag, &ops, &clock, times);
            if stopped.starting > 0 {
                eprintln!("[{}] the store process stops; {} mount(s) that are still starting end when their start ends", ts(), stopped.starting);
            }
        };
        if let Err(e) = crate::signals::install(on_stop) {
            eprintln!("[{}] WARNING: no signal handlers ({e}); stop the mount with `slicefs unmount`", ts());
        }
    }
    // The FUSE-T server may not exit at unmount (its SMB server did not), so
    // the session would never end (no destroy, no final commit): end it when
    // the mount is gone.
    #[cfg(target_os = "macos")]
    let unmount_watch_shutdown = crate::stop::StopSignal::with_clock(started.fs.clock());
    #[cfg(target_os = "macos")]
    let unmount_watch =
        crate::fuset_watch::spawn_unmount_watcher(mountpoint, move || println!("{mounted_msg}"), None, Arc::clone(&unmount_watch_shutdown));

    // POOL-03: a panic on a request thread (the reader or a worker) aborts
    // the daemon before the unwind: no reply for the half-done request and
    // no destroy() commit of it; the write log replays at the next mount.
    crate::pool::install_abort_hook();
    // Debug builds only: the test panic of the POOL-03 live check. It is set
    // after the write-log replay, so the entries of the replay do not count.
    #[cfg(debug_assertions)]
    set_test_panic_create(&started.fs, args.test_panic_create);

    #[allow(unused_mut, reason = "only the macOS code changes mounted")]
    let mut mounted = serve_root(&mut started, mountpoint, n_workers, &session_stop, || {
        if let Some(line) = ready_line.as_deref() {
            println!("{line}");
        }
    });
    own_ended.store(true, std::sync::atomic::Ordering::SeqCst);

    #[cfg(target_os = "macos")]
    {
        unmount_watch_shutdown.stop();
        let seen = unmount_watch.join().unwrap_or(true);
        if mounted.is_ok() && !seen {
            mounted = Err(std::io::Error::other(no_volume_text(mountpoint, selected_backend)));
        }
    }

    // mount has returned: the FUSE session ended (destroy() ran after a
    // clean unmount). Stop the threads and release the locks, also when
    // mount failed. The line of a removed temp ref comes before the error of
    // the mount, so its final commit is printed in both cases.
    let host = started.host().cloned();
    let (report, busy) = started.stop_with_busy();
    if let Some(lock) = own_lock {
        lock.release();
    }
    if let Some(mark) = alone {
        mark.end();
    }
    if let Some(line) = report.temp.as_ref().and_then(|end| temp_end_line(end, json)) {
        println!("{line}");
    }
    // The store process lives until the last mount of the store has ended
    // (D1): it waits for the roots that joined it, also for a join that is
    // still in its start or writes its end.
    if let Some(host) = host {
        if !host.has_ended() {
            println!("SliceFS serves more mounts of {}; it ends after the last one.", store_path.display());
        }
        host.wait_end();
    }
    mounted?;

    print_lock_rows();

    println!("{UNMOUNTED_LINE}");

    // A failed final commit keeps every step above (the ref stays, the
    // lines are printed), and the process exits with code 1, or 75 when the
    // final unit gave up on a busy store (owner answer Q2).
    end_result(&report, busy)
}

/// What the end of the session of a `--tar` mount runs (WR-03 of the
/// Phase 68 review): the own stop flag of the mount first, as at the entry of
/// `MountedFs::destroy`, then the shutdown of the tree file system. The
/// flag is set before the shutdown, so a wait of the shutdown can see it.
fn tar_destroy_hook(fs: Arc<SliceFsFilesystem>) -> Box<dyn FnOnce() + Send + Sync> {
    Box::new(move || {
        fs.stop_flag().stop_own();
        fs.shutdown();
    })
}

/// The time that each mount has at the first stop signal to unmount before
/// its FUSE session is stopped: `mount.unmount_limit` of `config`, else
/// [`crate::store_host::UNMOUNT_LIMIT`] (D-03 of Phase 64).
pub(crate) fn unmount_limit(config: &crate::Config) -> Duration {
    config.mount.unmount_limit.map_or(crate::store_host::UNMOUNT_LIMIT, Duration::from_secs)
}

/// The stall limit of the store process (STALL-02): `mount.stall_limit` of
/// `config`, else [`crate::config::STALL_LIMIT_DEFAULT`]. `store_options`
/// reads it, and the waits of a mount read it through
/// `HostPlaces::stall_limit` and `SliceFsFilesystem::stall_limit`.
pub(crate) fn stall_limit(config: &crate::Config) -> Duration {
    config.mount.stall_limit.map_or(crate::config::STALL_LIMIT_DEFAULT, Duration::from_secs)
}

/// The step fallback of the store process (Phase 72, #655): `write.step_fallback`
/// of `config`, else [`crate::config::STEP_FALLBACK_DEFAULT`]. `store_options`
/// reads it, and the `App` builds the policy of every mount from the same key.
pub(crate) fn step_fallback(config: &crate::Config) -> crate::StepFallback {
    config.write.step_fallback.unwrap_or(crate::config::STEP_FALLBACK_DEFAULT)
}

/// What a signal stop knows of one mount point (CR-01 and WR-01 of the
/// Phase 64 review). macOS: the id of its volume, read before the first
/// unmount of the stop. The mount table does not show a volume while an
/// unmount of it runs, also one that then fails, so only the kernel list of
/// mounts tells a busy volume from a gone one
/// ([`crate::fuset_watch::StopVolume`]). Linux: nothing; the mount table
/// decides.
#[derive(Debug, Default, Clone, Copy)]
struct StopMemory {
    #[cfg(target_os = "macos")]
    volume: crate::fuset_watch::StopVolume,
}

/// The [`StopMemory`] of each mount point of one signal stop. The lock is
/// held only to copy an entry out or in, never over an unmount program: one
/// worker uses one mount point.
#[derive(Default)]
struct StopMemories(std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, StopMemory>>);

impl StopMemories {
    /// Runs `f` with the memory of `mp`, and keeps what `f` changed.
    fn with<T>(&self, mp: &Path, f: impl FnOnce(&mut StopMemory) -> T) -> T {
        let lock = || self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut memory = lock().get(mp).copied().unwrap_or_default();
        let out = f(&mut memory);
        lock().insert(mp.to_path_buf(), memory);
        out
    }
}

/// The programs, the kernel tables and the end of the FUSE-T server of a
/// signal stop: the real ones in production ([`StopEnv::real`]), fakes in
/// tests (IN-04 of the Phase 64 review).
struct StopEnv<'a> {
    /// The soft unmount ([`crate::unmount::SOFT_PROGRAMS`]).
    soft: &'a [crate::unmount::Program],
    /// The forced unmount of the step after the limit, within the time that
    /// `left` gives; true when it worked. Linux: the lazy unmount programs
    /// ([`crate::unmount::FORCE_PROGRAMS`]). macOS: the `unmount` system call
    /// with `MNT_FORCE` ([`crate::unmount::force_call_within`]), not
    /// `diskutil`: `diskutil` only queues the unmount at `diskarbitrationd`,
    /// and when it is killed at its cap the queued unmount still runs, up
    /// to 10 s later, after the end of the process (#786).
    force: &'a ForceCall<'a>,
    /// The kernel tables of the gone check.
    #[cfg(target_os = "macos")]
    tables: &'a dyn crate::fuset_watch::MountTables,
    /// The end of the FUSE-T server of a mount point that is still mounted
    /// after the forced unmount.
    #[cfg(target_os = "macos")]
    end_server: &'a dyn Fn(&Path),
}

/// [`StopEnv::force`].
type ForceCall<'a> = dyn Fn(&Path, &crate::store_host::Left<'_>) -> bool + Sync + 'a;

impl StopEnv<'static> {
    /// The real programs, tables and end of the server.
    fn real() -> Self {
        #[cfg(not(target_os = "macos"))]
        fn force(mp: &Path, left: &crate::store_host::Left<'_>) -> bool {
            crate::unmount::run_within(crate::unmount::FORCE_PROGRAMS, mp, left)
        }
        #[cfg(target_os = "macos")]
        fn force(mp: &Path, left: &crate::store_host::Left<'_>) -> bool {
            crate::unmount::force_call_within(mp, left)
        }
        #[cfg(target_os = "macos")]
        fn end_server(mp: &Path) {
            crate::fuset_watch::end_own_server(mp, "did not unmount after the limit");
        }
        StopEnv {
            soft: crate::unmount::SOFT_PROGRAMS,
            force: &force,
            #[cfg(target_os = "macos")]
            tables: &crate::fuset_watch::KernelTables,
            #[cfg(target_os = "macos")]
            end_server: &end_server,
        }
    }
}

/// The unmount of a mount point at a signal: a soft unmount whose programs
/// have the time that `left` gives ([`crate::unmount::run_within`]), or a
/// mount point that is gone ([`is_gone`]; its session has ended). On macOS,
/// the first call reads the id of the volume before its unmount starts.
fn unmount_or_gone_within(mp: &Path, left: &crate::store_host::Left<'_>, memory: &mut StopMemory, env: &StopEnv<'_>) -> bool {
    #[cfg(target_os = "macos")]
    memory.volume.remember(&crate::unmount::table_points(mp), env.tables);
    crate::unmount::run_within(env.soft, mp, left) || is_gone(mp, memory, env)
}

/// True when the mount at `mp` is gone. Linux: the mount table does not have
/// it. macOS: the table does not show it and the kernel list of mounts no
/// longer has the id of its volume ([`crate::fuset_watch::StopVolume`]); when
/// the tables cannot tell, the mount counts as busy, not gone.
fn is_gone(mp: &Path, memory: &mut StopMemory, env: &StopEnv<'_>) -> bool {
    #[cfg(target_os = "macos")]
    {
        memory.volume.state(&crate::unmount::table_points(mp), env.tables) == crate::fuset_watch::StopState::Gone
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (memory, env);
        crate::unmount::in_mount_table(mp) == Some(false)
    }
}

/// The step after the limit of a signal stop (D-01 of Phase 64), with the
/// time that `left` gives. Linux: the lazy unmount, so the mount point does
/// not stay as a dead entry after the session stop. macOS: the forced
/// unmount, which makes the unmount watcher end the FUSE-T server; when the
/// volume is not gone after it (also when the tables cannot tell: WR-01 of
/// the review), the end of the FUSE-T server of this mount point here, so
/// the channel reaches EOF, the session ends, and destroy makes the final
/// commit. Then the forced unmount again: a volume whose server has ended
/// stays mounted until something unmounts it (#786). Returns true when the
/// volume is gone. On macOS, false prints a line that names the mount point.
fn force_after_limit(mp: &Path, left: &crate::store_host::Left<'_>, memory: &mut StopMemory, env: &StopEnv<'_>) -> bool {
    let forced = (env.force)(mp, left);
    #[cfg(target_os = "macos")]
    {
        let _ = forced;
        if is_gone(mp, memory, env) {
            return true;
        }
        (env.end_server)(mp);
        let _ = (env.force)(mp, left);
        let gone = is_gone(mp, memory, env);
        if !gone {
            eprintln!("[{}] {} is still mounted after the forced unmount and the end of its FUSE-T server; remove it with: umount -f <mount point>", ts(), crate::roots::printable(&mp.to_string_lossy()));
        }
        gone
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (memory, env);
        forced
    }
}

/// The role of a `slicefs mount` (D1, PD-06 and PD-13 of Phase 60).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// This process mounts: the first mount of the store (it becomes the
    /// store process), or a `--read-only` mount alone.
    Own,
    /// A store process of the store runs: send it the mount.
    Join,
}

/// Choose the role of a mount of `store` (`read_only`: `--read-only`):
/// a live `ctl/server.lock` gives [`Role::Join`]. A live
/// `ctl/mounted.lock` with no server is a store process that ends now: the
/// error asks to mount again later (no timed retry). A `--read-only` mount
/// takes no `ctl/` lock, so with no store process, or a lock that cannot be
/// read, it runs alone.
pub(crate) fn choose_role(places: &impl HostPlaces, store: &Path, read_only: bool) -> Result<Role, Box<dyn std::error::Error>> {
    match crate::ctl::probe(places, store) {
        crate::ctl::Server::Live => Ok(Role::Join),
        crate::ctl::Server::Absent if !read_only && crate::ctl::mount_live(places, store) => Err(crate::store_host::ending_text(store).into()),
        crate::ctl::Server::Absent => Ok(Role::Own),
        crate::ctl::Server::Unknown(_) if read_only => Ok(Role::Own),
        crate::ctl::Server::Unknown(e) => Err(crate::ctl::server_unknown(places, store, &e)),
    }
}

/// A sink that holds the lines of a start until [`Held::release`] gives them
/// to its target; after that each line goes to the target at once.
#[derive(Clone)]
struct Held {
    lines: Arc<Mutex<Option<Vec<Line>>>>,
    target: LineSink,
}

impl Held {
    fn new(target: &LineSink) -> (LineSink, Held) {
        let held = Held { lines: Arc::new(Mutex::new(Some(Vec::new()))), target: Arc::clone(target) };
        let h = held.clone();
        let sink: LineSink = Arc::new(move |stream, text: &str| {
            let mut lines = h.lines.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match lines.as_mut() {
                Some(kept) => kept.push(Line { stream, text: text.to_owned() }),
                None => (h.target)(stream, text),
            }
        });
        (sink, held)
    }

    /// Give the held lines to the target; the later lines go there at once.
    fn release(&self) {
        let kept = self.lines.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take().unwrap_or_default();
        for l in kept {
            (self.target)(l.stream, &l.text);
        }
    }

    /// Drop the held lines: the start gave way to another mount, which shows
    /// its own lines.
    fn discard(&self) {
        self.lines.lock().unwrap_or_else(std::sync::PoisonError::into_inner).replace(Vec::new());
    }
}

/// The start of the first mount of a store process ([`start_in`] with its
/// own host). The lines of the start go to `out` when the start ends.
/// `Ok(None)`: another first mount of the store took the `ctl/` locks in the
/// meantime ([`crate::ctl::LiveMount`], PD-13 (a)); its lines are dropped,
/// because the join that follows shows the lines of its own start.
fn start_first<A: MountServices>(
    app: &A,
    store: &Path,
    args: &StartArgs,
    #[cfg(target_os = "macos")] backend: Option<&crate::fuset_backend::FuseTBackend>,
    #[cfg(not(target_os = "macos"))] backend: Option<()>,
    joiner: Arc<dyn Joiner>,
    out: &LineSink,
    unmount_limit: Duration,
) -> Result<Option<Started>, Box<dyn std::error::Error>> {
    let (sink, held) = Held::new(out);
    match start_in(app, store, args, backend, HostRole::Own(Some(joiner)), &sink) {
        Ok(s) => {
            // Route A of Phase 73.1: the bound of the final commit after a stop.
            s.fs.set_unmount_limit(unmount_limit);
            held.release();
            Ok(Some(s))
        }
        Err(e) if e.is::<crate::ctl::LiveMount>() => {
            held.discard();
            Ok(None)
        }
        Err(e) => {
            held.release();
            Err(e)
        }
    }
}

/// The lock and the record in `ctl/` of a read-only mount alone (PD-19c of
/// Phase 60, B1): `slicefs root list` and `slicefs report` of this machine see it.
pub(crate) struct AloneMark {
    pub(crate) lock: crate::ctl::MountLock,
    record: std::path::PathBuf,
}

impl AloneMark {
    /// The end of the mount: the record first, then the lock.
    pub(crate) fn end(self) {
        crate::ctl::remove_mount_record(&self.record);
        self.lock.release();
    }
}

/// Take the lock `ctl/mount-<id>.lock` and write the record `rec` of a
/// read-only mount alone of `store` at `mountpoint` (no `ctl::prepare`: it is
/// no store process). When `ctl/` cannot be made or used, the mount goes on:
/// `out` gets one note ([`alone_note`]).
pub(crate) fn count_read_only_alone(places: &impl HostPlaces, store: &Path, mountpoint: &Path, rec: &crate::ctl::MountRecord, out: &LineSink) -> Option<AloneMark> {
    let made = (|| -> Result<AloneMark, Box<dyn std::error::Error>> {
        let dir = crate::ctl::ensure_dir(places, store)?;
        let id = crate::ctl::new_mount_id()?;
        let lock = crate::ctl::take_mount_lock(places, store, &id, &std::fs::canonicalize(mountpoint).unwrap_or_else(|_| mountpoint.to_path_buf()))?;
        match crate::ctl::write_mount_record_as(&dir, &id, rec) {
            Ok(record) => Ok(AloneMark { lock, record }),
            Err(e) => {
                lock.release();
                Err(e.into())
            }
        }
    })();
    match made {
        Ok(mark) => Some(mark),
        Err(e) => {
            out(Stream::Err, &alone_note(&e));
            None
        }
    }
}

/// The note of a read-only mount alone that cannot make its lock file in
/// `ctl/`, with the cause `e`.
pub(crate) fn alone_note(e: &dyn std::fmt::Display) -> String {
    format!("note: slicefs root list and slicefs report of this machine do not show this read-only mount: {e}")
}

/// R1 of Phase 61: write the ref link `ctl/mount-<id>.ref` of the root of
/// `started` beside its mount lock `lock`, after the start (E4 made a new
/// branch a ref) and before the mounted line or the answer of the join. The
/// ID of the ref comes from the note of its head; a note that does not read
/// gives a link with no ID (`root list` then joins by the engine name). A
/// failure is one note on `out` ([`link_note`]): the mount goes on, and
/// `root list` shows no mount point for it.
fn link_ref<A: MountServices>(app: &A, store: &Path, started: &Started, lock: &crate::ctl::MountLock, out: &LineSink) {
    let Some((name, kind, access)) = started.link_root.clone() else { return };
    let ref_id = crate::open::ref_map(app, store).ok().and_then(|refs| {
        let head = match kind {
            crate::ctl::RefKindWord::Branch | crate::ctl::RefKindWord::Temp => refs.store().branch(&name),
            crate::ctl::RefKindWord::Tag | crate::ctl::RefKindWord::Pin => refs.store().tag(&name),
        };
        head.ok().and_then(|c| metadata::names::Props::decode(&c.note).ok()).map(|p| p.id.to_string())
    });
    let link = crate::ctl::RefLink { schema: crate::ctl::REF_SCHEMA, ref_id, engine_name: name, kind, access };
    if let Err(e) = lock.write_link(&link) {
        out(Stream::Err, &link_note(&e));
    }
}

/// The warning of a mount whose record in `ctl/` cannot take the facts of
/// the run ([`Started::record_run_facts`]), with the kind of the error.
fn run_facts_warning(kind: std::io::ErrorKind) -> String {
    format!("[{}] WARNING: cannot add the workers to the mount record in ctl/ ({kind}); slicefs report shows them as not known", ts())
}

/// The note of a mount that cannot write its ref link into `ctl/`, with the
/// cause `e`.
pub(crate) fn link_note(e: &dyn std::fmt::Display) -> String {
    format!("note: slicefs root list of this machine does not show the mount point of this mount: {e}")
}

/// Make the mount point when it is not there, and refuse a mount point that
/// is in use (the pre-flight of a mount).
fn prepare_mountpoint(mountpoint: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if !mountpoint.exists() {
        std::fs::create_dir_all(mountpoint)
            .map_err(|e| format!("failed to create mountpoint {}: {}", mountpoint.display(), e))?;
    }
    check_mountpoint_not_in_use(mountpoint)
}

/// The line of a mount that is made (Linux; on macOS the unmount watcher
/// prints its own line).
fn mounted_line(mountpoint: &Path) -> String {
    format!("SliceFS mounted at {}", mountpoint.display())
}

/// The mounted line on macOS, with the backend and the FUSE-T version: the
/// unmount watcher prints it (or a joined mount sends it) when the volume
/// appears.
#[cfg(target_os = "macos")]
fn fskit_mounted_line(mountpoint: &Path, backend: crate::fuset_backend::FuseTBackend, v: (u32, u32, u32)) -> String {
    format!(
        "SliceFS mounted at {} (backend: {}, fuse-t: {}.{}.{})",
        mountpoint.display(),
        backend.as_mount_option().trim_start_matches("backend="),
        v.0,
        v.1,
        v.2,
    )
}

/// The error of a FUSE-T session that ended, or was ended, with no volume.
#[cfg(target_os = "macos")]
fn no_volume_text(mountpoint: &Path, backend: crate::fuset_backend::FuseTBackend) -> String {
    format!(
        "the FUSE-T session ended, but no volume was mounted at {} (backend: {}). \
         If the FUSE-T extension is not enabled: {}",
        mountpoint.display(),
        backend.as_mount_option().trim_start_matches("backend="),
        crate::fuset_backend::ENABLE_FSKIT_HINT,
    )
}

/// The time that a joined mount on macOS waits for its volume before it
/// answers the client with the no-volume error and ends its session.
#[cfg(target_os = "macos")]
const APPEAR_WITHIN: Duration = Duration::from_secs(30);

/// A later `slicefs mount` of a store whose store process runs (D1, PD-07 of
/// Phase 60): make and check the mount point, send the request `mount` with
/// the canonical mount point and the options of the root, print the lines of
/// the start, then wait until the mount ends ([`crate::ctl::join`]) and print
/// the lines of its end. A signal unmounts the mount point of this mount
/// only; the store process then ends the session. The result is the result
/// of the final commit of this root.
fn run_joined<A: MountServices>(app: &A, opts: &MountOptions) -> Result<(), Box<dyn std::error::Error>> {
    let args = &opts.start;
    prepare_mountpoint(&opts.mountpoint)?;
    let mountpoint = std::fs::canonicalize(&opts.mountpoint).map_err(|e| format!("cannot resolve the mount point {}: {e}", opts.mountpoint.display()))?;
    // The branch of this mount: the store process has its own default. With
    // `--root` or `--commit` only a given branch goes (`mount_target::resolve`
    // compares it with the branch that `--root` names).
    let branch = match &args.branch {
        Some(b) => Some(b.clone()),
        None if args.root.is_none() && args.commit.is_none() => Some(app.branch()?),
        None => None,
    };
    let root = crate::ctl::MountRoot {
        root: args.root.clone(),
        commit: args.commit.clone(),
        temp: args.temp,
        tar: args.tar,
        read_only: args.read_only,
        follow_interval_secs: args.follow_interval_secs,
        force_takeover: args.force_takeover,
        branch,
        hash: args.hash.clone(),
        chunk_profile: args.chunk_profile.map(|p| format!("{}/{}/{}", p.min() / 1024, p.avg() / 1024, p.max() / 1024)),
        json: opts.json,
    };
    let stop_point = mountpoint.clone();
    // One deadline for all the unmount programs of this mount point (the
    // signal + the limit), so together they never run past the limit. This
    // path has no App clock: the clock of the process, from the signal on;
    // the same `time_left` as the stop of the store process.
    let limit = unmount_limit(&opts.config);
    let joined = crate::ctl::join(app, &opts.store, &mountpoint, root, wire(store_values(app, opts), true), move |_, lines| {
        print_lines(lines);
        let on_stop = move |sig| {
            let clock = storage_engine::SystemClock::default();
            let deadline = storage_engine::Clock::now(&clock).saturating_add(limit);
            let left = || crate::store_host::time_left(&clock, deadline);
            // The client keeps the bare mount table: at a signal to the
            // process group, the unmount of the store process hides the
            // volume, and the fsid rule of the stop workers would print the
            // busy line for a mount that then unmounts. The store process
            // ends a busy mount at its limit.
            let gone = || crate::unmount::in_mount_table(&stop_point) == Some(false);
            let busy = if crate::unmount::run_within(crate::unmount::SOFT_PROGRAMS, &stop_point, &left) || gone() { Vec::new() } else { vec![stop_point.clone()] };
            eprintln!("{}", crate::signals::stop_text(sig, &busy));
        };
        if let Err(e) = crate::signals::install(on_stop) {
            eprintln!("[{}] WARNING: no signal handlers ({e}); stop the mount with `slicefs unmount`", ts());
        }
    })?;
    // The lines of the end are the lines of a single mount: the temp line,
    // then "SliceFS unmounted." when the session was served.
    print_lines(&joined.lines);
    joined_result(joined)
}

/// The result of a joined mount from its end record: the error of the
/// record, typed busy when the record says so (`MountEnd::busy`), so the
/// client exits 75 as the first mount does (owner answer Q2 of Phase 71).
fn joined_result(joined: crate::ctl::Joined) -> Result<(), Box<dyn std::error::Error>> {
    match joined.error {
        Some(e) if joined.busy => Err(crate::ctl::busy_error(e)),
        Some(e) => Err(e.into()),
        None => Ok(()),
    }
}

/// The failure of the start of a joined root for its client: busy when the
/// start gave up on a busy store (a replay or a commit after it, typed by
/// `recover_pending`), so the client exits 75 (owner answer Q2).
fn start_failure(e: &(dyn std::error::Error + 'static)) -> crate::ctl::Failed {
    crate::ctl::Failed::of(e)
}

/// The failure of the end of a joined root: an error of the session first
/// (never busy), then the end result of its stop ([`end_result`], typed
/// busy when the final unit gave up on a busy store). `None`: a clean end.
fn end_failure(served: std::io::Result<()>, ended: Result<(), Box<dyn std::error::Error>>) -> Option<crate::ctl::Failed> {
    match (served, ended) {
        (Err(e), _) => Some(crate::ctl::Failed::from(e.to_string())),
        (Ok(()), Err(e)) => Some(crate::ctl::Failed::of(&*e)),
        (Ok(()), Ok(())) => None,
    }
}

/// Print each line on its stream.
fn print_lines(lines: &[crate::ctl::Line]) {
    for l in lines {
        match l.stream {
            crate::ctl::Stream::Out => println!("{}", l.text),
            crate::ctl::Stream::Err => eprintln!("{}", l.text),
        }
    }
}

/// How a join thread serves its root until the session ends: `ready` runs
/// when the mount is made. A mount uses [`serve_step`]; a test gives a step
/// with no FUSE session.
type ServeStep = fn(&mut Started, &Path, usize, &SessionStop, &mut dyn FnMut()) -> std::io::Result<()>;

/// [`serve_root`] as a [`ServeStep`].
fn serve_step(started: &mut Started, mountpoint: &Path, n_workers: usize, stop: &SessionStop, ready: &mut dyn FnMut()) -> std::io::Result<()> {
    serve_root(started, mountpoint, n_workers, stop, ready)
}

/// The joins of a store process (`run_mount`): each later mount of the store
/// starts with the values of the whole store of the first mount and the
/// values of its own root (D3 of Phase 60), on its join thread, and is served
/// there like the first mount.
struct MountJoiner<A> {
    app: A,
    store: std::path::PathBuf,
    /// The setup of the first mount: the values of the whole store.
    base: StartArgs,
    n_workers: usize,
    /// `--workers` gave `n_workers` (else the default), for the record of a
    /// joined mount (R2 of Phase 61).
    workers_set: bool,
    #[cfg(target_os = "macos")]
    backend: crate::fuset_backend::FuseTBackend,
    /// The FUSE-T version of this process, for the mounted line.
    #[cfg(target_os = "macos")]
    fuse_t_version: (u32, u32, u32),
    /// macOS: `Some(bound)`: the answer to the client waits until the volume
    /// appears (at most `bound`; then the no-volume error). `None`: the
    /// answer goes when the serve step calls `ready`, as on Linux (the test
    /// hosts, whose serve step makes no FUSE session).
    #[cfg(target_os = "macos")]
    appear_within: Option<Duration>,
    serve: ServeStep,
    /// The values of the whole store of this process ([`store_options`]).
    own: Vec<crate::ctl::StoreOption>,
    /// The `mount.unmount_limit` of the store process (a value of the whole
    /// store): each joined root gets it, as the first root does (Route A of
    /// Phase 73.1; it bounds the final commit after a stop).
    unmount_limit: Duration,
}

impl<A: MountServices> MountJoiner<A> {
    /// The setup of a joined root: `base` with the values of `root`.
    fn args_of(&self, root: crate::ctl::MountRoot) -> Result<StartArgs, String> {
        let chunk_profile = root.chunk_profile.as_deref().map(crate::content::parse_chunk_profile).transpose()?;
        Ok(StartArgs {
            root: root.root,
            commit: root.commit,
            temp: root.temp,
            tar: root.tar,
            read_only: root.read_only,
            follow_interval_secs: root.follow_interval_secs,
            force_takeover: root.force_takeover,
            // The client sends its branch; none with `--root` or `--commit`.
            branch: root.branch,
            hash: root.hash,
            chunk_profile,
            #[cfg(debug_assertions)]
            test_panic_create: None,
            ..self.base.clone()
        })
    }
}

impl<A: MountServices> Joiner for MountJoiner<A> {
    /// Start the root with the host, answer the client with the lines of the
    /// start when the mount is made, serve it, and at its end write
    /// `ctl/mount-<id>.end` with the lines and the error that a single mount
    /// prints after its session (Pitfall 3). Runtime lines of the root (the
    /// lease) go to the stderr of the host, after `[<mount point>]`.
    fn join(&self, host: &StoreHost, req: crate::store_host::JoinRequest, responder: crate::ctl::Responder) {
        let crate::store_host::JoinRequest { mountpoint, root, client_pid, store_options } = req;
        // D3: a value of the whole store that the mount gives must be the
        // value of this process.
        if let Err(e) = crate::store_host::check_store_options(&self.store, &self.own, &store_options) {
            return responder.answer(Err(e), Vec::new());
        }
        let json = root.json;
        let (out, kept) = collect_sink();
        // A start that fails: the lines that it made go with the error, as
        // notes (on stderr), so the client shows what a single mount shows.
        // A busy start (owner answer Q2) goes to the client as a busy reply.
        let failed = |responder: crate::ctl::Responder, e: crate::ctl::Failed| {
            let notes = take_lines(&kept).into_iter().map(|l| l.text).collect();
            responder.answer_failed(Err(e), notes);
        };
        let mut args = match self.args_of(root) {
            Ok(a) => a,
            Err(e) => return failed(responder, e.into()),
        };
        let tag = format!("[{}]", mountpoint.display());
        args.lease.sink = Arc::new(move |line: &str| eprintln!("{tag} {line}"));
        #[cfg(target_os = "macos")]
        let started = start_in(&self.app, &self.store, &args, Some(&self.backend), HostRole::Joined(host), &out);
        #[cfg(not(target_os = "macos"))]
        let started = start_in(&self.app, &self.store, &args, None, HostRole::Joined(host), &out);
        let mut started = match started {
            Ok(s) => s,
            Err(e) => return failed(responder, start_failure(&*e)),
        };
        // Route A of Phase 73.1: the bound of the final commit after a stop.
        started.fs.set_unmount_limit(self.unmount_limit);
        let (Some(id), Some(key)) = (started.mount_id().map(str::to_owned), started.host_key()) else {
            started.stop();
            return failed(responder, "the joined root has no entry in the store process".to_owned().into());
        };
        let lock = match crate::ctl::take_mount_lock(&self.app, &self.store, &id, &mountpoint) {
            Ok(l) => l,
            Err(e) => {
                started.stop();
                return failed(responder, format!("cannot take the lock of the mount in ctl/: {e}").into());
            }
        };
        // R1 of Phase 61: the ref link beside the lock, before the answer.
        link_ref(&self.app, &self.store, &started, &lock, &out);
        // R2 of Phase 61: the facts of the run in the record of the joined
        // mount, as `run_mount` gives them to the first mount: the workers
        // of this process (D3) and, on macOS, the FUSE-T version.
        #[cfg(target_os = "macos")]
        let fuse_t = Some(self.fuse_t_version);
        #[cfg(not(target_os = "macos"))]
        let fuse_t = None;
        if let Err(e) = started.record_run_facts(self.n_workers, self.workers_set, fuse_t) {
            out(Stream::Err, &run_facts_warning(e.kind()));
        }
        let stop = match SessionStop::new() {
            Ok(s) => s,
            Err(e) => {
                started.stop();
                lock.release();
                return failed(responder, format!("cannot make the stop of the FUSE session: {e}").into());
            }
        };
        // A signal stops the store process (WR-04): this root ends before its
        // session is made; its final commit runs in the stop.
        if !host.set_session(key, mountpoint.clone(), stop.clone()) {
            started.stop();
            lock.release();
            return failed(responder, crate::store_host::ending_text(&self.store).into());
        }
        // One answer for the client: when the mount is made (Linux: the
        // session exists; macOS: the volume appeared), or the error after
        // the session. The slot makes sure that only one of them answers.
        let responder = Arc::new(Mutex::new(Some(responder)));
        let take = |slot: &Mutex<Option<crate::ctl::Responder>>| slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        let answer_mounted = {
            let (slot, kept, id) = (Arc::clone(&responder), Arc::clone(&kept), id.clone());
            move |line: String| {
                if let Some(r) = take(&slot) {
                    let mut lines = take_lines(&kept);
                    lines.push(Line { stream: Stream::Out, text: line });
                    r.answer(Ok(crate::ctl::Reply::Mounted { mount_id: id, lines }), Vec::new());
                }
            }
        };
        let client_gone = move || !crate::unmount::runs(i32::try_from(client_pid).unwrap_or(-1));
        // WR-04: a signal that stops the store process after `set_session`
        // but before the mount is made: the unmount of the signal stop found
        // no mount, so the mount ends here, when it is made.
        let stopping = {
            let host = host.clone();
            move || host.is_stopping()
        };
        // WR-05: after the answer, the client is watched while the session
        // serves. When it ends (killed, or a signal before its handler), the
        // store process unmounts this mount point and ends the session, as the
        // end of the process of a mount did before Phase 60. No `.end` then.
        let client_left = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let client_watch = {
            let watch_stop = crate::stop::StopSignal::with_clock(started.fs.clock());
            let (slot, left, mp, session) = (Arc::clone(&responder), Arc::clone(&client_left), mountpoint.clone(), stop.clone());
            let armed = move || slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_none();
            let on_gone = move || {
                left.store(true, std::sync::atomic::Ordering::SeqCst);
                crate::unmount::try_soft_unmount(&mp);
                session.stop();
            };
            match crate::store_host::spawn_client_watch(&watch_stop, client_pid, crate::store_host::CLIENT_POLL, armed, on_gone) {
                Ok(h) => Some((watch_stop, h)),
                Err(e) => {
                    eprintln!("[{}] WARNING: cannot watch the client of the mount at {} ({e}); kill of the client does not end the mount", ts(), mountpoint.display());
                    None
                }
            }
        };
        let mut answer_at_ready = Some(answer_mounted);
        // macOS (Pattern 9): the volume of a FUSE-T session appears after
        // the session serves, so the watcher of this mount point answers when
        // it sees the volume, or ends the session after `appear_within`. It
        // also ends the FUSE-T server of this mount point at its unmount (the
        // session stop does not reach a FUSE-T session).
        #[cfg(target_os = "macos")]
        let watch = self.appear_within.zip(answer_at_ready.take_if(|_| self.appear_within.is_some())).map(|(within, answer_mounted)| {
            let shutdown = crate::stop::StopSignal::with_clock(started.fs.clock());
            let line = fskit_mounted_line(&mountpoint, self.backend, self.fuse_t_version);
            let mp = mountpoint.clone();
            let stopping = stopping.clone();
            let on_mounted = move || {
                // PD-15: the client is gone, or (WR-04) a signal stops the store
                // process: the unmount ends the session (the watcher sees it and
                // ends the server); no `.end`.
                if client_gone() || stopping() {
                    crate::unmount::try_soft_unmount(&mp);
                } else {
                    answer_mounted(line);
                }
            };
            let h = crate::fuset_watch::spawn_unmount_watcher(&mountpoint, on_mounted, Some(within), Arc::clone(&shutdown));
            (shutdown, h)
        });
        let served = {
            let mut ready = || {
                let Some(answer) = answer_at_ready.take() else { return };
                // PD-15: the client that waits for this mount is gone, or
                // (WR-04) a signal stops the store process: end the session at
                // once; no `.end`.
                if client_gone() || stopping() {
                    stop.stop();
                    crate::unmount::try_soft_unmount(&mountpoint);
                    return;
                }
                answer(mounted_line(&mountpoint));
            };
            (self.serve)(&mut started, &mountpoint, self.n_workers, &stop, &mut ready)
        };
        #[cfg(target_os = "macos")]
        let served = match watch {
            Some((shutdown, h)) => {
                shutdown.stop();
                let seen = h.join().unwrap_or(true);
                match served {
                    Ok(()) if !seen => Err(std::io::Error::other(no_volume_text(&mountpoint, self.backend))),
                    other => other,
                }
            }
            None => served,
        };
        if let Some((watch_stop, h)) = client_watch {
            watch_stop.stop();
            let _ = h.join();
        }
        let (report, busy) = started.stop_with_busy();
        // The lines of the end, in the order of `run_mount`: the notes of the
        // stop, the line of a removed temp ref, and "SliceFS unmounted." when
        // the session was served; then the error.
        let mut lines = take_lines(&kept);
        if let Some(text) = report.temp.as_ref().and_then(|end| temp_end_line(end, json)) {
            lines.push(Line { stream: Stream::Out, text });
        }
        if served.is_ok() {
            lines.push(Line { stream: Stream::Out, text: UNMOUNTED_LINE.to_owned() });
        }
        let error = end_failure(served, end_result(&report, busy));
        // No answer was given (no session was made, or the client is gone):
        // the answer is the error; no `.end`.
        if let Some(r) = take(&responder) {
            lock.release();
            let notes = lines.into_iter().map(|l| l.text).filter(|t| t != UNMOUNTED_LINE).collect();
            let gone = || match host.is_stopping() {
                true => crate::store_host::ending_text(&self.store),
                false => format!("the client of this mount (pid {client_pid}) ended before the mount was made; the store process ended the mount"),
            };
            return r.answer_failed(Err(error.unwrap_or_else(|| gone().into())), notes);
        }
        // WR-05: the client is gone; nobody reads a `.end`. The end goes to
        // the log of the store process.
        if client_left.load(std::sync::atomic::Ordering::SeqCst) {
            let how = error.map_or_else(|| "with its final commit".to_owned(), |e| format!("with an error: {}", e.text()));
            eprintln!("[{}] the client of the mount at {} (pid {client_pid}) ended; the store process unmounted it, {how}", ts(), mountpoint.display());
            lock.release();
            return;
        }
        if let Err(e) = crate::ctl::write_mount_end(&self.app, &self.store, &id, &crate::ctl::MountEnd::new(error, lines)) {
            eprintln!("[{}] WARNING: cannot write the end of the mount at {} into ctl/ ({e})", ts(), mountpoint.display());
        }
        lock.release();
    }
}

/// Serve the root `started` at `mountpoint` until its session ends: the
/// request pool and the retry thread (or the one file of a `--tar` view),
/// then [`serve`]. `ready` runs when the mount is made. The first mount and
/// each joined root of a store process use it.
fn serve_root(started: &mut Started, mountpoint: &Path, n_workers: usize, session_stop: &SessionStop, ready: impl FnOnce()) -> std::io::Result<()> {
    // `--tar`: the session serves the one file of the tar view. Its requests
    // are a lookup, an attribute or a read of the view: no request pool and
    // no retry thread are started.
    match started.tar.take() {
        Some(tar) => serve(tar, mountpoint, &started.config, session_stop, ready),
        None => {
            // The request pool: only for 2 or more workers (1 runs each
            // request on the reader thread). The retry thread for the requests
            // that meet a busy store starts with it, in both cases, and counts
            // its work in the record of the pool (the one record of the
            // mount). A spawn error is a mount error, and goes through the
            // stop steps of the caller.
            let started_threads = (n_workers >= 2)
                .then(|| crate::pool::Pool::with_clock(n_workers, started.fs.clock()))
                .transpose()
                .map_err(|e| std::io::Error::other(format!("cannot start {n_workers} request workers: {e}")))
                .and_then(|pool| {
                    let progress = pool.as_ref().map_or_else(Default::default, crate::pool::Pool::progress);
                    crate::retry::RetryPark::start_for_fs(progress, &started.fs)
                        .map(|park| (pool, park))
                        .map_err(|e| std::io::Error::other(format!("cannot start the request retry thread: {e}")))
                });
            match started_threads {
                Ok((pool, park)) => serve(
                    crate::fuse_callbacks::MountedFs::with_park(Arc::clone(&started.fs), pool, park),
                    mountpoint,
                    &started.config,
                    session_stop,
                    ready,
                ),
                Err(e) => Err(e),
            }
        }
    }
}

/// Mount `fs` at `mountpoint` and serve its requests until the session ends:
/// the kernel ends the FUSE connection (the last reference to the mount is
/// gone), or `stop` is set (#606). Then `destroy()` of `fs` has run. Blocks.
/// `ready` runs after the mount is made (`Session::new` returned) and before
/// the session serves: on Linux the first mount prints its line there (on
/// macOS the unmount watcher prints it when the volume appears), and a
/// joined root answers its client there.
fn serve<FS: fuser::Filesystem>(fs: FS, mountpoint: &Path, config: &Config, stop: &SessionStop, ready: impl FnOnce()) -> std::io::Result<()> {
    let mut session = fuser::Session::new(fs, session_point(mountpoint), config)?;
    ready();
    session.set_stop(stop.clone());
    session.run()
}

/// The mount point that a FUSE session gets: the canonical form of
/// `mountpoint` (Pitfall 1 of Phase 60). FUSE-T drops a volume whose mount
/// point goes through a link (/tmp is a link to /private/tmp) 1-2 s after the
/// mount, because the kernel mount table holds the resolved path. A path that
/// does not resolve stays as it was given (the mount then fails with its own
/// error).
fn session_point(mountpoint: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(mountpoint).unwrap_or_else(|_| mountpoint.to_path_buf())
}

/// A lock-stats build (feature `lock-stats`) prints one `lock_row` line per
/// lock site that was taken during the mount; a normal build prints nothing.
fn print_lock_rows() {
    if !chunk_store::lock_stats::ENABLED {
        return;
    }
    let us = |ns: u64| ns as f64 / 1000.0;
    for st in chunk_store::lock_stats::snapshot().iter().filter(|s| s.count > 0) {
        println!(
            "lock_row site={} count={} wait_p99_us={:.1} wait_max_us={:.1} hold_p99_us={:.1} hold_max_us={:.1}",
            st.label,
            st.count,
            us(st.wait_p99_ns),
            us(st.wait_max_ns),
            us(st.hold_p99_ns),
            us(st.hold_max_ns)
        );
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CollectorService;
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use metadata::wal::WalConfig;
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};
    use tempfile::TempDir;

    const S_IFREG: u32 = 0o100_000;
    const S_IFDIR: u32 = 0o040_000;

    /// The text of a final unit that gave up on a busy store (the busy
    /// record of `SliceFsFilesystem::final_failure`, Plan 71-09).
    fn busy_end_text() -> String {
        format!(
            "the store is busy: it made no progress for 7 s (no pack upload ended); {}; {}",
            crate::filesystem::FINAL_COMMIT_FAILED,
            crate::filesystem::LEASE_STAYS
        )
    }

    /// Owner answer Q2, D-17 (Plan 71-12): the end of a mount whose final
    /// unit gave up on a busy store is an error with the text of
    /// `StopReport::result` and `MetaError::Busy` in its chain (the CLI exits
    /// 75). With no busy kind the same text has no busy type (exit 1). A
    /// report with no failed final commit is Ok, also with the busy kind.
    #[test]
    fn the_end_of_a_mount_whose_final_commit_gave_up_busy_is_a_typed_busy_error() {
        let r = StopReport { temp: None, final_commit_failed: true, failure: Some(busy_end_text()) };
        let text = r.result().expect_err("a failed final commit is an error").to_string();
        let busy = end_result(&r, true).expect_err("a busy end is an error");
        assert!(crate::is_busy_error(&*busy), "the end of a busy give-up has no busy type: {busy:?}");
        assert_eq!(busy.to_string(), text, "the busy end keeps the text of StopReport::result");
        let plain = end_result(&r, false).expect_err("a failed final commit is an error");
        assert!(!crate::is_busy_error(&*plain), "an end with no busy kind must not be busy: {plain:?}");
        assert_eq!(plain.to_string(), text);
        let clean = StopReport { temp: None, final_commit_failed: false, failure: None };
        assert!(end_result(&clean, true).is_ok(), "a clean end is Ok");
        assert!(end_result(&clean, false).is_ok());
    }

    /// Write a valid seeded store in segment format (new format only).
    fn write_seeded_store_segments(store_dir: &TempDir) {
        let app = crate::App::new(crate::Config::default()).unwrap();
        crate::header::create(&app, store_dir.path()).unwrap();
        use metadata::wal::create_wal;
        let branch = crate::host::default_branch().unwrap();
        let (io, log) = crate::open::store_io_on_branch(&app, store_dir.path(), &branch, None, None).unwrap();
        let io = Arc::new(Mutex::new(io));
        let wal = create_wal(WalConfig::PerOp, log).unwrap();
        let mut meta = DictMetadataStore::new(io);
        meta.set_wal(wal);

        let file_meta = InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644);
        let ino = meta.create_inode(&file_meta).unwrap();
        meta.link(1, "hello.txt", ino).unwrap();
        meta.commit().unwrap();
        meta.shutdown_wal().unwrap();
    }

    /// D-03 of Phase 64: the unmount limit of the signal stop comes from the
    /// Config: 5 s by default, else `mount.unmount_limit` in seconds.
    #[test]
    fn the_unmount_limit_comes_from_the_config() {
        assert_eq!(unmount_limit(&crate::Config::default()), Duration::from_secs(5));
        let config = crate::Config::builder().mount_unmount_limit(9u64).build().unwrap();
        assert_eq!(unmount_limit(&config), Duration::from_secs(9));
    }

    /// Plan 69-02 (tracer): `mount.stall_limit` of the config reaches the
    /// file system of a mount through the `App` (the composition root). A
    /// `Patience` on that file system stalls at exactly that limit of the
    /// mount clock, and its stop flag ends it with no move of the clock. A
    /// config with no key gives the default 60 s.
    #[test]
    fn the_stall_limit_of_the_config_reaches_the_file_system() {
        use crate::request::{Patience, Verdict, NO_PART};
        use storage_engine::Clock as _;
        const NS: Duration = Duration::from_nanos(1);
        // A seeded store in a new folder, and a mount of it on `manual`.
        let mount = |config: crate::Config| {
            let manual = storage_engine::ManualClock::new();
            let app = crate::App::builder(config).clock(manual.clone()).build().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let (src, store) = (dir.path().join("src"), dir.path().join("store"));
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("seed.txt"), b"seed").unwrap();
            crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
            let started = start(&app, &store, &StartArgs::default(), None).expect("start");
            (manual, started, dir)
        };
        // The end of a mount: `destroy`, then the stop while the clock moves
        // until no thread of the mount waits on it.
        let end = |manual: &Arc<storage_engine::ManualClock>, s: Started| {
            fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                s.stop();
                let _ = done_tx.send(());
            });
            manual.advance_until(Duration::from_secs(1), Duration::from_secs(60), || manual.next_deadline().is_none());
            // real time: watchdog: the real-time bound of a stop that hangs
            done_rx.recv_timeout(Duration::from_secs(60)).expect("the stop ends after the threads of the mount");
        };

        let limit = Duration::from_secs(7);
        let config = crate::Config::builder().mount_stall_limit(7u64).build().unwrap();
        let (manual, started, _dir) = mount(config);
        assert_eq!(started.fs.stall_limit(), limit, "the configured limit reaches the file system");
        let mut p = Patience::start(started.fs.content(), started.fs.stall_limit(), None);
        manual.advance(limit - NS);
        let before = p.check(NO_PART);
        manual.advance(NS);
        let at = p.check(NO_PART);
        let mut q = Patience::start(started.fs.content(), started.fs.stall_limit(), None);
        let t = manual.now();
        started.fs.stop_flag().stop_own();
        let stopped = q.check(NO_PART);
        let after = manual.now();
        end(&manual, started);
        assert_eq!(before, Verdict::Wait, "no stall before the limit");
        assert_eq!(at, Verdict::Stalled, "the stall at exactly the limit");
        assert_eq!(stopped, Verdict::Stopped, "the stop flag ends the wait");
        assert_eq!(after, t, "the stop needs no move of the clock");

        let (manual, started, _dir) = mount(crate::Config::default());
        let default = started.fs.stall_limit();
        end(&manual, started);
        assert_eq!(default, crate::config::STALL_LIMIT_DEFAULT, "no key: the default");
        assert_eq!(default, Duration::from_secs(60));
    }

    /// WR-01 of the Phase 70 review: a program that embeds SliceFS and sets
    /// a `Tuning::slot_stall` of 0 or above 66 s gets a plain error from the
    /// start of a mount, and the start changes nothing in the store. A seed
    /// with the same `App` works (no request pool, no bound).
    #[test]
    fn a_mount_refuses_a_slot_stall_of_the_program_that_breaks_the_pool_bound() {
        fn listing(dir: &Path) -> Vec<(std::path::PathBuf, u64)> {
            let mut out = Vec::new();
            let mut stack = vec![dir.to_path_buf()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap() {
                    let e = e.unwrap();
                    let meta = e.metadata().unwrap();
                    if meta.is_dir() {
                        stack.push(e.path());
                    } else {
                        out.push((e.path(), meta.len()));
                    }
                }
            }
            out.sort();
            out
        }
        for bad in [Duration::ZERO, Duration::from_secs(300)] {
            let t = storage_engine::Tuning { slot_stall: bad, ..storage_engine::Tuning::default() };
            let app = crate::App::builder(crate::Config::default()).tuning(t).build().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let (src, store) = (dir.path().join("src"), dir.path().join("store"));
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("seed.txt"), b"seed").unwrap();
            if bad.is_zero() {
                // A seed with 0 puts nothing that waits; seed with the default.
                let ok = crate::App::new(crate::Config::default()).unwrap();
                crate::test_flow::create_seed_clone(&ok, &store, &src, "base", None).unwrap();
            } else {
                crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).expect("a seed keeps a large slot_stall");
            }
            let before = listing(&store);
            let Err(e) = start(&app, &store, &StartArgs::default(), None) else {
                panic!("a mount started with a slot_stall of {bad:?}");
            };
            let e = e.to_string();
            assert!(e.contains("Tuning::slot_stall") && e.contains("at most 66 s") && e.contains("pool watchdog"), "{e}");
            assert_eq!(listing(&store), before, "the refused start changed the store");
        }
    }

    /// WR-03 of the Phase 68 review: the end of a `--tar` mount sets the own
    /// stop flag and shuts the file system down, and leaves the process part
    /// clear. The order (flag first) holds by the two lines of the hook.
    #[test]
    fn the_end_of_a_tar_mount_sets_the_own_stop_flag() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);
        let (meta, io, _lock) = load_store(&app, store_dir.path(), WalConfig::NoWal, None).unwrap();
        let fs = Arc::new(SliceFsFilesystem::new(meta, io, Some(store_dir.path().to_path_buf())));
        assert!(!fs.stop_flag().is_set(), "the flag is clear before the end");
        let hook = tar_destroy_hook(Arc::clone(&fs));
        assert!(!fs.is_shut_down());
        hook();
        assert!(fs.stop_flag().is_set(), "the end set the own flag");
        assert!(fs.is_shut_down(), "the end shut the file system down");
        assert!(!fs.stop_flag().for_store().is_set(), "the process part stays clear");
    }

    /// Review WR-05: the settings of a recovery that a tool or the mount
    /// runs take `mount.stall_limit` of the config of the app.
    #[test]
    fn recovery_settings_take_the_stall_limit_of_the_config() {
        let config = crate::Config::builder().mount_stall_limit(7u64).build().unwrap();
        let app = crate::App::builder(config).build().unwrap();
        let dirty = crate::filesystem::DirtyConfig::default();
        let opts = crate::mount_target::RecoverOpts::of_app(&app, &dirty, None, None);
        assert_eq!(opts.stall_limit, Duration::from_secs(7), "the configured limit reaches the recovery settings");
    }

    /// Review WR-05: the file system of a write-log recovery gets the stall
    /// limit of its settings, not the default of `SliceFsFilesystem::new`.
    #[test]
    fn the_recovery_file_system_gets_the_stall_limit_of_its_settings() {
        let dir = tempfile::tempdir().unwrap();
        let store = chunk_store::engine::dir_store(dir.path()).unwrap();
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
        let dirty = crate::filesystem::DirtyConfig::default();
        let app = crate::App::builder(crate::Config::default()).build().unwrap();
        let opts = crate::mount_target::RecoverOpts { stall_limit: Duration::from_secs(7), ..crate::mount_target::RecoverOpts::of_app(&app, &dirty, None, None) };
        let fs = recovery_fs(DictMetadataStore::new(io.clone()), &io, dir.path(), &opts);
        assert_eq!(fs.stall_limit(), Duration::from_secs(7), "the limit of the settings reaches the recovery file system");
    }

    /// A step policy that counts its calls and decides as `After(k)` does.
    #[derive(Debug)]
    struct CountingPolicy {
        calls: std::sync::atomic::AtomicUsize,
        inner: crate::step_policy::After,
    }

    impl crate::step_policy::StepPolicy for CountingPolicy {
        fn decide(&self, dropped: usize) -> crate::step_policy::StepDecision {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.decide(dropped)
        }
    }

    /// Phase 72 (#655), the composition root: `write.step_fallback` of the
    /// config reaches the file system of a mount through the `App`, and an
    /// injected policy wins over the key. A second in-order write of a file,
    /// with `drops` dropped steps armed, shows the policy end to end:
    /// `off` gives EIO at 16 drops; with no key the write falls back after 3
    /// drops; `After(1)` falls back after 1 drop; an injected policy wins.
    #[test]
    fn the_step_fallback_of_the_config_reaches_the_file_system() {
        use crate::config::StepFallback;
        use crate::step_policy::{After, StepPolicy};
        use std::sync::atomic::Ordering;
        const KIB: usize = 1 << 10;
        // What one write did: its result and the counters it moved
        // (`steps_dropped`, `step_fallbacks`, `step_tries`).
        let run = |config: crate::Config, injected: Option<Arc<dyn StepPolicy>>, drops: usize| {
            let manual = storage_engine::ManualClock::new();
            let mut builder = crate::App::builder(config).clock(manual.clone());
            if let Some(p) = injected {
                builder = builder.step_policy(p);
            }
            let app = builder.build().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let (src, store) = (dir.path().join("src"), dir.path().join("store"));
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("seed.txt"), b"seed").unwrap();
            crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
            let started = start(&app, &store, &StartArgs::default(), None).expect("start");
            let fs = Arc::clone(&started.fs);
            let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
            let first = vec![7u8; 16 * KIB];
            fs.test_write(fh, 0, &first).unwrap();
            let before = fs.busy_counters().snapshot();
            fs.test_drop_steps(drops);
            let result = fs.test_write(fh, 16 * KIB as u64, &vec![9u8; 16 * KIB]);
            fs.test_drop_steps(0);
            let after = fs.busy_counters().snapshot();
            fs.test_release(ino, fh).unwrap();
            drop(fs);
            end_mount(&manual, started);
            (result, after.steps_dropped - before.steps_dropped, after.step_fallbacks - before.step_fallbacks, after.step_tries - before.step_tries)
        };
        let key = |f: StepFallback| crate::Config::builder().write_step_fallback(f).build().unwrap();

        // `off`: the old rule, EIO at 16 dropped steps in a row.
        assert_eq!(run(key(StepFallback::Off), None, 16), (Err(5), 16, 0, 1), "off: EIO at 16 drops");
        // No key: the default, a fallback after 3 drops.
        assert_eq!(run(crate::Config::default(), None, 16), (Ok(16 * KIB as u32), 3, 1, 0), "no key: the fallback at 3 drops");
        // One drop is not enough for the default: the retry publishes.
        assert_eq!(run(crate::Config::default(), None, 1), (Ok(16 * KIB as u32), 1, 0, 0), "no key: 1 drop, no fallback");
        // After(1): a fallback after the first drop.
        assert_eq!(run(key(StepFallback::After(1)), None, 1), (Ok(16 * KIB as u32), 1, 1, 0), "After(1): the fallback at 1 drop");
        // An injected policy wins over the key (`off`).
        let fake = Arc::new(CountingPolicy { calls: std::sync::atomic::AtomicUsize::new(0), inner: After(1) });
        let injected: Arc<dyn StepPolicy> = fake.clone();
        assert_eq!(run(key(StepFallback::Off), Some(injected), 1), (Ok(16 * KIB as u32), 1, 1, 0), "the injected policy wins over the key");
        assert!(fake.calls.load(Ordering::SeqCst) >= 1, "the injected policy was asked");
    }

    /// The end of a mount of a test: `destroy`, then the stop while the clock
    /// moves until no thread of the mount waits on it.
    fn end_mount(manual: &Arc<storage_engine::ManualClock>, s: Started) {
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            s.stop();
            let _ = done_tx.send(());
        });
        manual.advance_until(Duration::from_secs(1), Duration::from_secs(60), || manual.next_deadline().is_none());
        // real time: watchdog: the real-time bound of a stop that hangs
        done_rx.recv_timeout(Duration::from_secs(60)).expect("the stop ends after the threads of the mount");
    }

    /// Phase 72 (#655): the settings of a recovery take the step policy of
    /// the app: the one policy object of the `App` (an injected one, or the
    /// policy of `write.step_fallback`).
    #[test]
    fn recovery_settings_take_the_step_policy_of_the_app() {
        use crate::config::StepFallback;
        use crate::step_policy::{After, StepDecision, StepPolicy};
        let dirty = crate::filesystem::DirtyConfig::default();
        // From the key: After(7) locks at 7 drops, not at 3.
        let config = crate::Config::builder().write_step_fallback(StepFallback::After(7)).build().unwrap();
        let app = crate::App::builder(config).build().unwrap();
        let opts = crate::mount_target::RecoverOpts::of_app(&app, &dirty, None, None);
        assert_eq!(opts.step_policy.decide(6), StepDecision::Unlocked);
        assert_eq!(opts.step_policy.decide(7), StepDecision::Locked);
        assert!(Arc::ptr_eq(&opts.step_policy, &HostPlaces::step_policy(&app)), "one policy object for the whole App");
        // Injected: the same object.
        let injected: Arc<dyn StepPolicy> = Arc::new(After(2));
        let app = crate::App::builder(crate::Config::default()).step_policy(Arc::clone(&injected)).build().unwrap();
        let opts = crate::mount_target::RecoverOpts::of_app(&app, &dirty, None, None);
        assert!(Arc::ptr_eq(&opts.step_policy, &injected), "the injected policy reaches the recovery settings");
    }

    /// Phase 72 (#655): the file system of a write-log recovery gets the step
    /// policy of its settings, not the default of `SliceFsFilesystem::new`.
    /// A write with 16 drops armed gives EIO under `Off`; with `After(1)` one
    /// drop makes a fallback.
    #[test]
    fn the_recovery_file_system_gets_the_step_policy_of_its_settings() {
        use crate::step_policy::{After, Off, StepPolicy};
        const KIB: usize = 1 << 10;
        let run = |policy: Arc<dyn StepPolicy>, drops: usize| {
            let dir = tempfile::tempdir().unwrap();
            let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
            let dirty = crate::filesystem::DirtyConfig::default();
            let app = crate::App::builder(crate::Config::default()).build().unwrap();
            let opts = crate::mount_target::RecoverOpts { step_policy: policy, ..crate::mount_target::RecoverOpts::of_app(&app, &dirty, None, None) };
            let fs = recovery_fs(DictMetadataStore::new(io.clone()), &io, dir.path(), &opts);
            let (_ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
            fs.test_write(fh, 0, &vec![7u8; 16 * KIB]).unwrap();
            let before = fs.busy_counters().snapshot();
            fs.test_drop_steps(drops);
            let result = fs.test_write(fh, 16 * KIB as u64, &vec![9u8; 16 * KIB]);
            fs.test_drop_steps(0);
            let after = fs.busy_counters().snapshot();
            (result, after.step_fallbacks - before.step_fallbacks, after.step_tries - before.step_tries)
        };
        assert_eq!(run(Arc::new(Off), 16), (Err(5), 0, 1), "Off: EIO at 16 drops");
        assert_eq!(run(Arc::new(After(1)), 1), (Ok(16 * KIB as u32), 1, 0), "After(1): the fallback at 1 drop");
    }

    /// Phase 72: the step fallback of the store process is 3 by default, else
    /// `write.step_fallback`; `store_options` lists it as `--step-fallback`
    /// (given only when the key is set), in the text form of the flag.
    #[test]
    fn the_step_fallback_comes_from_the_config_and_is_a_whole_store_option() {
        use crate::StepFallback::{After, Off};
        assert_eq!(step_fallback(&crate::Config::default()), After(3));
        let option = |config: crate::Config| {
            let opts = MountOptions { config, ..MountOptions::default() };
            store_options(&opts).into_iter().find(|v| v.name == "--step-fallback").map(|v| (v.value, v.given))
        };
        assert_eq!(option(crate::Config::default()), Some(("3".to_owned(), false)));
        let off = crate::Config::builder().write_step_fallback(Off).build().unwrap();
        assert_eq!(step_fallback(&off), Off);
        assert_eq!(option(off), Some(("off".to_owned(), true)));
        let five = crate::Config::builder().write_step_fallback(After(5)).build().unwrap();
        assert_eq!(option(five), Some(("5".to_owned(), true)));
    }

    /// WR-02 of the Phase 72 review: the store-wide `--step-fallback` is the
    /// policy that the `App` runs. A store process with an injected policy
    /// shows it as such, so a join that gives any value is refused (it would
    /// get the injected policy, not its value), and a join that gives none
    /// is let in. A joining `App` with an injected policy gives that, so a
    /// store process that runs the key refuses it. With no injected policy
    /// the value is the key, as before.
    #[test]
    fn wr02_the_store_wide_step_fallback_is_the_policy_that_the_app_runs() {
        use crate::step_policy::Off;
        let store = Path::new("/the/store");
        let opts = MountOptions::default();
        let plain = crate::App::builder(crate::Config::default()).build().unwrap();
        let injected = crate::App::builder(crate::Config::default()).step_policy(Arc::new(Off)).build().unwrap();
        let value = |app: &crate::App| store_values(app, &opts).into_iter().find(|v| v.name == "--step-fallback").map(|v| (v.value, v.given));
        let opt = |v: &str| crate::ctl::StoreOption { name: "--step-fallback".to_owned(), value: v.to_owned() };
        let (own_plain, own_injected) = (wire(store_values(&plain, &opts), false), wire(store_values(&injected, &opts), false));
        let given_injected = wire(store_values(&injected, &opts), true);
        let seen = (
            value(&plain),
            value(&injected),
            crate::store_host::check_store_options(store, &own_injected, &[opt("off")]).is_err(),
            crate::store_host::check_store_options(store, &own_injected, &[opt("3")]).is_err(),
            crate::store_host::check_store_options(store, &own_injected, &[]).is_ok(),
            crate::store_host::check_store_options(store, &own_plain, &given_injected).is_err(),
        );
        eprintln!("wr02: {seen:?}");
        assert_eq!(seen.0, Some(("3".to_owned(), false)), "no injected policy: the key (default 3)");
        assert_eq!(seen.1, Some((format!("{INJECTED_STEP_POLICY} (Off)"), true)), "an injected policy shows as such, and counts as given");
        let same = crate::App::builder(crate::Config::default()).step_policy(Arc::new(crate::step_policy::After(3))).build().unwrap();
        assert_eq!(value(&same), Some(("3".to_owned(), false)), "an injected policy that is the rule of the key keeps the key");
        assert!(seen.2 && seen.3, "a join that gives a value is refused by a store process with an injected policy");
        assert!(seen.4, "a join that gives no value is let in");
        assert!(seen.5, "a joining App with an injected policy is refused by a store process that runs the key");
    }

    /// STALL-02: the stall limit is 60 s by default, else `mount.stall_limit`.
    #[test]
    fn the_stall_limit_comes_from_the_config() {
        assert_eq!(stall_limit(&crate::Config::default()), Duration::from_secs(60));
        let config = crate::Config::builder().mount_stall_limit(30u64).build().unwrap();
        assert_eq!(stall_limit(&config), Duration::from_secs(30));
    }

    /// The fake end of the FUSE-T server of a stop test: it records each
    /// mount point.
    #[cfg(target_os = "macos")]
    type Ends = Mutex<Vec<std::path::PathBuf>>;

    /// A stop env with the soft programs `soft` (harmless ones: `true`,
    /// `false`; IN-04 of the Phase 64 review), the fake forced unmount
    /// `force` and, on macOS, the fake tables and the recording end of the
    /// server.
    fn test_env<'a>(
        soft: &'a [crate::unmount::Program],
        force: &'a ForceCall<'a>,
        #[cfg(target_os = "macos")] tables: &'a dyn crate::fuset_watch::MountTables,
        #[cfg(target_os = "macos")] end_server: &'a dyn Fn(&Path),
    ) -> StopEnv<'a> {
        StopEnv {
            soft,
            force,
            #[cfg(target_os = "macos")]
            tables,
            #[cfg(target_os = "macos")]
            end_server,
        }
    }

    /// Phase 64: at a signal, a mount point that is not mounted counts as
    /// unmounted when its unmount fails, also when no time is left for an
    /// unmount program; the step after the limit on it returns and ends no
    /// server. The programs are `false` (IN-04 of the review: no real
    /// unmount program runs on the folder of the host).
    #[test]
    fn a_mount_point_that_is_not_mounted_counts_as_gone_at_a_signal() {
        let dir = tempfile::TempDir::new().unwrap();
        let ample = || Duration::from_secs(30);
        let fails: &[crate::unmount::Program] = &[("false", &[])];
        #[cfg(target_os = "macos")]
        let (tables, ends) = (crate::fuset_watch::tests::FakeTables::new(vec![(Some(vec![(b"/".to_vec(), [1, 2])]), Some(vec![[1, 2]]))]), Ends::default());
        #[cfg(target_os = "macos")]
        let end = |mp: &Path| ends.lock().unwrap().push(mp.to_path_buf());
        let env = test_env(
            fails,
            &|_: &Path, _: &crate::store_host::Left<'_>| false,
            #[cfg(target_os = "macos")]
            &tables,
            #[cfg(target_os = "macos")]
            &end,
        );
        let mut memory = StopMemory::default();
        assert!(unmount_or_gone_within(dir.path(), &ample, &mut memory, &env));
        assert!(unmount_or_gone_within(dir.path(), &|| Duration::ZERO, &mut memory, &env));
        #[cfg(target_os = "macos")]
        assert!(force_after_limit(dir.path(), &ample, &mut memory, &env), "a gone mount");
        #[cfg(not(target_os = "macos"))]
        let _ = force_after_limit(dir.path(), &ample, &mut memory, &env);
        #[cfg(target_os = "macos")]
        assert!(ends.lock().unwrap().is_empty(), "no server is ended for a gone mount");
        assert!(dir.path().is_dir(), "the folder stays");
        let works: &[crate::unmount::Program] = &[("true", &[])];
        let env = test_env(
            works,
            &|_: &Path, _: &crate::store_host::Left<'_>| true,
            #[cfg(target_os = "macos")]
            &tables,
            #[cfg(target_os = "macos")]
            &end,
        );
        assert!(unmount_or_gone_within(Path::new("/no/such/mount"), &ample, &mut StopMemory::default(), &env), "an unmount that works");
    }

    /// CR-01 and WR-01 of the Phase 64 review (macOS): the stop reads the id
    /// of the volume before its first unmount. While an unmount hides the
    /// volume from the mount table but the kernel list still has its id, the
    /// mount is busy, not gone, and the step after the limit ends its FUSE-T
    /// server. When the kernel list cannot be read, the mount is busy too.
    /// It is gone only when the kernel list loses the id.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_volume_that_an_unmount_hides_is_busy_at_a_signal() {
        let mp = Path::new("/private/tmp/slicefs-stop-test-b");
        let (id, other) = ([7, 9], [1, 2]);
        let shown = vec![(b"/".to_vec(), other), (mp.as_os_str().as_encoded_bytes().to_vec(), id)];
        let hidden = vec![(b"/".to_vec(), other)];
        let tables = crate::fuset_watch::tests::FakeTables::new(vec![
            (Some(shown), Some(vec![other, id])),
            (Some(hidden.clone()), Some(vec![other, id])),
            (Some(hidden.clone()), None),
            (Some(hidden.clone()), Some(vec![other, id])),
            (Some(hidden.clone()), Some(vec![other, id])),
            (Some(hidden.clone()), None),
            (Some(hidden.clone()), None),
            (Some(hidden), Some(vec![other])),
        ]);
        let ends = Ends::default();
        let end = |mp: &Path| ends.lock().unwrap().push(mp.to_path_buf());
        let fails: &[crate::unmount::Program] = &[("false", &[])];
        let env = test_env(fails, &|_: &Path, _: &crate::store_host::Left<'_>| false, &tables, &end);
        let ample = || Duration::from_secs(30);
        let memory = StopMemories::default();
        assert!(!memory.with(mp, |m| unmount_or_gone_within(mp, &ample, m, &env)), "hidden, its id is listed: busy");
        assert!(!memory.with(mp, |m| unmount_or_gone_within(mp, &ample, m, &env)), "no kernel list: busy");
        assert!(!memory.with(mp, |m| force_after_limit(mp, &ample, m, &env)), "the id stays listed: not gone");
        assert_eq!(*ends.lock().unwrap(), vec![mp.to_path_buf()], "the force step ends the server of the busy volume");
        assert!(!memory.with(mp, |m| force_after_limit(mp, &ample, m, &env)), "no kernel list: not gone");
        assert_eq!(ends.lock().unwrap().len(), 2, "no kernel list: the force step ends the server too");
        assert!(memory.with(mp, |m| unmount_or_gone_within(mp, &ample, m, &env)), "the id is gone from the list: gone");
        // The table read before the first unmount, one read for each check,
        // and two checks in each force step (before and after the end of
        // the server).
        assert_eq!(tables.table_reads.load(std::sync::atomic::Ordering::SeqCst), 8);
    }

    /// A volume of the fake kernel of [`a_busy_volume_is_gone_after_the_force_step`]:
    /// it is mounted until a forced unmount comes when its server has ended.
    #[cfg(target_os = "macos")]
    struct DeadServerVolume {
        mp: std::path::PathBuf,
        mounted: std::sync::atomic::AtomicBool,
        server: std::sync::atomic::AtomicBool,
    }

    #[cfg(target_os = "macos")]
    impl crate::fuset_watch::MountTables for DeadServerVolume {
        fn table(&self) -> Option<crate::fuset_watch::MountTable> {
            let mut t = vec![(b"/".to_vec(), [1, 2])];
            if self.mounted.load(std::sync::atomic::Ordering::SeqCst) {
                t.push((self.mp.as_os_str().as_encoded_bytes().to_vec(), [7, 9]));
            }
            Some(t)
        }
        fn ids(&self) -> Option<Vec<crate::fuset_watch::Fsid>> {
            let mut ids = vec![[1, 2]];
            if self.mounted.load(std::sync::atomic::Ordering::SeqCst) {
                ids.push([7, 9]);
            }
            Some(ids)
        }
    }

    /// #786 (macOS): the forced unmount after the limit did not work in its
    /// time (on CI `diskutil unmount force` was killed at its cap), so the
    /// step ends the FUSE-T server. A volume whose server has ended stays
    /// mounted until something unmounts it: the step forces the unmount
    /// again, and the volume is gone before the process can end.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_busy_volume_is_gone_after_the_force_step() {
        let mp = Path::new("/private/tmp/slicefs-stop-test-786");
        let volume = DeadServerVolume { mp: mp.to_path_buf(), mounted: true.into(), server: true.into() };
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let force = |_: &Path, _: &crate::store_host::Left<'_>| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // A busy volume with a live server: the forced unmount does not
            // end in time. With no server, it works.
            let works = !volume.server.load(std::sync::atomic::Ordering::SeqCst);
            if works {
                volume.mounted.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            works
        };
        let ends = Ends::default();
        let end = |p: &Path| {
            ends.lock().unwrap().push(p.to_path_buf());
            volume.server.store(false, std::sync::atomic::Ordering::SeqCst);
        };
        let fails: &[crate::unmount::Program] = &[("false", &[])];
        let env = test_env(fails, &force, &volume, &end);
        let ample = || Duration::from_secs(30);
        let mut memory = StopMemory::default();
        assert!(!unmount_or_gone_within(mp, &ample, &mut memory, &env), "busy");
        assert!(force_after_limit(mp, &ample, &mut memory, &env), "the volume is gone after the force step");
        assert!(!volume.mounted.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(*ends.lock().unwrap(), vec![mp.to_path_buf()], "its server was ended once");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2, "a forced unmount before and after the end of the server");
    }

    #[test]
    fn dirty_config_check_refuses_a_limit_above_the_budget() {
        let mib = 1 << 20;
        let cfg = DirtyConfig { budget: 8 * mib, limit: 8 * mib, ..DirtyConfig::default() };
        assert_eq!(cfg.check(), Ok(()), "a limit equal to the budget is Ok");
        assert_eq!(DirtyConfig::default().check(), Ok(()));
        let cfg = DirtyConfig { budget: 8 * mib, limit: 16 * mib, ..DirtyConfig::default() };
        let err = cfg.check().expect_err("a limit above the budget is refused");
        assert!(err.contains("16777216") && err.contains("8388608"), "the message has both values: {err}");
        for bad in [
            DirtyConfig { budget: 0, limit: 0, ..DirtyConfig::default() },
            DirtyConfig { limit: 4 * mib - 1, ..DirtyConfig::default() },
            DirtyConfig { idle_secs: 0, ..DirtyConfig::default() },
            DirtyConfig { expire_secs: 0, ..DirtyConfig::default() },
            DirtyConfig { expire_secs: u64::MAX / 1000 + 1, ..DirtyConfig::default() },
        ] {
            assert!(bad.check().is_err(), "{bad:?} is refused");
        }
    }

    /// A limit above the budget stops the mount before the mount point is
    /// made (no mount is tried).
    #[test]
    fn run_mount_refuses_a_dirty_limit_above_the_budget_first() {
        let dir = tempfile::tempdir().unwrap();
        let mnt = dir.path().join("mnt");
        let cfg = DirtyConfig { budget: 8 << 20, limit: 16 << 20, ..DirtyConfig::default() };
        let opts = MountOptions { store: dir.path().join("no-store"), mountpoint: mnt.clone(), start: StartArgs { noatime: true, dirty: cfg, ..StartArgs::default() }, ..MountOptions::default() };
        let r = run_mount(&crate::App::new(crate::Config::default()).unwrap(), &opts);
        let err = r.expect_err("run_mount refuses the dirty values").to_string();
        assert!(!mnt.exists(), "the mount point was not made ({err})");
        assert!(err.contains("16777216") && err.contains("8388608"), "{err}");
    }

    /// `--meta-cache-size` reaches the node cache of the loaded store; the
    /// plain `load_store` keeps the default.
    #[test]
    fn meta_cache_size_sets_the_node_cache_cap() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);
        let cap = |io: &Arc<Mutex<StoreIo>>| io.lock().unwrap().node_cache().stats().cap;
        {
            let (_meta, io, _lock) = load_store_with(&app, store_dir.path(), WalConfig::NoWal, None, 1 << 20).unwrap();
            assert_eq!(cap(&io), 1 << 20);
        }
        let (_meta, io, _lock) = load_store(&app, store_dir.path(), WalConfig::NoWal, None).unwrap();
        assert_eq!(cap(&io), NODE_CACHE_BYTES);
    }

    #[test]
    fn test_load_store_returns_correct_inode_1() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);

        let (meta, _io, _lock) = load_store(&app, store_dir.path(), WalConfig::NoWal, None).expect("load_store failed");

        // Inode 1 must exist and be a directory (root)
        let root_meta = meta.get_inode(1).expect("root inode missing");
        let kind = root_meta.mode & 0o170_000;
        assert_eq!(kind, S_IFDIR, "inode 1 should be a directory");
    }

    #[test]
    fn test_load_store_finds_seeded_file() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);

        let (meta, _io, _lock) = load_store(&app, store_dir.path(), WalConfig::NoWal, None).expect("load_store failed");

        // hello.txt was seeded
        let ino = meta.lookup(1, "hello.txt").expect("hello.txt not found");
        assert!(ino > 1, "file inode should be > 1");
    }

    #[test]
    fn test_load_store_rejects_missing_store() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        // No store at all: it should fail.
        let result = load_store(&app, store_dir.path(), WalConfig::NoWal, None);
        assert!(result.is_err(), "should fail with missing store");
        let msg = result.err().unwrap().to_string();
        assert!(
            msg.contains("store not found"),
            "error should say that the store is not found, got: {}",
            msg
        );
    }

    #[test]
    fn test_load_store_from_segment_format() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);

        let (meta, _io, _lock) = load_store(&app, store_dir.path(), WalConfig::NoWal, None)
            .expect("load_store from segments failed");

        // hello.txt was seeded
        let ino = meta.lookup(1, "hello.txt").expect("hello.txt not found in segment store");
        assert!(ino > 1, "file inode should be > 1");
    }

    // ── build_mount_options ───────────────────────────────────────────────────

    // Helper: call build_mount_options with a platform-appropriate backend argument.
    #[cfg(target_os = "macos")]
    fn bmo(noatime: bool, allow_other: bool) -> Config {
        build_mount_options(noatime, allow_other, None)
    }
    #[cfg(not(target_os = "macos"))]
    fn bmo(noatime: bool, allow_other: bool) -> Config {
        build_mount_options(noatime, allow_other, None)
    }

    #[test]
    fn test_build_mount_options_with_noatime() {
        let config = bmo(true, false);
        assert!(
            !config.mount_options.contains(&MountOption::RO),
            "RO must NOT be present (mount is read-write)"
        );
        assert!(
            config.mount_options.contains(&MountOption::NoAtime),
            "NoAtime must be present when noatime=true"
        );
        assert!(
            config.mount_options.contains(&MountOption::DefaultPermissions),
            "DefaultPermissions must always be present"
        );
    }

    #[test]
    fn test_build_mount_options_without_noatime() {
        let config = bmo(false, false);
        assert!(
            !config.mount_options.contains(&MountOption::RO),
            "RO must NOT be present (mount is read-write)"
        );
        assert!(
            !config.mount_options.contains(&MountOption::NoAtime),
            "NoAtime must NOT be present when noatime=false"
        );
        assert!(
            config.mount_options.contains(&MountOption::DefaultPermissions),
            "DefaultPermissions must always be present"
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn test_build_mount_options_no_direct_io() {
        // direct_io must NOT be present — it breaks FUSE-T's go-nfsv4 write path.
        let config = bmo(false, false);
        assert!(
            !config.mount_options.contains(&MountOption::CUSTOM("direct_io".to_string())),
            "CUSTOM(direct_io) must NOT be present — breaks FUSE-T write forwarding"
        );
    }

    #[test]
    fn test_build_mount_options_allow_other() {
        let config = bmo(false, true);
        assert!(
            matches!(config.acl, SessionACL::All),
            "SessionACL must be All when allow_other=true"
        );
    }

    #[test]
    fn test_build_mount_options_no_allow_other() {
        let config = bmo(false, false);
        assert!(
            matches!(config.acl, SessionACL::Owner),
            "SessionACL must be Owner when allow_other=false"
        );
    }

    /// Verify CUSTOM("backend=fskit") is injected when backend=Some(Fskit).
    #[test]
    #[cfg(target_os = "macos")]
    fn test_build_mount_options_passes_backend_on_macos() {
        use crate::fuset_backend::FuseTBackend;
        let config = build_mount_options(false, false, Some(&FuseTBackend::Fskit));
        let customs: Vec<_> = config.mount_options.iter().filter_map(|opt| match opt {
            MountOption::CUSTOM(s) => Some(s.as_str()),
            _ => None,
        }).collect();
        assert_eq!(customs, vec!["backend=fskit"], "backend must reach FUSE-T as backend=<name>");
        let none = build_mount_options(false, false, None);
        assert!(!none.mount_options.iter().any(|o| matches!(o, MountOption::CUSTOM(_))));
    }

    /// The backend goes to FUSE-T as one custom option, and nothing else.
    #[cfg(target_os = "macos")]
    #[test]
    fn test_build_mount_options_backend_only_custom_option() {
        use crate::fuset_backend::FuseTBackend;
        let customs = |b| -> Vec<String> {
            build_mount_options(false, false, Some(b)).mount_options.iter().filter_map(|o| match o {
                MountOption::CUSTOM(s) => Some(s.clone()),
                _ => None,
            }).collect()
        };
        assert_eq!(customs(&FuseTBackend::Fskit), vec!["backend=fskit"]);
    }

    // ── WAL config ────────────────────────────────────────────────────────────

    #[test]
    fn test_parse_wal_config_defaults_to_per_op() {
        assert!(matches!(parse_wal_config(None), WalConfig::PerOp));
        assert!(matches!(parse_wal_config(Some("per-op")), WalConfig::PerOp));
    }

    #[test]
    fn test_parse_wal_config_flush_on_fsync() {
        assert!(matches!(parse_wal_config(Some("flush-on-fsync")), WalConfig::FlushOnFsync));
    }

    #[test]
    fn test_parse_wal_config_no_wal() {
        assert!(matches!(parse_wal_config(Some("no-wal")), WalConfig::NoWal));
    }

    #[test]
    fn test_parse_wal_config_periodic() {
        assert!(matches!(parse_wal_config(Some("periodic")), WalConfig::Periodic { .. }));
    }

    // ── parse_wal_config unknown strategy fallback ────────────────────────────

    #[test]
    fn test_parse_wal_config_unknown_defaults_to_per_op() {
        // Unknown strategy strings should fall through to PerOp default.
        assert!(matches!(parse_wal_config(Some("invalid-strategy")), WalConfig::PerOp));
        assert!(matches!(parse_wal_config(Some("FLUSH-ON-FSYNC")), WalConfig::PerOp));
        assert!(matches!(parse_wal_config(Some("")), WalConfig::PerOp));
    }

    // ── build_mount_options additional combinations ───────────────────────────

    #[test]
    fn test_build_mount_options_noatime_and_allow_other() {
        #[cfg(target_os = "macos")]
        let config = build_mount_options(true, true, None);
        #[cfg(not(target_os = "macos"))]
        let config = build_mount_options(true, true, None);
        assert!(config.mount_options.contains(&MountOption::NoAtime));
        assert!(matches!(config.acl, SessionACL::All));
    }

    #[test]
    fn test_build_mount_options_always_has_fsname() {
        #[cfg(target_os = "macos")]
        let config = build_mount_options(false, false, None);
        #[cfg(not(target_os = "macos"))]
        let config = build_mount_options(false, false, None);
        let has_fsname = config.mount_options.iter().any(|opt| {
            matches!(opt, MountOption::FSName(s) if s == "slicefs")
        });
        assert!(has_fsname, "FSName(slicefs) must always be present");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn test_build_mount_options_no_noappledouble_on_macos() {
        // FUSE-T 1.2.0 rejects unknown CUSTOM options. noappledouble is handled
        // internally by go-nfsv4's --namedattr flag.
        let config = build_mount_options(false, false, None);
        let has_custom = config.mount_options.iter().any(|opt| {
            matches!(opt, MountOption::CUSTOM(_))
        });
        assert!(!has_custom, "No CUSTOM options on macOS — FUSE-T rejects them");
    }

    // ── Read-only mount of a ro_compat store (tracer) ─────────────────────────

    use crate::handlers::{self, DataResult, EmptyResult, EntryResult, OpenResult, ReaddirResult};
    use std::collections::BTreeMap;

    /// The test-only ro_compat flag line.
    const RO_FLAG_LINE: &str = "ro_compat test-ro-feature r-test\n";

    /// The store tree: each directory as `<rel>/`, each file as its relative
    /// name with `"<len> <blake3 hex>"`. Files are read in 64 KiB pieces.
    fn tree(root: &Path) -> BTreeMap<String, String> {
        use std::io::Read;
        let mut out = BTreeMap::new();
        let mut todo = vec![root.to_path_buf()];
        let mut buf = vec![0u8; 64 << 10];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                let rel = p.strip_prefix(root).unwrap().display().to_string();
                let m = std::fs::symlink_metadata(&p).unwrap();
                if m.is_dir() {
                    out.insert(format!("{rel}/"), String::new());
                    todo.push(p);
                    continue;
                }
                let mut f = std::fs::File::open(&p).unwrap();
                let mut h = blake3::Hasher::new();
                loop {
                    let n = f.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                }
                out.insert(rel, format!("{} {}", m.len(), h.finalize().to_hex()));
            }
        }
        out
    }

    /// One line per change from `a` to `b`: `+ <name>`, `- <name>` or `~ <name>`.
    fn diff(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>) -> String {
        let mut out = String::new();
        for (k, v) in b {
            match a.get(k) {
                None => out.push_str(&format!("+ {k}\n")),
                Some(old) if old != v => out.push_str(&format!("~ {k}\n")),
                Some(_) => {}
            }
        }
        for k in a.keys().filter(|k| !b.contains_key(*k)) {
            out.push_str(&format!("- {k}\n"));
        }
        out
    }

    /// The source files of the fixture: two small files, one in a subdirectory.
    fn source_files() -> Vec<(String, Vec<u8>)> {
        vec![
            ("a.txt".to_string(), (0..3000u32).map(|i| (i % 251) as u8).collect()),
            ("sub/b.bin".to_string(), (0..5000u32).map(|i| (i * 7 % 253) as u8).collect()),
        ]
    }

    /// A small seeded store at `<dir>/store`. Its header has the test-only
    /// ro_compat flag line: a test opens it with the default services (the
    /// flag is unknown), or with [`knowing`] for a normal store (a SliceFS
    /// that knows the flag). Then `gc-tmp/bait` (one byte), as bait for the
    /// cleanup of a writable open.
    fn ro_fixture() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        for (name, data) in source_files() {
            let p = src.join(&name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, data).unwrap();
        }
        let store = dir.path().join("store");
        // The header is made once, with the test flag. A store "without" the
        // flag is a store for which this build knows the flag. The seed and
        // the clone write, so they run on the services of [`knowing`].
        crate::test_flow::create_seed_clone_full(&knowing(), &store, &src, "base", None, None, None, &[RO_FLAG_LINE.trim_end().to_string()]).unwrap();
        std::fs::create_dir_all(store.join("gc-tmp")).unwrap();
        std::fs::write(store.join("gc-tmp").join("bait"), b"x").unwrap();
        dir
    }

    /// The services of a SliceFS that knows the test-only flag (a header is a
    /// create-once tag: the test gives the store to another `App` in place of
    /// a change of the header).
    fn knowing() -> crate::App {
        crate::App::builder(crate::Config::default()).known_flag("test-ro-feature").build().unwrap()
    }

    /// [`start`] on the services of [`knowing`]: the flag does not count.
    fn start_known(store: &Path, args: &StartArgs) -> Result<Started, Box<dyn std::error::Error>> {
        start(&knowing(), store, args, None)
    }

    /// PD-05: the FUSE options of a mount as words. FSName and a CUSTOM
    /// `k=v` keep their values when they are tokens; another value gives
    /// `custom`; the ACL adds `allow_other` or `allow_root`.
    #[test]
    fn the_fuse_options_of_a_record_are_words() {
        let mut cfg = Config::default();
        cfg.mount_options = vec![
            MountOption::FSName("slicefs".to_owned()),
            MountOption::CUSTOM("backend=fskit".to_owned()),
            MountOption::CUSTOM("a value with spaces".to_owned()),
            MountOption::Subtype("x/y".to_owned()),
        ];
        cfg.acl = SessionACL::All;
        assert_eq!(fuse_option_words(&cfg), ["fsname=slicefs", "backend=fskit", "custom", "custom", "allow_other"]);
        cfg.mount_options.clear();
        cfg.acl = SessionACL::RootAndOwner;
        assert_eq!(fuse_option_words(&cfg), ["allow_root"]);
        let all = [
            (MountOption::AutoUnmount, "auto_unmount"),
            (MountOption::DefaultPermissions, "default_permissions"),
            (MountOption::Dev, "dev"),
            (MountOption::NoDev, "nodev"),
            (MountOption::Suid, "suid"),
            (MountOption::NoSuid, "nosuid"),
            (MountOption::RO, "ro"),
            (MountOption::RW, "rw"),
            (MountOption::Exec, "exec"),
            (MountOption::NoExec, "noexec"),
            (MountOption::Atime, "atime"),
            (MountOption::NoAtime, "noatime"),
            (MountOption::DirSync, "dirsync"),
            (MountOption::Sync, "sync"),
            (MountOption::Async, "async"),
        ];
        for (o, w) in all {
            assert_eq!(option_word(&o), w);
        }
    }

    /// PD-05: the record takes the setup values of the mount and never a
    /// name: the branch and the journal folder as given or not.
    #[test]
    fn the_record_has_the_setup_values_and_no_names() {
        use crate::ctl::{AccessWord, BranchFrom, LocalDirFrom, PoolsWord, RefKindWord, WalWord};
        let args = StartArgs {
            allow_other: true,
            wal_strategy: Some("no-wal".to_owned()),
            commit_interval_secs: 7,
            gc_interval_secs: 9,
            zstd_level: 5,
            meta_cache_size: Some(1 << 20),
            branch: Some("branch-canary-Z1".to_owned()),
            local_dir: Some(std::path::PathBuf::from("/tmp/localdir-canary")),
            pools: Some(false),
            temp: true,
            ..StartArgs::default()
        };
        let rec = mount_record(&args, false, RefKindWord::Temp, crate::ctl::RoleWord::Joined, &build_mount_options(false, true, None));
        assert_eq!((rec.access, rec.ref_kind, rec.wal_strategy), (AccessWord::ReadOnly, RefKindWord::Temp, WalWord::NoWal));
        assert_eq!((rec.branch, rec.local_dir, rec.pools), (BranchFrom::Given, LocalDirFrom::Given, PoolsWord::Off));
        assert_eq!((rec.commit_interval_secs, rec.gc_interval_secs, rec.zstd_level, rec.meta_cache_bytes), (7, 9, 5, 1 << 20));
        assert!(rec.allow_other && rec.temp && !rec.tar);
        let text = String::from_utf8(serde_json::to_vec(&rec).unwrap()).unwrap();
        assert!(!text.contains("canary") && !text.contains('/'), "{text}");
        let rec = mount_record(&StartArgs { wal_strategy: Some("periodic".to_owned()), pools: Some(true), ..StartArgs::default() }, true, RefKindWord::Branch, crate::ctl::RoleWord::First, &Config::default());
        assert_eq!((rec.wal_strategy, rec.pools, rec.branch, rec.local_dir), (WalWord::Periodic, PoolsWord::On, BranchFrom::Host, LocalDirFrom::Default));
        assert_eq!(mount_record(&StartArgs { wal_strategy: Some("flush-on-fsync".to_owned()), ..StartArgs::default() }, true, RefKindWord::Pin, crate::ctl::RoleWord::First, &Config::default()).wal_strategy, WalWord::FlushOnFsync);
    }

    /// The start values of these tests: the commit timer with a short
    /// interval, so a mount that starts it does so.
    fn ro_args() -> StartArgs {
        StartArgs { commit_interval_secs: 1, ..Default::default() }
    }

    /// The test-only flag as the access of a ro_compat store.
    fn ro_access() -> header::Access {
        header::Access::ReadOnly(header::Flag {
            class: header::Class::RoCompat,
            name: "test-ro-feature".to_string(),
            release: "r-test".to_string(),
        })
    }

    /// Read one file through the handlers: lookup, open (read-only), read to
    /// the end, release.
    fn read_file(fs: &SliceFsFilesystem, parent: u64, name: &str) -> Vec<u8> {
        let EntryResult::Ok(ino, _) = handlers::handle_lookup(fs, parent, name) else { panic!("lookup {name}") };
        let OpenResult::Ok(fh, _) = handlers::handle_open(fs, ino, libc::O_RDONLY) else { panic!("open {name}") };
        let mut data = Vec::new();
        loop {
            let DataResult::Ok(piece) = handlers::handle_read(fs, ino, data.len() as u64, 64 << 10) else {
                panic!("read {name}")
            };
            if piece.is_empty() {
                break;
            }
            data.extend_from_slice(&piece);
        }
        assert!(matches!(handlers::handle_release(fs, ino, fh), EmptyResult::Ok), "release {name}");
        data
    }

    /// Read every file below directory `ino` through the handlers (readdir
    /// of each directory).
    fn read_all(fs: &SliceFsFilesystem, ino: u64, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
        let ReaddirResult::Ok(entries) = handlers::handle_readdir(fs, ino, 0) else { panic!("readdir {prefix}") };
        for (child, kind, name) in entries {
            if name == "." || name == ".." {
                continue;
            }
            let rel = format!("{prefix}{name}");
            if kind == fuser::FileType::Directory {
                read_all(fs, child, &format!("{rel}/"), out);
            } else {
                out.push((rel, read_file(fs, ino, &name)));
            }
        }
    }

    /// FMT-02 tracer: a store with an unknown ro_compat flag goes through
    /// the real mount setup, reads of every file, `destroy` and `stop`. During
    /// the mount the tree has only the hold lease of the reader (its record in
    /// the store, and its lock file in the local folder) as new entries, and
    /// no entry changed; after `stop` the tree is the same as before (names,
    /// sizes, content hashes): lease records only, never data (#356). The tree
    /// is taken after the setup and reads too, so a write that `stop` undoes
    /// is seen.
    #[test]
    fn ro_compat_mount_writes_only_its_hold_lease() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let t0 = tree(&store);
        let s = start(&app, &store, &ro_args(), None).expect("start");
        assert_eq!(s.access, ro_access(), "the access is read-only, by the test flag");
        assert!(s.config.mount_options.contains(&MountOption::RO), "the mount options have RO");
        // Record now, assert after the tree checks.
        let threads = [s.flusher_fs.is_some(), s.commit_timer.is_some()];
        let lock = s.host.is_some();
        let mut got = Vec::new();
        read_all(&s.fs, 1, "", &mut got);
        got.sort();
        assert!(got == source_files(), "the files read through the handlers equal the source");
        // A change that reaches the daemon (a backend may not honour `RO`) gets EROFS.
        assert!(
            matches!(
                crate::handlers::handle_create(&s.fs, 1, "new.txt", 0o644, 0, 0, 0, libc::O_WRONLY),
                crate::handlers::CreateResult::Error(e) if e == libc::EROFS
            ),
            "create on a ro_compat mount gives EROFS"
        );
        assert!(
            matches!(
                crate::handlers::handle_mkdir(&s.fs, 1, "newdir", 0o755, 0, 0, 0),
                crate::handlers::EntryResult::Error(e) if e == libc::EROFS
            ),
            "mkdir on a ro_compat mount gives EROFS"
        );
        let t1 = tree(&store);
        let renew = s.renew.is_some();
        // No entry went away or changed. The new entries are the hold lease
        // record and its lock file, with the same lease id (random: pinned by
        // the folder and the name form).
        let changed: Vec<&String> = t0.iter().filter(|(k, v)| t1.get(*k) != Some(*v)).map(|(k, _)| k).collect();
        assert!(changed.is_empty(), "the mount changed or removed entries of the store tree: {changed:?}\n{}", diff(&t0, &t1));
        let added: Vec<&String> = t1.keys().filter(|k| !t0.contains_key(*k)).collect();
        let ids: Vec<&str> = added.iter().filter_map(|k| k.strip_prefix("lease/")).collect();
        let locks: Vec<&str> = added.iter().filter_map(|k| k.strip_prefix("local/lease+")?.strip_suffix(".lock")).collect();
        assert!(ids.len() == 1 && locks == ids && added.len() == 2, "only the hold lease and its lock file are new:\n{}", diff(&t0, &t1));
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
        let t2 = tree(&store);
        assert!(t2 == t0, "destroy and stop changed the store tree:\n{}", diff(&t0, &t2));
        assert_eq!(threads, [false; 2], "no thread started (flusher, commit timer)");
        assert!(renew, "the renew thread keeps the hold alive");
        assert!(!lock, "no mounted lock held");
        assert!(!store.join("ctl").exists(), "no ctl/ and no request thread (F7)");
    }

    /// #356: a collector of another host does not see the host-local store
    /// lock of a read-only mount. Only the hold lease of the mount keeps its
    /// commit alive. The second host is a second `App` with its own local
    /// folder and other host ids: it writes a new head on the same branch (the
    /// old head is dead), and its collector runs with no grace and deletes
    /// every pack that has a dead byte. The mount must still read every file.
    #[test]
    fn a_ro_compat_mount_keeps_its_commit_against_a_collector_of_another_host() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let s = start(&app, &store, &ro_args(), None).expect("start");
        assert_eq!(s.access, ro_access(), "the access is read-only, by the test flag");

        let other_local = dir.path().join("host2-local");
        let config = crate::Config::builder().branch(crate::host::default_branch().unwrap()).local_dir(other_local).build().unwrap();
        let host2 = crate::App::builder(config)
            .known_flag("test-ro-feature")
            .host_ids(storage_engine::HostIds::new(Some([0x51; 16]), Some([0x52; 16])))
            .build()
            .unwrap();
        // Host 2 makes a new head that has none of the old files.
        let w = start(&host2, &store, &ro_args(), None).expect("the second host mounts the branch for writing");
        assert_eq!(w.access, header::Access::ReadWrite);
        let EntryResult::Ok(sub, _) = handlers::handle_lookup(&w.fs, 1, "sub") else { panic!("lookup sub") };
        assert!(matches!(handlers::handle_unlink(&w.fs, sub, "b.bin"), EmptyResult::Ok));
        assert!(matches!(handlers::handle_unlink(&w.fs, 1, "a.txt"), EmptyResult::Ok));
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&w.fs), None));
        w.stop();

        // The collector of host 2: no lease proof of the lock files of host 1,
        // no grace, and a pack with one dead byte is condemned. It does not
        // wait for the hold of the mount and does not end it.
        let collector = crate::open::collector_store(&host2, &store).unwrap();
        let opts = storage_engine::CollectOptions { grace: Duration::ZERO, dead_one_of: u64::MAX, ..storage_engine::CollectOptions::default() };
        let done = crate::collector::run_collect(&collector, &opts).unwrap();
        assert_eq!(done.packs, 0, "the hold keeps the packs of the commit of the mount: {done:?}");

        let mut got = Vec::new();
        read_all(&s.fs, 1, "", &mut got);
        got.sort();
        assert!(got == source_files(), "the mount reads every file of its commit after the collector of another host ran");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
    }

    /// A store that this release can only read does not follow (a follow mount
    /// is a separate feature, with a hold for each live view): a poll interval
    /// that is not zero is refused, with nothing changed; `--follow-interval 0` and no value mount as before.
    #[test]
    fn a_ro_compat_store_does_not_follow() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let t0 = tree(&store);
        let args = StartArgs { read_only: true, follow_interval_secs: Some(5), ..ro_args() };
        let err = match start(&app, &store, &args, None) {
            Ok(s) => {
                s.stop();
                panic!("must be refused");
            }
            Err(e) => e.to_string(),
        };
        assert!(err.contains("--follow-interval needs a store that this release can write"), "{err}");
        assert!(tree(&store) == t0, "a refused mount changes nothing");
        for secs in [Some(0), None] {
            let s = start(&app, &store, &StartArgs { read_only: true, follow_interval_secs: secs, ..ro_args() }, None).expect("start");
            assert!(s.follower().is_none() && s.fs.following().is_none());
            s.stop();
        }
    }

    /// The head and the registry of the branch of this host, read as a
    /// read-only mount reads them.
    fn branch_state(store: &Path) -> BranchState {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let branch = crate::host::default_branch().unwrap();
        let (io, commit) = crate::open::store_io_read_branch(&app, store, &branch).unwrap();
        read_branch_state(io.store(), commit.as_ref(), None).unwrap()
    }

    /// The requests that the journal of the branch of this host holds above its
    /// last commit (the journal is not open).
    fn journal_requests(store: &Path) -> usize {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let branch = crate::host::default_branch().unwrap();
        let (_io, commit) = crate::open::store_io_read_branch(&app, store, &branch).unwrap();
        let from = commit.and_then(|c| c.cover).map_or(0, |(_, lsn)| lsn);
        let dir = storage_engine::DirHome::new(&crate::content::default_local_dir(store)).journal_path(&branch).unwrap();
        let mut n = 0;
        storage_engine::read_records(&dir, from, &mut |rec| {
            if matches!(metadata::wal::decode_record(rec), Ok(metadata::wal::Record::Op(_))) {
                n += 1;
            }
            Ok(())
        })
        .unwrap();
        n
    }

    /// WR-02: a read-only mount holds a shared lock on the store directory
    /// while it runs. A SliceFS that knows the flag (here: the header with
    /// no flag line) sees it: offline gc, seed and rehash
    /// refuse, and stats shows the store as mounted. After `stop`, gc
    /// runs.
    #[test]
    fn offline_commands_see_a_ro_compat_mount() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let s = start(&app, &store, &ro_args(), None).expect("start");
        // A SliceFS that knows the flag: it decides the offline commands.
        let known = knowing();
        let results = [
            ("gc", crate::gc::gc_report(&known, &store, &crate::gc::GcOptions::default()).map(drop).map_err(|e| e.to_string())),
        ];
        for (name, r) in results {
            let err = r.err().unwrap_or_else(|| panic!("{name} is refused while a read-only mount runs"));
            assert!(err.contains("is in use"), "{name}: {err}");
        }
        assert!(crate::stats::store_stats(&crate::App::new(crate::Config::default()).unwrap(), &store).unwrap().mounted, "stats shows the read-only mount");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
        assert!(!crate::stats::store_stats(&crate::App::new(crate::Config::default()).unwrap(), &store).unwrap().mounted, "not mounted after stop");
        crate::gc::gc_report(&known, &store, &crate::gc::GcOptions::default()).expect("gc runs after the unmount");
    }

    /// A writable mount is fenced by the lease of its branch, not by a lock of
    /// the store: a second mount of the same branch is `BranchBusy`; a second
    /// mount of another branch on this machine is refused by `mounted.lock`
    /// (host-local) and leaves the first mount alone; that lock is held
    /// until the end of `stop`. After `stop`, the branch has no writer.
    #[test]
    fn a_writable_mount_is_fenced_by_its_lease_and_holds_its_mounted_lock_until_stop() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let host = crate::host::default_branch().unwrap();
        let s = start_known(&store, &ro_args()).expect("start");
        assert_eq!(s.access, header::Access::ReadWrite);
        let writer = |store: &Path| crate::open::ref_map(&app, store).unwrap().list(&[metadata::names::RefKind::Branch]).unwrap().iter().find_map(|i| (i.engine_name == host).then(|| crate::open::ref_map(&app, store).unwrap().writer(i)).flatten());
        assert!(writer(&store).is_some(), "the lease names the writer of the branch");
        let err = start_known(&store, &ro_args()).err().expect("a second mount of the branch is refused").to_string();
        assert_eq!(err, crate::lease::busy_text(&host), "{err}");
        // Phase 60 (Pitfall 7): another branch joins the store process of the
        // mount and is accepted.
        let other = StartArgs { branch: Some("other".into()), ..ro_args() };
        let joined = start_in(&knowing(), &store, &other, None, HostRole::Joined(s.host().expect("a host")), &print_sink()).expect("another branch through the host is accepted");
        // A bare start of a third branch beside the store process gets the
        // F11 text, and the refusal leaves the requests of the live server
        // alone.
        let request = store.join("ctl").join("probe.req");
        std::fs::write(&request, b"x").unwrap();
        let third = StartArgs { branch: Some("third".into()), ..ro_args() };
        let err = start_known(&store, &third).err().expect("a bare start beside the store process is refused").to_string();
        assert_eq!(err, format!("{}/ctl/mounted.lock is held by another process: another mount of this store runs on this machine", store.display()));
        assert!(request.exists(), "the refused mount did not clean ctl/");
        std::fs::remove_file(&request).unwrap();
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&joined.fs), None));
        joined.stop();
        assert!(crate::ctl::mount_live(&knowing(), &store), "the mounted lock is held while the first root runs");
        // A seed beside the mount makes a new root (a tag, OBJ-04 of plan
        // 49-07): it takes no branch, so the lease of the mount stays. The
        // fixture has the tag `base`; the seed adds the tag `beside`.
        let tags = || crate::open::ref_map(&app, &store).unwrap().list(&[metadata::names::RefKind::Tag]).unwrap().into_iter().map(|t| t.engine_name).collect::<Vec<_>>();
        let before = tags();
        let beside = crate::seed::SeedOptions { name: "beside".into(), ..crate::seed::SeedOptions::default() };
        crate::seed::run_seed_opts(&knowing(), &store, &dir.path().join("src"), &beside).expect("a seed beside a mount makes a tag");
        let after = tags();
        assert_eq!(after.len(), before.len() + 1, "one new tag: {before:?} -> {after:?}");
        assert!(after.iter().any(|t| t == "beside") && !before.iter().any(|t| t == "beside"), "the new tag is `beside`: {after:?}");
        assert!(writer(&store).is_some(), "the mount keeps the lease of its branch");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        assert!(crate::ctl::mount_live(&knowing(), &store), "the mounted lock is held after destroy, until stop");
        s.stop();
        assert!(!crate::ctl::mount_live(&knowing(), &store), "the mounted lock is free after stop");
        assert!(writer(&store).is_none(), "the branch has no writer after stop");
    }

    /// A writable mount with `--gc-interval 1` runs the engine collector in a
    /// thread. The collector keeps its state in the engine, so the mount writes
    /// no `gc.*` file, in the store or in `ctl/` (the files of the old online
    /// collector). The mount runs on a manual clock. The first round meets a
    /// reader lock of the test and says that it skips: so the rounds run on
    /// that clock. The next round, with no reader, runs the collector.
    #[test]
    fn a_mount_with_a_gc_interval_writes_no_gc_file() {
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let sink_lines = Arc::clone(&lines);
        let lease = crate::lease::LeaseSetup { sink: Arc::new(move |l: &str| sink_lines.lock().unwrap().push(l.to_string())), ..Default::default() };
        let args = StartArgs { gc_interval_secs: 1, lease, ..ro_args() };
        let manual = storage_engine::ManualClock::new();
        let app = crate::App::builder(crate::Config::default()).known_flag("test-ro-feature").clock(manual.clone()).build().unwrap();
        let s = start(&app, &store, &args, None).expect("start");
        assert_eq!(s.access, header::Access::ReadWrite);
        let reader = header::lock_read_mount(&app, &store).expect("the test takes the reader lock");
        manual.advance(Duration::from_millis(1200));
        let skipped = lines.lock().unwrap().iter().any(|l| l.starts_with("gc: this round is skipped"));
        assert!(skipped, "the first round ran on the clock of the mount: {:?}", lines.lock().unwrap());
        drop(reader);
        // The second round starts at 2 s; it waits on the clock in its round.
        manual.advance(Duration::from_secs(1));
        let names = |p: &Path| -> Vec<String> {
            std::fs::read_dir(p).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
        };
        for name in ["gc.request", "gc.running", "gc.result", "gc.active"] {
            assert!(!store.join(name).exists(), "{name} in the store");
            assert!(!names(&store.join("ctl")).iter().any(|n| n == name), "{name} in ctl/");
        }
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        // The collector sees the stop after its sleep on the clock in the
        // round: the clock moves until no thread of the mount waits on it.
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            s.stop();
            let _ = done_tx.send(());
        });
        manual.advance_until(Duration::from_secs(1), Duration::from_secs(60), || manual.next_deadline().is_none());
        // real time: watchdog: the real-time bound of a stop that hangs
        done_rx.recv_timeout(Duration::from_secs(60)).expect("the stop ends after the threads of the mount");
    }

    /// A stop with nothing to write does not wait for a tick of a thread
    /// (the commit timer waits 10 s and the lease renew 15 s on the clock):
    /// the stop wakes the threads at once. The mount runs on a manual clock
    /// that nobody moves, so only the stop can end the waits.
    #[test]
    fn a_stop_does_not_wait_for_a_thread_tick() {
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let args = StartArgs { commit_interval_secs: 10, ..Default::default() };
        let manual = storage_engine::ManualClock::new();
        let app = crate::App::builder(crate::Config::default()).known_flag("test-ro-feature").clock(manual.clone()).build().unwrap();
        let s = start(&app, &store, &args, None).expect("start");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        // The threads are in their waits: the least deadline is the look of
        // the lease renew thread at `gc/state` after one poll (2 s; #741), then
        // the tick of the commit timer at 10 s and the renewal at 15 s.
        let hang_guard = std::time::Instant::now() + Duration::from_secs(10);
        while manual.next_deadline() != Some(storage_engine::Tuning::default().poll) {
            assert!(std::time::Instant::now() < hang_guard, "the renew thread is not in its wait: {:?}", manual.next_deadline());
            // real time: event poll: the renew thread reaches its wait on the clock
            std::thread::yield_now();
        }
        // An advance of zero moves no time: it returns when each tracked
        // loop of the clock (commit timer, lease renew) is in its wait.
        manual.advance(Duration::ZERO);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            s.stop();
            let _ = done_tx.send(());
        });
        // real time: watchdog: the real-time bound of a stop that waits for a tick
        done_rx.recv_timeout(Duration::from_secs(10)).expect("the stop ends with no move of the clock");
        assert_eq!(storage_engine::Clock::now(&*manual), Duration::ZERO, "the stop used no time of the clock");
    }

    /// Control of the tracer: the same steps on a normal store change its
    /// tree, so the tree compare sees the writes of a mount.
    #[test]
    fn a_normal_mount_changes_the_tree() {
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let t0 = tree(&store);
        let s = start_known(&store, &ro_args()).expect("start");
        assert_eq!(s.access, header::Access::ReadWrite);
        assert_eq!(read_file(&s.fs, 1, "a.txt"), source_files()[0].1);
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
        let t2 = tree(&store);
        assert!(t2 != t0, "a normal mount changes the store tree");
    }

    /// TMP-01: a store that this release can only read refuses a temp mount
    /// before it takes a lock, and its tree does not change.
    #[test]
    fn ro_compat_refuses_a_temp_mount() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let h = branch_state(&store).head.unwrap().commit;
        let t0 = tree(&store);
        let args = StartArgs { commit: Some(h.to_hex()), temp: true, ..ro_args() };
        let Err(e) = start(&app, &store, &args, None) else { panic!("a temp mount of a ro_compat store must be refused") };
        assert!(e.to_string().contains("--commit --temp"), "{e}");
        assert!(tree(&store) == t0, "the refused mount wrote nothing");
    }

    /// [Ro-compat]: a ro_compat mount refuses a store whose write log has
    /// records to replay (a crash), and writes nothing.
    #[test]
    fn ro_compat_refuses_a_pending_write_log() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = ro_fixture();
        let store = dir.path().join("store");
        {
            let (meta, io, log) = load_store_on(&knowing(), &store, WalConfig::PerOp, None, NODE_CACHE_BYTES, None, None).unwrap();
            let fs = SliceFsFilesystem::new(meta, io, Some(store.clone()));
            assert!(matches!(handlers::handle_mkdir(&fs, 1, "d", 0o755, 0, 0, 0), EntryResult::Ok(..)), "mkdir");
            fs.meta().flush_wal().unwrap();
            drop(fs); // a crash: no commit, no destroy (the journal is not locked any more)
            drop(log); // the journal lock ends with the process of a crash
        }
        // From here the default services open the store: the flag counts.
        let n = journal_requests(&store);
        assert!(n >= 1, "the write log has the mkdir record");
        let t0 = tree(&store);
        let err = start(&app, &store, &ro_args(), None).err().expect("the mount is refused").to_string();
        for part in ["write log", &format!("{n} request(s)"), "test-ro-feature", "r-test"] {
            assert!(err.contains(part), "the message has {part:?}: {err}");
        }
        let t1 = tree(&store);
        assert!(t1 == t0, "the refusal changed the store tree:\n{}", diff(&t0, &t1));
    }

    /// An empty write log after the last root (a clean unmount) does not
    /// refuse a ro_compat mount.
    #[test]
    fn a_ro_compat_mount_with_an_empty_log_is_not_refused() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let s = start_known(&store, &ro_args()).expect("a normal start");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
        // From here the default services open the store: the flag counts.
        let s = start(&app, &store, &ro_args(), None).expect("an empty log is not refused");
        assert_eq!(s.access, ro_access());
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
    }

    /// A store that this release can only read refuses `--root` and
    /// `--commit --temp`: a hold writes a lease record, and a temporary branch
    /// is a new branch. Nothing is written.
    #[test]
    fn a_ro_compat_mount_refuses_a_ref_mount() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = ro_fixture();
        let store = dir.path().join("store");
        let s = start_known(&store, &ro_args()).expect("a normal start");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
        // From here the default services open the store: the flag counts.
        let hash = "ab".repeat(33);
        for args in [
            StartArgs { root: Some("v1".into()), ..ro_args() },
            StartArgs { commit: Some(hash), temp: true, ..ro_args() },
        ] {
            let err = start(&app, &store, &args, None).err().expect("refused").to_string();
            assert!(err.contains("needs a store that this release can write"), "{err}");
        }
    }

    /// TMP-01 [Unmount output]: the line of a removed temp branch, as text and
    /// as one JSON line. A kept temp branch prints no stdout line (its note
    /// goes to stderr).
    #[test]
    fn temp_end_line_text_and_json() {
        let id = metadata::names::RefId::new_v7(1_700_000_000_000, [7; 10]);
        let commit = slicefs_traits::key::ObjectKey([0xab; 33]);
        let hex = "ab".repeat(33);
        let removed = TempEnd::Removed { id, commit };
        assert_eq!(temp_end_line(&removed, false), Some(format!("temp branch {id} removed; final commit {hex}")));
        let line = temp_end_line(&removed, true).expect("one JSON line");
        assert_eq!(line, format!(r#"{{"final_commit":"{hex}","removed":true,"temp_branch":"{id}"}}"#), "the text in docs/user/roots.md");
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v, serde_json::json!({"temp_branch": id.to_string(), "removed": true, "final_commit": hex}));
        assert_eq!(temp_end_line(&TempEnd::Kept { id }, false), None);
        assert_eq!(temp_end_line(&TempEnd::Kept { id }, true), None);
    }

    /// A test double of the services of a mount. It is not `App`: it gives
    /// each call to an `App`, and keeps the name of the thread of each call.
    #[derive(Clone)]
    struct Recorder {
        app: crate::App,
        threads: Arc<Mutex<Vec<String>>>,
    }

    impl Recorder {
        fn note(&self) {
            let name = std::thread::current().name().unwrap_or("").to_owned();
            self.threads.lock().unwrap().push(name);
        }

        fn calls(&self) -> usize {
            self.threads.lock().unwrap().len()
        }

        fn called_on(&self, thread: &str) -> bool {
            self.threads.lock().unwrap().iter().any(|t| t == thread)
        }
    }

    impl StoreOpener for Recorder {
        fn open_store(&self, at: &crate::Location, mode: &crate::OpenMode) -> std::io::Result<storage_engine::Store> {
            self.note();
            self.app.open_store(at, mode)
        }
        fn knows_flag(&self, name: &str) -> bool {
            self.app.knows_flag(name)
        }
    }

    impl HostPlaces for Recorder {
        fn branch(&self) -> std::io::Result<String> {
            self.note();
            self.app.branch()
        }
        fn journal_dir(&self, at: &crate::Location, local: Option<&Path>) -> std::path::PathBuf {
            self.note();
            self.app.journal_dir(at, local)
        }
        fn ctl_dir(&self, at: &crate::Location, local: Option<&Path>) -> std::path::PathBuf {
            self.note();
            self.app.ctl_dir(at, local)
        }
        fn host_ids(&self, at: &crate::Location, local: Option<&Path>) -> std::io::Result<storage_engine::HostIds> {
            self.note();
            self.app.host_ids(at, local)
        }
    }

    impl Hashers for Recorder {
        fn hasher_by_name(&self, name: &str) -> Option<&'static dyn object_core::hash::ObjectHasher> {
            self.note();
            self.app.hasher_by_name(name)
        }
        fn hasher_by_tag(&self, tag: u8) -> Option<&'static dyn object_core::hash::ObjectHasher> {
            self.note();
            self.app.hasher_by_tag(tag)
        }
    }

    impl CollectorService for Recorder {
        fn collector(&self) -> Arc<dyn crate::collector::Collector> {
            self.note();
            self.app.collector()
        }
    }

    /// DI-06: the mount takes the small traits, not `App`. A writable mount
    /// starts on a double, a commit request goes to its request thread, and
    /// that thread uses its own clone of the double.
    #[test]
    fn the_mount_runs_on_a_double_of_the_services() {
        let dir = tempfile::tempdir().unwrap();
        let (src, store) = (dir.path().join("src"), dir.path().join("store"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"hello").unwrap();
        let app = crate::App::new(crate::Config::default()).unwrap();
        crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
        let store = store.as_path();
        let double = Recorder { app, threads: Arc::default() };
        let started = start(&double, store, &StartArgs::default(), None).expect("the mount starts on the double");
        let at_start = double.calls();
        assert!(at_start > 0, "the start opens the store through the double");
        assert!(!double.called_on("slicefs-ctl"), "no request yet");
        let op = crate::ctl::Op::Commit { sel: None, message: Some("on the double".into()), snapshot: false, name: None };
        crate::ctl::send(&double, store, op).expect("the request thread commits");
        assert!(double.called_on("slicefs-ctl"), "the request thread uses its clone of the double");
        assert!(started.fs.shutdown(), "the final commit works");
        started.stop();
    }

    /// The hook of the R4 tests: the directory backend, and when a test arms
    /// it, the first pack write of the armed thread waits `wait` on the clock
    /// (a long replay; in sleeps of 1 s) or fails. It counts the renewals of a branch lease:
    /// the swaps of `Space::Branch` on the renew thread. While the test holds
    /// the disk (`hold_writes`), each pack write of any thread waits until
    /// the test ends the hold: a slow disk, ended by an event.
    struct ReplayHook {
        clock: Arc<storage_engine::ManualClock>,
        armed: Mutex<Option<std::thread::ThreadId>>,
        wait: Duration,
        fail: bool,
        fired: std::sync::atomic::AtomicUsize,
        renewals: std::sync::atomic::AtomicUsize,
        hold: Mutex<Hold>,
        hold_changed: std::sync::Condvar,
        /// While set, each pack read of a thread whose replay applies a
        /// record of this time fails (`fail_reads_in_record`).
        read_fault: Mutex<Option<(i64, u32)>>,
        /// The pack reads that `read_fault` failed.
        reads_failed: std::sync::atomic::AtomicUsize,
    }

    /// The hold of the pack writes of a [`ReplayHook`].
    #[derive(Default)]
    struct Hold {
        /// The pack writes wait.
        on: bool,
        /// The pack writes that wait now.
        parked: usize,
        /// The pack writes that the hold parked so far.
        fired: usize,
    }

    /// The most real time that a held pack write waits: a watchdog bound of
    /// a test that does not end its hold.
    const HOLD_CAP: Duration = Duration::from_secs(60);

    impl ReplayHook {
        fn new(clock: &Arc<storage_engine::ManualClock>, wait: Duration, fail: bool) -> Arc<ReplayHook> {
            Arc::new(ReplayHook {
                clock: Arc::clone(clock),
                armed: Mutex::new(None),
                wait,
                fail,
                fired: Default::default(),
                renewals: Default::default(),
                hold: Mutex::default(),
                hold_changed: std::sync::Condvar::new(),
                read_fault: Mutex::new(None),
                reads_failed: Default::default(),
            })
        }

        /// Fail each pack read of a thread whose replay applies a record of
        /// the time `time` (the frozen clock of the record, `oplog::Clock`):
        /// a read error of the store for a short time, in that record only.
        /// `None` ends it.
        fn fail_reads_in_record(&self, time: Option<(i64, u32)>) {
            *self.read_fault.lock().unwrap() = time;
        }

        /// The pack reads that `fail_reads_in_record` failed.
        fn reads_failed(&self) -> usize {
            self.reads_failed.load(std::sync::atomic::Ordering::SeqCst)
        }

        /// Before a pack read: fail it in the record of `read_fault`.
        fn before_read(&self) -> storage::Result<()> {
            let fault = *self.read_fault.lock().unwrap();
            if fault.is_some() && crate::oplog::frozen_now() == fault {
                self.reads_failed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Err(storage::StoreError::with(storage::ErrorKind::Io, "packs.read", "the hook of the test fails this read"));
            }
            Ok(())
        }

        /// Hold (`true`) or let go the pack writes of all threads.
        fn hold_writes(&self, on: bool) {
            self.hold.lock().unwrap().on = on;
            self.hold_changed.notify_all();
        }

        /// Wait (real time, up to `HOLD_CAP`) until `n` pack writes wait in
        /// the hold. True when they do.
        fn wait_parked(&self, n: usize) -> bool {
            let h = self.hold.lock().unwrap();
            let (h, _) = self.hold_changed.wait_timeout_while(h, HOLD_CAP, |h| h.parked < n).unwrap();
            h.parked >= n
        }

        /// The pack writes that the hold parked so far.
        fn held(&self) -> usize {
            self.hold.lock().unwrap().fired
        }

        /// A held pack write waits here until the hold ends.
        fn wait_if_held(&self) {
            let mut h = self.hold.lock().unwrap();
            if !h.on {
                return;
            }
            h.parked += 1;
            h.fired += 1;
            self.hold_changed.notify_all();
            let (mut h, _) = self.hold_changed.wait_timeout_while(h, HOLD_CAP, |h| h.on).unwrap();
            h.parked -= 1;
        }

        /// Arm the hook for the calling thread.
        fn arm(&self) {
            *self.armed.lock().unwrap() = Some(std::thread::current().id());
        }

        fn fired(&self) -> usize {
            self.fired.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn renewals(&self) -> usize {
            self.renewals.load(std::sync::atomic::Ordering::SeqCst)
        }

        /// Before a pack write: the hold, then the armed thread waits or
        /// fails once.
        fn before_write(&self) -> storage::Result<()> {
            self.wait_if_held();
            let mut armed = self.armed.lock().unwrap();
            if *armed != Some(std::thread::current().id()) {
                return Ok(());
            }
            *armed = None;
            drop(armed);
            self.fired.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.fail {
                return Err(storage::StoreError::with(storage::ErrorKind::Io, "packs.write", "the hook of the test fails this write"));
            }
            // A loop of short clock sleeps, not one long sleep: the real-time
            // cap of a sleep counts from its start, and on a busy machine the
            // clock can need more real time than the cap to move `wait`.
            let end = storage_engine::Clock::now(&*self.clock) + self.wait;
            while storage_engine::Clock::now(&*self.clock) < end {
                storage_engine::Clock::sleep(&*self.clock, Duration::from_secs(1));
            }
            Ok(())
        }
    }

    impl crate::Backend for Arc<ReplayHook> {
        fn scheme(&self) -> &str {
            crate::DirBackend.scheme()
        }

        fn home_key(&self, at: &crate::Location) -> Vec<u8> {
            crate::DirBackend.home_key(at)
        }

        fn connect(&self, at: &crate::Location, home: &Path) -> std::io::Result<crate::Parts> {
            let inner = crate::DirBackend.connect_with(at, home, storage::FileSync::Skip)?;
            Ok(crate::Parts {
                packs: Arc::new(HookPacks { inner: inner.packs, hook: Arc::clone(self) }),
                values: Arc::new(HookValues { inner: inner.values, hook: Arc::clone(self) }),
                scratch: inner.scratch,
            })
        }
    }

    struct HookPacks {
        inner: Arc<dyn storage::SharedPacks>,
        hook: Arc<ReplayHook>,
    }

    impl storage::SharedPacks for HookPacks {
        fn max_pack(&self) -> u64 {
            self.inner.max_pack()
        }
        fn write(&self, name: storage::PackName, data: &[u8]) -> storage::Result<()> {
            self.hook.before_write()?;
            self.inner.write(name, data)
        }
        fn write_shared(&self, name: storage::PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
            self.hook.before_write()?;
            self.inner.write_shared(name, data)
        }
        fn read(&self, name: storage::PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
            self.hook.before_read()?;
            self.inner.read(name, off, buf)
        }
        fn remove(&self, names: &[storage::PackName]) -> storage::Result<()> {
            self.inner.remove(names)
        }
        fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
            self.inner.each(f)
        }
        fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
            self.inner.snap_write(name, from)
        }
        fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
            self.hook.before_read()?;
            self.inner.snap_read(name, off, buf)
        }
        fn snap_copy(&self, name: storage::SnapName, to: &mut dyn FnMut(u64, &[u8]) -> storage::Result<()>) -> storage::Result<()> {
            self.inner.snap_copy(name, to)
        }
        fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
            self.inner.snap_each(f)
        }
        fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
            self.inner.snap_remove(names)
        }
    }

    struct HookValues {
        inner: Arc<dyn storage::Values>,
        hook: Arc<ReplayHook>,
    }

    impl storage::Values for HookValues {
        fn get(&self, space: storage::Space, key: &str) -> storage::Result<Option<(Vec<u8>, storage::Version)>> {
            self.inner.get(space, key)
        }
        fn swap(&self, space: storage::Space, key: &str, expected: Option<&storage::Version>, new: &[u8]) -> storage::Result<storage::Version> {
            if space == storage::Space::Branch && std::thread::current().name() == Some("lease-renew") {
                self.hook.renewals.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            self.inner.swap(space, key, expected, new)
        }
        fn remove(&self, space: storage::Space, key: &str) -> storage::Result<()> {
            self.inner.remove(space, key)
        }
        fn remove_if(&self, space: storage::Space, key: &str, version: &storage::Version) -> storage::Result<()> {
            self.inner.remove_if(space, key, version)
        }
        fn list(&self, space: storage::Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
            self.inner.list(space, prefix, after, limit)
        }
    }

    /// The lease times of the R4 tests: `expire` is short, so a replay
    /// longer than it fits in a test.
    fn r4_tuning() -> storage_engine::Tuning {
        storage_engine::Tuning { renew: Duration::from_secs(10), poll: Duration::from_secs(1), expire: Duration::from_secs(60), ..storage_engine::Tuning::default() }
    }

    /// An `App` on `clock` with the lease times of the R4 tests, the hook and
    /// the collector `rounds`.
    fn r4_app(clock: &Arc<storage_engine::ManualClock>, hook: &Arc<ReplayHook>, rounds: &Arc<CountedRounds>) -> crate::App {
        crate::App::builder(crate::Config::default())
            .clock(clock.clone())
            .tuning(r4_tuning())
            .backend(Arc::new(Arc::clone(hook)))
            .collector(Arc::clone(rounds) as Arc<dyn crate::collector::Collector>)
            .build()
            .unwrap()
    }

    /// The real collector, with a count of the rounds that ended and of the
    /// leases that they ended.
    #[derive(Default)]
    struct CountedRounds {
        ended: std::sync::atomic::AtomicUsize,
        expired: std::sync::atomic::AtomicU64,
    }

    impl crate::collector::Collector for CountedRounds {
        fn collect(&self, step: &crate::collector::CollectStep<'_>, opts: &storage_engine::CollectOptions) -> storage_engine::Result<storage_engine::Collected> {
            let c = crate::collector::EngineCollector.collect(step, opts)?;
            self.expired.fetch_add(c.expired, std::sync::atomic::Ordering::SeqCst);
            self.ended.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(c)
        }
    }

    /// A seeded store (tag `base`, branches `a` and `b`) in a new folder.
    fn r4_store(app: &crate::App) -> (TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (src, store) = (dir.path().join("src"), dir.path().join("store"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("seed.txt"), b"seed").unwrap();
        crate::test_flow::create_seed_clone(app, &store, &src, "base", None).unwrap();
        for name in ["a", "b"] {
            crate::roots::clone(app, &store, "base", Some(name), metadata::names::RefKind::Branch, false).unwrap();
        }
        (dir, store)
    }

    /// The bytes of the file of the write log of `b`.
    fn r4_bytes() -> Vec<u8> {
        (0..256 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect()
    }

    /// A crash of a writer of the branch `b`: a file in its write log, no
    /// commit, and no stop (the journal lock ends as with a dead process).
    fn crash_with_a_log(app: &crate::App, store: &Path) {
        let (meta, io, log) = load_store_on(app, store, WalConfig::PerOp, None, NODE_CACHE_BYTES, Some("b"), None).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
        let (ino, fh) = match handlers::handle_create(&fs, 1, "logged.bin", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
            handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
            _ => panic!("create logged.bin"),
        };
        assert!(matches!(handlers::handle_write(&fs, fh, 0, &r4_bytes()), handlers::WriteResult::Ok(_)), "write logged.bin");
        assert!(matches!(handlers::handle_release(&fs, ino, fh), handlers::EmptyResult::Ok), "release logged.bin");
        fs.meta().flush_wal().unwrap();
        drop(fs);
        drop(log);
    }

    /// A line sink that keeps the lines.
    fn kept_lines() -> (LineSink, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&lines);
        (Arc::new(move |_, l: &str| into.lock().unwrap().push(l.to_owned())), lines)
    }

    /// The end of a root on a manual clock: `destroy` (the final commit), then
    /// the stop on a helper while the clock moves (a stop can wait for a
    /// collector round on the clock). True when the final commit worked. It
    /// asserts nothing, so a test ends each root before its asserts and a red
    /// assert leaves no thread that waits on the clock.
    fn r4_end(clock: &Arc<storage_engine::ManualClock>, s: Started) -> bool {
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        let committed = s.fs.final_commit_ok();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            s.stop();
            let _ = tx.send(());
        });
        clock.advance_until(Duration::from_secs(1), Duration::from_secs(600), || {
            // real time: watchdog: the real-time pace of one pass of the advance_until poll; the poll ends when the stop has ended
            !matches!(rx.recv_timeout(Duration::from_millis(20)), Err(std::sync::mpsc::RecvTimeoutError::Timeout))
        });
        committed
    }

    /// What `replay_keeps_its_lease` saw of root b.
    struct SeenB {
        replayed: Vec<String>,
        bytes: Vec<u8>,
        commit: Result<(), String>,
        final_commit: bool,
    }

    /// R4 (Pitfall 1): root b joins the store process of root a, whose
    /// collector runs a round each second, and replays a write log; the
    /// replay waits three times `expire` on the clock. The lease of b is
    /// renewed from its branch open on, so the commit after the replay works,
    /// the rounds of the collector end and end no lease; b then commits again.
    #[test]
    fn replay_keeps_its_lease() {
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, 3 * r4_tuning().expire, false);
        let rounds = Arc::new(CountedRounds::default());
        let app = r4_app(&clock, &hook, &rounds);
        let (_dir, store) = r4_store(&app);
        crash_with_a_log(&app, &store);
        let gc_lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let into = Arc::clone(&gc_lines);
        let gc_sink: crate::lease::Sink = Arc::new(move |l: &str| into.lock().unwrap().push(l.to_owned()));
        let args_a = StartArgs { branch: Some("a".into()), gc_interval_secs: 1, lease: LeaseSetup { sink: gc_sink, ..LeaseSetup::default() }, ..StartArgs::default() };
        let a = start(&app, &store, &args_a, None).expect("root a");
        let host = a.host().cloned().expect("the host of a");
        let (out, lines) = kept_lines();
        let args_b = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        // A panic in the start or in the checks of b must not leave root a
        // (and its collector) waiting on the clock: it is caught, root a
        // ends, and then it goes on.
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let started = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || {
                hook.arm();
                start_in(&app, &store, &args_b, None, HostRole::Joined(&host), &out)
            });
            let (ended, expired) = (rounds.ended.load(std::sync::atomic::Ordering::SeqCst), rounds.expired.load(std::sync::atomic::Ordering::SeqCst));
            let seen = started.map_err(|e| e.to_string()).map(|b| {
                let replayed = lines.lock().unwrap().iter().filter(|l| l.starts_with("Replayed ")).cloned().collect();
                let bytes = read_file(&b.fs, 1, "logged.bin");
                let commit = {
                    let head = b.fs.hold_head();
                    crate::commit_timer::commit_now(&b.fs, &b.fs.commit_gate(), Some("after the replay".into()), &head).map(|_| ()).map_err(|e| e.to_string())
                };
                let final_commit = r4_end(&clock, b);
                SeenB { replayed, bytes, commit, final_commit }
            });
            (seen, ended, expired)
        }));
        r4_end(&clock, a);
        drop(host);
        let (seen, ended, expired) = run.unwrap_or_else(|e| std::panic::resume_unwind(e));
        let gc_seen = gc_lines.lock().unwrap().clone();
        assert_eq!(hook.fired(), 1, "the replay waited on the clock");
        let seen = seen.unwrap_or_else(|e| panic!("the start of b after a long replay: {e}; lease and gc lines {gc_seen:?}"));
        assert_eq!(seen.replayed.len(), 1, "{:?}", lines.lock().unwrap());
        assert!(seen.replayed[0].contains("of the branch b ("), "{:?}", seen.replayed);
        assert!(seen.bytes == r4_bytes(), "logged.bin reads back");
        assert!(ended >= 2, "rounds of the collector ended beside the replay: {ended}; {gc_seen:?}");
        assert_eq!(expired, 0, "no round ended a lease: {gc_seen:?}");
        assert!(seen.commit.is_ok(), "b commits after the replay: {:?}", seen.commit);
        assert!(seen.final_commit, "the final commit of b works");
    }

    /// R4: a start that fails after the branch open (a pack write of the
    /// replay fails) renews nothing after its error: the clock moves past
    /// five renew times and no renewal comes. Control: a start that works
    /// renews in the same time.
    #[test]
    fn a_failed_start_renews_nothing() {
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, true);
        let app = r4_app(&clock, &hook, &Arc::default());
        let (_dir, store) = r4_store(&app);
        crash_with_a_log(&app, &store);
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let failed = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || {
            hook.arm();
            start(&app, &store, &args, None)
        });
        assert_eq!(hook.fired(), 1, "the hook failed a pack write of the replay");
        let Err(e) = failed else { panic!("the start must fail") };
        assert!(e.to_string().contains("replay"), "{e}");
        // #846 review IN-05: the log stays for the next start, and so does the
        // lease, as after a crash: a writer with another journal must not take
        // the branch first (its open would set the log aside).
        assert!(lease_writer(&app, &store, "b").is_some(), "a start whose replay failed must keep the lease of the branch");
        assert!(e.to_string().contains(crate::filesystem::LEASE_STAYS), "{e}");
        let before = hook.renewals();
        clock.advance(5 * r4_tuning().renew);
        assert_eq!(hook.renewals(), before, "no renewal after a failed start");
        // Control: the next start replays the log that stayed, and renews.
        let s = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(&app, &store, &args, None)).expect("the next start");
        assert_eq!(read_file(&s.fs, 1, "logged.bin"), r4_bytes());
        let before = hook.renewals();
        clock.advance(5 * r4_tuning().renew);
        let renewed = hook.renewals() > before;
        let committed = r4_end(&clock, s);
        assert!(renewed, "a mount that runs renews");
        assert!(committed, "the final commit works");
    }

    /// IN-05 of the #846 review, `recover_pending` alone: a replay that fails
    /// (here a record that cannot apply: a link into a directory that is not
    /// there) returns the error with the words of the lease, and the drop of
    /// the front keeps the lease of the branch, as after a crash. A replay
    /// that works and commits gives the lease back at the drop.
    #[test]
    fn a_failed_recovery_keeps_the_lease_at_the_drop_of_the_front() {
        use crate::oplog::{Op, Record};
        for bad in [true, false] {
            let clock = storage_engine::ManualClock::new();
            let hook = ReplayHook::new(&clock, Duration::ZERO, false);
            let app = r4_app(&clock, &hook, &Arc::default());
            let (_dir, store) = r4_store(&app);
            let (meta, io, log) = load_store_on(&app, &store, WalConfig::PerOp, None, NODE_CACHE_BYTES, Some("b"), None).unwrap();
            let op = if bad { Op::Link { ino: 1, newparent: 999_999, newname: "x".into() } } else { Op::Setxattr { ino: 1, name: "user.ok".into(), value: vec![1] } };
            meta.log_op(Record { time: (1_700_000_000, 0), op }.encode());
            meta.flush_wal().unwrap();
            drop(meta);
            drop(io);
            drop(log);
            let opened = check_writable(&app, &store).unwrap();
            let (io, log) = open_branch_io(&app, &store, "b", None, None, NODE_CACHE_BYTES, None).unwrap();
            let cs = Arc::clone(io.lock().unwrap().store());
            let state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log)).unwrap();
            let opts = crate::mount_target::RecoverOpts {
                hash: None,
                wal_config: WalConfig::PerOp,
                meta_cache_size: NODE_CACHE_BYTES,
                zstd_level: 0,
                dirty: &crate::filesystem::DirtyConfig::default(),
                header: opened.header.as_ref(),
                message: None,
                stall_limit: crate::config::STALL_LIMIT_DEFAULT,
                hook: None,
                step_policy: crate::step_policy::policy_of(crate::config::STEP_FALLBACK_DEFAULT),
            };
            let got = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || recover_pending(&store, &io, &log, &state, &opts).map(|r| r.line).map_err(|e| e.to_string()));
            drop(cs);
            drop(io);
            drop(log);
            let lease = lease_writer(&app, &store, "b");
            if bad {
                let err = got.expect_err("a record that cannot apply fails the recovery");
                assert!(err.contains("(link) did not replay") && err.contains(crate::filesystem::LEASE_STAYS), "{err}");
                assert!(lease.is_some(), "a failed recovery must keep the lease of the branch at the drop");
            } else {
                assert!(got.is_ok(), "{got:?}");
                assert_eq!(lease, None, "a recovery that commits gives the lease back at the drop");
            }
        }
    }

    /// A crash of a writer of the branch `b` whose write log holds one
    /// change of the root directory (the xattr `user.ok`): its replay puts no
    /// content, so the first pack write of the recovery is the one of the
    /// commit after the replay.
    fn crash_with_a_root_xattr_in_the_log(app: &crate::App, store: &Path) {
        use crate::oplog::{Op, Record};
        let (meta, io, log) = load_store_on(app, store, WalConfig::PerOp, None, NODE_CACHE_BYTES, Some("b"), None).unwrap();
        meta.log_op(Record { time: (1_700_000_000, 0), op: Op::Setxattr { ino: 1, name: "user.ok".into(), value: vec![1] } }.encode());
        meta.flush_wal().unwrap();
        drop(meta);
        drop(io);
        drop(log);
    }

    /// The xattr `user.ok` of the root directory of `fs`.
    fn root_ok(fs: &SliceFsFilesystem) -> Option<Vec<u8>> {
        match handlers::handle_getxattr(fs, 1, "user.ok", 64, 0) {
            handlers::XattrResult::Data(v) => Some(v),
            _ => None,
        }
    }

    /// IN-05 of the #846 review, `recover_pending` alone: the replay works,
    /// and the commit after it fails (its pack write fails, before the head
    /// moves), so the write log stays uncovered for the next mount. The error
    /// names the lease, and the drop of the front keeps the lease of the
    /// branch, as after a crash.
    #[test]
    fn a_failed_commit_after_a_replay_keeps_the_lease_at_the_drop_of_the_front() {
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, true);
        let app = r4_app(&clock, &hook, &Arc::default());
        let (_dir, store) = r4_store(&app);
        crash_with_a_root_xattr_in_the_log(&app, &store);
        let opened = check_writable(&app, &store).unwrap();
        let (io, log) = open_branch_io(&app, &store, "b", None, None, NODE_CACHE_BYTES, None).unwrap();
        let cs = Arc::clone(io.lock().unwrap().store());
        let state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log)).unwrap();
        let head = cs.branch_head().map(|c| c.root);
        let opts = crate::mount_target::RecoverOpts {
            hash: None,
            wal_config: WalConfig::PerOp,
            meta_cache_size: NODE_CACHE_BYTES,
            zstd_level: 0,
            dirty: &crate::filesystem::DirtyConfig::default(),
            header: opened.header.as_ref(),
            message: None,
            stall_limit: crate::config::STALL_LIMIT_DEFAULT,
            hook: None,
            step_policy: crate::step_policy::policy_of(crate::config::STEP_FALLBACK_DEFAULT),
        };
        let got = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || {
            hook.arm();
            recover_pending(&store, &io, &log, &state, &opts).map(|r| r.line).map_err(|e| e.to_string())
        });
        let moved = cs.branch_head().map(|c| c.root) != head;
        drop(cs);
        drop(io);
        drop(log);
        let lease = lease_writer(&app, &store, "b");
        eprintln!("a failed commit after a replay: {got:?}; the hook fired {}; head moved={moved}; lease {lease:?}", hook.fired());
        assert_eq!(hook.fired(), 1, "the hook failed the pack write of the commit");
        let err = got.expect_err("a commit that fails fails the recovery");
        assert!(err.starts_with("commit after replay failed: ") && err.contains(crate::filesystem::LEASE_STAYS), "{err}");
        assert!(!moved, "the head did not move: the write log stays uncovered");
        assert!(lease.is_some(), "a failed commit after a replay must keep the lease of the branch at the drop");
    }

    /// Owner answer Q2, D-12 (Plan 71-12, a guard): the mount start passes
    /// the typed error of `recover_pending` on, so a busy replay or a busy
    /// commit after it reaches the CLI with `MetaError::Busy` in its chain
    /// (exit 75). A busy start cannot be made in a test (the start opens its
    /// own writer, whose upload slots no helper can hold), so the rig of
    /// `a_start_whose_commit_after_the_replay_fails_keeps_the_lease_and_a_later_start_replays`
    /// fails the commit after the replay with a store error. The error of
    /// `start` is the `RecoveryFailed` of the recovery, and its source is the
    /// `MetaError` of the commit: the start did not turn it into text.
    #[test]
    fn a_mount_start_keeps_the_typed_error_of_its_recovery() {
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, true);
        let app = r4_app(&clock, &hook, &Arc::default());
        let (_dir, store) = r4_store(&app);
        crash_with_a_root_xattr_in_the_log(&app, &store);
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let failed = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || {
            hook.arm();
            start(&app, &store, &args, None)
        });
        let e = match failed {
            Ok(s) => {
                r4_end(&clock, s);
                panic!("a commit after the replay that fails fails the start");
            }
            Err(e) => e,
        };
        assert_eq!(hook.fired(), 1, "the hook failed one pack write");
        let recovery = e.downcast_ref::<RecoveryFailed>().unwrap_or_else(|| panic!("the start error is not the typed error of the recovery: {e:?}"));
        assert!(recovery.text.starts_with("commit after replay failed: "), "{}", recovery.text);
        let source = std::error::Error::source(recovery).expect("the recovery error has a source");
        assert!(source.downcast_ref::<slicefs_traits::metadata::MetaError>().is_some(), "the source is not the MetaError of the commit: {source:?}");
    }

    /// IN-05 of the #846 review, end to end: the mount start replays the log
    /// of a crash, and the commit after the replay fails (its pack write
    /// fails). The start fails, says that the log and the lease stay, and the
    /// lease of the branch stays. A later start on this machine takes the
    /// branch at once, replays the log and commits: the change is there.
    #[test]
    fn a_start_whose_commit_after_the_replay_fails_keeps_the_lease_and_a_later_start_replays() {
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, true);
        let app = r4_app(&clock, &hook, &Arc::default());
        let (_dir, store) = r4_store(&app);
        crash_with_a_root_xattr_in_the_log(&app, &store);
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let failed = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || {
            hook.arm();
            start(&app, &store, &args, None)
        });
        let failed = match failed {
            Ok(s) => {
                r4_end(&clock, s);
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        };
        let kept = lease_writer(&app, &store, "b");
        let t0 = storage_engine::Clock::now(&*clock);
        let (seen, ended) = match clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(&app, &store, &args, None)) {
            Ok(s) => {
                let seen = root_ok(&s.fs);
                (Ok(seen), r4_end(&clock, s))
            }
            Err(e) => (Err(format!("the next start failed: {e}")), false),
        };
        let waited = storage_engine::Clock::now(&*clock) - t0;
        eprintln!("a start whose commit after the replay fails: {failed:?}; hook fired {}; lease {kept:?}; next start after {waited:?}: user.ok {seen:?}", hook.fired());
        assert_eq!(hook.fired(), 1, "the hook failed one pack write");
        let err = failed.expect_err("a commit after the replay that fails fails the start");
        assert!(err.contains("commit after replay failed: ") && err.contains(crate::filesystem::LEASE_STAYS), "{err}");
        assert_eq!(seen, Ok(Some(vec![1])), "a later start replays the log that stayed");
        assert!(ended, "the final commit of the later start works");
        assert!(waited < r4_tuning().renew, "the later start here takes the branch at once: {waited:?}");
        assert!(kept.is_some(), "a start whose commit after the replay failed must keep the lease of the branch");
    }

    /// A crash of a writer of the branch `b` with the file `open.bin` still
    /// open: its create and its write are in the write log, its release is
    /// not.
    fn crash_with_an_open_file(app: &crate::App, store: &Path, bytes: &[u8]) {
        crash_with_open_files(app, store, &[("open.bin", bytes)]);
    }

    /// [`crash_with_an_open_file`] with each file of `files` (name, bytes).
    fn crash_with_open_files(app: &crate::App, store: &Path, files: &[(&str, &[u8])]) {
        let (meta, io, log) = load_store_on(app, store, WalConfig::PerOp, None, NODE_CACHE_BYTES, Some("b"), None).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
        for (name, bytes) in files {
            let handlers::CreateResult::Ok(_, fh, _) = handlers::handle_create(&fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
                panic!("create {name}")
            };
            assert!(matches!(handlers::handle_write(&fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
        }
        fs.meta().flush_wal().unwrap();
        drop(fs);
        drop(log);
    }

    /// Bytes that do not compress, different for each `seed`.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = (seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// Put objects of the small class, then of the ordinary class, until a
    /// put of each class meets full upload slots and gives the busy error:
    /// the open pack of each class is then at its object cap.
    fn fill_to_the_cap(cs: &chunk_store::ChunkStore) -> Result<(), String> {
        for (size, class) in [(512usize, 1u64), (4096, 2)] {
            let busy = (0..64u64).find_map(|i| match cs.put(&noise(size, (class << 32) | i)) {
                Ok(_) => None,
                Err(e) if chunk_store::is_store_busy(&e) => Some(Ok(())),
                Err(e) => Some(Err(format!("put of {size} bytes: {e}"))),
            });
            busy.unwrap_or_else(|| Err(format!("no put of {size} bytes met the full slots")))?;
        }
        Ok(())
    }

    /// The bytes of the file `name` of the root directory, or what failed.
    fn try_read_file(fs: &SliceFsFilesystem, name: &str) -> Result<Vec<u8>, String> {
        let EntryResult::Ok(ino, _) = handlers::handle_lookup(fs, 1, name) else { return Err(format!("lookup {name} failed")) };
        let OpenResult::Ok(fh, _) = handlers::handle_open(fs, ino, libc::O_RDONLY) else { return Err(format!("open {name} failed")) };
        let mut data = Vec::new();
        let r = loop {
            match handlers::handle_read(fs, ino, data.len() as u64, 64 << 10) {
                DataResult::Ok(piece) if piece.is_empty() => break Ok(data),
                DataResult::Ok(piece) => data.extend_from_slice(&piece),
                DataResult::Error(e) => break Err(format!("read {name}: errno {e}")),
            }
        };
        let _ = handlers::handle_release(fs, ino, fh);
        r
    }

    /// #792, EVID-03: no byte of a file is lost when its last release in a
    /// replay meets a busy store. The replay of a write log ends with the
    /// release of each file that the log left open (`open.bin`, 3000 bytes:
    /// the release makes the puts). The REL-02 rig holds the disk: two
    /// helpers keep both upload slots full, and the replay thread hands back
    /// after `REL02_HAND_BACK` (the production replay has no hand-back). The
    /// disk is free at the first busy put of the recovery. Since Phase 71
    /// (D-10) the release waits on the retry while the store makes progress:
    /// the recovery ends `Ok`, its commit covers the log, and a new start
    /// reads the file back in full. Before #792 the replay ignored the error
    /// of the release, and the commit of the replay lost the bytes. A replay
    /// that gives up keeps the log: see
    /// `rel02_a_replay_with_no_progress_fails_at_the_stall_and_keeps_the_log`.
    #[test]
    fn a_busy_store_at_the_last_release_of_a_replay_loses_no_data() {
        let dog = rel02_watchdog("a_busy_store_at_the_last_release_of_a_replay_loses_no_data");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        let bytes = noise(3000, 7);
        crash_with_an_open_file(&app, &store, &bytes);

        let busy = std::sync::atomic::AtomicBool::new(false);
        let run = rel02_run(&app, &clock, &hook, &store, crate::config::STALL_LIMIT_DEFAULT, |disk| {
            // The free of the disk at the first busy put of the recovery.
            busy.store(disk.busy_try(disk.slot_waits()), std::sync::atomic::Ordering::SeqCst);
        });
        let (content, _, ended) = rel02_read_back(&app, &clock, &store, "open.bin");
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, closed, pending, .. } = run;
        eprintln!("recovery under a busy store: {recovered:?} after {waited:?}; slot waits {slot_waits}; pending after it {pending:?}; held {}; rig {rig:?}", hook.held());
        assert_eq!(rig, None, "the rig failed");
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(busy.into_inner() && slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the release");
        assert!(waited >= REL02_HAND_BACK, "no put of the recovery waited its hand-back: the store was not busy for it ({waited:?})");
        match &content {
            Ok(got) => assert!(*got == bytes, "open.bin lost its bytes: {} bytes read, {} written; the recovery gave {recovered:?}", got.len(), bytes.len()),
            Err(e) => panic!("open.bin does not read: {e}; the recovery gave {recovered:?}"),
        }
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        assert!(recovered.is_ok(), "the release must wait for the busy store and the recovery must end Ok: {recovered:?}");
        assert_eq!(pending, Ok(0), "the commit of the recovery must cover the log");
    }

    /// A writer of the branch `b` commits the file `t.bin` with `old`, then
    /// logs an open with `O_TRUNC` and a write of `new` at 0 (the records
    /// that these requests log), syncs the log and crashes. The records go
    /// in with `log_op`: the live truncate would put the empty manifest page,
    /// and the test needs that page to be new at the replay.
    fn crash_with_a_logged_truncate(app: &crate::App, store: &Path, clock: &storage_engine::ManualClock, old: &[u8], new: &[u8]) {
        use crate::oplog::{Op, Record};
        let (meta, io, log) = load_store_on(app, store, WalConfig::PerOp, None, NODE_CACHE_BYTES, Some("b"), None).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
        let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(&fs, 1, "t.bin", 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
            panic!("create t.bin")
        };
        assert!(matches!(handlers::handle_write(&fs, fh, 0, old), handlers::WriteResult::Ok(_)), "write t.bin");
        assert!(matches!(handlers::handle_release(&fs, ino, fh), handlers::EmptyResult::Ok), "release t.bin");
        clock.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.commit_cut()).expect("the commit of the old version");
        let time = (1_700_000_000, 0);
        fs.meta().log_op(Record { time, op: Op::Truncate { ino } }.encode());
        fs.meta().log_op(Record { time, op: Op::Write { ino, offset: 0, data: new.to_vec() } }.encode());
        fs.meta().flush_wal().unwrap();
        drop(fs);
        drop(log);
    }

    /// #847: the replay at the next start opens `t.bin` with `O_TRUNC`, and
    /// the put of the empty manifest page meets a busy store: two helpers
    /// keep both upload slots full, the open packs are at their object cap,
    /// and a put gives up at the slot stall (1 s; the replay has no
    /// hand-back). Since Phase 71 the open waits on the retry while the store
    /// makes progress (D-10). Here the disk stays held for the whole
    /// recovery (no progress), so the open gives up at the stall limit of the
    /// recovery (7 s). A truncate that did not replay must fail the replay,
    /// so the log stays. Before #847 the replay skipped the truncate, wrote
    /// the new bytes on the old ones, and the commit of the replay kept the
    /// old size. The next start, with a free disk, replays the log and reads
    /// the new content.
    #[test]
    fn a_busy_truncate_in_a_replay_keeps_the_log_and_the_next_start_reads_the_new_content() {
        const STALL: Duration = Duration::from_secs(1);
        const STALL_LIMIT: Duration = Duration::from_secs(7);
        let dog = rel02_watchdog("a_busy_truncate_in_a_replay_keeps_the_log_and_the_next_start_reads_the_new_content");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let tuning = storage_engine::Tuning { pack_objects: 4, slot_stall: STALL, ..r4_tuning() };
        let app = crate::App::builder(crate::Config::default())
            .clock(clock.clone())
            .tuning(tuning)
            .backend(Arc::new(Arc::clone(&hook)))
            .build()
            .unwrap();
        let (_dir, store) = r4_store(&app);
        let (old, new) = (noise(64 << 10, 11), noise(3000, 12));
        crash_with_a_logged_truncate(&app, &store, &clock, &old, &new);

        let run = rel02_run_with(&app, &clock, &hook, &store, STALL_LIMIT, None, |disk| {
            // No progress: the disk stays held until the recovery returns.
            disk.sleep_until(REL02_EVENT);
        });
        let (content, _, ended) = rel02_read_back(&app, &clock, &store, "t.bin");
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, closed, pending, .. } = run;
        eprintln!(
            "recovery with a busy truncate: {recovered:?} after {waited:?}; slot waits {slot_waits}; pending {pending:?}; next start: {}",
            match &content { Ok(c) => format!("{} bytes, new={}", c.len(), *c == new), Err(e) => e.clone() }
        );
        assert_eq!(rig, None, "the rig failed");
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(slot_waits >= 1, "no put of the recovery waited the slot stall: the store was not busy for the truncate");
        // The data first: a replay that drops the truncate ends Ok on a free
        // store, and its commit keeps the old size and the old tail (#847).
        match &content {
            Ok(got) => assert!(*got == new, "t.bin must hold the 3000 new bytes after the truncate: {} bytes read; the recovery gave {recovered:?}", got.len()),
            Err(e) => panic!("t.bin does not read: {e}; the recovery gave {recovered:?}"),
        }
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        assert_eq!(pending, Ok(2), "the failed recovery must keep the truncate and the write in the log");
        let Err(e) = &recovered else { panic!("the recovery on a held disk must fail at the truncate: {recovered:?}") };
        assert!(e.contains("write log replay failed: write log record 0 (truncate) did not replay: errno 5"), "the error must name the truncate: {e}");
        assert!(e.contains("made no progress for 7 s") && e.contains("the write log stays as it was"), "the error must name the stall and keep the log: {e}");
        assert!(
            waited >= STALL_LIMIT && waited < STALL_LIMIT + crate::retry::PAUSE_MAX,
            "the recovery must fail at the stall limit {STALL_LIMIT:?} (within one pause), not at the first busy result: {waited:?}"
        );
    }

    /// D-10 check 1 (Phase 71): the rig of the #847 test, but the replay must
    /// wait. The put of the empty manifest page of the `O_TRUNC` open meets a
    /// busy store (two helpers keep both upload slots full, the open packs are
    /// at their object cap, no hand-back) and gives up at the slot stall
    /// (1 s). The disk is free at that give-up: store progress well before the
    /// stall limit of the replay (7 s). So the replay tries the open again,
    /// applies the truncate and the write, and the recovery ends `Ok`. On the
    /// phase base the #847 rule fails the replay at the first busy result of
    /// the open (no wait): the log stays, so no byte is lost.
    #[test]
    fn replay_truncate_whose_o_trunc_open_meets_a_busy_store_waits() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        use storage_engine::Clock as _;
        const STALL: Duration = Duration::from_secs(1);
        const STALL_LIMIT: Duration = Duration::from_secs(7);
        const STEP: Duration = Duration::from_millis(10);

        // No unbounded wait: abort the process if the test does not end.
        let (dog, dog_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            // real time: watchdog: the real-time bound of a test that hangs
            if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = dog_rx.recv_timeout(Duration::from_secs(120)) {
                eprintln!("replay_truncate_whose_o_trunc_open_meets_a_busy_store_waits: no finish after 120 s");
                std::process::abort();
            }
        });

        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let tuning = storage_engine::Tuning { pack_objects: 4, slot_stall: STALL, ..r4_tuning() };
        let app = crate::App::builder(crate::Config::default())
            .clock(clock.clone())
            .tuning(tuning)
            .backend(Arc::new(Arc::clone(&hook)))
            .build()
            .unwrap();
        let (_dir, store) = r4_store(&app);
        let (old, new) = (noise(64 << 10, 11), noise(3000, 12));
        crash_with_a_logged_truncate(&app, &store, &clock, &old, &new);

        // The steps of `start` up to the recovery of the log.
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let opened = check_writable(&app, &store).unwrap();
        let (io, log) = open_branch_io(&app, &store, "b", None, None, NODE_CACHE_BYTES, None).unwrap();
        let cs = Arc::clone(io.lock().unwrap().store());
        let state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log)).unwrap();
        assert!(state.pending >= 2, "the log holds the truncate and the write: {}", state.pending);
        let opts = crate::mount_target::RecoverOpts {
            hash: None,
            wal_config: WalConfig::PerOp,
            meta_cache_size: NODE_CACHE_BYTES,
            zstd_level: args.zstd_level,
            dirty: &args.dirty,
            header: opened.header.as_ref(),
            message: None,
            stall_limit: STALL_LIMIT,
            hook: None,
            step_policy: crate::step_policy::policy_of(crate::config::STEP_FALLBACK_DEFAULT),
        };

        // Ends the hold and stops the helpers, also on a panic.
        struct EndHold<'a>(&'a ReplayHook, &'a AtomicBool);
        impl Drop for EndHold<'_> {
            fn drop(&mut self) {
                self.1.store(true, SeqCst);
                self.0.hold_writes(false);
            }
        }
        let (stop, freed) = (AtomicBool::new(false), AtomicBool::new(false));
        let (recovered, counted) = std::thread::scope(|s| {
            let _end = EndHold(&hook, &stop);
            hook.hold_writes(true);
            // Two helpers put until each one has filled a pack: both uploads
            // park in the held disk and take the two upload slots.
            for h in 0..2u64 {
                let (cs, stop) = (&cs, &stop);
                s.spawn(move || {
                    // A short hand-back: a put of a helper that finds no slot gives up quickly.
                    let _hand_back = storage_engine::HandBack::enter(Some(Duration::from_millis(100)));
                    let mut n = 0u64;
                    while !stop.load(SeqCst) {
                        // An error is a busy store: the loop looks at `stop`.
                        let _ = cs.put(&noise(256 << 10, (h << 40) | n));
                        n += 1;
                    }
                });
            }
            if !hook.wait_parked(2) {
                return (Err("the two uploads of the helpers did not park".to_owned()), 0);
            }
            let filled = clock.drive(STEP, Duration::from_secs(60), || {
                let _hand_back = storage_engine::HandBack::enter(Some(Duration::from_millis(100)));
                fill_to_the_cap(&cs)
            });
            if let Err(e) = filled {
                return (Err(e), 0);
            }
            // After the fill: its hand-backs count on `slot_wait` too.
            let slot_waits = cs.busy_counters().snapshot().slot_wait;
            // The disk is free at an event: the put of the truncate gave up
            // (it counts one slot wait). The thread is a tracked loop of the
            // clock (as in the #847 test): the clock does not move while it
            // frees the disk and waits for the held uploads to end, so the
            // replay tries the open again on a store with free slots.
            let (hook, stop, cs, clock, freed) = (&hook, &stop, &cs, &clock, &freed);
            let (tracked_tx, tracked) = std::sync::mpsc::channel();
            s.spawn(move || {
                let _track = clock.track("the free of the disk at the give-up of the busy truncate");
                tracked_tx.send(()).ok();
                let start = clock.now();
                while cs.busy_counters().snapshot().slot_wait == slot_waits && clock.now() - start < Duration::from_secs(60) {
                    clock.sleep(STEP);
                }
                let ended = cs.progress();
                stop.store(true, SeqCst);
                hook.hold_writes(false);
                let t = std::time::Instant::now();
                while cs.progress() < ended + 2 && t.elapsed() < Duration::from_secs(60) {
                    // real time: event poll: the upload ends of the store (no event)
                    std::thread::sleep(Duration::from_millis(2));
                }
                // Still a tracked loop: the clock cannot move before this store.
                freed.store(true, SeqCst);
            });
            // real time: watchdog: the thread has its track before the clock moves
            tracked.recv_timeout(Duration::from_secs(60)).expect("the free thread is tracked");
            let got = clock.drive(STEP, Duration::from_secs(60), || {
                let r = recover_pending(&store, &io, &log, &state, &opts).map(|r| r.line).map_err(|e| e.to_string());
                (r, cs.busy_counters().snapshot().slot_wait - slot_waits)
            });
            clock.advance_until(STEP, Duration::from_secs(60), || freed.load(SeqCst));
            got
        });
        drop(log);
        let closed = clock.drive(STEP, Duration::from_secs(60), || cs.close());
        drop(cs);
        drop(io);

        // The next start: it reads the file (a log that stayed replays first).
        let next = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(&app, &store, &args, None));
        let (content, ended) = match next {
            Ok(s) => {
                let content = try_read_file(&s.fs, "t.bin");
                (content, r4_end(&clock, s))
            }
            Err(e) => (Err(format!("the next start failed: {e}")), false),
        };
        drop(dog);

        eprintln!(
            "recovery with a busy truncate and a stall limit of {STALL_LIMIT:?}: {recovered:?}; slot waits {counted}; next start: {}",
            match &content { Ok(c) => format!("{} bytes, new={}", c.len(), *c == new), Err(e) => e.clone() }
        );
        // The rig: the store was busy for the truncate of the recovery.
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(counted >= 1, "no put of the recovery waited the slot stall: the store was not busy for the truncate");
        // The data: the new content, no old byte after it.
        match &content {
            Ok(got) => assert!(*got == new, "t.bin must hold the 3000 new bytes after the truncate: {} bytes read; the recovery gave {recovered:?}", got.len()),
            Err(e) => panic!("t.bin does not read: {e}; the recovery gave {recovered:?}"),
        }
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        // The behaviour of Phase 71: the busy open waited while the store
        // made progress, and the recovery ended Ok.
        assert!(recovered.is_ok(), "the recovery must wait for the busy truncate and end Ok: {recovered:?}");
    }

    // ── REL-02: a replay on a busy store waits (Phase 71, D-10 to D-13) ──

    /// The hand-back of the replay thread of the REL-02 rig (as in the #793
    /// test): a put that finds no slot gives the busy result after it.
    const REL02_HAND_BACK: Duration = Duration::from_millis(100);
    /// The step of the clock in the REL-02 rig.
    const REL02_STEP: Duration = Duration::from_millis(10);
    /// The most clock time of one wait of a disk script for an event.
    const REL02_EVENT: Duration = Duration::from_secs(60);

    /// What a disk script of the REL-02 rig can see and do. The script runs
    /// on a tracked loop of the clock: the clock does not move while it
    /// runs its pass.
    struct Rel02Disk<'a> {
        clock: &'a storage_engine::ManualClock,
        hook: &'a ReplayHook,
        cs: &'a chunk_store::ChunkStore,
        /// The clock time at the start of the recovery.
        start: Duration,
        /// Set when `recover_pending` returned.
        returned: &'a std::sync::atomic::AtomicBool,
    }

    impl Rel02Disk<'_> {
        /// The puts of the store that ended busy at a slot wait (a give-up
        /// of a hand-back or of the slot stall).
        fn slot_waits(&self) -> u64 {
            self.cs.busy_counters().snapshot().slot_wait
        }

        fn returned(&self) -> bool {
            self.returned.load(std::sync::atomic::Ordering::SeqCst)
        }

        /// Sleep on the clock until `at` after the start of the recovery.
        /// False when the recovery returned before that time.
        fn sleep_until(&self, at: Duration) -> bool {
            use storage_engine::Clock as _;
            while self.clock.now() < self.start + at {
                if self.returned() {
                    return false;
                }
                self.clock.sleep(REL02_STEP);
            }
            !self.returned()
        }

        /// Wait on the clock until a put of the store ends busy after the
        /// count `seen` of [`Self::slot_waits`]. The recovery then goes to a
        /// pause (or returns). False when no busy put came before the
        /// recovery returned, or for `REL02_EVENT`.
        fn busy_try(&self, seen: u64) -> bool {
            use storage_engine::Clock as _;
            let from = self.clock.now();
            loop {
                if self.slot_waits() != seen {
                    return true;
                }
                if self.returned() || self.clock.now() - from >= REL02_EVENT {
                    return false;
                }
                self.clock.sleep(REL02_STEP);
            }
        }

        /// One round of store progress (the model is `upload_round` of
        /// `store_busy_tests.rs`): the held pack writes go on until an upload
        /// ends, then the disk holds again, the helpers fill both upload
        /// slots again and the open packs are at their object cap again. Call
        /// it only while the recovery sleeps in a pause (after `busy_try`).
        fn round(&self) -> Result<(), String> {
            let before = self.cs.progress();
            self.hook.hold_writes(false);
            let t = std::time::Instant::now();
            while self.cs.progress() == before {
                if t.elapsed() >= HOLD_CAP {
                    return Err("no held upload ended in a round".to_owned());
                }
                // real time: event poll: the upload ends of the store (no event)
                std::thread::sleep(Duration::from_millis(1));
            }
            self.hook.hold_writes(true);
            if !self.hook.wait_parked(2) {
                return Err("the helpers did not fill both upload slots again".to_owned());
            }
            let _hand_back = storage_engine::HandBack::enter(Some(REL02_HAND_BACK));
            fill_to_the_cap(self.cs)
        }
    }

    /// What a run of the REL-02 rig saw.
    struct Rel02Run {
        /// The result of `recover_pending` (its line, or its error).
        recovered: Result<String, String>,
        /// The clock time from the start of the recovery to its return.
        waited: Duration,
        /// The puts that ended busy at a slot wait during the recovery.
        slot_waits: u64,
        /// A failure of the rig (not of the code under test).
        rig: Option<String>,
        /// The close of the chunk store after the recovery.
        closed: Result<(), String>,
        /// The records of the log that no commit covers, after the recovery.
        pending: Result<usize, String>,
        /// The type of the error of the recovery, read before its text.
        typed: Typed,
    }

    /// What the chain of an error holds (owner answer Q2): `crate::is_busy_error`
    /// (the CLI exits 75 when it is true) and the stall of the first
    /// `MetaError::Busy` in the `source()` chain (`None`: no such error).
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    struct Typed {
        busy: bool,
        meta_busy: Option<Option<Duration>>,
    }

    /// The [`Typed`] of the error `e`.
    fn typed_of(e: &(dyn std::error::Error + 'static)) -> Typed {
        let mut meta_busy = None;
        let mut next = Some(e);
        while let Some(e) = next {
            if let Some(slicefs_traits::metadata::MetaError::Busy { stall, .. }) = e.downcast_ref::<slicefs_traits::metadata::MetaError>() {
                meta_busy = Some(*stall);
                break;
            }
            next = e.source();
        }
        Typed { busy: crate::is_busy_error(e), meta_busy }
    }

    /// The #793 rig for the REL-02 tests: the log of branch `b` of `store`
    /// is in place. Two helpers keep both upload slots full in the held disk
    /// of `hook`, the open packs are at their object cap, and the recovery
    /// (`recover_pending` with the stall limit `stall_limit`) runs in a
    /// `HandBack` scope of `REL02_HAND_BACK`: a put gives the busy result
    /// before the engine stall (production replay has no hand-back, research
    /// P11). `script` runs on a tracked loop of the clock from the start of
    /// the recovery. After `script` returns, the disk is free: the helpers
    /// stop, the hold ends, and the helpers end.
    fn rel02_run(
        app: &crate::App,
        clock: &Arc<storage_engine::ManualClock>,
        hook: &Arc<ReplayHook>,
        store: &Path,
        stall_limit: Duration,
        script: impl FnOnce(&Rel02Disk<'_>) + Send,
    ) -> Rel02Run {
        rel02_run_with(app, clock, hook, store, stall_limit, Some(REL02_HAND_BACK), script)
    }

    /// [`rel02_run`] with the hand-back `hand_back` of the replay thread
    /// (`None`: no hand-back, as the production replay; a put then gives
    /// the busy result at the slot stall of the store).
    fn rel02_run_with(
        app: &crate::App,
        clock: &Arc<storage_engine::ManualClock>,
        hook: &Arc<ReplayHook>,
        store: &Path,
        stall_limit: Duration,
        hand_back: Option<Duration>,
        script: impl FnOnce(&Rel02Disk<'_>) + Send,
    ) -> Rel02Run {
        rel02_run_full(app, clock, hook, store, stall_limit, hand_back, true, script)
    }

    /// [`rel02_run_with`] that closes the chunk store after the recovery
    /// only with `close`. With no close the store is dropped: a recovery
    /// that failed keeps the lease of the branch at the drop (#849), and a
    /// test can see it.
    #[allow(clippy::too_many_arguments, reason = "the rig of rel02_run_with and one switch")]
    fn rel02_run_full(
        app: &crate::App,
        clock: &Arc<storage_engine::ManualClock>,
        hook: &Arc<ReplayHook>,
        store: &Path,
        stall_limit: Duration,
        hand_back: Option<Duration>,
        close: bool,
        script: impl FnOnce(&Rel02Disk<'_>) + Send,
    ) -> Rel02Run {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
        use storage_engine::Clock as _;
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let opened = check_writable(app, store).unwrap();
        let (io, log) = open_branch_io(app, store, "b", None, None, NODE_CACHE_BYTES, None).unwrap();
        let cs = Arc::clone(io.lock().unwrap().store());
        let state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log)).unwrap();
        assert!(state.pending >= 1, "the log holds the records of the test: {}", state.pending);
        let opts = crate::mount_target::RecoverOpts {
            hash: None,
            wal_config: WalConfig::PerOp,
            meta_cache_size: NODE_CACHE_BYTES,
            zstd_level: args.zstd_level,
            dirty: &args.dirty,
            header: opened.header.as_ref(),
            message: None,
            stall_limit,
            hook: None,
            step_policy: crate::step_policy::policy_of(crate::config::STEP_FALLBACK_DEFAULT),
        };

        // Ends the hold and stops the helpers, also on a panic.
        struct EndHold<'a>(&'a ReplayHook, &'a AtomicBool);
        impl Drop for EndHold<'_> {
            fn drop(&mut self) {
                self.1.store(true, SeqCst);
                self.0.hold_writes(false);
            }
        }
        // Counts down when a helper ends.
        struct Alive<'a>(&'a AtomicUsize);
        impl Drop for Alive<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, SeqCst);
            }
        }
        let (stop, freed, returned) = (AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false));
        let alive = AtomicUsize::new(2);
        let mut run = Rel02Run {
            recovered: Err("the recovery did not run".to_owned()),
            waited: Duration::ZERO,
            slot_waits: 0,
            rig: None,
            closed: Ok(()),
            pending: Err("the recovery did not run".to_owned()),
            typed: Typed::default(),
        };
        std::thread::scope(|s| {
            let _end = EndHold(hook, &stop);
            hook.hold_writes(true);
            // Two helpers put until each one has filled a pack: both uploads
            // park in the held disk and take the two upload slots.
            for h in 0..2u64 {
                let (cs, stop, alive) = (&cs, &stop, &alive);
                s.spawn(move || {
                    let _alive = Alive(alive);
                    // A short hand-back: a put of a helper that finds no slot gives up quickly.
                    let _hand_back = storage_engine::HandBack::enter(Some(REL02_HAND_BACK));
                    let mut n = 0u64;
                    while !stop.load(SeqCst) {
                        // An error is a busy store: the loop looks at `stop`.
                        let _ = cs.put(&noise(256 << 10, (h << 40) | n));
                        n += 1;
                    }
                });
            }
            if !hook.wait_parked(2) {
                run.rig = Some("the two uploads of the helpers did not park".to_owned());
                return;
            }
            let (hook, cs, clock, stop, freed, returned, alive) = (&**hook, &cs, &**clock, &stop, &freed, &returned, &alive);
            let (recovered, typed, waited, slot_waits, rig) = clock.drive(REL02_STEP, Duration::from_secs(600), || {
                // The fill and the recovery run on this thread, with the
                // hand-back of the test. The fill is rig work: its busy put
                // hands back, so it is no give-up of the store (plan 71-18:
                // after a give-up with no progress since, a later wait ends
                // at once, and the recovery would start in that state).
                let filled = {
                    let _fill = storage_engine::HandBack::enter(Some(REL02_HAND_BACK));
                    fill_to_the_cap(cs)
                };
                let _hand_back = storage_engine::HandBack::enter(hand_back);
                if let Err(e) = filled {
                    freed.store(true, SeqCst);
                    return (Err("the recovery did not run".to_owned()), Typed::default(), Duration::ZERO, 0, Some(e));
                }
                // After the fill: its hand-backs count on `slot_wait` too.
                let slot_waits = cs.busy_counters().snapshot().slot_wait;
                let t = clock.now();
                let (tracked_tx, tracked) = std::sync::mpsc::channel();
                s.spawn(move || {
                    let _track = clock.track("the disk script of a REL-02 test");
                    tracked_tx.send(()).ok();
                    script(&Rel02Disk { clock, hook, cs, start: t, returned });
                    // The free of the disk. Still a tracked loop: the clock
                    // does not move until the helpers have ended (each one
                    // ends after its upload has ended) and `freed` is set.
                    stop.store(true, SeqCst);
                    hook.hold_writes(false);
                    let t = std::time::Instant::now();
                    while alive.load(SeqCst) > 0 && t.elapsed() < HOLD_CAP {
                        // real time: event poll: the end of the helpers (no event)
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    freed.store(true, SeqCst);
                });
                // real time: watchdog: the script has its track before the clock moves
                tracked.recv_timeout(Duration::from_secs(60)).expect("the disk script is tracked");
                let r = recover_pending(store, &io, &log, &state, &opts).map(|r| r.line);
                let typed = r.as_ref().err().map(|e| typed_of(&**e)).unwrap_or_default();
                let r = r.map_err(|e| e.to_string());
                let waited = clock.now() - t;
                let counted = cs.busy_counters().snapshot().slot_wait - slot_waits;
                returned.store(true, SeqCst);
                while !freed.load(SeqCst) {
                    clock.sleep(REL02_STEP);
                }
                (r, typed, waited, counted, None)
            });
            run.recovered = recovered;
            run.typed = typed;
            run.waited = waited;
            run.slot_waits = slot_waits;
            run.rig = rig;
        });
        run.pending = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log)).map(|s| s.pending).map_err(|e| e.to_string());
        drop(log);
        if close {
            run.closed = clock.drive(REL02_STEP, Duration::from_secs(60), || cs.close()).map_err(|e| e.to_string());
        }
        drop(cs);
        drop(io);
        run
    }

    /// What [`rel02_read_back`] saw: the bytes of the file, its inode, and
    /// whether the final commit of the start worked.
    type Rel02ReadBack = (Result<Vec<u8>, String>, Option<u64>, bool);

    /// A new start of branch `b` with `app` (a log that stayed replays
    /// first): the bytes of the file `name`, its inode, and whether the final
    /// commit of the start worked.
    fn rel02_read_back(app: &crate::App, clock: &Arc<storage_engine::ManualClock>, store: &Path, name: &str) -> Rel02ReadBack {
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        match clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(app, store, &args, None)) {
            Ok(s) => {
                let ino = match handlers::handle_lookup(&s.fs, 1, name) {
                    EntryResult::Ok(ino, _) => Some(ino),
                    _ => None,
                };
                let content = try_read_file(&s.fs, name);
                (content, ino, r4_end(clock, s))
            }
            Err(e) => (Err(format!("the next start failed: {e}")), None, false),
        }
    }

    /// The `App` of the REL-02 rig: packs of four objects (two parked uploads
    /// take both upload slots) on `clock`, with the backend `hook`.
    fn rel02_app(clock: &Arc<storage_engine::ManualClock>, hook: &Arc<ReplayHook>) -> crate::App {
        let tuning = storage_engine::Tuning { pack_objects: 4, ..r4_tuning() };
        crate::App::builder(crate::Config::default()).clock(clock.clone()).tuning(tuning).backend(Arc::new(Arc::clone(hook))).build().unwrap()
    }

    /// No unbounded wait: abort the process if the test `name` does not end
    /// before the returned sender drops.
    fn rel02_watchdog(name: &'static str) -> std::sync::mpsc::Sender<()> {
        let (dog, dog_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            // real time: watchdog: the real-time bound of a test that hangs
            if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = dog_rx.recv_timeout(Duration::from_secs(120)) {
                eprintln!("{name}: no finish after 120 s");
                std::process::abort();
            }
        });
        dog
    }

    /// A writer of the branch `b` commits the file `s.bin` with `old`, then
    /// logs a size change of it to `size` (the record of a `setattr`), syncs
    /// the log and crashes. The record goes in with `log_op`, as the request
    /// logs it: a live size change would store the new tail chunk, and the
    /// test needs that chunk to be new at the replay.
    fn crash_with_a_logged_size_change(app: &crate::App, store: &Path, clock: &storage_engine::ManualClock, old: &[u8], size: u64) {
        use crate::oplog::{Op, Record};
        let (meta, io, log) = load_store_on(app, store, WalConfig::PerOp, None, NODE_CACHE_BYTES, Some("b"), None).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
        let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(&fs, 1, "s.bin", 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
            panic!("create s.bin")
        };
        assert!(matches!(handlers::handle_write(&fs, fh, 0, old), handlers::WriteResult::Ok(_)), "write s.bin");
        assert!(matches!(handlers::handle_release(&fs, ino, fh), handlers::EmptyResult::Ok), "release s.bin");
        clock.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.commit_cut()).expect("the commit of s.bin");
        let op = Op::Setattr { ino, mode: None, uid: None, gid: None, size: Some(size), atime: None, mtime: None };
        fs.meta().log_op(Record { time: (1_700_000_000, 0), op }.encode());
        fs.meta().flush_wal().unwrap();
        drop(fs);
        drop(log);
    }

    /// D-10 check 2: the replay of a size change (`setattr` with a size)
    /// puts the new tail chunk, so it can meet a busy store. The disk is held
    /// past one hand-back and is free 59 s later (store progress, under the
    /// stall limit of 60 s). The replay must wait and end `Ok`, and the file
    /// must read as the first 3000 bytes. On the phase base the first busy
    /// result fails the replay (`(setattr) did not replay`); the log stays.
    #[test]
    fn a_busy_setattr_size_in_a_replay_waits() {
        const FREE_AT: Duration = Duration::from_secs(59);
        let dog = rel02_watchdog("a_busy_setattr_size_in_a_replay_waits");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        let old = noise(8000, 21);
        crash_with_a_logged_size_change(&app, &store, &clock, &old, 3000);

        let run = rel02_run(&app, &clock, &hook, &store, crate::config::STALL_LIMIT_DEFAULT, |disk| {
            disk.sleep_until(FREE_AT);
        });
        let (content, _, ended) = rel02_read_back(&app, &clock, &store, "s.bin");
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, closed, .. } = run;
        eprintln!("busy setattr: {recovered:?} after {waited:?}; slot waits {slot_waits}; held {}; rig {rig:?}", hook.held());
        assert_eq!(rig, None, "the rig failed");
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the size change");
        match &content {
            Ok(got) => assert!(got[..] == old[..3000], "s.bin must hold the first 3000 bytes: {} bytes read; the recovery gave {recovered:?}", got.len()),
            Err(e) => panic!("s.bin does not read: {e}; the recovery gave {recovered:?}"),
        }
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        assert!(recovered.is_ok(), "the recovery must wait for the busy size change and end Ok: {recovered:?}");
        assert!(waited >= FREE_AT, "the recovery ended at {waited:?}, before the disk was free at {FREE_AT:?}");
    }

    /// D-10 (`Op::Write`): the replay of a write of 256 KiB of noise to a new
    /// file streams its chunks to the store during the record, so the
    /// `Write` arm meets the busy store before the release at the end of the
    /// log. The disk is held past one hand-back and is free 6 s later (store
    /// progress under the stall limit of the recovery, 7 s here). The small
    /// write and the short limit keep the work of the test small: with 4 MiB
    /// and 60 s (57 tries) it passed the 120 s real-time bound of its
    /// watchdog in a parallel suite run. A busy write applied nothing, so the replay
    /// tries it again: the recovery must end `Ok` after the free, and the
    /// file must read back in full. Before Plan 71-07 the first busy result
    /// of the write failed the replay (`(write) did not replay`); the log
    /// stayed.
    #[test]
    fn a_busy_write_in_a_replay_is_tried_again() {
        const STALL_LIMIT: Duration = Duration::from_secs(7);
        const FREE_AT: Duration = Duration::from_secs(6);
        let dog = rel02_watchdog("a_busy_write_in_a_replay_is_tried_again");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        let bytes = noise(256 << 10, 25);
        crash_with_an_open_file(&app, &store, &bytes);

        let run = rel02_run(&app, &clock, &hook, &store, STALL_LIMIT, |disk| {
            disk.sleep_until(FREE_AT);
        });
        let (content, _, ended) = rel02_read_back(&app, &clock, &store, "open.bin");
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, closed, pending, .. } = run;
        eprintln!("busy write: {recovered:?} after {waited:?}; slot waits {slot_waits}; pending {pending:?}; held {}; rig {rig:?}", hook.held());
        assert_eq!(rig, None, "the rig failed");
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the write");
        match &content {
            Ok(got) => assert!(*got == bytes, "open.bin lost its bytes: {} bytes read, {} written; the recovery gave {recovered:?}", got.len(), bytes.len()),
            Err(e) => panic!("open.bin does not read: {e}; the recovery gave {recovered:?}"),
        }
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        assert!(recovered.is_ok(), "the recovery must wait for the busy write and end Ok: {recovered:?}");
        assert!(waited >= FREE_AT, "the recovery ended at {waited:?}, before the disk was free at {FREE_AT:?}");
        assert_eq!(pending, Ok(0), "the commit of the recovery must cover the log");
    }

    /// A writer of the branch `b` logs the create of the symbolic link `l`
    /// in the root to `target` (the record of a `symlink`, with a free inode
    /// number), syncs the log and crashes. The record goes in with `log_op`:
    /// a live symlink would store the target, and the test needs the target
    /// to be new at the replay.
    fn crash_with_a_logged_symlink(app: &crate::App, store: &Path, target: &str) {
        use crate::oplog::{Op, Record};
        let (meta, io, log) = load_store_on(app, store, WalConfig::PerOp, None, NODE_CACHE_BYTES, Some("b"), None).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
        let op = Op::Symlink { parent: 1, name: "l".into(), target: target.into(), uid: 501, gid: 20, ino: 1000 };
        fs.meta().log_op(Record { time: (1_700_000_000, 0), op }.encode());
        fs.meta().flush_wal().unwrap();
        drop(fs);
        drop(log);
    }

    /// D-10 (`Op::Symlink`): the replay of a symlink stores its target like
    /// file content (a content chunk and a manifest page, before the entry:
    /// #830), so it can meet a busy store. The disk is held past one
    /// hand-back and is free 59 s later (store progress under the stall
    /// limit of 60 s). A busy try made no entry, so the replay tries it
    /// again: the recovery must end `Ok` after the free, and a new start
    /// must read the target. Before Plan 71-07 the first busy result of the
    /// symlink failed the replay (`(symlink) did not replay`); the log
    /// stayed.
    #[test]
    fn a_busy_symlink_in_a_replay_is_tried_again() {
        const FREE_AT: Duration = Duration::from_secs(59);
        const TARGET: &str = "the/target/of/the/busy/symlink/of/the/replay";
        let dog = rel02_watchdog("a_busy_symlink_in_a_replay_is_tried_again");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        crash_with_a_logged_symlink(&app, &store, TARGET);

        let run = rel02_run(&app, &clock, &hook, &store, crate::config::STALL_LIMIT_DEFAULT, |disk| {
            disk.sleep_until(FREE_AT);
        });
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let (link, ended) = match clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(&app, &store, &args, None)) {
            Ok(s) => {
                let link = match handlers::handle_lookup(&s.fs, 1, "l") {
                    EntryResult::Ok(ino, _) => match handlers::handle_readlink(&s.fs, ino) {
                        DataResult::Ok(t) => Ok(t),
                        DataResult::Error(e) => Err(format!("readlink l: errno {e}")),
                    },
                    EntryResult::Error(e) => Err(format!("lookup l: errno {e}")),
                };
                (link, r4_end(&clock, s))
            }
            Err(e) => (Err(format!("the next start failed: {e}")), false),
        };
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, closed, pending, .. } = run;
        eprintln!("busy symlink: {recovered:?} after {waited:?}; slot waits {slot_waits}; pending {pending:?}; held {}; rig {rig:?}", hook.held());
        assert_eq!(rig, None, "the rig failed");
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the symlink");
        assert_eq!(link, Ok(TARGET.as_bytes().to_vec()), "a new start must read the target of l; the recovery gave {recovered:?}");
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        assert!(recovered.is_ok(), "the recovery must wait for the busy symlink and end Ok: {recovered:?}");
        assert!(waited >= FREE_AT, "the recovery ended at {waited:?}, before the disk was free at {FREE_AT:?}");
        assert_eq!(pending, Ok(0), "the commit of the recovery must cover the log");
    }

    /// REL-02 (D-12): a replay on a busy store waits while the store makes
    /// progress. The file of the log (20000 bytes) must be put by the replay.
    /// A script gives one round of store progress every `ROUND` for five
    /// rounds (each in a pause of the recovery, with both slots full again
    /// before its next try), then frees the disk. `ROUND` is 58 s: a round
    /// comes at most one pause and one hand-back after its time, so the
    /// progress of the store is never 60 s (the stall limit) apart. The
    /// recovery must end `Ok` after the free (6 x 58 s, more than 5 x 59 s
    /// of the plan), and the file must read back in full. On the phase base
    /// the first busy result fails the replay.
    #[test]
    fn rel02_a_replay_waits_on_a_busy_store_through_five_rounds() {
        const ROUND: Duration = Duration::from_secs(58);
        const ROUNDS: u32 = 5;
        const FREE_AT: Duration = Duration::from_secs(58 * 6);
        let dog = rel02_watchdog("rel02_a_replay_waits_on_a_busy_store_through_five_rounds");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        let bytes = noise(20000, 22);
        crash_with_an_open_file(&app, &store, &bytes);

        let rounds = std::sync::atomic::AtomicU32::new(0);
        let round_error = Mutex::new(None::<String>);
        let run = rel02_run(&app, &clock, &hook, &store, crate::config::STALL_LIMIT_DEFAULT, |disk| {
            for k in 1..=ROUNDS {
                if !disk.sleep_until(ROUND * k) || !disk.busy_try(disk.slot_waits()) {
                    return;
                }
                if let Err(e) = disk.round() {
                    *round_error.lock().unwrap() = Some(e);
                    return;
                }
                rounds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            disk.sleep_until(FREE_AT);
        });
        let (content, _, ended) = rel02_read_back(&app, &clock, &store, "open.bin");
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, closed, .. } = run;
        let rounds = rounds.into_inner();
        let round_error = round_error.into_inner().unwrap();
        eprintln!("busy replay with rounds: {recovered:?} after {waited:?}; rounds {rounds}; slot waits {slot_waits}; held {}; rig {rig:?} {round_error:?}", hook.held());
        assert_eq!(rig, None, "the rig failed");
        assert_eq!(round_error, None, "a round of the disk script failed");
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the replay");
        match &content {
            Ok(got) => assert!(*got == bytes, "open.bin lost its bytes: {} bytes read, {} written; the recovery gave {recovered:?}", got.len(), bytes.len()),
            Err(e) => panic!("open.bin does not read: {e}; the recovery gave {recovered:?}"),
        }
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        assert!(recovered.is_ok(), "the recovery must wait while the store makes progress and end Ok: {recovered:?}");
        assert_eq!(rounds, ROUNDS, "the recovery did not wait through all the rounds");
        assert!(waited >= FREE_AT, "the recovery ended at {waited:?}, before the disk was free at {FREE_AT:?}");
    }

    /// The rig of the two stall tests (REL-02 D-11, WR-05 D-13): the log has
    /// `open.bin` (3000 bytes, so the release at the end of the replay makes
    /// the puts), the disk stays held with no progress until the recovery
    /// returns, and the recovery has the stall limit `stall_limit`. Returns
    /// the run, the bytes, and what a new start with a free store reads.
    fn rel02_stall_run(name: &'static str, stall_limit: Duration) -> (Rel02Run, Vec<u8>, Rel02ReadBack, usize) {
        let dog = rel02_watchdog(name);
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        let bytes = noise(3000, 23);
        crash_with_an_open_file(&app, &store, &bytes);
        let run = rel02_run(&app, &clock, &hook, &store, stall_limit, |disk| {
            // No progress: the disk stays held until the recovery returns.
            disk.sleep_until(REL02_EVENT);
        });
        let next = rel02_read_back(&app, &clock, &store, "open.bin");
        drop(dog);
        (run, bytes, next, hook.held())
    }

    /// REL-02 (D-11): with no store progress the replay fails at the stall
    /// limit (7 s here), not at the first busy result. The error names the
    /// inode and the reason, and the first run marks nothing as replayed: a
    /// new start with a free store reads the file back in full. On the phase
    /// base the error comes at about one hand-back, with the text "did not
    /// replay: errno 5".
    #[test]
    fn rel02_a_replay_with_no_progress_fails_at_the_stall_and_keeps_the_log() {
        const STALL_LIMIT: Duration = Duration::from_secs(7);
        let (run, bytes, (content, ino, ended), held) = rel02_stall_run("rel02_a_replay_with_no_progress_fails_at_the_stall_and_keeps_the_log", STALL_LIMIT);
        let Rel02Run { recovered, waited, slot_waits, rig, closed, pending, .. } = run;
        // The create and the write of `open.bin`: no commit covers them.
        assert_eq!(pending, Ok(2), "the failed recovery must keep the whole log");
        eprintln!("busy replay with no progress: {recovered:?} after {waited:?}; slot waits {slot_waits}; held {held}; rig {rig:?}");
        assert_eq!(rig, None, "the rig failed");
        assert!(held >= 2, "no pack write was held: the disk was not slow");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the replay");
        match &content {
            Ok(got) => assert!(*got == bytes, "open.bin lost its bytes: {} bytes read, {} written; the recovery gave {recovered:?}", got.len(), bytes.len()),
            Err(e) => panic!("open.bin does not read: {e}; the recovery gave {recovered:?}"),
        }
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        let ino = ino.expect("the inode of open.bin");
        let Err(e) = &recovered else { panic!("the recovery on a held disk must fail: {recovered:?}") };
        assert!(e.contains(&format!("inode {ino}")), "the error must name the inode {ino}: {e}");
        assert!(e.contains("made no progress for"), "the error must name the stall: {e}");
        assert!(
            waited >= STALL_LIMIT && waited < STALL_LIMIT + crate::retry::PAUSE_MAX,
            "the recovery must fail at the stall limit {STALL_LIMIT:?} (within one pause): it failed after {waited:?}"
        );
    }

    /// REL-02 (D-11, D-12): the log leaves two files open, so the end of
    /// the replay releases two handles. With no store progress the first
    /// release gives up at the stall limit (7 s here). The replay fails
    /// then: the other handle is only detached, so the recovery fails at one
    /// stall limit, not at one for each handle. A new start with a free
    /// store reads both files back in full.
    #[test]
    fn rel02_a_replay_with_two_open_files_gives_up_at_one_stall_limit() {
        const STALL_LIMIT: Duration = Duration::from_secs(7);
        let dog = rel02_watchdog("rel02_a_replay_with_two_open_files_gives_up_at_one_stall_limit");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        let (a, b) = (noise(3000, 26), noise(3000, 27));
        crash_with_open_files(&app, &store, &[("a.bin", &a), ("b.bin", &b)]);
        let run = rel02_run(&app, &clock, &hook, &store, STALL_LIMIT, |disk| {
            // No progress: the disk stays held until the recovery returns.
            disk.sleep_until(4 * STALL_LIMIT);
        });
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let (content, ended) = match clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(&app, &store, &args, None)) {
            Ok(s) => {
                let content = (try_read_file(&s.fs, "a.bin"), try_read_file(&s.fs, "b.bin"));
                (content, r4_end(&clock, s))
            }
            Err(e) => ((Err(format!("the next start failed: {e}")), Err(String::new())), false),
        };
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, closed, pending, .. } = run;
        eprintln!("busy replay of two open files: {recovered:?} after {waited:?}; slot waits {slot_waits}; pending {pending:?}; held {}; rig {rig:?}", hook.held());
        assert_eq!(rig, None, "the rig failed");
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the replay");
        assert_eq!(pending, Ok(4), "the failed recovery must keep the whole log (two creates, two writes)");
        assert_eq!(content, (Ok(a), Ok(b)), "a new start must read both files in full; the recovery gave {recovered:?}");
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        let Err(e) = &recovered else { panic!("the recovery on a held disk must fail: {recovered:?}") };
        assert!(e.contains("made no progress for 7 s"), "the error must name the stall: {e}");
        assert!(
            waited >= STALL_LIMIT && waited < STALL_LIMIT + crate::retry::PAUSE_MAX,
            "the recovery must fail at one stall limit {STALL_LIMIT:?} (within one pause), not one for each handle: it failed after {waited:?}"
        );
    }

    /// D-11 (M10), the rule of `replay_log` itself: a replay that gives up
    /// at the end of the log (the release of `open.bin` meets a busy store
    /// with no progress for the stall limit, 2 s here) marks nothing as
    /// replayed (`note_replayed`). So a commit of the same file system after
    /// the free of the store does not cover the log: both records stay. The
    /// mount never makes that commit (`recover_pending` returns the error
    /// and drops the file system: a commit would also put the half replay in
    /// the head, and the next start could not replay the create again), so
    /// only this test sees the mark. The busy store is the REL-02 rig: two
    /// helpers keep both upload slots full in the held disk, and the replay
    /// thread hands back after `REL02_HAND_BACK`.
    #[test]
    fn a_failed_replay_marks_nothing_as_replayed() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
        use storage_engine::Clock as _;
        const STALL_LIMIT: Duration = Duration::from_secs(2);
        let dog = rel02_watchdog("a_failed_replay_marks_nothing_as_replayed");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        crash_with_an_open_file(&app, &store, &noise(3000, 28));

        // The steps of `recover_pending` up to the replay.
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let opened = check_writable(&app, &store).unwrap();
        let (io, log) = open_branch_io(&app, &store, "b", None, None, NODE_CACHE_BYTES, None).unwrap();
        let cs = Arc::clone(io.lock().unwrap().store());
        let state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log)).unwrap();
        assert_eq!(state.pending, 2, "the log holds the create and the write");
        let opts = crate::mount_target::RecoverOpts {
            hash: None,
            wal_config: WalConfig::PerOp,
            meta_cache_size: NODE_CACHE_BYTES,
            zstd_level: args.zstd_level,
            dirty: &args.dirty,
            header: opened.header.as_ref(),
            message: None,
            stall_limit: STALL_LIMIT,
            hook: None,
            step_policy: crate::step_policy::policy_of(crate::config::STEP_FALLBACK_DEFAULT),
        };
        let meta = open_meta(&store, &io, &log, state.head, state.note.clone(), opts.header, opts.wal_config.clone(), None).unwrap();
        let fs = recovery_fs(meta, &io, &store, &opts);

        // Ends the hold and stops the helpers, also on a panic.
        struct EndHold<'a>(&'a ReplayHook, &'a AtomicBool);
        impl Drop for EndHold<'_> {
            fn drop(&mut self) {
                self.1.store(true, SeqCst);
                self.0.hold_writes(false);
            }
        }
        let (stop, alive) = (AtomicBool::new(false), AtomicUsize::new(2));
        let replayed = std::thread::scope(|s| {
            let _end = EndHold(&hook, &stop);
            hook.hold_writes(true);
            for h in 0..2u64 {
                let (cs, stop, alive) = (&cs, &stop, &alive);
                s.spawn(move || {
                    let _hand_back = storage_engine::HandBack::enter(Some(REL02_HAND_BACK));
                    let mut n = 0u64;
                    while !stop.load(SeqCst) {
                        // An error is a busy store: the loop looks at `stop`.
                        let _ = cs.put(&noise(256 << 10, (h << 40) | n));
                        n += 1;
                    }
                    alive.fetch_sub(1, SeqCst);
                });
            }
            assert!(hook.wait_parked(2), "the two uploads of the helpers did not park");
            clock.drive(REL02_STEP, Duration::from_secs(60), || {
                let r = {
                    let _hand_back = storage_engine::HandBack::enter(Some(REL02_HAND_BACK));
                    fill_to_the_cap(&cs).map(|()| crate::oplog::replay_log(&fs, &log))
                };
                // The free of the disk, on a tracked thread: the clock does
                // not move until the helpers have ended (each one ends after
                // its upload ended in real time), as in `rel02_run`.
                std::thread::scope(|f| {
                    f.spawn(|| {
                        let _track = clock.track("the free of the disk of the M10 test");
                        stop.store(true, SeqCst);
                        hook.hold_writes(false);
                        let t = std::time::Instant::now();
                        while alive.load(SeqCst) > 0 && t.elapsed() < HOLD_CAP {
                            // real time: event poll: the end of the helpers (no event)
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    });
                });
                r
            })
        });
        let replayed = replayed.expect("the fill of the open packs");
        let Err(e) = &replayed else { panic!("the replay must give up at the release: {replayed:?}") };
        assert!(e.starts_with("the release of inode ") && e.contains("made no progress for 2 s"), "the give-up of the release: {e}");
        let committed = clock.drive(REL02_STEP, Duration::from_secs(60), || fs.meta().begin_commit_with(None).and_then(|p| fs.meta().finish_commit_outcome(p)));
        assert!(committed.is_ok(), "the commit after the failed replay: {committed:?}");
        let pending = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log)).unwrap().pending;
        let _ = fs.meta().shutdown_wal();
        drop(fs);
        drop(log);
        assert!(clock.drive(REL02_STEP, Duration::from_secs(60), || cs.close()).is_ok(), "the chunk store closes");
        drop(cs);
        drop(io);
        drop(dog);
        assert_eq!(pending, 2, "a failed replay must mark nothing as replayed: a commit after it covered the log");
    }

    /// REL-02 (D-12, pitfall 5): a stop ends the replay at once and keeps
    /// the log. The disk is held. In the first pause of the recovery (after
    /// its first busy put) the script sets the process part of the stop flag
    /// of the `App` (the path of a first stop signal; it reaches the store of
    /// the recovery file system). The recovery must fail with the stop text
    /// and with no clock move after the stop. The process part never resets,
    /// so a new `App` on the same clock, backend and folder reads the file
    /// back in full. On the phase base the text differs, and the error comes
    /// before any pause.
    #[test]
    fn rel02_a_stop_ends_the_replay_at_once_and_keeps_the_log() {
        use storage_engine::Clock as _;
        let dog = rel02_watchdog("rel02_a_stop_ends_the_replay_at_once_and_keeps_the_log");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        let bytes = noise(3000, 24);
        crash_with_an_open_file(&app, &store, &bytes);

        // (set before the stop, set after it, the clock at the stop)
        let seen = Mutex::new(None::<(bool, bool, Duration)>);
        // The recovery returned while the script still held the clock.
        let returned_in_hold = std::sync::atomic::AtomicBool::new(false);
        let run = rel02_run(&app, &clock, &hook, &store, crate::config::STALL_LIMIT_DEFAULT, |disk| {
            if !disk.busy_try(disk.slot_waits()) {
                return;
            }
            let before = disk.cs.stop_flag().is_set();
            app.stop_flag().stop_process();
            let after = disk.cs.stop_flag().is_set();
            *seen.lock().unwrap() = Some((before, after, disk.clock.now()));
            // Still a tracked loop: the clock does not move while this
            // waits for the return of the recovery. The bound is below the
            // settle cap of the clock (60 s), so a replay that does not stop
            // fails at the assert below, not at a panic of the clock.
            let t = std::time::Instant::now();
            while !disk.returned() && t.elapsed() < Duration::from_secs(30) {
                // real time: event poll: the return of the recovery (no event)
                std::thread::sleep(Duration::from_millis(1));
            }
            returned_in_hold.store(disk.returned(), std::sync::atomic::Ordering::SeqCst);
        });
        // A new `App`: the process part of the stop flag of `app` stays set.
        let next_app = rel02_app(&clock, &hook);
        let (content, _, ended) = rel02_read_back(&next_app, &clock, &store, "open.bin");
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, closed, pending, .. } = run;
        assert_eq!(pending, Ok(2), "the stopped recovery must keep the whole log");
        let seen = seen.into_inner().unwrap();
        let returned_in_hold = returned_in_hold.into_inner();
        eprintln!("busy replay with a stop: {recovered:?} after {waited:?}; stop {seen:?}; returned in the hold of the clock {returned_in_hold}; slot waits {slot_waits}; held {}; rig {rig:?}", hook.held());
        assert_eq!(rig, None, "the rig failed");
        assert!(!next_app.stop_flag().is_set(), "the stop of one App reached a new App: the process part must belong to one App");
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the replay");
        let Some((before, after, stopped_at)) = seen else { panic!("the script did not stop the process: no busy put of the recovery") };
        assert!(!before, "the stop flag of the store was set before the stop");
        assert!(after, "the process part of the stop flag of the App must reach the store of the recovery");
        match &content {
            Ok(got) => assert!(*got == bytes, "open.bin lost its bytes: {} bytes read, {} written; the recovery gave {recovered:?}", got.len(), bytes.len()),
            Err(e) => panic!("open.bin does not read: {e}; the recovery gave {recovered:?}"),
        }
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        let Err(e) = &recovered else { panic!("the recovery with a stop must fail: {recovered:?}") };
        assert!(e.contains("the replay was stopped; the write log replays at the next mount"), "the error must name the stop: {e}");
        assert!(returned_in_hold, "the recovery did not return while the clock stayed at the stop ({stopped_at:?}): the stop did not end the replay at once");
    }

    /// REL-02 WR-05 (D-13): `recover_pending` gives its stall limit
    /// (`RecoverOpts::stall_limit`, 7 s here) to the waits of the replay. The
    /// replay on a held disk with no progress fails at 7 s after the start,
    /// not at 60 s (the default). On the phase base the error comes at about
    /// one hand-back.
    #[test]
    fn rel02_recover_pending_waits_with_the_configured_stall_limit() {
        const STALL_LIMIT: Duration = Duration::from_secs(7);
        let (run, bytes, (content, _, ended), held) = rel02_stall_run("rel02_recover_pending_waits_with_the_configured_stall_limit", STALL_LIMIT);
        let Rel02Run { recovered, waited, slot_waits, rig, closed, .. } = run;
        eprintln!("replay with a stall limit of {STALL_LIMIT:?}: {recovered:?} after {waited:?}; slot waits {slot_waits}; held {held}; rig {rig:?}");
        assert_eq!(rig, None, "the rig failed");
        assert!(held >= 2, "no pack write was held: the disk was not slow");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the replay");
        match &content {
            Ok(got) => assert!(*got == bytes, "open.bin lost its bytes: {} bytes read, {} written; the recovery gave {recovered:?}", got.len(), bytes.len()),
            Err(e) => panic!("open.bin does not read: {e}; the recovery gave {recovered:?}"),
        }
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert!(ended, "the final commit of the next start works");
        assert!(recovered.is_err(), "the recovery on a held disk must fail: {recovered:?}");
        assert!(waited >= STALL_LIMIT, "the recovery failed after {waited:?}, before the configured stall limit {STALL_LIMIT:?}");
        assert!(
            waited < STALL_LIMIT + crate::retry::PAUSE_MAX && waited < crate::config::STALL_LIMIT_DEFAULT,
            "the recovery failed after {waited:?}: not at the configured stall limit {STALL_LIMIT:?} (the default is {:?})",
            crate::config::STALL_LIMIT_DEFAULT
        );
    }

    // ── A store read error of the inode in a replay (#846 review CR-02, WR-03) ──

    /// The time of the first record of the logs of the read-error tests: the
    /// hook fails each pack read of a replay record of this time.
    const FAULT_TIME: (i64, u32) = (1_700_000_000, 0);
    /// The time of the other records of these logs.
    const LATER_TIME: (i64, u32) = (1_700_000_001, 0);
    /// The empty files that a writer makes before `t.bin`: the inode tree then
    /// has more than one leaf, so the start of a mount reads the leaf of the
    /// root inode, not the leaf of `t.bin` (a cold inode at the replay).
    const MANY: usize = 1500;

    /// A writer of the branch `b` makes `MANY` empty files, then `t.bin` with
    /// `old` and the xattr `user.k`, and commits. Then it logs the records of
    /// `ops` (made from the inode of `t.bin`), the first at `FAULT_TIME` and
    /// the others at `LATER_TIME`, syncs the log and crashes. The records go
    /// in with `log_op`, as the requests log them. Returns the inode.
    fn crash_with_a_cold_log(
        app: &crate::App,
        store: &Path,
        clock: &storage_engine::ManualClock,
        old: &[u8],
        ops: impl FnOnce(u64) -> Vec<crate::oplog::Op>,
    ) -> u64 {
        use crate::oplog::Record;
        let (meta, io, log) = load_store_on(app, store, WalConfig::PerOp, None, NODE_CACHE_BYTES, Some("b"), None).unwrap();
        let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
        for i in 0..MANY {
            let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(&fs, 1, &format!("f{i}"), 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
                panic!("create f{i}")
            };
            assert!(matches!(handlers::handle_release(&fs, ino, fh), handlers::EmptyResult::Ok), "release f{i}");
        }
        let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(&fs, 1, "t.bin", 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
            panic!("create t.bin")
        };
        assert!(matches!(handlers::handle_write(&fs, fh, 0, old), handlers::WriteResult::Ok(_)), "write t.bin");
        assert!(matches!(handlers::handle_release(&fs, ino, fh), handlers::EmptyResult::Ok), "release t.bin");
        assert!(matches!(handlers::handle_setxattr(&fs, ino, "user.k", b"old"), handlers::EmptyResult::Ok), "setxattr user.k");
        clock.drive(Duration::from_millis(10), Duration::from_secs(60), || fs.commit_cut()).expect("the commit of t.bin");
        for (i, op) in ops(ino).into_iter().enumerate() {
            let time = if i == 0 { FAULT_TIME } else { LATER_TIME };
            fs.meta().log_op(Record { time, op }.encode());
        }
        fs.meta().flush_wal().unwrap();
        drop(fs);
        drop(log);
        ino
    }

    /// What a read-error start saw.
    struct ColdStart<T> {
        /// The first start: `Err` when its replay failed (the log stays).
        first: Result<(), String>,
        /// The pack reads that the hook failed in the first record.
        reads_failed: usize,
        /// What `see` read on the next start, or why that start failed.
        seen: Result<T, String>,
        /// The final commit of the next start worked.
        ended: bool,
    }

    /// The e2e read-error case: a writer of `b` crashes with the log of
    /// `ops` (see `crash_with_a_cold_log`). The next start (the full mount
    /// start) replays it, while each pack read of its first record fails (a
    /// read error of the store for a short time); then the reads work again.
    /// A start whose replay dropped the record ends Ok, and its commit covers
    /// the log; it is ended cleanly. Then one more start runs, and `see`
    /// reads its file system (it must not panic, so that start ends too).
    fn cold_read_error_start<T>(old: &[u8], ops: impl FnOnce(u64) -> Vec<crate::oplog::Op>, see: impl FnOnce(&SliceFsFilesystem, u64) -> T) -> ColdStart<T> {
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = crate::App::builder(crate::Config::default())
            .clock(clock.clone())
            .tuning(r4_tuning())
            .backend(Arc::new(Arc::clone(&hook)))
            .build()
            .unwrap();
        let (_dir, store) = r4_store(&app);
        let ino = crash_with_a_cold_log(&app, &store, &clock, old, ops);
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        hook.fail_reads_in_record(Some(FAULT_TIME));
        let first = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(&app, &store, &args, None));
        hook.fail_reads_in_record(None);
        let reads_failed = hook.reads_failed();
        let first = match first {
            Ok(s) => {
                r4_end(&clock, s);
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        };
        let (seen, ended) = match clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(&app, &store, &args, None)) {
            Ok(s) => {
                let seen = see(&s.fs, ino);
                (Ok(seen), r4_end(&clock, s))
            }
            Err(e) => (Err(format!("the next start failed: {e}")), false),
        };
        ColdStart { first, reads_failed, seen, ended }
    }

    /// The checks of a read-error start after the check of the data: the
    /// first start failed at record 0 of the replay with errno 5, the hook
    /// failed pack reads (the inode was cold), and the next start ended clean.
    fn assert_cold_start_stopped<T>(case: &ColdStart<T>, what: &str) {
        let err = case.first.as_ref().expect_err("a record whose inode read failed must fail the start: the log must stay");
        assert!(err.contains(&format!("write log replay failed: write log record 0 ({what}) did not replay: errno 5")), "{what}: {err}");
        assert!(case.reads_failed > 0, "{what}: the hook failed no pack read: the inode of t.bin was not cold at the replay");
        assert!(case.ended, "{what}: the final commit of the next start works");
    }

    /// CR-02 of the #846 review, end to end: the log of a crash has a
    /// truncate of `t.bin` and a write of 3000 bytes. At the next start, each
    /// pack read of the truncate fails (the read of the open with `O_TRUNC`
    /// and the read of the check of a gone inode); then the reads work again.
    /// Before the fix the check took any read error for a gone inode: the
    /// truncate was skipped, the write went on the old bytes, and the commit
    /// of the replay kept the old size. The start must fail, and a later
    /// start must read the 3000 new bytes only.
    #[test]
    fn a_store_read_error_in_a_replayed_truncate_keeps_the_log_and_a_later_start_reads_the_new_content() {
        use crate::oplog::Op;
        let (old, new) = (noise(64 << 10, 21), noise(3000, 22));
        let case = cold_read_error_start(&old, |ino| vec![Op::Truncate { ino }, Op::Write { ino, offset: 0, data: new.clone() }, Op::Release { ino }], |fs, _| {
            try_read_file(fs, "t.bin")
        });
        let got = case.seen.clone().and_then(|r| r);
        eprintln!("read error in a replayed truncate: first={:?} reads_failed={}; next start: {:?}", case.first, case.reads_failed, got.as_ref().map(|b| (b.len(), *b == new)));
        assert!(got.as_ref().is_ok_and(|b| *b == new), "a later start must read the 3000 new bytes only: {:?}", got.map(|b| b.len()));
        assert_cold_start_stopped(&case, "truncate");
    }

    /// WR-03 of the #846 review, end to end: the log of a crash has a write
    /// of 3000 bytes at the start of `t.bin`. At the next start, each pack
    /// read of the write fails (the read of the inode of its open). Before the
    /// fix the open gave ENOENT for any read error, the write was skipped,
    /// and the commit of the replay lost the bytes. The start must fail, and a
    /// later start must read the written bytes.
    #[test]
    fn a_store_read_error_in_a_replayed_write_keeps_the_log_and_a_later_start_reads_the_bytes() {
        use crate::oplog::Op;
        let (old, new) = (noise(64 << 10, 23), noise(3000, 24));
        let case = cold_read_error_start(&old, |ino| vec![Op::Write { ino, offset: 0, data: new.clone() }, Op::Release { ino }], |fs, _| try_read_file(fs, "t.bin"));
        let mut want = old.clone();
        want[..new.len()].copy_from_slice(&new);
        let got = case.seen.clone().and_then(|r| r);
        eprintln!("read error in a replayed write: first={:?} reads_failed={}; next start: {:?}", case.first, case.reads_failed, got.as_ref().map(|b| (b.len(), *b == want)));
        assert!(got.as_ref().is_ok_and(|b| *b == want), "a later start must read the written bytes: {:?}", got.map(|b| b.len()));
        assert_cold_start_stopped(&case, "write");
    }

    /// WR-03 of the #846 review, end to end: the log of a crash has a
    /// setattr, a setxattr or a removexattr of `t.bin`. At the next start,
    /// each pack read of the change fails (the read of the check of a gone
    /// inode). Before the fix the check took any read error for a gone inode,
    /// the change was skipped, and the commit of the replay lost it. The start
    /// must fail, and a later start must see the change.
    #[test]
    fn a_store_read_error_in_a_replayed_change_keeps_the_log_and_a_later_start_sees_it() {
        use crate::oplog::Op;
        let old = noise(16 << 10, 25);
        let xattr = |fs: &SliceFsFilesystem, ino: u64, name: &str| match handlers::handle_getxattr(fs, ino, name, 64, 0) {
            handlers::XattrResult::Data(v) => Some(v),
            _ => None,
        };
        let case = cold_read_error_start(
            &old,
            |ino| vec![Op::Setattr { ino, mode: Some(0o600), uid: None, gid: None, size: None, atime: None, mtime: None }],
            |fs, ino| fs.test_getattr(ino).map(|m| m.mode & 0o7777).ok(),
        );
        eprintln!("read error in a replayed setattr: first={:?} reads_failed={}; next start mode: {:?}", case.first, case.reads_failed, case.seen);
        assert_eq!(case.seen.clone().ok().flatten(), Some(0o600), "a later start must see the new mode");
        assert_cold_start_stopped(&case, "setattr");

        let case = cold_read_error_start(&old, |ino| vec![Op::Setxattr { ino, name: "user.n".into(), value: b"new".to_vec() }], |fs, ino| xattr(fs, ino, "user.n"));
        eprintln!("read error in a replayed setxattr: first={:?} reads_failed={}; next start user.n: {:?}", case.first, case.reads_failed, case.seen);
        assert_eq!(case.seen.clone().ok().flatten().as_deref(), Some(&b"new"[..]), "a later start must see the new xattr");
        assert_cold_start_stopped(&case, "setxattr");

        let case = cold_read_error_start(&old, |ino| vec![Op::Removexattr { ino, name: "user.k".into() }], |fs, ino| xattr(fs, ino, "user.k"));
        eprintln!("read error in a replayed removexattr: first={:?} reads_failed={}; next start user.k: {:?}", case.first, case.reads_failed, case.seen);
        assert_eq!(case.seen.clone(), Ok(None), "a later start must not see the removed xattr");
        assert_cold_start_stopped(&case, "removexattr");
    }

    // ── REL-03: the commit after a replay on a busy store (Phase 71, D-14) ──

    /// A new start of branch `b` with `app` (a log that stayed replays
    /// first): the xattr `user.ok` of the root, and whether the final commit
    /// of the start worked.
    fn rel03_read_back(app: &crate::App, clock: &Arc<storage_engine::ManualClock>, store: &Path) -> (Result<Option<Vec<u8>>, String>, bool) {
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        match clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(app, store, &args, None)) {
            Ok(s) => {
                let seen = root_ok(&s.fs);
                (Ok(seen), r4_end(clock, s))
            }
            Err(e) => (Err(format!("the next start failed: {e}")), false),
        }
    }

    /// REL-03 / SC3 (D-14, D-20): the log has one change that puts nothing
    /// at its replay (a small xattr of the root), so the replay ends, and
    /// the commit after it meets the held disk (the REL-02 rig: helpers hold
    /// both upload slots, the open packs are at their cap, and the recovery
    /// thread hands back after 100 ms). The disk ends its held writes in
    /// three rounds of 58 s, each while the retry pauses (a round comes up
    /// to one pause and one hand-back after its time, so the progress is
    /// never 60 s apart), and is then free. `recover_pending` ends `Ok`, the
    /// log is covered, and a new start sees the change. On the plan start
    /// the recovery fails at the first busy result of the commit.
    #[test]
    fn rel03_the_commit_after_replay_waits_on_a_busy_store_and_succeeds() {
        const ROUND: Duration = Duration::from_secs(58);
        const ROUNDS: u32 = 3;
        const FREE_AT: Duration = Duration::from_secs(58 * 4);
        let dog = rel02_watchdog("rel03_the_commit_after_replay_waits_on_a_busy_store_and_succeeds");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        crash_with_a_root_xattr_in_the_log(&app, &store);

        let rounds = std::sync::atomic::AtomicU32::new(0);
        let round_error = Mutex::new(None::<String>);
        let run = rel02_run(&app, &clock, &hook, &store, crate::config::STALL_LIMIT_DEFAULT, |disk| {
            for k in 1..=ROUNDS {
                if !disk.sleep_until(ROUND * k) || !disk.busy_try(disk.slot_waits()) {
                    return;
                }
                if let Err(e) = disk.round() {
                    *round_error.lock().unwrap() = Some(e);
                    return;
                }
                rounds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            disk.sleep_until(FREE_AT);
        });
        let (seen, ended) = rel03_read_back(&app, &clock, &store);
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, closed, pending, .. } = run;
        let rounds = rounds.into_inner();
        let round_error = round_error.into_inner().unwrap();
        eprintln!("busy commit after a replay with rounds: {recovered:?} after {waited:?}; rounds {rounds}; slot waits {slot_waits}; pending {pending:?}; rig {rig:?} {round_error:?}");
        assert_eq!(rig, None, "the rig failed");
        assert_eq!(round_error, None, "a round of the disk script failed");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the commit");
        if let Err(e) = &recovered {
            assert!(e.starts_with("commit after replay failed: "), "the rig: the replay itself failed, not the commit after it: {e}");
        }
        assert!(recovered.is_ok(), "the commit after the replay must wait while the store makes progress and end Ok: {recovered:?}");
        assert_eq!(rounds, ROUNDS, "the commit did not wait through all the rounds");
        assert!(waited >= FREE_AT, "the recovery ended at {waited:?}, before the disk was free at {FREE_AT:?}");
        assert_eq!(pending, Ok(0), "the commit covers the log");
        assert!(closed.is_ok(), "the chunk store closes: {closed:?}");
        assert_eq!(seen, Ok(Some(vec![1])), "a new start sees the change of the log");
        assert!(ended, "the final commit of the next start works");
    }

    /// REL-03 / SC3 (D-14, D-18, D-20, #849): the commit after a replay on a
    /// store with no progress (the rig of
    /// `rel03_the_commit_after_replay_waits_on_a_busy_store_and_succeeds`,
    /// with the disk held until the recovery returns), stall limit 7 s. The
    /// start fails at the stall limit (within one pause), with the text of
    /// `MetaError::Busy` that names the limit and the `LEASE_STAYS` end. The
    /// log is not covered, the lease of the branch stays at the drop of the
    /// front, and a new start with a free store replays the log. On the plan
    /// start the recovery fails at the first busy result (one hand-back).
    #[test]
    fn rel03_the_commit_after_replay_with_no_progress_fails_the_start_with_meta_error_busy_and_keeps_the_log() {
        const STALL_LIMIT: Duration = Duration::from_secs(7);
        let dog = rel02_watchdog("rel03_the_commit_after_replay_with_no_progress_fails_the_start_with_meta_error_busy_and_keeps_the_log");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        crash_with_a_root_xattr_in_the_log(&app, &store);
        let run = rel02_run_full(&app, &clock, &hook, &store, STALL_LIMIT, Some(REL02_HAND_BACK), false, |disk| {
            // No progress: the disk stays held until the recovery returns.
            disk.sleep_until(REL02_EVENT);
        });
        let lease = lease_writer(&app, &store, "b");
        let (seen, ended) = rel03_read_back(&app, &clock, &store);
        drop(dog);

        let Rel02Run { recovered, waited, slot_waits, rig, pending, .. } = run;
        eprintln!("busy commit after a replay with no progress: {recovered:?} after {waited:?}; slot waits {slot_waits}; pending {pending:?}; lease {lease:?}; rig {rig:?}");
        assert_eq!(rig, None, "the rig failed");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the commit");
        let Err(e) = &recovered else { panic!("the recovery on a held disk must fail: {recovered:?}") };
        assert!(e.starts_with("commit after replay failed: "), "the commit after the replay must fail, not the replay: {e}");
        assert!(
            waited >= STALL_LIMIT && waited < STALL_LIMIT + crate::retry::PAUSE_MAX,
            "the commit after the replay must fail at the stall limit {STALL_LIMIT:?} (within one pause): it failed after {waited:?}"
        );
        assert!(e.contains("the store is busy: it made no progress for 7 s") && e.contains("try the call again"), "the text of MetaError::Busy with the stall limit: {e}");
        assert!(e.ends_with(crate::filesystem::LEASE_STAYS), "the text ends with LEASE_STAYS: {e}");
        assert_eq!(pending, Ok(1), "the failed commit must keep the whole log");
        assert!(lease.is_some(), "the lease of the branch stays at the drop of the front (#849)");
        assert_eq!(seen, Ok(Some(vec![1])), "a new start with a free store replays the log that stayed");
        assert!(ended, "the final commit of the next start works");
    }

    // ── Plan 71-15: a busy own writer of a recovery (the recovery hook) ──

    /// The helpers that a recovery hook starts on the chunk store of a
    /// recovery (see [`busy_recovery`]).
    #[derive(Default)]
    struct HookHelpers {
        stop: Arc<std::sync::atomic::AtomicBool>,
        threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
        /// The hook made the store busy (it does it once).
        armed: std::sync::atomic::AtomicBool,
        /// A failure of the rig in the hook.
        rig: Mutex<Option<String>>,
    }

    impl HookHelpers {
        /// Stop the helpers, end the hold of `hook` and wait (real time,
        /// bounded) until the helpers ended: each one ends after its upload
        /// ended.
        fn free(&self, hook: &ReplayHook) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            hook.hold_writes(false);
            let threads = std::mem::take(&mut *self.threads.lock().unwrap());
            let t = std::time::Instant::now();
            while !threads.iter().all(std::thread::JoinHandle::is_finished) {
                assert!(t.elapsed() < HOLD_CAP, "the helpers of the recovery hook did not end");
                // real time: event poll: the end of the helpers (no event)
                std::thread::sleep(Duration::from_millis(1));
            }
            for t in threads {
                t.join().expect("a helper of the recovery hook panicked");
            }
        }
    }

    /// A recovery hook that makes the store of the recovery busy at the
    /// first point `at`, as the rig of [`rel02_run`] does it, but on the own
    /// writer of the recovery: the pack writes of `hook` wait, two helpers
    /// put until both upload slots wait in the held disk, and the open packs
    /// are at their object cap. The disk stays held until `helpers.free`.
    fn busy_recovery(hook: &Arc<ReplayHook>, at: crate::RecoveryPoint, helpers: &Arc<HookHelpers>) -> crate::RecoveryHook {
        use std::sync::atomic::Ordering::SeqCst;
        let (hook, helpers) = (Arc::clone(hook), Arc::clone(helpers));
        Arc::new(move |p, cs| {
            if p != at || helpers.armed.swap(true, SeqCst) {
                return;
            }
            hook.hold_writes(true);
            for h in 0..2u64 {
                let (cs, stop) = (Arc::clone(cs), Arc::clone(&helpers.stop));
                helpers.threads.lock().unwrap().push(std::thread::spawn(move || {
                    // A short hand-back: a put of a helper that finds no slot gives up quickly.
                    let _hand_back = storage_engine::HandBack::enter(Some(REL02_HAND_BACK));
                    let mut n = 0u64;
                    while !stop.load(SeqCst) {
                        // An error is a busy store: the loop looks at `stop`.
                        let _ = cs.put(&noise(256 << 10, (h << 40) | (1 << 50) | n));
                        n += 1;
                    }
                }));
            }
            if !hook.wait_parked(2) {
                *helpers.rig.lock().unwrap() = Some("the two uploads of the helpers did not park".to_owned());
                return;
            }
            let _hand_back = storage_engine::HandBack::enter(Some(REL02_HAND_BACK));
            if let Err(e) = fill_to_the_cap(cs) {
                *helpers.rig.lock().unwrap() = Some(e);
            }
        })
    }

    /// The `App` of the recovery-hook tests: the `App` of [`rel02_app`],
    /// with `mount.stall_limit` `stall` and the recovery hook `rec`.
    fn hook_app(clock: &Arc<storage_engine::ManualClock>, hook: &Arc<ReplayHook>, stall: Duration, rec: crate::RecoveryHook) -> crate::App {
        let tuning = storage_engine::Tuning { pack_objects: 4, ..r4_tuning() };
        let config = crate::Config::builder().mount_stall_limit(stall.as_secs()).build().unwrap();
        crate::App::builder(config).clock(clock.clone()).tuning(tuning).backend(Arc::new(Arc::clone(hook))).recovery_hook(rec).build().unwrap()
    }

    /// Verification gap of Phase 71 (D-12, owner answer Q2), end to end: a
    /// mount start whose own writer is busy for the replay of the write log
    /// (the recovery hook holds both upload slots of that writer, with no
    /// progress) fails at the stall limit with the typed busy error: the
    /// CLI exits 75 for it (`is_busy_error`, which `cmd::exit_code` uses),
    /// and the error is `MetaError::Busy` in the chain. The log stays: a
    /// later start with a free store replays it and reads the file back.
    #[test]
    fn a_mount_start_whose_own_replay_meets_a_stalled_store_fails_busy_and_keeps_the_log() {
        const STALL: Duration = Duration::from_secs(7);
        let dog = rel02_watchdog("a_mount_start_whose_own_replay_meets_a_stalled_store_fails_busy_and_keeps_the_log");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let helpers = Arc::new(HookHelpers::default());
        let app = hook_app(&clock, &hook, STALL, busy_recovery(&hook, crate::RecoveryPoint::BeforeReplay, &helpers));
        let (_dir, store) = r4_store(&app);
        let bytes = noise(3000, 41);
        crash_with_an_open_file(&app, &store, &bytes);
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let t0 = storage_engine::Clock::now(&*clock);
        let started = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(&app, &store, &args, None));
        let waited = storage_engine::Clock::now(&*clock) - t0;
        helpers.free(&hook);
        let rig = helpers.rig.lock().unwrap().clone();
        let e = match started {
            Ok(s) => {
                r4_end(&clock, s);
                panic!("a start whose replay meets a stalled store must fail (rig: {rig:?})");
            }
            Err(e) => e,
        };
        let typed = typed_of(&*e);
        let text = e.to_string();
        let (content, _, ended) = rel02_read_back(&app, &clock, &store, "open.bin");
        drop(dog);
        eprintln!("a start with a busy replay: {text} after {waited:?}; typed {typed:?}; held {}", hook.held());
        assert_eq!(rig, None, "the rig failed");
        assert!(hook.held() >= 2, "no pack write was held: the disk was not slow");
        assert!(typed.busy, "the start error is not busy for the CLI (exit 75): {text}");
        assert!(matches!(typed.meta_busy, Some(Some(_))), "no MetaError::Busy of a stall in the chain: {typed:?}: {text}");
        assert!(text.contains("made no progress for") && text.contains("write log replay failed"), "the text: {text}");
        assert!(waited >= STALL, "the start failed after {waited:?}, before the stall limit {STALL:?}");
        assert_eq!(content, Ok(bytes), "a later start replays the kept log and reads the file back");
        assert!(ended, "the final commit of the later start works");
    }

    /// Review WR-02 (owner answer Q2): `recover_pending_log` (the recovery
    /// of `root commit` and `root keep` on a store that no mount holds)
    /// keeps the type of a busy close of the chunk store. The recovery hook
    /// makes the store busy after the replay and its commit, before the
    /// close: the close (a flush of the open pack) meets full upload slots
    /// and no progress, and ends busy at the engine stall. The error is busy
    /// for the CLI (exit 75), and its text stays. Before, the close error
    /// became text and the command exited 1.
    #[test]
    fn a_command_recovery_whose_close_meets_a_stalled_store_keeps_the_busy_type() {
        const STALL: Duration = Duration::from_secs(7);
        let dog = rel02_watchdog("a_command_recovery_whose_close_meets_a_stalled_store_keeps_the_busy_type");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let helpers = Arc::new(HookHelpers::default());
        let app = hook_app(&clock, &hook, STALL, busy_recovery(&hook, crate::RecoveryPoint::BeforeClose, &helpers));
        let (_dir, store) = r4_store(&app);
        crash_with_an_open_file(&app, &store, &noise(3000, 42));
        let opened = check_writable(&app, &store).unwrap();
        let dirty = crate::filesystem::DirtyConfig::default();
        let opts = crate::mount_target::RecoverOpts::of_app(&app, &dirty, opened.header.as_ref(), None);
        let r = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || crate::mount_target::recover_pending_log(&app, &store, "b", &opts).map(|r| r.map(|r| r.line)));
        helpers.free(&hook);
        drop(dog);
        let rig = helpers.rig.lock().unwrap().clone();
        assert_eq!(rig, None, "the rig failed");
        let e = match r {
            Ok(line) => panic!("a recovery whose close meets a stalled store must fail: {line:?}"),
            Err(e) => e,
        };
        let text = e.to_string();
        eprintln!("a recovery with a busy close: {text}; held {}", hook.held());
        assert!(text.starts_with("closing the chunk store failed: "), "the text: {text}");
        assert!(crate::is_busy_error(&*e), "the busy close lost its type (exit 1, not 75): {e:?}");
    }

    // ── Owner answer Q2 (Phase 71): the typed busy reply of `root commit` ──

    /// What the client of a test request saw of its error: the text, the
    /// busy fact (`crate::is_busy_error`), and the `MetaError` that is the
    /// source of the error, if there is one. A `Box<dyn Error>` is not
    /// `Send`, so the client thread sends these.
    type SentError = (String, bool, Option<String>);

    /// The parse of a `Duration` in its `Debug` form ("7s", "7.05s", "150ms",
    /// "3µs", "0ns"), as `ManualClock::describe` prints it.
    fn debug_duration(s: &str) -> Option<Duration> {
        let s = s.trim();
        let (num, scale) = if let Some(n) = s.strip_suffix("ns") {
            (n, 1e-9)
        } else if let Some(n) = s.strip_suffix("µs") {
            (n, 1e-6)
        } else if let Some(n) = s.strip_suffix("ms") {
            (n, 1e-3)
        } else {
            (s.strip_suffix('s')?, 1.0)
        };
        num.parse::<f64>().ok().map(|v| Duration::from_secs_f64(v * scale))
    }

    /// True when the thread `name` waits on `clock` now: a sleep or a slice
    /// wait of it whose deadline is after the time of the clock, in one read of
    /// `ManualClock::describe`. A slice record whose deadline passed stays
    /// until the next slice of the thread, and the thread can run then, so it
    /// does not count. A test moves the clock for a thread that is not a clock
    /// thread only while this is true (else the clock can run past the thread).
    fn waits_on_clock(clock: &storage_engine::ManualClock, name: &str) -> bool {
        let d = clock.describe();
        let Some(now) = d.strip_prefix("clock at ").and_then(|r| r.split(';').next()).and_then(debug_duration) else { return false };
        let key = format!("{name} until ");
        d.match_indices(&key).any(|(i, _)| {
            let rest = &d[i + key.len()..];
            let end = rest.find([';', ']']).unwrap_or(rest.len());
            debug_duration(&rest[..end]).is_some_and(|deadline| deadline > now)
        })
    }

    /// The rig check of [`waits_on_clock`]: the `Debug` forms of a
    /// `Duration`, and a thread that sleeps on the clock counts only until
    /// its deadline passed.
    #[test]
    fn waits_on_clock_sees_a_sleep_of_the_named_thread_only_before_its_deadline() {
        assert_eq!(debug_duration("7s"), Some(Duration::from_secs(7)));
        assert_eq!(debug_duration("7.25s"), Some(Duration::from_millis(7250)));
        assert_eq!(debug_duration("150ms"), Some(Duration::from_millis(150)));
        assert_eq!(debug_duration("3µs"), Some(Duration::from_micros(3)));
        assert_eq!(debug_duration("0ns"), Some(Duration::ZERO));
        assert_eq!(debug_duration("soon"), None);
        let clock = storage_engine::ManualClock::new();
        assert!(!waits_on_clock(&clock, "rig-sleeper"));
        let c = Arc::clone(&clock);
        let t = std::thread::Builder::new().name("rig-sleeper".into()).spawn(move || storage_engine::Clock::sleep(&*c, Duration::from_secs(5))).unwrap();
        let start = std::time::Instant::now();
        // real time: event-wait: the sleeper thread starts its sleep on the clock
        while !waits_on_clock(&clock, "rig-sleeper") {
            assert!(start.elapsed() < Duration::from_secs(10), "the sleep is not seen: {}", clock.describe());
            std::thread::yield_now();
        }
        assert!(!waits_on_clock(&clock, "rig"), "only the whole name before ' until' counts as the same thread here");
        clock.advance(Duration::from_secs(5));
        t.join().unwrap();
        assert!(!waits_on_clock(&clock, "rig-sleeper"), "{}", clock.describe());
    }

    /// The [`SentError`] of the error `e`.
    fn sent_error(e: &(dyn std::error::Error + 'static)) -> SentError {
        let source = e.source().and_then(|s| s.downcast_ref::<slicefs_traits::metadata::MetaError>()).map(|m| format!("{m:?}"));
        (e.to_string(), crate::is_busy_error(e), source)
    }

    /// Owner answer Q2, A9: `root commit` through the control socket of a
    /// started mount on a store with no progress gets the typed busy reply.
    /// The rig of `rel03_root_commit_with_no_progress_gives_meta_error_busy_at_the_stall_limit`
    /// (busy-store rig rule): helpers hold both upload slots in the held
    /// backend, the open pack is full and a dirty file keeps the objects of
    /// the commit in it, so the pre-gate sync of the commit waits in the
    /// slot wait of the flush (the stall limit is 7 s). The request runs on
    /// the request thread of the mount (`slicefs-ctl`); `ctl::send` runs on a
    /// thread of the test. The test thread moves the clock only after the
    /// request thread waits on the clock, and only until the retry gave up
    /// (`busy_limit`); then it waits in real time for the reply. The error
    /// of the client prints the text of the server (it names the stall
    /// limit), and its chain holds `MetaError::Busy`, so the CLI exits 75. On
    /// the plan start the reply is a plain text.
    #[cfg(not(loom))]
    #[test]
    fn root_commit_on_a_busy_mount_gives_a_typed_busy_reply() {
        use crate::patient_wait_tests::{fill_open_pack, rel03_mount, rt, seeded, Helpers, REL03_STALL, STEP};
        use storage_engine::Clock as _;
        let m = rel03_mount(None);
        let started = m.start();
        let fs = Arc::clone(&started.fs);
        let (ino, fh) = fs.test_create(1, "stuck", 0o644, 0, 0, 0).unwrap();
        let data = seeded(84, 16 << 10);
        assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
        let mut helpers = Helpers::start(&m, &fs);
        m.manual.drive(STEP, crate::config::STALL_LIMIT_DEFAULT, || fill_open_pack(&fs, 84));
        let before = fs.busy_counters().snapshot();
        let t0 = m.manual.now();
        let (tx, rx) = std::sync::mpsc::channel::<Result<crate::ctl::Reply, SentError>>();
        let (app, store) = (m.app.clone(), m.store.clone());
        let client = std::thread::spawn(move || {
            let op = crate::ctl::Op::Commit { sel: None, message: None, snapshot: false, name: None };
            let _ = tx.send(crate::ctl::send(&app, &store, op).map(|(r, _)| r).map_err(|e| sent_error(&*e)));
        });
        // The request thread (`slicefs-ctl`) is not a clock thread. Before
        // each step the clock waits (real time) until that thread waits on
        // the clock (the slot wait of its pre-gate sync, or a pause of the
        // retry) or its retry gave up (`busy_limit`).
        let gave_up = || fs.busy_counters().snapshot().busy_limit > before.busy_limit;
        m.manual.advance_until(STEP, 4 * REL03_STALL, || {
            // real time: event-wait: the request thread waits on the clock again, or it gave up
            rt::until_with("the request thread of the mount waits on the clock or gave up", || m.manual.describe(), || gave_up() || waits_on_clock(&m.manual, "slicefs-ctl"));
            gave_up()
        });
        let waited = m.manual.now() - t0;
        // real time: event-wait: the reply goes through the spool files and the 200 ms poll of the client, with no clock wait
        let reply = rt::within(&rx).expect("the client got the reply of the mount");
        client.join().expect("the client thread");
        let after = fs.busy_counters().snapshot();
        helpers.free();
        let released = fs.test_release(ino, fh);
        drop(fs);
        let committed = m.unmount(started);
        let (text, busy, source) = match reply {
            Err(e) => e,
            Ok(r) => panic!("the root commit gave {r:?} on a store with no progress"),
        };
        assert!(busy, "the error of the client has no MetaError::Busy in its chain (exit code 75 needs it): {text}");
        assert!(matches!(source.as_deref(), Some(s) if s.starts_with("Busy")), "the source of the error is not MetaError::Busy: {source:?}");
        assert!(text.starts_with("commit failed: ") && text.contains("the store is busy: it made no progress for 7 s"), "the client prints the text of the server, which names the stall limit: {text}");
        assert!(waited >= REL03_STALL, "the request gave up after {waited:?}, before the stall limit {REL03_STALL:?}");
        assert_eq!(after.busy_limit, before.busy_limit + 1, "one busy_limit");
        assert!(after.slot_wait > before.slot_wait, "the busy try did not end at a slot wait");
        assert_eq!(released, Ok(()), "the release");
        assert!(committed, "the unmount commits");
    }

    /// Owner answer Q2, D-11, #849: a replay that gives up at the stall
    /// limit with no store progress (the rig of
    /// `rel02_a_replay_with_no_progress_fails_at_the_stall_and_keeps_the_log`,
    /// stall limit 7 s) gives an error of `recover_pending` whose chain holds
    /// `MetaError::Busy` with the stall limit, so `root commit` offline and a
    /// mount start exit 75. The text keeps the words of D-11 and the
    /// `LEASE_STAYS` end, the log stays, and the lease of the branch stays at
    /// the drop of the front. On the plan start the error is a text.
    #[test]
    fn recover_pending_gives_a_typed_busy_error_when_the_replay_gives_up() {
        const STALL_LIMIT: Duration = Duration::from_secs(7);
        let dog = rel02_watchdog("recover_pending_gives_a_typed_busy_error_when_the_replay_gives_up");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        let bytes = noise(3000, 25);
        crash_with_an_open_file(&app, &store, &bytes);
        let run = rel02_run_full(&app, &clock, &hook, &store, STALL_LIMIT, Some(REL02_HAND_BACK), false, |disk| {
            // No progress: the disk stays held until the recovery returns.
            disk.sleep_until(REL02_EVENT);
        });
        let lease = lease_writer(&app, &store, "b");
        let (content, _, ended) = rel02_read_back(&app, &clock, &store, "open.bin");
        drop(dog);

        let Rel02Run { recovered, typed, waited, slot_waits, rig, pending, .. } = run;
        eprintln!("typed replay give-up: {recovered:?} ({typed:?}) after {waited:?}; slot waits {slot_waits}; pending {pending:?}; lease {lease:?}; rig {rig:?}");
        assert_eq!(rig, None, "the rig failed");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the replay");
        let Err(e) = &recovered else { panic!("the recovery on a held disk must fail: {recovered:?}") };
        assert!(e.starts_with("write log replay failed: ") && e.contains("made no progress for"), "the replay must give up at the stall (the words of D-11): {e}");
        assert!(typed.busy, "the error of the replay give-up has no busy error in its chain (exit code 75 needs it): {e}");
        assert_eq!(typed.meta_busy, Some(Some(STALL_LIMIT)), "the chain holds MetaError::Busy with the stall limit of the recovery: {e}");
        assert!(e.ends_with(crate::filesystem::LEASE_STAYS), "the text ends with LEASE_STAYS: {e}");
        assert_eq!(pending, Ok(2), "the failed recovery must keep the whole log");
        assert!(lease.is_some(), "the lease of the branch stays at the drop of the front (#849)");
        assert!(matches!(&content, Ok(got) if *got == bytes), "a new start with a free store reads open.bin back: {:?}", content.as_ref().map(Vec::len));
        assert!(ended, "the final commit of the next start works");
    }

    /// Owner answer Q2, D-12, #849: the commit after a replay that gives up
    /// at the stall limit with no store progress (the rig of
    /// `rel03_the_commit_after_replay_with_no_progress_fails_the_start_with_meta_error_busy_and_keeps_the_log`)
    /// gives an error of `recover_pending` whose chain holds `MetaError::Busy`
    /// with the stall limit. The text and the kept log and lease do not
    /// change. On the plan start the error is a text.
    #[test]
    fn recover_pending_gives_a_typed_busy_error_when_the_commit_after_replay_gives_up() {
        const STALL_LIMIT: Duration = Duration::from_secs(7);
        let dog = rel02_watchdog("recover_pending_gives_a_typed_busy_error_when_the_commit_after_replay_gives_up");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        crash_with_a_root_xattr_in_the_log(&app, &store);
        let run = rel02_run_full(&app, &clock, &hook, &store, STALL_LIMIT, Some(REL02_HAND_BACK), false, |disk| {
            // No progress: the disk stays held until the recovery returns.
            disk.sleep_until(REL02_EVENT);
        });
        let lease = lease_writer(&app, &store, "b");
        let (seen, ended) = rel03_read_back(&app, &clock, &store);
        drop(dog);

        let Rel02Run { recovered, typed, waited, slot_waits, rig, pending, .. } = run;
        eprintln!("typed commit-after-replay give-up: {recovered:?} ({typed:?}) after {waited:?}; slot waits {slot_waits}; pending {pending:?}; lease {lease:?}; rig {rig:?}");
        assert_eq!(rig, None, "the rig failed");
        assert!(slot_waits >= 1, "no put of the recovery ended busy: the store was not busy for the commit");
        let Err(e) = &recovered else { panic!("the recovery on a held disk must fail: {recovered:?}") };
        assert!(e.starts_with("commit after replay failed: ") && e.contains("the store is busy: it made no progress for 7 s"), "the commit after the replay must give up at the stall: {e}");
        assert!(typed.busy, "the error of the commit give-up has no busy error in its chain (exit code 75 needs it): {e}");
        assert_eq!(typed.meta_busy, Some(Some(STALL_LIMIT)), "the chain holds MetaError::Busy with the stall limit: {e}");
        assert!(e.ends_with(crate::filesystem::LEASE_STAYS), "the text ends with LEASE_STAYS: {e}");
        assert_eq!(pending, Ok(1), "the failed commit must keep the whole log");
        assert!(lease.is_some(), "the lease of the branch stays at the drop of the front (#849)");
        assert_eq!(seen, Ok(Some(vec![1])), "a new start with a free store replays the log that stayed");
        assert!(ended, "the final commit of the next start works");
    }

    /// T-71-21, D-12: a stop during a busy replay (the rig of
    /// `rel02_a_stop_ends_the_replay_at_once_and_keeps_the_log`) is not busy:
    /// the error of `recover_pending` has no busy error in its chain, so the
    /// exit code stays 1. A guard: on the plan start the error is a text, so
    /// it passes there; mutation M40 is its red record.
    #[test]
    fn recover_pending_after_a_stop_gives_no_busy_type() {
        let dog = rel02_watchdog("recover_pending_after_a_stop_gives_no_busy_type");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = rel02_app(&clock, &hook);
        let (_dir, store) = r4_store(&app);
        crash_with_an_open_file(&app, &store, &noise(3000, 26));
        let stopped = std::sync::atomic::AtomicBool::new(false);
        let run = rel02_run(&app, &clock, &hook, &store, crate::config::STALL_LIMIT_DEFAULT, |disk| {
            if !disk.busy_try(disk.slot_waits()) {
                return;
            }
            app.stop_flag().stop_process();
            stopped.store(true, std::sync::atomic::Ordering::SeqCst);
            // Still a tracked loop: the clock does not move while this
            // waits for the return of the recovery.
            let t = std::time::Instant::now();
            while !disk.returned() && t.elapsed() < Duration::from_secs(30) {
                // real time: event poll: the return of the recovery (no event)
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        drop(dog);

        let Rel02Run { recovered, typed, rig, pending, .. } = run;
        eprintln!("replay with a stop: {recovered:?} ({typed:?}); pending {pending:?}; rig {rig:?}");
        assert_eq!(rig, None, "the rig failed");
        assert!(stopped.into_inner(), "the script did not stop the process: no busy put of the recovery");
        let Err(e) = &recovered else { panic!("the recovery with a stop must fail: {recovered:?}") };
        assert!(e.contains("the replay was stopped; the write log replays at the next mount"), "the error must name the stop: {e}");
        assert_eq!(typed, Typed { busy: false, meta_busy: None }, "a stop is not busy: no busy error in the chain of {e}");
        assert_eq!(pending, Ok(2), "the stopped recovery must keep the whole log");
    }

    /// The time left of the clock wait of the thread `name` (its sleep or
    /// slice wait with the latest deadline), in one read of
    /// `ManualClock::describe`; `None` when it does not wait on the clock.
    #[cfg(not(loom))]
    fn stop731_wait_left(clock: &storage_engine::ManualClock, name: &str) -> Option<Duration> {
        let d = clock.describe();
        let now = d.strip_prefix("clock at ").and_then(|r| r.split(';').next()).and_then(debug_duration)?;
        let key = format!("{name} until ");
        d.match_indices(&key)
            .filter_map(|(i, _)| {
                let rest = &d[i + key.len()..];
                let end = rest.find([';', ']']).unwrap_or(rest.len());
                debug_duration(&rest[..end]).filter(|deadline| *deadline > now).map(|deadline| deadline - now)
            })
            .max()
    }

    /// Where the stop comes in [`stop731_joined_recovery_at_the_signal`]: in
    /// a slot wait of the replay (a file of the log), or of the commit after
    /// the replay (the log holds one small xattr of the root: its replay puts
    /// nothing, and the commit's puts meet the full slots).
    #[cfg(not(loom))]
    #[derive(Clone, Copy, Debug)]
    enum Stop731Recovery {
        Replay,
        CommitAfterReplay,
    }

    /// W17 of plan 73.1-04, option (a) of the orchestrator of plan 73.1-05:
    /// the replay of a joined root and its commit run in a `StopEnds` scope.
    /// A store process runs root `a`; root `b` joins it (`HostRole::Joined`,
    /// as the `slicefs-join-N` thread of `MountJoiner::join` does) and
    /// replays the write log of branch `b`. The recovery hook makes the own
    /// writer of that recovery busy (both upload slots wait in the held disk,
    /// the open packs are at their cap), so the step of `case` waits for a
    /// slot by the stall rule (7 s, no hand-back). The first signal (the
    /// process part of the stop flag) comes in that wait. The join start ends
    /// at once, with no move of the clock; its error is not busy and keeps
    /// the write log and the lease, as a failed recovery does. A later start
    /// replays the log and sees the change. Before, the slot wait went on up
    /// to the stall limit, and the store process waited for it
    /// (`StoreHost::wait_end`).
    #[cfg(not(loom))]
    fn stop731_joined_recovery_at_the_signal(case: Stop731Recovery, seed: u64) {
        const STALL: Duration = Duration::from_secs(7);
        const JOIN: &str = "slicefs-join-1";
        use storage_engine::Clock as _;
        struct NoJoin;
        impl crate::store_host::Joiner for NoJoin {
            fn join(&self, _host: &StoreHost, _req: crate::store_host::JoinRequest, responder: crate::ctl::Responder) {
                responder.answer(Err("no join in this test".into()), Vec::new());
            }
        }
        let dog = rel02_watchdog("stop731_joined_recovery_at_the_signal");
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let helpers = Arc::new(HookHelpers::default());
        let app = hook_app(&clock, &hook, STALL, busy_recovery(&hook, crate::RecoveryPoint::BeforeReplay, &helpers));
        let (_dir, store) = r4_store(&app);
        let bytes = noise(3000, seed);
        match case {
            Stop731Recovery::Replay => crash_with_an_open_file(&app, &store, &bytes),
            Stop731Recovery::CommitAfterReplay => crash_with_a_root_xattr_in_the_log(&app, &store),
        }
        let a = start_in(&app, &store, &StartArgs { branch: Some("a".into()), ..StartArgs::default() }, None, HostRole::Own(Some(Arc::new(NoJoin))), &print_sink()).expect("the first root");
        let host = a.host().cloned().expect("a host");
        let join = {
            let (app, store, clock) = (app.clone(), store.clone(), Arc::clone(&clock));
            std::thread::Builder::new()
                .name(JOIN.to_string())
                .spawn(move || {
                    let _track = clock.track(JOIN);
                    let r = start_in(&app, &store, &StartArgs { branch: Some("b".into()), ..StartArgs::default() }, None, HostRole::Joined(&host), &print_sink());
                    let at = clock.now();
                    let r = match r {
                        Ok(s) => {
                            s.stop();
                            Ok(())
                        }
                        Err(e) => Err((e.to_string(), typed_of(&*e))),
                    };
                    (r, at)
                })
                .unwrap()
        };
        // The clock moves through the fill of the hook (hand-backs of
        // `REL02_HAND_BACK`) and stops when the recovery waits for a slot by
        // the stall rule.
        let in_slot_wait = || stop731_wait_left(&clock, JOIN).is_some_and(|left| left > Duration::from_secs(1));
        clock.advance_until(REL02_STEP, Duration::from_secs(60), || in_slot_wait() || join.is_finished());
        assert!(in_slot_wait(), "{case:?}: the recovery of the joined root did not wait for a slot: the test did not run the case ({})", clock.describe());
        let left = stop731_wait_left(&clock, JOIN);
        let t0 = clock.now();
        app.stop_flag().stop_process();
        crate::patient_wait_tests::rt::until_with("the join start ends at the first signal with no move of the clock", || clock.describe(), || join.is_finished());
        let (r, at) = join.join().expect("the join thread");
        helpers.free(&hook);
        let rig = helpers.rig.lock().unwrap().clone();
        let lease = lease_writer(&app, &store, "b");
        let a_ended = r4_end(&clock, a);
        let (seen, ended) = match case {
            Stop731Recovery::Replay => {
                let (content, _, ended) = rel02_read_back(&app, &clock, &store, "open.bin");
                (content.map(|c| c == bytes).map_err(|e| e.clone()), ended)
            }
            Stop731Recovery::CommitAfterReplay => {
                let (seen, ended) = rel03_read_back(&app, &clock, &store);
                (seen.map(|s| s == Some(vec![1])), ended)
            }
        };
        drop(dog);
        eprintln!("stop731 joined recovery at the first signal ({case:?}): {r:?} at +{:?} (slot wait left {left:?}); lease {lease:?}; rig {rig:?}; a ended {a_ended}; next start sees the change: {seen:?}, ended {ended}", at - t0);
        assert_eq!(rig, None, "the rig failed");
        let Err((text, typed)) = r else { panic!("{case:?}: the join start whose recovery the stop ended must fail") };
        assert_eq!(at, t0, "{case:?}: the join start ended after a move of the clock: its slot wait did not end at the first signal");
        let kept = match case {
            Stop731Recovery::Replay => "the write log stays as it was, and the next mount replays it again",
            Stop731Recovery::CommitAfterReplay => "commit after replay failed",
        };
        assert!(text.contains(kept), "{case:?}: the error must keep the write log ({kept}): {text}");
        assert!(text.ends_with(crate::filesystem::LEASE_STAYS), "{case:?}: the error keeps the lease: {text}");
        // Plan 73.1-09: the text names the stop with the words of the other
        // stopped paths (the stop error of a commit), not "errno 5" or "the
        // call was stopped".
        let stop = match case {
            Stop731Recovery::Replay => "write log replay failed: a stop signal came while the store was busy; the write log stays as it was",
            // The stop error is `MetaError::Io` (kind `Interrupted`), as the
            // stop error of `root commit` and of the retry at a stop.
            Stop731Recovery::CommitAfterReplay => "commit after replay failed: I/O error: the commit after replay was not made: a stop signal came while the store was busy; ",
        };
        assert!(text.starts_with(stop), "{case:?}: the error must name the stop ({stop}): {text}");
        assert!(!text.contains("errno 5") && !text.contains("the call was stopped"), "{case:?}: the error must not give the stopped store call as the cause: {text}");
        assert!(!typed.busy, "{case:?}: a stop is not busy (exit 1, not 75): {typed:?}: {text}");
        assert!(lease.is_some(), "{case:?}: the stopped recovery keeps the lease of the branch, as a failed recovery does");
        assert!(a_ended, "the first root ends clean");
        assert_eq!(seen, Ok(true), "{case:?}: a later start replays the kept log and sees the change");
        assert!(ended, "the final commit of the later start works");
    }

    /// [`stop731_joined_recovery_at_the_signal`] with the stop in a slot
    /// wait of the replay of a file.
    #[cfg(not(loom))]
    #[test]
    fn stop731_a_joined_replay_in_a_slot_wait_ends_at_the_first_signal_and_keeps_the_log() {
        stop731_joined_recovery_at_the_signal(Stop731Recovery::Replay, 731);
    }

    /// [`stop731_joined_recovery_at_the_signal`] with the stop in a slot
    /// wait of the commit after the replay.
    #[cfg(not(loom))]
    #[test]
    fn stop731_a_joined_commit_after_replay_in_a_slot_wait_ends_at_the_first_signal_and_keeps_the_log() {
        stop731_joined_recovery_at_the_signal(Stop731Recovery::CommitAfterReplay, 732);
    }

    // ── The lease after an unmount that left a write log (#846 review IN-05) ──

    /// The writer of the lease of the branch `name` now (`None`: no lease).
    fn lease_writer(app: &crate::App, store: &Path, name: &str) -> Option<String> {
        let refs = crate::open::ref_map(app, store).unwrap();
        let info = refs.list(&[metadata::names::RefKind::Branch]).unwrap().into_iter().find(|i| i.engine_name == name)?;
        refs.writer(&info).map(|w| format!("{w:?}"))
    }

    /// A lease sink that keeps the lines.
    fn kept_sink() -> (crate::lease::Sink, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&lines);
        (Arc::new(move |l: &str| into.lock().unwrap().push(l.to_owned())), lines)
    }

    /// A mount of the branch `b` (the journal folder of this machine, the
    /// default) writes `a.bin`, and its final commit fails, so the unmount
    /// leaves the write log for the next mount ("the next mount replays a
    /// write log that the mount left"). Returns the bytes of `a.bin`.
    fn unmount_leaving_a_write_log(app: &crate::App, store: &Path, clock: &Arc<storage_engine::ManualClock>) -> Vec<u8> {
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let s = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(app, store, &args, None)).expect("the mount of b");
        let bytes = noise(64 << 10, 41);
        let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(&s.fs, 1, "a.bin", 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
            panic!("create a.bin")
        };
        assert!(matches!(handlers::handle_write(&s.fs, fh, 0, &bytes), handlers::WriteResult::Ok(_)), "write a.bin");
        assert!(matches!(handlers::handle_release(&s.fs, ino, fh), handlers::EmptyResult::Ok), "release a.bin");
        s.fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply);
        assert!(!r4_end(clock, s), "the final commit fails: the unmount leaves the write log");
        bytes
    }

    /// IN-05 of the #846 review, what happens when another writer comes
    /// first: the mount of `b` ends with no final commit and leaves its write
    /// log (in the journal folder of this machine). Then a mount of `b` with
    /// another journal folder (another machine, or another `--local-dir`)
    /// starts, writes `b.bin` and commits. Then this machine mounts `b` again.
    ///
    /// No damage: the head of `b` is the commit of the other writer, and its
    /// file reads back. The open of the branch does not replay the log of
    /// this machine on that head: the last writer of the branch is not in its
    /// journal, so the journal is set aside (a line says where), and `a.bin`
    /// is not on the branch. No command puts the records of a journal that
    /// was set aside back. So the other writer must not take the branch at
    /// once: the lease stays, as after a crash, and the other writer waits
    /// for it to expire (`expire`, 60 s in this test). This machine has that
    /// time to mount again and replay the log. Before the fix the unmount gave
    /// the lease back, and the other writer took the branch at once.
    #[test]
    fn after_an_unmount_that_left_a_write_log_a_writer_with_another_journal_waits_for_the_lease() {
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = crate::App::builder(crate::Config::default())
            .clock(clock.clone())
            .tuning(r4_tuning())
            .backend(Arc::new(Arc::clone(&hook)))
            .build()
            .unwrap();
        let (dir, store) = r4_store(&app);
        let bytes = unmount_leaving_a_write_log(&app, &store, &clock);
        let kept = lease_writer(&app, &store, "b");
        // The other writer: another journal folder.
        let (sink, other_lines) = kept_sink();
        let other = StartArgs {
            branch: Some("b".into()),
            local_dir: Some(dir.path().join("other-local")),
            lease: LeaseSetup { sink: Arc::clone(&sink), print_every: Duration::from_secs(10) },
            ..StartArgs::default()
        };
        let t0 = storage_engine::Clock::now(&*clock);
        let s = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start_with_lines(&app, &store, &other, None, Arc::clone(&sink))).expect("the other writer of b");
        let waited = storage_engine::Clock::now(&*clock) - t0;
        let b_bytes = noise(16 << 10, 42);
        let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(&s.fs, 1, "b.bin", 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
            panic!("create b.bin")
        };
        assert!(matches!(handlers::handle_write(&s.fs, fh, 0, &b_bytes), handlers::WriteResult::Ok(_)), "write b.bin");
        assert!(matches!(handlers::handle_release(&s.fs, ino, fh), handlers::EmptyResult::Ok), "release b.bin");
        let other_committed = r4_end(&clock, s);
        // This machine again.
        let (sink, lines) = kept_sink();
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let s = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start_with_lines(&app, &store, &args, None, Arc::clone(&sink))).expect("this machine mounts b again");
        let (a_back, b_back) = (try_read_file(&s.fs, "a.bin"), try_read_file(&s.fs, "b.bin"));
        let ended = r4_end(&clock, s);
        let lines = lines.lock().unwrap().clone();
        let aside: Vec<&String> = lines.iter().filter(|l| l.contains("was set aside at")).collect();
        eprintln!(
            "IN-05, another writer first: lease after the failed unmount: {kept:?}; the other writer waited {waited:?} (lines {:?}) and committed={other_committed}; \
             next mount here: a.bin {:?}, b.bin {:?}, set-aside lines {aside:?}",
            other_lines.lock().unwrap(),
            a_back.as_ref().map(|b| *b == bytes),
            b_back.as_ref().map(|b| *b == b_bytes)
        );
        // No damage: the commit of the other writer is the head, and the log
        // of this machine did not go onto it.
        assert!(other_committed, "the other writer commits");
        assert!(b_back.as_ref().is_ok_and(|b| *b == b_bytes), "the commit of the other writer is on the branch");
        assert_eq!(aside.len(), 1, "the journal of this machine is set aside, not replayed on the moved head: {lines:?}");
        assert!(a_back.is_err(), "the records of a journal that was set aside are not on the branch");
        assert!(ended, "the final commit of the next mount works");
        // The fix: the lease stayed, as after a crash.
        assert!(kept.is_some(), "an unmount that leaves a write log must keep the lease of the branch");
        assert!(waited >= r4_tuning().expire, "a writer with another journal must wait for the lease to expire; it took the branch after {waited:?}");
    }

    /// IN-05 of the #846 review, this machine first: after an unmount that
    /// left its write log, the next mount on this machine (the same journal
    /// folder) takes the branch at once, also with the lease that stays
    /// (the lease proves that its writer is dead: the same kernel, the lock
    /// file of the journal is free), replays the log and reads `a.bin`.
    #[test]
    fn after_an_unmount_that_left_a_write_log_the_next_mount_here_takes_the_branch_at_once_and_replays() {
        let clock = storage_engine::ManualClock::new();
        let hook = ReplayHook::new(&clock, Duration::ZERO, false);
        let app = crate::App::builder(crate::Config::default())
            .clock(clock.clone())
            .tuning(r4_tuning())
            .backend(Arc::new(Arc::clone(&hook)))
            .build()
            .unwrap();
        let (_dir, store) = r4_store(&app);
        let bytes = unmount_leaving_a_write_log(&app, &store, &clock);
        let kept = lease_writer(&app, &store, "b");
        let args = StartArgs { branch: Some("b".into()), ..StartArgs::default() };
        let t0 = storage_engine::Clock::now(&*clock);
        let s = clock.drive(Duration::from_secs(1), Duration::from_secs(600), || start(&app, &store, &args, None)).expect("this machine mounts b again");
        let waited = storage_engine::Clock::now(&*clock) - t0;
        let a_back = try_read_file(&s.fs, "a.bin");
        let ended = r4_end(&clock, s);
        let after = lease_writer(&app, &store, "b");
        eprintln!("IN-05, this machine first: lease after the failed unmount {kept:?}; the next mount waited {waited:?}; a.bin {:?}; lease after a clean unmount {after:?}", a_back.as_ref().map(|b| *b == bytes));
        assert!(a_back.as_ref().is_ok_and(|b| *b == bytes), "the next mount here replays the log and reads a.bin");
        assert!(waited < r4_tuning().renew, "the next mount here takes the branch at once: it waited {waited:?}");
        assert!(ended, "the final commit of the next mount works");
        assert!(after.is_none(), "a clean unmount gives the lease back");
        assert!(kept.is_some(), "an unmount that leaves a write log must keep the lease of the branch");
    }
}

/// The lines and the end of a joined mount (plan 60-03, Pitfall 3): a test
/// host with the real [`MountJoiner`] and a serve step with no FUSE session.
#[cfg(test)]
mod join_tests {
    use super::*;
    use crate::ctl::{self, MountRoot};
    use std::path::PathBuf;

    /// Pitfall 1: each FUSE session gets the canonical mount point (a path
    /// through a link gives its target, as /tmp gives /private/tmp); the
    /// mounted line keeps the path as it was given.
    #[test]
    fn the_session_gets_the_canonical_mount_point() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let given = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &given).unwrap();
        assert_eq!(session_point(&given), std::fs::canonicalize(&real).unwrap());
        assert_eq!(mounted_line(&given), format!("SliceFS mounted at {}", given.display()));
        // A path that does not resolve stays as it was given.
        let gone = dir.path().join("gone");
        assert_eq!(session_point(&gone), gone);
    }

    /// The text of a failed final commit ([`StopReport::result`]): the log
    /// and the lease of the branch stay (#846 review IN-05).
    fn final_commit_failed() -> String {
        format!(
            "the final commit at the unmount failed; the head does not hold the last writes of the mount; the next mount replays a write log that the mount left; {}",
            crate::filesystem::LEASE_STAYS
        )
    }

    /// The services on a manual clock that nobody moves.
    fn app() -> crate::App {
        crate::App::builder(crate::Config::default()).clock(storage_engine::ManualClock::new()).build().unwrap()
    }

    /// A seeded store (tag `base`, branches `a` and `b`) in a new folder.
    fn seeded(app: &crate::App) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (src, store) = (dir.path().join("src"), dir.path().join("store"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("seed.txt"), b"seed").unwrap();
        crate::test_flow::create_seed_clone(app, &store, &src, "base", None).unwrap();
        for name in ["a", "b"] {
            crate::roots::clone(app, &store, "base", Some(name), metadata::names::RefKind::Branch, false).unwrap();
        }
        (dir, store)
    }

    /// The end of a session: `destroy` (the final commit).
    fn destroy(started: &Started) {
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&started.fs), None));
    }

    /// A serve step with no FUSE: the mount is made at once, then the session ends.
    fn no_fuse(started: &mut Started, _mp: &Path, _n: usize, _stop: &SessionStop, ready: &mut dyn FnMut()) -> std::io::Result<()> {
        ready();
        destroy(started);
        Ok(())
    }

    /// A serve step whose final commit fails.
    fn failing_commit(started: &mut Started, _mp: &Path, _n: usize, _stop: &SessionStop, ready: &mut dyn FnMut()) -> std::io::Result<()> {
        ready();
        let (ino, fh) = match crate::handlers::handle_create(&started.fs, 1, "x.txt", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
            crate::handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
            _ => panic!("create"),
        };
        assert!(matches!(crate::handlers::handle_write(&started.fs, fh, 0, b"not in a commit"), crate::handlers::WriteResult::Ok(_)));
        assert!(matches!(crate::handlers::handle_release(&started.fs, ino, fh), crate::handlers::EmptyResult::Ok));
        started.fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply);
        destroy(started);
        Ok(())
    }

    /// The first root (branch `a`) of a host whose joins use `serve`.
    fn host(app: &crate::App, store: &Path, serve: ServeStep) -> Started {
        host_with(app, store, serve, StartArgs { branch: Some("a".into()), ..StartArgs::default() })
    }

    /// The first root of a host with the setup `base`.
    fn host_with(app: &crate::App, store: &Path, serve: ServeStep, base: StartArgs) -> Started {
        let joiner: Arc<dyn Joiner> = Arc::new(MountJoiner {
            app: app.clone(),
            store: store.to_path_buf(),
            base: base.clone(),
            n_workers: 1,
            workers_set: false,
            #[cfg(target_os = "macos")]
            backend: crate::fuset_backend::FuseTBackend::Fskit,
            #[cfg(target_os = "macos")]
            fuse_t_version: (1, 2, 9),
            #[cfg(target_os = "macos")]
            appear_within: None,
            serve,
            own: wire(store_options(&MountOptions { start: base.clone(), ..MountOptions::default() }), false),
            // No bound: the tests of the joins keep the stall limit.
            unmount_limit: Duration::MAX,
        });
        start_in(app, store, &base, None, HostRole::Own(Some(joiner)), &print_sink()).expect("the first root")
    }

    /// `ctl::join` of `root` at `mp`, with a bound that fails the test: the
    /// lines of the start and what the end gave.
    fn join(app: &crate::App, store: &Path, mp: &Path, root: MountRoot) -> (Vec<Line>, Result<ctl::Joined, String>) {
        join_with(app, store, mp, root, Vec::new())
    }

    /// [`join`] with the given values of the whole store.
    fn join_with(app: &crate::App, store: &Path, mp: &Path, root: MountRoot, given: Vec<ctl::StoreOption>) -> (Vec<Line>, Result<ctl::Joined, String>) {
        std::fs::create_dir_all(mp).unwrap();
        let mp = std::fs::canonicalize(mp).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let (app, store, mp) = (app.clone(), store.to_path_buf(), mp.to_path_buf());
        std::thread::spawn(move || {
            let mut start = Vec::new();
            let r = ctl::join(&app, &store, &mp, root, given, |_, lines| start = lines.to_vec()).map_err(|e| e.to_string());
            let _ = tx.send((start, r));
        });
        rx.recv_timeout(Duration::from_secs(60)).expect("the join ended")
    }

    /// The full hash of the head commit of `name`.
    fn head(app: &crate::App, store: &Path, name: &str) -> String {
        crate::open::ref_map(app, store).unwrap().resolve(name, |_| true).unwrap().commit_key().to_hex()
    }

    fn out(text: &str) -> Line {
        Line { stream: Stream::Out, text: text.to_owned() }
    }

    /// A single mount gives the same lines on the same streams as before:
    /// the target line and the compression line on stdout, for a temp mount;
    /// the read-only lines for a read-only mount of a branch. Nothing of a
    /// start goes around the sink.
    #[test]
    fn a_single_mount_gives_its_lines_to_its_sink() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let (sink, kept) = collect_sink();
        let args = StartArgs { commit: Some(head(&app, &store, "a")), temp: true, ..StartArgs::default() };
        let s = start_in(&app, &store, &args, None, HostRole::Own(None), &sink).expect("a temp mount");
        let lines = take_lines(&kept);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0].stream, Stream::Out);
        assert!(lines[0].text.starts_with("Ref: ") && lines[0].text.ends_with(", writable."), "{lines:?}");
        assert_eq!(lines[1], out("Compression of new data: zstd default level (the engine has no setting for none)."));
        destroy(&s);
        s.stop();
        assert_eq!(take_lines(&kept), Vec::new(), "a clean end of a temp mount has no note");

        let args = StartArgs { branch: Some("b".into()), read_only: true, follow_interval_secs: Some(0), ..StartArgs::default() };
        let s = start_in(&app, &store, &args, None, HostRole::Own(None), &sink).expect("a read-only mount");
        assert!(s.host().is_none(), "a read-only mount alone is no store process");
        assert!(!ctl::server_live(&app, &store) && !ctl::mount_live(&app, &store), "it takes no server.lock and no mounted.lock");
        assert_eq!(
            take_lines(&kept),
            vec![
                out("Chunk store: read-only."),
                out("Read-only mount of branch b: it shows the commit that it opened."),
                out("Compression of new data: zstd default level (the engine has no setting for none)."),
            ]
        );
        destroy(&s);
        s.stop();
    }

    /// A joined temp mount: the reply has the target line and the mounted
    /// line; the end has the line of the removed temp ref (text, or JSON
    /// with `--json`) and "SliceFS unmounted.", and no error.
    #[test]
    fn a_joined_temp_mount_gets_the_lines_of_a_single_mount() {
        let app = app();
        let (dir, store) = seeded(&app);
        let a = host(&app, &store, no_fuse);
        for json in [false, true] {
            let mp = dir.path().join(format!("mp-{json}"));
            let root = MountRoot { commit: Some(head(&app, &store, "b")), temp: true, json, ..MountRoot::default() };
            let (start, end) = join(&app, &store, &mp, root);
            let end = end.expect("the join ends clean");
            assert_eq!(start.len(), 3, "{start:?}");
            assert!(start[0].stream == Stream::Out && start[0].text.starts_with("Ref: ") && start[0].text.ends_with(", writable."), "{start:?}");
            assert_eq!(start[1], out("Compression of new data: zstd default level (the engine has no setting for none)."));
            assert_eq!(start[2], out(&mounted_line(&std::fs::canonicalize(&mp).unwrap())));
            assert_eq!(end.error, None);
            assert_eq!(end.lines.len(), 2, "{:?}", end.lines);
            if json {
                assert!(end.lines[0].text.contains(r#""removed":true"#), "{:?}", end.lines);
            } else {
                assert!(end.lines[0].text.starts_with("temp branch ") && end.lines[0].text.contains(" removed; final commit "), "{:?}", end.lines);
            }
            assert_eq!(end.lines[1], out(UNMOUNTED_LINE));
        }
        destroy(&a);
        a.stop();
    }

    /// A joined root whose final commit fails: the end has
    /// "SliceFS unmounted." and the error of `StopReport::result`, so the
    /// client prints the line and exits with code 1.
    #[test]
    fn a_joined_root_whose_final_commit_fails_ends_with_the_error() {
        let app = app();
        let (dir, store) = seeded(&app);
        let a = host(&app, &store, failing_commit);
        let root = MountRoot { branch: Some("b".into()), ..MountRoot::default() };
        let (start, end) = join(&app, &store, &dir.path().join("mp"), root);
        let end = end.expect("the join reads its end");
        assert_eq!(start.last(), Some(&out(&mounted_line(&std::fs::canonicalize(dir.path().join("mp")).unwrap()))));
        assert_eq!(end.lines, vec![out(UNMOUNTED_LINE)]);
        assert_eq!(end.error, Some(final_commit_failed()));
        destroy(&a);
        a.stop();
    }

    /// `ctl::join` of a mount at `/m/b` against a store process of the test
    /// (`ctl::tests::held_server`): `serve` answers the request; then `end`
    /// (when it is given) becomes the `.end` record of the mount, and the
    /// lock of the mount is freed. The result of the client.
    fn join_served(serve: impl FnOnce(ctl::Responder), end: Option<ctl::MountEnd>) -> Result<ctl::Joined, Box<dyn std::error::Error + Send>> {
        let (tmp, ctl_dir, server) = ctl::tests::held_server();
        let store = tmp.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let s = store.clone();
        std::thread::spawn(move || {
            let r = ctl::join(&app(), &s, Path::new("/m/b"), MountRoot::default(), Vec::new(), |_, _| {}).map_err(|e| SendError(e.to_string(), crate::is_busy_error(&*e)));
            let _ = tx.send(r);
        });
        ctl::tests::wait_for_request(&ctl_dir);
        let mut lock = None;
        let mut serve = Some(serve);
        ctl::serve_once(&ctl_dir, || false, |_, r| {
            if end.is_some() {
                lock = Some(ctl::take_mount_lock(&app(), &store, &ctl::tests::mid('a'), Path::new("/m/b")).unwrap());
            }
            (serve.take().unwrap())(r);
        });
        if let Some(end) = &end {
            ctl::write_mount_end(&app(), &store, &ctl::tests::mid('a'), end).unwrap();
        }
        if let Some(l) = lock {
            l.release();
        }
        // real time: watchdog: the client thread polls the lock of the mount on real time
        let r = rx.recv_timeout(Duration::from_secs(10)).expect("the join ended");
        drop(server);
        r.map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send>)
    }

    /// The error of the client of [`join_served`], with its busy fact read
    /// on the client thread.
    #[derive(Debug)]
    struct SendError(String, bool);

    impl std::fmt::Display for SendError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }

    impl std::error::Error for SendError {}

    /// Owner answer Q2, D-12 (Plan 71-12): the start of a joined root that
    /// gave up on a busy store (the typed error of `recover_pending`) goes
    /// to the client as a busy reply, so its error has `MetaError::Busy` in
    /// its chain (the client exits 75) and the text of the store process. A
    /// start error that is not busy stays a plain error. The unit form of
    /// the plan: a join rig whose replay meets a held disk needs a
    /// `ChunkStore` of the test in the store process.
    #[test]
    fn a_joined_mount_whose_start_gives_up_busy_returns_a_typed_busy_error() {
        let text = "write log replay failed: the store made no progress for 7 s; the write log stays as it was, and the next mount replays it again";
        let busy: Box<dyn std::error::Error> = Box::new(RecoveryFailed { text: text.to_owned(), source: Box::new(slicefs_traits::metadata::MetaError::busy(Some(Duration::from_secs(7)), None)) });
        let f = start_failure(&*busy);
        let e = join_served(move |r| r.answer_failed(Err(f), Vec::new()), None).expect_err("a failed start is an error");
        let got = e.downcast_ref::<SendError>().expect("the error of the client");
        assert_eq!(got.0, text, "the client prints the text of the store process");
        assert!(got.1, "the error of a busy joined start has no busy type: {got:?}");
        let plain: Box<dyn std::error::Error> = "cannot open the branch".into();
        let f = start_failure(&*plain);
        let e = join_served(move |r| r.answer_failed(Err(f), Vec::new()), None).expect_err("a failed start is an error");
        let got = e.downcast_ref::<SendError>().expect("the error of the client");
        assert!(!got.1, "a start error that is not busy must not be busy: {got:?}");
    }

    /// Owner answer Q2, D-17 (Plan 71-12): a joined root whose final unit
    /// gave up on a busy store. The store process builds the end failure from
    /// its stop (`end_result` with the busy kind), the `.end` record says
    /// busy, and the client (`joined_result`, what `run_joined` returns)
    /// gives an error with `MetaError::Busy` in its chain and the text of the
    /// stop report. The same end with no busy kind gives a plain error. The
    /// unit form of the plan (see the start test above).
    #[test]
    fn a_joined_mount_whose_final_commit_gives_up_busy_returns_a_typed_busy_error() {
        let text = format!("the store is busy: it made no progress for 7 s (no pack upload ended); {}", final_commit_failed());
        let report = StopReport { temp: None, final_commit_failed: true, failure: Some(text.clone()) };
        for busy in [true, false] {
            let end = ctl::MountEnd::new(end_failure(Ok(()), end_result(&report, busy)), vec![out(UNMOUNTED_LINE)]);
            let mounted = |r: ctl::Responder| r.answer(Ok(ctl::Reply::Mounted { mount_id: ctl::tests::mid('a'), lines: Vec::new() }), Vec::new());
            let joined = join_served(mounted, Some(end)).expect("the join reads its end");
            assert_eq!(joined.lines, vec![out(UNMOUNTED_LINE)]);
            let e = joined_result(joined).expect_err("a failed final commit is an error");
            assert_eq!(e.to_string(), text, "the client prints the text of the stop report");
            assert_eq!(crate::is_busy_error(&*e), busy, "busy kind {busy}: the error of the joined mount: {e:?}");
        }
        // A session error is never busy, also with a busy stop.
        let served = end_failure(Err(std::io::Error::other("the session failed")), end_result(&report, true)).expect("an error");
        assert!(!ctl::MountEnd::new(Some(served), Vec::new()).busy, "a session error is not busy");
    }

    fn given(name: &str, value: &str) -> ctl::StoreOption {
        ctl::StoreOption { name: name.to_owned(), value: value.to_owned() }
    }

    /// D3 (PD-11) through the joiner of a store process started with
    /// `--commit-interval 10`: a join that gives no value, or 10, runs; a
    /// join that gives 30 is refused with the option, both values and the
    /// advice, and adds no root.
    #[test]
    fn a_join_with_another_whole_store_value_is_refused() {
        let app = app();
        let (dir, store) = seeded(&app);
        let a = host_with(&app, &store, no_fuse, StartArgs { branch: Some("a".into()), commit_interval_secs: 10, ..StartArgs::default() });
        let host = a.host().cloned().unwrap();
        let root = || MountRoot { branch: Some("b".into()), ..MountRoot::default() };
        let (_, end) = join_with(&app, &store, &dir.path().join("m1"), root(), Vec::new());
        assert_eq!(end.map(|e| e.error), Ok(None), "no value given: the join runs");
        let (_, end) = join_with(&app, &store, &dir.path().join("m2"), root(), vec![given("--commit-interval", "10")]);
        assert_eq!(end.map(|e| e.error), Ok(None), "the same value: the join runs");
        let (start, end) = join_with(&app, &store, &dir.path().join("m3"), root(), vec![given("--commit-interval", "30")]);
        assert_eq!(start, Vec::new());
        assert_eq!(
            end.unwrap_err(),
            format!(
                "this mount gives other values for options of the whole store than the store process of {} runs with:\n--commit-interval: the store process has 10, this mount has 30\ngive the same values, or leave these options out, or unmount the other mounts of the store first",
                store.display()
            )
        );
        assert_eq!(host.roots(), 1, "the refused join added no root");
        // STALL-02: `--stall-limit` is a value of the whole store too.
        let (_, end) = join_with(&app, &store, &dir.path().join("m4"), root(), vec![given("--stall-limit", "60")]);
        assert_eq!(end.map(|e| e.error), Ok(None), "the host default: the join runs");
        let (start, end) = join_with(&app, &store, &dir.path().join("m5"), root(), vec![given("--stall-limit", "30")]);
        assert_eq!(start, Vec::new());
        assert_eq!(
            end.unwrap_err(),
            format!(
                "this mount gives other values for options of the whole store than the store process of {} runs with:\n--stall-limit: the store process has 60, this mount has 30\ngive the same values, or leave these options out, or unmount the other mounts of the store first",
                store.display()
            )
        );
        assert_eq!(host.roots(), 1, "the refused join added no root");
        // Phase 72: `--step-fallback` is a value of the whole store too (the
        // policy of the first mount serves every root).
        let (_, end) = join_with(&app, &store, &dir.path().join("m6"), root(), vec![given("--step-fallback", "3")]);
        assert_eq!(end.map(|e| e.error), Ok(None), "the host default: the join runs");
        let (start, end) = join_with(&app, &store, &dir.path().join("m7"), root(), vec![given("--step-fallback", "off")]);
        assert_eq!(start, Vec::new());
        assert_eq!(
            end.unwrap_err(),
            format!(
                "this mount gives other values for options of the whole store than the store process of {} runs with:\n--step-fallback: the store process has 3, this mount has off\ngive the same values, or leave these options out, or unmount the other mounts of the store first",
                store.display()
            )
        );
        assert_eq!(host.roots(), 1, "the refused join added no root");
        // The joined root runs with the values of the whole store of the host.
        let joiner = MountJoiner { app: app.clone(), store: store.clone(), base: StartArgs { commit_interval_secs: 10, ..StartArgs::default() }, n_workers: 1, workers_set: false, #[cfg(target_os = "macos")] backend: crate::fuset_backend::FuseTBackend::Fskit, #[cfg(target_os = "macos")] fuse_t_version: (1, 2, 9), #[cfg(target_os = "macos")] appear_within: None, serve: no_fuse, own: Vec::new(), unmount_limit: Duration::MAX };
        assert_eq!(joiner.args_of(root()).unwrap().commit_interval_secs, 10);
        destroy(&a);
        a.stop();
    }

    /// PD-12: a `--read-only` mount joins a store process as a read-only root
    /// of its own, with the lines of a read-only mount.
    #[test]
    fn a_read_only_mount_joins_the_store_process() {
        let app = app();
        let (dir, store) = seeded(&app);
        let a = host(&app, &store, no_fuse);
        let root = MountRoot { branch: Some("a".into()), read_only: true, follow_interval_secs: Some(0), ..MountRoot::default() };
        let mp = dir.path().join("ro");
        let (start, end) = join(&app, &store, &mp, root);
        assert_eq!(
            start,
            vec![
                out("Chunk store: read-only."),
                out("Read-only mount of branch a: it shows the commit that it opened."),
                out("Compression of new data: zstd default level (the engine has no setting for none)."),
                out(&mounted_line(&std::fs::canonicalize(&mp).unwrap())),
            ]
        );
        assert_eq!(end.map(|e| (e.lines, e.error)), Ok((vec![out(UNMOUNTED_LINE)], None)));
        destroy(&a);
        a.stop();
    }

    /// PD-15: when the client of a join is gone after its session is made,
    /// the store process ends the session at once, writes no `.end`, and no
    /// root of the join stays.
    #[test]
    fn a_join_whose_client_is_gone_leaves_no_root() {
        let app = app();
        let (dir, store) = seeded(&app);
        let a = host(&app, &store, no_fuse);
        let host = a.host().cloned().unwrap();
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let gone = child.id();
        child.wait().unwrap();
        let mp = dir.path().join("gone");
        std::fs::create_dir_all(&mp).unwrap();
        let op = ctl::Op::Mount { mountpoint: std::fs::canonicalize(&mp).unwrap(), root: MountRoot { branch: Some("b".into()), ..MountRoot::default() }, client_pid: gone, store_options: Vec::new(), mnt_ns: None };
        let (tx, rx) = std::sync::mpsc::channel();
        let (app2, store2) = (app.clone(), store.clone());
        std::thread::spawn(move || {
            let _ = tx.send(ctl::send(&app2, &store2, op).map(|_| ()).map_err(|e| e.to_string()));
        });
        let err = rx.recv_timeout(Duration::from_secs(60)).expect("the request got an answer").unwrap_err();
        assert_eq!(err, format!("the client of this mount (pid {gone}) ended before the mount was made; the store process ended the mount"));
        assert_eq!(host.roots(), 1, "no root of the join stays");
        let ctl_dir = host.dir().to_path_buf();
        let ends: Vec<_> = std::fs::read_dir(&ctl_dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".end")).collect();
        assert!(ends.is_empty(), "no .end is written");
        destroy(&a);
        a.stop();
    }

    /// A serve step in which a signal stops the store process after the
    /// session stop is kept and before the mount is made (WR-04).
    fn signal_before_ready(started: &mut Started, _mp: &Path, _n: usize, _stop: &SessionStop, ready: &mut dyn FnMut()) -> std::io::Result<()> {
        let (sessions, _) = started.host().expect("a joined root").begin_stop();
        assert_eq!(sessions.len(), 1, "the signal stop sees the session of the join");
        ready();
        destroy(started);
        Ok(())
    }

    /// WR-04 of the Phase 60 review: a signal that stops the store process
    /// between the keep of the session and the mount (the unmount of the
    /// signal stop finds no mount yet) ends the mount at its ready step; the
    /// client gets the text of a store process that ends, not a mount.
    #[test]
    fn a_signal_before_the_mount_is_made_ends_the_join() {
        let app = app();
        let (dir, store) = seeded(&app);
        let a = host(&app, &store, signal_before_ready);
        let host = a.host().cloned().unwrap();
        let (start, end) = join(&app, &store, &dir.path().join("mp"), MountRoot { branch: Some("b".into()), ..MountRoot::default() });
        assert!(!start.iter().any(|l| l.text.starts_with("SliceFS mounted")), "no mounted line: {start:?}");
        assert_eq!(end.map(|_| ()), Err(crate::store_host::ending_text(&store)));
        assert_eq!(host.roots(), 1, "no root of the join stays");
        destroy(&a);
        a.stop();
    }

    /// PD-06 and PD-13 (b): the role of a mount. No store process: this
    /// process mounts. A store process: join. `mounted.lock` held with no
    /// server: the store process ends now (an error), but a `--read-only`
    /// mount runs alone.
    #[test]
    fn the_role_of_a_mount_follows_the_locks_of_ctl() {
        let app = app();
        let (_dir, store) = seeded(&app);
        assert_eq!(choose_role(&app, &store, false).unwrap(), Role::Own);
        let a = host(&app, &store, no_fuse);
        assert_eq!(choose_role(&app, &store, false).unwrap(), Role::Join);
        assert_eq!(choose_role(&app, &store, true).unwrap(), Role::Join, "a --read-only mount joins too");
        destroy(&a);
        a.stop();
        let (_, server, mounted) = ctl::prepare(&app, &store).unwrap().into_parts();
        drop(server);
        assert_eq!(choose_role(&app, &store, false).unwrap_err().to_string(), crate::store_host::ending_text(&store));
        assert_eq!(choose_role(&app, &store, true).unwrap(), Role::Own, "a --read-only mount runs alone");
        drop(mounted);
    }

    /// The services of a store at a URL with the run folder `run` and the
    /// local folder `local` (R8).
    fn url_app(run: Option<&Path>, local: &Path) -> crate::App {
        let mut c = crate::Config::builder().branch("b").local_dir(local);
        if let Some(run) = run {
            c = c.run_dir(run);
        }
        crate::App::new(c.build().unwrap()).unwrap()
    }

    /// R8: a store process of a store at a URL that `prepare` started with
    /// `--local-dir` l1 is met by a mount with `--local-dir` l2: it joins
    /// (and the D3 check then refuses the other `--local-dir`). `prepare`
    /// makes the run folder and the folder of the store in it with mode 0700.
    #[test]
    fn a_mount_of_a_url_store_with_another_local_dir_joins() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        let store = Path::new("s3://b/p");
        let (l1, l2) = (url_app(Some(&run), &dir.path().join("l1")), url_app(Some(&run), &dir.path().join("l2")));
        assert_eq!(choose_role(&l2, store, false).unwrap(), Role::Own);
        let (ctl, server, mounted) = ctl::prepare(&l1, store).unwrap().into_parts();
        assert_eq!(ctl.parent().unwrap().parent(), Some(run.as_path()));
        for d in [&run, &ctl.parent().unwrap().to_path_buf(), &ctl] {
            assert_eq!(std::fs::metadata(d).unwrap().permissions().mode() & 0o777, 0o700, "{}", d.display());
        }
        assert_eq!(choose_role(&l2, store, false).unwrap(), Role::Join);
        assert_eq!(choose_role(&l2, store, true).unwrap(), Role::Join);
        assert!(!dir.path().join("l1").exists() && !dir.path().join("l2").exists(), "no ctl/ in --local-dir");
        drop((server, mounted));
        // With no run folder, the old rule: one store process per --local-dir.
        let (o1, o2) = (url_app(None, &dir.path().join("l1")), url_app(None, &dir.path().join("l2")));
        std::fs::create_dir_all(o1.journal_dir(&crate::Location::Url { scheme: "s3".into(), bucket: "b".into(), prefix: "p".into() }, None)).unwrap();
        let (_, server, mounted) = ctl::prepare(&o1, store).unwrap().into_parts();
        assert_eq!(choose_role(&o2, store, false).unwrap(), Role::Own);
        drop((server, mounted));
    }

    /// R8, the read path of v2.7.0: a live `server.lock` or `mounted.lock` in
    /// the `ctl/` folder of the journal folder in `--local-dir` (a mount of an
    /// older release) refuses a mount of the store at a URL; a free one does
    /// not. With no run folder the place is the same and the note is due; a
    /// store in a folder has no such place.
    #[test]
    fn an_older_mount_in_the_old_place_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (run, local) = (dir.path().join("run"), dir.path().join("l"));
        let store = Path::new("s3://b/p");
        let app = url_app(Some(&run), &local);
        assert!(!ctl::check_old_place(&app, store).unwrap());
        let at = crate::Location::Url { scheme: "s3".into(), bucket: "b".into(), prefix: "p".into() };
        let old = app.journal_dir(&at, None).join(ctl::CTL_DIR);
        std::fs::create_dir_all(&old).unwrap();
        for name in [ctl::SERVER_LOCK, ctl::MOUNTED_LOCK] {
            // The lock of the older mount unlocks at its drop ([`crate::header::Flock`]):
            // a close alone keeps the lock while a child process that another
            // test starts holds a copy of the handle (until its exec ends).
            let file = crate::header::Flock(std::fs::File::create(old.join(name)).unwrap());
            assert!(!ctl::check_old_place(&app, store).unwrap(), "a free {name}");
            file.0.try_lock().unwrap();
            let e = ctl::check_old_place(&app, store).unwrap_err().to_string();
            assert_eq!(e, format!("a mount of this store with no run folder (key run_dir) or by an older SliceFS runs on this machine (its control files are in {}); unmount that mount first, then mount again", old.display()));
            // Such a copy lives over the drop.
            let copy = file.0.try_clone().unwrap();
            drop(file);
            assert!(!ctl::check_old_place(&app, store).unwrap(), "{name} freed");
            drop(copy);
        }
        assert!(ctl::check_old_place(&url_app(None, &local), store).unwrap(), "no run folder: the note");
        assert!(!ctl::check_old_place(&app, &dir.path().join("store")).unwrap(), "a store in a folder");
    }

    /// PD-13 (a): a first mount that loses the race for the `ctl/` locks
    /// gives way ([`start_first`] gives `None`) and shows none of the lines
    /// of its start: the join that follows shows its own. With no other
    /// store process the lines go to the sink.
    #[test]
    fn a_first_mount_that_loses_the_race_shows_no_lines() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host(&app, &store, no_fuse);
        let (sink, kept) = collect_sink();
        let joiner = || -> Arc<dyn Joiner> { Arc::new(MountJoiner { app: app.clone(), store: store.clone(), base: StartArgs::default(), n_workers: 1, workers_set: false, #[cfg(target_os = "macos")] backend: crate::fuset_backend::FuseTBackend::Fskit, #[cfg(target_os = "macos")] fuse_t_version: (1, 2, 9), #[cfg(target_os = "macos")] appear_within: None, serve: no_fuse, own: Vec::new(), unmount_limit: Duration::MAX }) };
        let temp = StartArgs { commit: Some(head(&app, &store, "b")), temp: true, ..StartArgs::default() };
        let lost = start_first(&app, &store, &temp, None, joiner(), &sink, crate::store_host::UNMOUNT_LIMIT).expect("no error");
        assert!(lost.is_none(), "the start gave way to the store process");
        assert_eq!(take_lines(&kept), Vec::new(), "no line of the start that gave way");
        destroy(&a);
        a.stop();
        let won = start_first(&app, &store, &StartArgs { branch: Some("b".into()), ..StartArgs::default() }, None, joiner(), &sink, crate::store_host::UNMOUNT_LIMIT).expect("no error").expect("this start is the store process");
        assert_eq!(take_lines(&kept), vec![out("Compression of new data: zstd default level (the engine has no setting for none).")]);
        destroy(&won);
        won.stop();
    }

    /// The unmount limit of the joiner of the stop731 wiring test.
    const STOP731_JOIN_LIMIT: Duration = Duration::from_secs(4);

    /// A serve step that fails the join when the joined root did not get
    /// `STOP731_JOIN_LIMIT` as its unmount limit.
    fn serve_needs_the_join_limit(started: &mut Started, _mp: &Path, _n: usize, _stop: &SessionStop, ready: &mut dyn FnMut()) -> std::io::Result<()> {
        let limit = started.fs.unmount_limit();
        if limit != Some(STOP731_JOIN_LIMIT) {
            destroy(started);
            return Err(std::io::Error::other(format!("the joined root has the unmount limit {limit:?}, not {STOP731_JOIN_LIMIT:?}")));
        }
        ready();
        destroy(started);
        Ok(())
    }

    /// Route A of Phase 73.1: `mount.unmount_limit` reaches the file system
    /// of the first mount (through `start_first`, as `run_mount` calls it)
    /// and of a joined root (through the `MountJoiner`). A mount that
    /// `start` makes (a program that calls it directly) has no bound.
    #[test]
    fn stop731_the_unmount_limit_reaches_the_file_system_of_the_first_mount_and_of_a_joined_mount() {
        let app = app();
        let (dir, store) = seeded(&app);
        let temp = start(&app, &store, &StartArgs { commit: Some(head(&app, &store, "b")), temp: true, ..StartArgs::default() }, None).expect("a temp mount");
        assert_eq!(temp.fs.unmount_limit(), None, "a mount that start makes has no bound");
        destroy(&temp);
        temp.stop();
        let base = StartArgs { branch: Some("a".into()), ..StartArgs::default() };
        let joiner: Arc<dyn Joiner> = Arc::new(MountJoiner {
            app: app.clone(),
            store: store.clone(),
            base: base.clone(),
            n_workers: 1,
            workers_set: false,
            #[cfg(target_os = "macos")]
            backend: crate::fuset_backend::FuseTBackend::Fskit,
            #[cfg(target_os = "macos")]
            fuse_t_version: (1, 2, 9),
            #[cfg(target_os = "macos")]
            appear_within: None,
            serve: serve_needs_the_join_limit,
            own: wire(store_options(&MountOptions { start: base.clone(), ..MountOptions::default() }), false),
            unmount_limit: STOP731_JOIN_LIMIT,
        });
        let first = start_first(&app, &store, &base, None, joiner, &print_sink(), Duration::from_secs(3)).expect("no error").expect("this start is the store process");
        assert_eq!(first.fs.unmount_limit(), Some(Duration::from_secs(3)), "the first mount gets the limit of start_first");
        let (_, end) = join(&app, &store, &dir.path().join("m"), MountRoot { branch: Some("b".into()), ..MountRoot::default() });
        assert_eq!(end.map(|e| e.error), Ok(None), "the joined root gets the limit of the joiner");
        destroy(&first);
        first.stop();
    }

    /// The commits of the ref `name`, newest first.
    fn log_of(app: &crate::App, store: &Path, name: &str) -> Vec<(slicefs_traits::key::ObjectKey, metadata::commit::Commit)> {
        let refs = crate::open::ref_map(app, store).unwrap();
        let info = refs.resolve(name, |_| true).unwrap();
        let mut commits = Vec::new();
        refs.log(&info, &mut |item| {
            if let metadata::names::LogItem::Commit(key, c) = item {
                commits.push((key, c));
            }
            Ok(true)
        })
        .unwrap();
        commits
    }

    /// E4 of Phase 61: [`start`] of a branch with no commit makes the
    /// first commit of the branch before it returns: the branch is a ref at
    /// once, its one commit has the empty root directory of the mount and no
    /// parent. A branch that has a commit gets no new commit at the start.
    #[test]
    fn a_mount_of_a_new_branch_commits_its_empty_root() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let s = start(&app, &store, &StartArgs { branch: Some("fresh".into()), ..StartArgs::default() }, None).expect("a mount of a new branch");
        let commits = log_of(&app, &store, "fresh");
        assert_eq!(commits.len(), 1, "one commit, made by the start");
        let (key, first) = &commits[0];
        assert!(first.parents.is_empty() && first.message.is_none(), "{first:?}");
        assert_eq!(head(&app, &store, "fresh"), key.to_hex(), "the head is the first commit");
        assert_eq!(s.fs.meta().current_root(), Some(first.tree), "the tree of the head is the tree of the mount");
        assert!(s.fs.meta().dir_is_empty(1).unwrap(), "an empty root directory");
        assert!(!s.fs.meta().has_uncommitted_changes(), "nothing is left to commit");
        destroy(&s);
        s.stop();

        let before = head(&app, &store, "a");
        let s = start(&app, &store, &StartArgs { branch: Some("a".into()), ..StartArgs::default() }, None).expect("a mount of a branch with a commit");
        assert_eq!(head(&app, &store, "a"), before, "no commit at the start");
        assert_eq!(log_of(&app, &store, "a").len(), log_of(&app, &store, "base").len(), "the clone has only the commits of base");
        destroy(&s);
        s.stop();
    }

    /// The `ctl/` folder that [`links_at_serve`] looks at, and what it saw
    /// there (R1). Only [`each_mount_has_its_ref_link_while_it_runs`] sets it.
    static LINK_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
    static LINKS_SEEN: Mutex<Vec<ctl::LinkRead>> = Mutex::new(Vec::new());
    static RECORDS_SEEN: Mutex<Vec<serde_json::Value>> = Mutex::new(Vec::new());

    /// A serve step with no FUSE that keeps the ref links of [`LINK_DIR`]
    /// while the mount is served, then ends the session.
    fn links_at_serve(started: &mut Started, _mp: &Path, _n: usize, _stop: &SessionStop, ready: &mut dyn FnMut()) -> std::io::Result<()> {
        if let Some(dir) = LINK_DIR.lock().unwrap().clone() {
            for entry in std::fs::read_dir(dir)? {
                let path = entry?.path();
                if path.extension().is_some_and(|e| e == "ref") {
                    LINKS_SEEN.lock().unwrap().extend(ctl::read_link(&path));
                }
                if path.extension().is_some_and(|e| e == "json") {
                    RECORDS_SEEN.lock().unwrap().push(serde_json::from_slice(&std::fs::read(&path)?).unwrap());
                }
            }
        }
        ready();
        destroy(started);
        Ok(())
    }

    /// The ID text of the ref `name`.
    fn ref_id(app: &crate::App, store: &Path, name: &str) -> Option<String> {
        Some(crate::open::ref_map(app, store).unwrap().resolve(name, |_| true).unwrap().id.to_string())
    }

    /// R1 of Phase 61: the first mount, a joined mount and a read-only mount
    /// alone each have the ref link `ctl/mount-<id>.ref` of their ref while
    /// they run, beside their live lock; after the end of each, the link is
    /// gone. The links name the ref by its ID and engine name, never in the
    /// record that `slicefs report` reads.
    #[test]
    fn each_mount_has_its_ref_link_while_it_runs() {
        use crate::ctl::{AccessWord, LinkRead, RefKindWord};
        let app = app();
        let (dir, store) = seeded(&app);
        let link = |name: &str, kind, access| LinkRead { ref_id: ref_id(&app, &store, name), engine_name: Some(name.to_owned()), kind: Some(kind), access: Some(access) };
        // The first mount: its lock and its link, as `run_mount` takes them.
        let a = host_with(&app, &store, links_at_serve, StartArgs { branch: Some("a".into()), ..StartArgs::default() });
        let ctl_dir = ctl::ctl_dir_of(&app, &store).unwrap();
        let lock_a = ctl::take_mount_lock(&app, &store, a.mount_id().unwrap(), &dir.path().join("ma")).unwrap();
        link_ref(&app, &store, &a, &lock_a, &print_sink());
        let live = ctl::live_mounts(&app, &store).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].link, Some(link("a", RefKindWord::Branch, AccessWord::ReadWrite)));
        // A joined mount: its link is there while it is served.
        *LINK_DIR.lock().unwrap() = Some(ctl_dir.clone());
        let (_, end) = join(&app, &store, &dir.path().join("mb"), MountRoot { branch: Some("b".into()), ..MountRoot::default() });
        assert!(end.unwrap().error.is_none());
        *LINK_DIR.lock().unwrap() = None;
        let mut seen = std::mem::take(&mut *LINKS_SEEN.lock().unwrap());
        seen.sort_by(|x, y| x.engine_name.cmp(&y.engine_name));
        assert_eq!(seen, vec![link("a", RefKindWord::Branch, AccessWord::ReadWrite), link("b", RefKindWord::Branch, AccessWord::ReadWrite)]);
        // R2 (61-09): the record of the joined mount has its role and the
        // run facts of this process; the first one has the role `first`.
        let mut records = std::mem::take(&mut *RECORDS_SEEN.lock().unwrap());
        records.sort_by_key(|r| r["role"].as_str().map(str::to_owned));
        assert_eq!(records.iter().map(|r| r["role"].clone()).collect::<Vec<_>>(), [serde_json::json!("first"), serde_json::json!("joined")]);
        assert_eq!((records[1]["workers"].clone(), records[1]["workers_from"].clone()), (serde_json::json!(1), serde_json::json!("default")));
        #[cfg(target_os = "macos")]
        assert_eq!((records[1]["backend"].clone(), records[1]["fuse_t_version"].clone()), (serde_json::json!("fskit"), serde_json::json!("1.2.9")));
        let refs_left = || std::fs::read_dir(&ctl_dir).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "ref")).count();
        assert_eq!(refs_left(), 1, "the link of the joined mount is gone after its end");
        // No ref name in the records that `report` reads.
        for rec in ctl::mount_records(&app, &store).unwrap() {
            let ctl::RecordRead::Recorded(map) = rec else { panic!("a record") };
            assert!(!serde_json::to_string(&map).unwrap().contains("\"a\""), "{map:?}");
        }
        lock_a.release();
        destroy(&a);
        a.stop();
        assert_eq!(refs_left(), 0, "the release removes the link of the first mount");
        // A read-only mount alone.
        let args = StartArgs { branch: Some("b".into()), read_only: true, follow_interval_secs: Some(0), ..StartArgs::default() };
        let ro = start(&app, &store, &args, None).expect("a read-only mount alone");
        let mark = count_read_only_alone(&app, &store, &dir.path().join("mro"), &mount_record(&args, false, RefKindWord::Branch, crate::ctl::RoleWord::Alone, &ro.config), &print_sink()).expect("its lock");
        link_ref(&app, &store, &ro, &mark.lock, &print_sink());
        let live = ctl::live_mounts(&app, &store).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].link, Some(link("b", RefKindWord::Branch, AccessWord::ReadOnly)));
        mark.end();
        assert!(ctl::live_mounts(&app, &store).unwrap().is_empty());
        assert_eq!(refs_left(), 0, "the end of the read-only mount removes its link");
        destroy(&ro);
        ro.stop();
    }
}
