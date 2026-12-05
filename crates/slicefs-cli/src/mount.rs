//! `mount` subcommand — loads a seeded SliceFS store and starts a FUSE session.
//!
//! ## Store layout
//!
//! ```text
//! <store>/
//!   pack/ name/ branch/ ...  # The engine store (objects, tags, branches)
//!   local/                   # This machine: the journal of each branch
//!     <branch>.journal/      # The write log of the branch
//!   mount.lock               # Created on mount, removed on clean unmount
//!   dictionary.bin           # Legacy format — refused at mount; re-seed needed
//! ```
//!
//! A writable mount writes one branch of the store: the branch named after the
//! host name, or `--branch NAME`. The head of the store is the root of the
//! last commit of that branch (a head record, `metadata::head`), and the write
//! log is the journal of the branch on this machine (`--local-dir`).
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

use fuser::{mount, Config, MountOption, SessionACL};
use metadata::mount_lock::{acquire_mount_lock, MountLock, MountLockError};
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::{StoreIo, NODE_CACHE_BYTES};
use metadata::wal::{WalConfig, create_wal};
use slicefs_traits::metadata::MetaError;
use crate::filesystem::{DirtyConfig, SliceFsFilesystem};
use crate::header;
use crate::util::ts;
use chunk_store::ChunkProfile;

// ── Store loading ─────────────────────────────────────────────────────────────

/// The locks of a writable mount (#201): `mount.lock` and the exclusive
/// store lock. The fields drop in their order: `mount.lock` is removed
/// first, and the store lock is released last.
pub struct WriteLocks {
    /// `mount.lock`, the dirty-mount marker.
    pub(crate) mount: MountLock,
    /// The exclusive store lock (`header::lock_write_mount`).
    pub(crate) store: header::StoreLock,
}

/// The node store of a writable mount on its branch, and the journal of the branch.
pub(crate) type BranchIo = (Arc<Mutex<StoreIo>>, Arc<storage_engine::BranchLog>);

/// The node store of a read-only mount, and what it read of the branch.
type ReadOnlyBranch = (Arc<Mutex<StoreIo>>, BranchState);

/// The store of a writable mount: the metadata, its node store and its locks.
type LoadedStore = (DictMetadataStore, Arc<Mutex<StoreIo>>, WriteLocks);

/// What a mount reads of its branch (the shape of the old scan of the
/// segments): the head, the registry, and the journal.
pub(crate) struct BranchState {
    /// The head commit of the branch: the head record that is the root of its
    /// last commit. `None`: the branch has no commit yet.
    pub(crate) head: Option<metadata::head::Head>,
    /// The registry of the head record, with the ref records of the journal
    /// applied in order.
    pub(crate) registry: metadata::registry::Registry,
    /// The requests (`Op` records) of the journal that no commit covers.
    pub(crate) pending: usize,
    /// The journal position of the last record that was read (a request or a
    /// ref record), or `None`.
    pub(crate) last: Option<metadata::wal::JournalLsn>,
}

/// Reads the head of a branch, and the journal that the branch has on this
/// machine. `commit` is the head commit of the branch (`None`: no commit);
/// the head record is the root of it. With `log`, the ref records that no
/// commit covers are applied to the registry (the pass that `scan_store` made
/// over the segments), and the requests are counted: they are replayed by the
/// mount, one at a time, so memory does not grow with the log.
pub(crate) fn read_branch_state(
    cs: &chunk_store::ChunkStore,
    commit: Option<&storage_engine::Commit>,
    log: Option<&storage_engine::BranchLog>,
) -> Result<BranchState, Box<dyn std::error::Error>> {
    use metadata::wal::Record;
    let record = commit
        .map(|c| metadata::head::read_head(cs, c))
        .transpose()
        .map_err(|e| format!("the head of the branch cannot be read: {e}"))?;
    let mut registry = match &record {
        Some(r) => r.registry().map_err(|e| format!("the registry of the head does not decode: {e}"))?,
        None => metadata::registry::Registry::new(),
    };
    let head = record.and_then(|r| r.head());
    let (mut pending, mut last) = (0, None);
    if let Some(log) = log {
        last = metadata::wal::replay(log, &mut |rec| {
            match rec {
                Record::Op(_) => pending += 1,
                Record::RefPut(bytes) => {
                    let entry = metadata::registry::RefEntry::decode(bytes)
                        .map_err(|e| metadata::wal::WalError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("a RefPut record does not decode: {e}"))))?;
                    registry.apply_put(entry);
                }
                Record::RefDel(id) => {
                    registry.apply_del(&id);
                }
            }
            Ok(())
        })
        .map_err(|e| format!("failed to read the write log: {e}"))?;
    }
    Ok(BranchState { head, registry, pending, last })
}

/// The branch that a mount writes: `--branch`, else the name of this host.
fn branch_of(args_branch: Option<&str>) -> Result<String, Box<dyn std::error::Error>> {
    match args_branch {
        Some(b) => Ok(b.to_owned()),
        None => Ok(crate::host::default_branch()?),
    }
}

/// Load a seeded store from disk, returning `(DictMetadataStore, Arc<Mutex<StoreIo>>, WriteLocks)`.
///
/// The returned `WriteLocks` must be kept alive for the duration of the mount;
/// dropping it removes `mount.lock` from the store directory, then releases
/// the store lock. The branch is the branch of this host, with its journal in
/// `local` of the store directory ([`load_store_on`] gives others).
///
/// Steps:
/// 1. Take the exclusive store lock, with no wait. If another mount or an
///    offline command holds it, refuse ("in use") and leave `mount.lock` as
///    it is: it belongs to that holder.
/// 2. Acquire `mount.lock` (returns `DirtyMount` if previous mount crashed).
///    With the store lock held, an existing `mount.lock` is a crash leftover.
///    The write log of the branch (its journal) still holds every request
///    that was durably written before the crash; the caller replays it.
/// 3. Open the branch (the writer lease and the journal) and read its head
///    record.
/// 4. Reconstruct `DictMetadataStore` via `load_from_root`.
/// 5. Create the write log with `wal_config` on the journal and attach it.
///
/// `hash` is `--hash`: a new write hash, recorded under the mount lock
/// before the store opens (`None` keeps the recorded one).
pub fn load_store(
    store_path: &Path,
    wal_config: WalConfig,
    hash: Option<&str>,
) -> Result<LoadedStore, Box<dyn std::error::Error>> {
    load_store_with(store_path, wal_config, hash, NODE_CACHE_BYTES)
}

/// [`load_store`] with the byte cap of the metadata node cache
/// (`--meta-cache-size`). It opens the head as it is (the owner of the last
/// head record) and writes no switch record: [`start`] chooses a ref.
pub fn load_store_with(
    store_path: &Path,
    wal_config: WalConfig,
    hash: Option<&str>,
    meta_cache_size: usize,
) -> Result<LoadedStore, Box<dyn std::error::Error>> {
    load_store_on(store_path, wal_config, hash, meta_cache_size, None, None)
}

/// [`load_store_with`] on the branch `branch` (`None`: the name of this host)
/// with its journal in `local` (`None`: `local` in the store directory).
pub fn load_store_on(
    store_path: &Path,
    wal_config: WalConfig,
    hash: Option<&str>,
    meta_cache_size: usize,
    branch: Option<&str>,
    local: Option<&Path>,
) -> Result<LoadedStore, Box<dyn std::error::Error>> {
    let (locks, opened) = lock_for_write(store_path)?;
    let branch = branch_of(branch)?;
    let (io, log) = open_branch_io(store_path, &branch, local, hash, meta_cache_size, None)?;
    let cs = Arc::clone(io.lock().unwrap().store());
    let state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log))?;
    check_default(store_path, &state.registry)?;
    if state.head.is_none() {
        return Err(format!("no committed state found on the branch {branch} of {}", store_path.display()).into());
    }
    // A request in the journal is replayed by the caller (`oplog::replay_log`),
    // and that also covers the ref records. With no request there is nothing
    // to replay, and the first commit covers the ref records.
    let replayed = if state.pending == 0 { state.last } else { None };
    let meta = open_meta(store_path, &io, &log, state.head, state.registry, opened.header.as_ref(), wal_config, replayed)?;
    Ok((meta, io, locks))
}

/// The steps of a writable mount before any state is read: the refusals of
/// the header, the exclusive store lock and `mount.lock`. Returns the locks
/// (keep them for the whole mount) and the open decision of the header.
///
/// 1. Check the store header. A store that this build may only read is
///    refused ([`start`] chooses the read-only mode for it). A store with no
///    header is not a store.
/// 2. Take the exclusive store lock, with no wait. If another mount or an
///    offline command holds it, refuse ("in use") and leave `mount.lock` as
///    it is: it belongs to that holder (#201).
/// 3. Acquire `mount.lock` (`DirtyMount` if a previous mount crashed). With
///    the store lock held, an existing `mount.lock` is a crash leftover; the
///    write log is replayed by the mount, and the stale file is replaced.
fn lock_for_write(store_path: &Path) -> Result<(WriteLocks, header::Opened), Box<dyn std::error::Error>> {
    if store_path.join("dictionary.bin").exists() {
        return Err(format!(
            "legacy store format detected at {}. Re-seed required: slicefs seed <store> <source>",
            store_path.display()
        ).into());
    }

    // The store header, before the lock. The read-only mode is
    // `load_store_read_only`, chosen by `start`: refuse it here.
    let opened = header::check(store_path, header::Want::Mount)?;
    if opened.header.is_none() {
        return Err(format!(
            "store not found at {}: it has no header (the tag sys/format); make one with: slicefs seed",
            store_path.display()
        ).into());
    }
    if let header::Access::ReadOnly(flag) = &opened.access {
        return Err(header::msg_ro_write(store_path, flag).into());
    }

    // The exclusive store lock, before mount.lock (#201). If it is held, a
    // live daemon (or an offline command) owns the store and its
    // mount.lock: refuse, and touch nothing.
    let store_lock = header::lock_write_mount(store_path)?;

    // With the store lock held, no other mount runs: DirtyMount means a
    // previous mount crashed. The journal holds every durably written
    // request, and the mount replays them.
    let mount_lock = match acquire_mount_lock(store_path) {
        Ok(lock) => lock,
        Err(MountLockError::DirtyMount) => {
            // Remove the stale lock file and create a fresh one.
            let _ = std::fs::remove_file(store_path.join("mount.lock"));
            acquire_mount_lock(store_path)
                .map_err(|e| format!("failed to acquire mount lock after dirty mount: {}", e))?
        }
        Err(e) => return Err(format!("mount lock error: {}", e).into()),
    };
    Ok((WriteLocks { mount: mount_lock, store: store_lock }, opened))
}

/// The node store (the front on the branch, with the node cache) of a
/// writable mount, with the write hash of `--hash` (recorded now, under the
/// lock; `None` keeps the recorded one), and the journal of the branch on this
/// machine. The cache cap is set before the store loads: the store keeps the
/// cache it is given. The writer holds the lease of the branch from here: a
/// live writer of the same branch is `BranchBusy`.
pub(crate) fn open_branch_io(
    store_path: &Path,
    branch: &str,
    local: Option<&Path>,
    hash: Option<&str>,
    meta_cache_size: usize,
    zstd_level: Option<i32>,
) -> Result<BranchIo, Box<dyn std::error::Error>> {
    crate::content::select_hash(store_path, hash)?;
    let (mut node_io, log) = crate::content::store_io_on_branch(store_path, branch, local, zstd_level)?;
    node_io.set_node_cache_bytes(meta_cache_size);
    if let Some(kept_at) = log.set_aside() {
        eprintln!("{}", set_aside_message(branch, kept_at));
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
/// branch with no commit): reconstruct it with `load_from_root`, check the
/// head, attach the head commit and the registry (`check_head` read the head
/// commit), then create the write log on the journal `log` and attach it.
/// `replayed` is the last record of the journal that the caller applied (see
/// `DictMetadataStore::note_replayed`). `header` is the header of the store
/// (every commit object of the store carries its node ID).
#[allow(clippy::too_many_arguments, reason = "the parts of one open; a struct would only move them")]
pub(crate) fn open_meta(
    store_path: &Path,
    io: &Arc<Mutex<StoreIo>>,
    log: &Arc<storage_engine::BranchLog>,
    head: Option<metadata::head::Head>,
    registry: metadata::registry::Registry,
    header: Option<&header::Header>,
    wal_config: WalConfig,
    replayed: Option<metadata::wal::JournalLsn>,
) -> Result<DictMetadataStore, Box<dyn std::error::Error>> {
    let node_id = node_of(header)?;
    let mut meta = match head {
        Some(head) => {
            let meta = DictMetadataStore::load_from_root(io.clone(), &head.root)
                .map_err(|e| load_error(store_path, "failed to reconstruct metadata store", e))?;
            check_head(io, &head, &registry)?;
            meta.attach_refs(RefsInit { owner: head.owner, node_id, head: Some((head.commit, head.root)), registry });
            meta
        }
        None => {
            let meta = DictMetadataStore::new(io.clone());
            meta.attach_refs(RefsInit { owner: metadata::registry::RefId::NIL, node_id, head: None, registry });
            meta
        }
    };
    let wal = create_wal(wal_config, Arc::clone(log)).map_err(|e| format!("failed to create WAL: {}", e))?;
    meta.set_wal(wal);
    meta.note_replayed(replayed);
    Ok(meta)
}

/// Replay the pending write log of the branch onto its own owner and commit
/// it (MNT-03). The owner of a log is the owner of the head record that the
/// log follows (`state.head`), so the requests apply to the tree they were
/// made on, never to the tree of the ref that the mount will open. Nothing
/// here moves the head to another ref, and no record leaves the journal
/// before it is replayed and committed: the commit is the first write that
/// covers the log.
///
/// It streams the journal (`oplog::replay_log`, bounded memory) and always
/// commits when it runs, also when the replay applied nothing: the commit
/// covers the log, so the log is closed. The commit carries `opts.message`.
/// It returns the `Replayed` line and the outcome of the commit, and prints
/// nothing. The front and the journal stay open: the caller goes on with
/// them (the mount), and a failed replay or commit returns the error with the
/// journal as it was, for the next start.
pub(crate) fn recover_pending(
    store_path: &Path,
    io: &Arc<Mutex<StoreIo>>,
    log: &Arc<storage_engine::BranchLog>,
    state: &BranchState,
    opts: &crate::mount_target::RecoverOpts,
) -> Result<crate::mount_target::Recovered, Box<dyn std::error::Error>> {
    let owner = state.head.map_or(metadata::registry::RefId::NIL, |h| h.owner);
    let meta = open_meta(store_path, io, log, state.head, state.registry.clone(), opts.header, opts.wal_config.clone(), None)?;
    let fs = SliceFsFilesystem::new(meta, io.clone(), Some(store_path.to_path_buf()));
    fs.content().set_zstd_level(opts.zstd_level);
    fs.set_dirty_config(opts.dirty);
    let stop = |fs: &SliceFsFilesystem| {
        let _ = fs.meta().shutdown_wal();
    };
    let stats = match crate::oplog::replay_log(&fs, log) {
        Ok(stats) => stats,
        Err(e) => {
            stop(&fs);
            return Err(format!("write log replay failed: {e}").into());
        }
    };
    let meta = fs.meta();
    let outcome = match meta.begin_commit_with(opts.message.map(str::to_owned)).and_then(|p| meta.finish_commit_outcome(p)) {
        Ok(outcome) => outcome,
        Err(e) => {
            stop(&fs);
            return Err(format!("commit after replay failed: {e}").into());
        }
    };
    let synced = meta.flush_wal();
    stop(&fs);
    synced.map_err(|e| format!("sync after replay failed: {e}"))?;
    Ok(crate::mount_target::Recovered { line: crate::mount_target::recovery_line(&stats, &owner), outcome })
}

/// The mount of the ref `target` as the head of the branch (the old switch
/// record): one commit of a head record whose owner is `target`, with the tree
/// of the target commit and the registry of `state`. Returns `false` when the
/// target already owns the head (nothing is written).
///
/// Preconditions: the pending write log was replayed and committed
/// ([`recover_pending`]); the switch moves the head of the branch, so a
/// request that was not replayed would be applied to another tree. The commit
/// covers the ref records that the registry of `state` already has.
pub(crate) fn switch_head(
    io: &Arc<Mutex<StoreIo>>,
    log: &Arc<storage_engine::BranchLog>,
    state: &BranchState,
    target: &crate::mount_target::Target,
) -> Result<bool, Box<dyn std::error::Error>> {
    let head = state.head.as_ref().ok_or("no committed state found on the branch")?;
    if target.id == head.owner {
        return Ok(false);
    }
    if state.pending != 0 {
        return Err(format!("the switch to ref {} is refused: the branch has a write log that it would drop", target.id).into());
    }
    let cs = Arc::clone(io.lock().unwrap().store());
    let commit = metadata::commit::read_commit(&mut metadata::store_io::NodeReader(Arc::clone(&cs)), &target.commit)
        .map_err(|e| format!("the commit {} of ref {} cannot be read: {e}", target.commit.to_hex(), target.id))?;
    let record = metadata::head::HeadRecord {
        owner: target.id,
        commit: Some(target.commit),
        root: commit.tree,
        checkpoint: state.registry.encode_checkpoint(),
    };
    let id = cs.put_kind(metadata::kinds::K_HEAD, &record.encode()).map_err(|e| format!("cannot write the switch record: {e}"))?;
    cs.commit_branch(log, id, metadata::kinds::K_HEAD, &[], state.last).map_err(|e| format!("cannot write the switch record: {e}"))?;
    Ok(true)
}

/// The store of a read-only mount: the metadata and its node store.
type ReadOnlyStore = (DictMetadataStore, Arc<Mutex<StoreIo>>);

/// Load a store for the read-only daemon mode (a store with the unknown
/// ro_compat flag `flag`): the head record of the branch of this host, a
/// reader of its head commit, no write hash change, no write log, no
/// `mount.lock`. Nothing in the store changes. Refuses a store that needs a
/// writer first: `mount.lock` exists (a crash, or a mount runs now). It opens
/// the head as it is; [`start`] opens the ref that a mount asks for with
/// [`load_store_read_only_at`].
pub fn load_store_read_only(
    store_path: &Path,
    flag: &header::Flag,
) -> Result<ReadOnlyStore, Box<dyn std::error::Error>> {
    load_store_read_only_with(store_path, flag, NODE_CACHE_BYTES)
}

/// [`load_store_read_only`] with the byte cap of the metadata node cache
/// (`--meta-cache-size`).
pub fn load_store_read_only_with(
    store_path: &Path,
    flag: &header::Flag,
    meta_cache_size: usize,
) -> Result<ReadOnlyStore, Box<dyn std::error::Error>> {
    let (io, state) = open_read_only_branch(store_path, flag, meta_cache_size, None, None)?;
    let head = state.head.as_ref().ok_or_else(|| no_head(store_path))?;
    let target = crate::mount_target::Target { id: head.owner, commit: head.commit, kind: None, name: None };
    let loaded = load_read_only_at(store_path, io, &state, &target)?;
    check_default(store_path, &state.registry)?;
    Ok(loaded)
}

fn no_head(store_path: &Path) -> String {
    format!("no committed state found on the branch of {}", store_path.display())
}

/// The refusals of a mount of a store that this release can only read
/// (`mount.lock` exists: a crash, or a mount runs now; a legacy store), then
/// a reader of the head commit of the branch `branch` (`None`: this host).
/// Reads only. The write log of the branch is not read: this release cannot
/// replay it.
fn open_read_only_branch(
    store_path: &Path,
    flag: &header::Flag,
    meta_cache_size: usize,
    branch: Option<&str>,
    local: Option<&Path>,
) -> Result<ReadOnlyBranch, Box<dyn std::error::Error>> {
    if store_path.join("mount.lock").exists() {
        return Err(header::msg_lock_present(store_path, flag).into());
    }
    if store_path.join("dictionary.bin").exists() {
        return Err(format!(
            "legacy store format detected at {}. Re-seed required: slicefs seed <store> <source>",
            store_path.display()
        ).into());
    }
    let branch = branch_of(branch)?;
    let (mut node_io, commit) = crate::content::store_io_read_branch(store_path, &branch)?;
    node_io.set_node_cache_bytes(meta_cache_size);
    let cs = Arc::clone(node_io.store());
    let mut state = read_branch_state(&cs, commit.as_ref(), None)?;
    // A write log that a crash left has requests that this release cannot
    // replay. The journal is read with no lease and no change.
    if let Some(commit) = &commit {
        let local = local.map_or_else(|| crate::content::default_local_dir(store_path), Path::to_path_buf);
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

/// The mount of a store with the unknown ro_compat flag `flag` at the ref
/// that `root` names (`None`: the default branch, or the head of a store with
/// no refs). It has the refusal for `mount.lock` and then loads the commit of
/// that ref, read-only: no switch record, no write log, nothing in the store
/// changes. Returns the target too, so that the caller can print it. A tag, a
/// pin and a branch mount the same way here; a temp ref is refused with the
/// promote hint.
fn load_store_read_only_at(
    store_path: &Path,
    flag: &header::Flag,
    meta_cache_size: usize,
    root: Option<&str>,
    branch: Option<&str>,
    local: Option<&Path>,
) -> Result<(ReadOnlyStore, crate::mount_target::Target), Box<dyn std::error::Error>> {
    let (io, state) = open_read_only_branch(store_path, flag, meta_cache_size, branch, local)?;
    if state.head.is_none() {
        return Err(no_head(store_path).into());
    }
    check_default(store_path, &state.registry)?;
    let target = crate::mount_target::resolve_target(root, &state, store_path)?;
    let loaded = load_read_only_at(store_path, io, &state, &target)?;
    Ok((loaded, target))
}

/// Load the commit `target.commit` of `state` on the node store `io`, with no
/// write log (nothing is written, none is made). The tree comes from that
/// commit, not from the head, so a tag or a pin shows its own state. The head
/// is checked as for every load, and the registry of `state` is attached with
/// `target.id` as the owner: no commit runs on this store, so the owner never
/// moves the head.
fn load_read_only_at(
    store_path: &Path,
    io: Arc<Mutex<StoreIo>>,
    state: &BranchState,
    target: &crate::mount_target::Target,
) -> Result<ReadOnlyStore, Box<dyn std::error::Error>> {
    let head = state.head.as_ref().ok_or_else(|| no_head(store_path))?;
    // The tree of the head is the root of the head record (the order of the
    // checks of a head load stays: tree first, so an interim store gets M19
    // before any other message, then `check_head`). Another commit gives its
    // own tree.
    let tree = if target.commit == head.commit {
        head.root
    } else {
        let cs = Arc::clone(io.lock().unwrap().store());
        metadata::commit::read_commit(&mut metadata::store_io::NodeReader(cs), &target.commit)
            .map_err(|e| format!("the commit {} of ref {} cannot be read: {e}", target.commit.to_hex(), target.id))?
            .tree
    };
    let meta = DictMetadataStore::load_from_root(io.clone(), &tree)
        .map_err(|e| load_error(store_path, "failed to reconstruct metadata store", e))?;
    check_head(&io, head, &state.registry)?;
    let node_id = node_of(header::check(store_path, header::Want::Read)?.header.as_ref())?;
    meta.attach_refs(RefsInit { owner: target.id, node_id, head: Some((target.commit, tree)), registry: state.registry.clone() });
    Ok((meta, io))
}

/// The checks of a head at load (CMT-03), shared by both loaders: the head
/// commit decodes, its tree is the root of the head record, and the owner
/// ref names this commit. Only the head commit is read: a parent is weak,
/// and one that is gone does not stop a mount.
pub(crate) fn check_head(
    io: &Arc<Mutex<StoreIo>>,
    head: &metadata::head::Head,
    registry: &metadata::registry::Registry,
) -> Result<(), Box<dyn std::error::Error>> {
    let cs = Arc::clone(io.lock().unwrap().store());
    let mut reader = metadata::store_io::NodeReader(cs);
    let commit = metadata::commit::read_commit(&mut reader, &head.commit)
        .map_err(|e| format!("the head commit {} cannot be read: {e}", head.commit.to_hex()))?;
    if commit.tree != head.root {
        return Err(format!(
            "the head commit {} holds tree {}, but the head record names tree {}",
            head.commit.to_hex(),
            commit.tree.to_hex(),
            head.root.to_hex()
        )
        .into());
    }
    if head.owner != metadata::registry::RefId::NIL {
        match registry.get(&head.owner) {
            Some(e) if e.target == head.commit => {}
            Some(e) => {
                return Err(format!(
                    "the owner ref {} names commit {}, but the head commit is {}",
                    head.owner,
                    e.target.to_hex(),
                    head.commit.to_hex()
                )
                .into())
            }
            None => return Err(format!("the owner ref {} is not in the registry", head.owner).into()),
        }
    }
    Ok(())
}

/// A store with refs and no default branch is not mounted: `root delete
/// --force` or `root unset <ref> default` left it so, and the mount would
/// have to guess a branch. A store with no refs at all (one that was made
/// without a seed) mounts as before. Both loaders call this; the offline
/// root commands do not, so `root set <store> <ref> default` can repair the
/// store.
pub(crate) fn check_default(store_path: &Path, registry: &metadata::registry::Registry) -> Result<(), Box<dyn std::error::Error>> {
    if !registry.is_empty() && registry.default_ref().is_none() {
        return Err(format!(
            "the store at {0} has no default branch. Name one with `slicefs root set {0} <ref> default`, then mount again.",
            store_path.display()
        )
        .into());
    }
    Ok(())
}

/// The node ID of a store header: every commit object of the store carries
/// it. A header always has one (the parse refuses a format 9 header with no
/// node line); `None` is a store with no header at all.
pub(crate) fn node_of(header: Option<&header::Header>) -> Result<[u8; 16], Box<dyn std::error::Error>> {
    header.and_then(header::Header::node).ok_or_else(|| "the store header has no node line".into())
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

/// Determine the next segment ID by scanning existing segment files.
///
/// Returns `max_existing_id + 1`, or `1` if no segments exist.
#[allow(dead_code, reason = "the offline writers of plan 41-29 and the tests of the segment files still name it")]
pub(crate) fn next_segment_id(segs_dir: &Path) -> u64 {
    let max_id = std::fs::read_dir(segs_dir)
        .ok()
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with("segment-") && name.ends_with(".seg") {
                        // segment-000042.seg → parse "000042"
                        let num_str = &name[8..name.len() - 4];
                        num_str.parse::<u64>().ok()
                    } else {
                        None
                    }
                })
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    max_id + 1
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
    #[cfg(target_os = "macos")] backend: Option<&crate::backend::FuseTBackend>,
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

/// Debug builds only (POOL-03 live check): with the variable below set to
/// a number k of 1 or more, the k-th new entry of this mount panics at its
/// half-done point (linked, its record not appended). Creates, mknods,
/// symlinks and mkdirs count together. Any other value is ignored.
#[cfg(debug_assertions)]
fn set_test_panic_create(fs: &SliceFsFilesystem) {
    let Ok(v) = std::env::var("SLICEFS_TEST_PANIC_CREATE") else { return };
    let k = match v.trim().parse::<u64>() {
        Ok(k) if k >= 1 => k,
        _ => {
            eprintln!("[{}] WARNING: SLICEFS_TEST_PANIC_CREATE={v:?} is not a number of 1 or more; ignored", ts());
            return;
        }
    };
    eprintln!(
        "[{}] WARNING: test panic set: new entry number {k} panics (creates, mknods, symlinks and mkdirs count together)",
        ts()
    );
    let seen = std::sync::atomic::AtomicU64::new(0);
    fs.test_set_mkdir_hook(Some(Arc::new(move || {
        if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 == k {
            panic!("SLICEFS_TEST_PANIC_CREATE: test panic in new entry number {k}");
        }
    })));
}

// ── start / stop ──────────────────────────────────────────────────────────────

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
    /// `--gc-interval` in seconds. Object collection is off, so a value
    /// other than 0 only prints a note.
    pub gc_interval_secs: u64,
    /// The zstd level of new data (0: the default level of zstd; the engine has no "none").
    pub zstd_level: i32,
    /// `--hash`: a new write hash (`None` keeps the recorded one).
    pub hash: Option<String>,
    /// `--chunk-profile`: the profile the store must have (`None` takes
    /// the recorded one).
    pub chunk_profile: Option<ChunkProfile>,
    /// The dirty-data values (checked by the caller before any side effect).
    pub dirty: DirtyConfig,
    /// `--meta-cache-size`: the byte cap of the metadata node cache (`None`:
    /// the default of 64 MiB, `NODE_CACHE_BYTES`).
    pub meta_cache_size: Option<usize>,
    /// `--root`: the branch to mount, as a selector (`None`: the default
    /// branch of the store).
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
}

/// A mount after its setup: the file system, its FUSE configuration, and
/// the threads and the lock that [`Started::stop`] ends.
pub struct Started {
    /// The file system to give to the FUSE session.
    pub fs: Arc<SliceFsFilesystem>,
    /// The FUSE configuration (mount options and ACL).
    pub config: Config,
    /// The open decision of the store header.
    pub access: header::Access,
    /// The clone of `fs` that stops the flusher (`None`: no flusher started).
    flusher_fs: Option<Arc<SliceFsFilesystem>>,
    /// The commit timer thread (`None`: not started) and its stop flag.
    commit_timer: Option<std::thread::JoinHandle<()>>,
    commit_shutdown: Arc<crate::stop::StopSignal>,
    /// The store path: [`Started::stop`] reads the segments of a temp mount.
    store: std::path::PathBuf,
    /// The temp ref of `--commit --temp` (`None` for every other mount).
    /// [`Started::stop`] removes it at a clean unmount.
    temp: Option<metadata::registry::RefId>,
    // The three locks are the last fields, in the order of their release:
    // fields drop in declaration order, so an implicit drop (a panic between
    // `start` and `stop`) releases them in the order of `stop` too.
    /// The flock of the ref this mount uses (MNT-02): it makes the ref
    /// "mounted" for `root list`, and keeps delete and expiry away from it.
    /// A writable mount makes the file and holds it exclusive; a read-only
    /// mount (a tag or a pin, or a store that this release can only read)
    /// writes nothing, so it holds the lock (shared) only when the file
    /// already exists. `None` for a store with no owner ref. Dropped after
    /// the file system, before `lock` and `store_lock`.
    root_lock: Option<crate::roots::RootLock>,
    /// `mount.lock` (`None`: a store that this release can only read takes
    /// none). A tag or pin mount of a writable store holds it, as a writable
    /// mount does. Dropped after `root_lock`.
    lock: Option<MountLock>,
    /// The store lock: shared for a store that this release can only read,
    /// exclusive for every mount of a store that it can write, also a tag or
    /// pin mount (#201). Dropped last, after `lock`.
    store_lock: Option<header::StoreLock>,
}

/// What [`Started::stop`] did. The caller may ignore it: a mount that is not
/// a temp mount has nothing to report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopReport {
    /// The end of the temp ref of a temp mount (`None`: not a temp mount).
    pub temp: Option<TempEnd>,
    /// True when the file system shut down (a clean unmount) but its final
    /// commit failed (WR-01). A stop with no shutdown (a crash) is false.
    pub final_commit_failed: bool,
}

impl StopReport {
    /// The result of the mount process after the unmount (owner decision
    /// (a)): an error when the final commit failed, so the process exits
    /// with code 1. `run_mount` prints the unmount line first.
    pub fn result(&self) -> Result<(), Box<dyn std::error::Error>> {
        if self.final_commit_failed {
            return Err("the final commit at the unmount failed; the head does not hold the last writes of the mount; the next mount replays a write log that the mount left".into());
        }
        Ok(())
    }
}

/// The end of the temp ref of a temp mount (TMP-01).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TempEnd {
    /// A clean unmount: one root record names the default branch and leaves
    /// the temp ref out. `commit` is the final commit of the temp ref.
    Removed {
        /// The temp ref.
        id: metadata::registry::RefId,
        /// The last commit of the temp ref.
        commit: slicefs_traits::key::ObjectKey,
    },
    /// `root set <temp> kind branch` made the temp ref a branch while it was
    /// mounted (research F13): it stays, at a clean unmount and after a
    /// crash, with its lock file. No root record moves the head. `commit` is
    /// the target of the ref in the scan at the stop (after a crash, the next
    /// mount replays the write log onto it).
    Promoted {
        /// The ref, now a branch.
        id: metadata::registry::RefId,
        /// The last commit of the ref.
        commit: slicefs_traits::key::ObjectKey,
    },
    /// Not a clean unmount, or a step of the removal failed: the temp ref
    /// stays for the crash rule. The note is on stderr.
    Kept {
        /// The temp ref.
        id: metadata::registry::RefId,
    },
}

/// The stdout line of the end of a temp ref (CONTEXT [Unmount output]):
/// `temp branch <id> removed; final commit <hash>`, or with `json` one JSON
/// line with `temp_branch`, `removed` and `final_commit`. A promoted ref
/// (research F13) has its own line, which says that the ref stays, and its
/// JSON has `removed` false and `promoted` true. `None` for a kept temp ref:
/// its note goes to stderr.
pub fn temp_end_line(end: &TempEnd, json: bool) -> Option<String> {
    Some(match end {
        TempEnd::Removed { id, commit } if json => {
            serde_json::json!({ "temp_branch": id.to_string(), "removed": true, "final_commit": commit.to_hex() }).to_string()
        }
        TempEnd::Removed { id, commit } => format!("temp branch {id} removed; final commit {}", commit.to_hex()),
        TempEnd::Promoted { id, commit } if json => {
            serde_json::json!({ "temp_branch": id.to_string(), "removed": false, "promoted": true, "final_commit": commit.to_hex() }).to_string()
        }
        TempEnd::Promoted { id, commit } => format!("temp branch {id} was made a branch while mounted; it stays; final commit {}", commit.to_hex()),
        TempEnd::Kept { .. } => return None,
    })
}

/// The setup of a mount, from the store load to the commit timer: take the
/// locks and scan the store; replay a write log that a crash left onto its own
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
pub fn start(
    store_path: &Path,
    args: &StartArgs,
    #[cfg(target_os = "macos")] backend: Option<&crate::backend::FuseTBackend>,
    #[cfg(not(target_os = "macos"))] backend: Option<()>,
) -> Result<Started, Box<dyn std::error::Error>> {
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
    let opened = header::check(store_path, header::Want::Mount)?;
    if opened.header.is_some() {
        crate::content::check_profile(store_path, opened.header.as_ref(), args.chunk_profile)?;
    }
    let access = opened.access;
    if temp_commit.is_some() && matches!(access, header::Access::ReadOnly(_)) {
        return Err("a temporary branch needs a store that this release can write".into());
    }
    // A read-only mount writes nothing: refuse the options that write.
    if let header::Access::ReadOnly(flag) = &access
        && args.hash.is_some()
    {
        return Err(header::msg_ro_hash(store_path, flag).into());
    }
    let wal_config = parse_wal_config(args.wal_strategy.as_deref());

    // A store that this release can write: the exclusive store lock and
    // mount.lock, then the load of the ref (writable for a branch; for a tag or
    // a pin: no write log and a read-only chunk store, the locks stay). A store
    // that it can only read: no mount.lock, no write log, a read-only store;
    // the shared store lock first, so a SliceFS that can write the store sees
    // the mount (no file is written for it).
    // The locks are declared before everything else of the mount, so on an
    // error below (`?`) they drop after it, the store lock last (#201).
    let store_lock: Option<header::StoreLock>;
    let mount_lock: Option<MountLock>;
    let meta_cache_size = args.meta_cache_size.unwrap_or(NODE_CACHE_BYTES);
    // `mount_writable` is the mode of this mount. `access` is the mode of the
    // store: a store that this release can write may still mount read-only,
    // when the target is a tag or a pin.
    let (meta, io, mount_writable) = match &access {
        header::Access::ReadWrite => {
            let (locks, _) = lock_for_write(store_path)?;
            // A temp mount makes a temp ref with a write of the registry: it
            // is not on the engine branch yet.
            if temp_commit.is_some() {
                return Err("--commit --temp is not ported to the engine branch yet (plan 41-29)".into());
            }
            let branch = branch_of(args.branch.as_deref())?;
            // The branch of this host: the writer lease and the journal. A
            // live writer of the same branch makes the mount fail here, with
            // nothing changed. The recorded write hash is checked here too.
            let (io, log) =
                open_branch_io(store_path, &branch, args.local_dir.as_deref(), args.hash.as_deref(), meta_cache_size, Some(args.zstd_level))?;
            let cs = Arc::clone(io.lock().unwrap().store());
            // The order matters (research Q2): the refusals first, then the
            // writes. A refused mount writes nothing, except the recovery of
            // a write log that a crash left (MNT-03).
            let mut state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log))?;
            check_default(store_path, &state.registry)?;
            // MNT-03: a pending write log is replayed onto its own owner and
            // committed before the target is resolved and before any switch,
            // so no write is lost or applied to the ref that this mount opens.
            // The commit covers the log; the read after it shows the new head.
            if state.pending > 0 {
                let opts = crate::mount_target::RecoverOpts {
                    hash: None,
                    wal_config: wal_config.clone(),
                    meta_cache_size,
                    zstd_level: args.zstd_level,
                    dirty: &args.dirty,
                    header: opened.header.as_ref(),
                    message: None,
                };
                let recovered = recover_pending(store_path, &io, &log, &state, &opts)?;
                println!("{}", recovered.line);
                state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log))?;
            }
            // A branch with no commit is new: an empty store, with no refs.
            // Else the ref to mount: a branch, a tag, a pin, or the head of a
            // store with no refs.
            let target = match state.head {
                Some(_) => Some(crate::mount_target::resolve_target(args.root.as_deref(), &state, store_path)?),
                None if args.root.is_some() => {
                    return Err(format!("cannot mount {}: the branch {branch} has no commit and no refs", args.root.as_deref().unwrap_or("")).into())
                }
                None => None,
            };
            if let Some(target) = &target {
                crate::mount_target::refuse_foreign_log(store_path, &state, target)?;
            }
            let mount_writable = target.as_ref().is_none_or(|t| t.is_writable());
            let meta = if mount_writable {
                // WR-02: a head that no ref names was kept as a temporary
                // branch before the switch moved away from it. That write of
                // a ref is not on the engine branch yet.
                if let (Some(head), Some(target)) = (&state.head, &target)
                    && !state.registry.is_empty()
                    && head.owner == metadata::registry::RefId::NIL
                    && target.id != head.owner
                    && !state.registry.iter().any(|e| e.target == head.commit)
                {
                    return Err(format!(
                        "the head commit {} is named by no ref, and the switch to ref {} would drop it; keeping it as a temporary branch is not ported to the engine branch yet (plan 41-29)",
                        head.commit.to_hex(),
                        target.id
                    )
                    .into());
                }
                if let Some(target) = &target
                    && switch_head(&io, &log, &state, target)?
                {
                    state = read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log))?;
                }
                // With no request to replay (the recovery ran, or there was
                // none), the first commit covers the ref records that the
                // registry has.
                open_meta(store_path, &io, &log, state.head, state.registry.clone(), opened.header.as_ref(), wal_config, state.last)?
            } else {
                // A tag or a pin (MNT-01): no rescue and no switch, because
                // the head stays with its owner and nothing is written; no
                // write log; the tree of the target commit. The store lock,
                // `mount.lock` and the writer of the branch stay held for
                // the whole mount.
                let Some(target) = &target else { unreachable!("a mount with no target is writable") };
                load_read_only_at(store_path, Arc::clone(&io), &state, target)?.0
            };
            if let Some(line) = target.as_ref().and_then(|t| t.line(mount_writable)) {
                println!("{line}");
            }
            store_lock = Some(locks.store);
            mount_lock = Some(locks.mount);
            (meta, io, mount_writable)
        }
        header::Access::ReadOnly(flag) => {
            let lock = header::lock_read_mount(store_path)?;
            // `--root` opens the commit of that ref, read-only; the refusal
            // for `mount.lock` stays.
            let ((meta, io), target) = load_store_read_only_at(store_path, flag, meta_cache_size, args.root.as_deref(), args.branch.as_deref(), args.local_dir.as_deref())?;
            println!("{}", header::msg_mount_read_only(store_path, flag));
            if let Some(line) = target.line(false) {
                println!("{line}");
            }
            store_lock = Some(lock);
            mount_lock = None;
            (meta, io, false)
        }
    };
    // The root lock of the ref this mount uses (MNT-02): after the store
    // lock and `mount.lock`, so on an error it drops first. A writable mount
    // makes the file and holds it exclusive; a read-only mount writes
    // nothing, so it takes the lock shared and only when the file exists.
    // The request server (`ctl`) takes its lock after this lock, so no
    // request reaches the window of the switch and the temp ref above
    // (IN-01, research Q5). Do not move this lock.
    let owner = meta.owner();
    // A temp mount owns its new temp ref: the switch made it the owner.
    let temp = temp_commit.map(|_| owner);
    let root_lock = if owner == metadata::registry::RefId::NIL {
        None
    } else {
        let taken = if mount_writable {
            crate::roots::RootLock::try_acquire(store_path, &owner, false)
        } else {
            crate::roots::RootLock::try_acquire_existing(store_path, &owner, true)
        };
        match taken.map_err(|e| format!("cannot take the lock of ref {owner}: {e}"))? {
            Some(lock) => Some(lock),
            None => return Err(format!("ref {owner} is mounted by another process; unmount it first").into()),
        }
    };
    // The request server, first part (LIVE-01): `ctl/`, the cleanup and the
    // server lock, before any thread starts, so a refusal here leaves no
    // thread. A store that this release can only read gets no server (F7):
    // the mount writes nothing. The thread starts last, below.
    let ctl = match access {
        header::Access::ReadWrite => Some(crate::ctl::prepare(store_path)?),
        header::Access::ReadOnly(_) => None,
    };

    // Expiry pass, sweep, flusher and commit timer: only a writable mount.

    let mut config = build_mount_options(args.noatime, args.allow_other, backend);
    if !mount_writable {
        config.mount_options.push(MountOption::RO);
    }

    let mut fs = SliceFsFilesystem::new(
        meta,
        io,
        Some(store_path.to_path_buf()),
    );
    fs.set_read_only(!mount_writable);
    // No mount runs a GC while object collection is off.
    if !mount_writable {
        println!("Chunk store: read-only.");
    }
    if args.gc_interval_secs != 0 {
        eprintln!("--gc-interval: object collection is off in this build");
    }
    fs.content().set_zstd_level(args.zstd_level);
    if args.zstd_level > 0 {
        println!("Compression of new data: zstd level {}.", args.zstd_level);
    } else {
        // The engine has no setting for "no compression": level 0 is the
        // default level of zstd.
        println!("Compression of new data: zstd default level (the engine has no setting for none).");
    }

    fs.set_dirty_config(&args.dirty);

    // The write log of a crash was replayed and committed before the switch
    // (`recover_pending_log`), so the log of this mount is empty here. Not on a
    // read-only mount (the log stays for the next normal mount).
    if mount_writable {
        // The expiry pass (PIN-02), after the recovery. The ref of this mount
        // is the owner, so it is skipped; each removal is one synced record,
        // and the next commit folds them. Then the sweep (TMP-02), with the
        // same time: each temp ref that no mount owns and that has no end time
        // gets one, 24 h from now. Not when the clock is behind the high-water
        // time (CR-01): an end time from that clock can already be over when
        // the clock is correct again. The refs keep no end time until a start
        // with a clock that is not behind.
        let now = crate::roots::Now::read().secs;
        let pass = crate::expiry::run_pass(fs.meta(), store_path, now);
        for note in crate::expiry::notes(&pass) {
            eprintln!("{note}");
        }
        let pass = pass.map_err(|e| format!("expiry at mount start failed: {e}"))?;
        if !pass.clock_behind {
            crate::mount_target::sweep_temp_refs(fs.meta(), store_path, now).map_err(|e| format!("the end time of a temporary branch at mount start failed: {e}"))?;
        }
    }
    let fs = Arc::new(fs);

    // The dirty-data flusher (Phase 20). Not on a read-only mount.
    // The clone is for the stop after mount() returns.
    let flusher_fs = mount_writable.then(|| {
        fs.start_flusher();
        Arc::clone(&fs)
    });

    // Commit metadata periodically, so a crash does not lose everything since mount (#18).
    let commit_shutdown = crate::stop::StopSignal::new();
    let commit_timer = (mount_writable && args.commit_interval_secs > 0).then(|| {
        crate::commit_timer::spawn_commit_timer(
            Arc::downgrade(&fs),
            fs.commit_gate(),
            Duration::from_secs(args.commit_interval_secs),
            Arc::clone(&commit_shutdown),
        )
    });

    let started = Started {
        fs,
        config,
        access,
        flusher_fs,
        commit_timer,
        commit_shutdown,
        store: store_path.to_path_buf(),
        temp,
        lock: mount_lock,
        store_lock,
        root_lock,
    };
    // The request thread of the root and pin commands, last. A failed spawn
    // stops the threads above, so a failed start leaves no thread.
    if let Some(prepared) = ctl
        && let Err(e) = crate::ctl::start_server(&started.fs, store_path, prepared)
    {
        started.stop();
        return Err(format!("cannot start the request thread: {e}").into());
    }
    Ok(started)
}

impl Started {
    /// Stop what [`start`] started, in this order: the request thread, the
    /// flusher, the commit timer; then drop the file system; for a temp mount, end
    /// the temp ref ([`crate::mount_target::finish_temp`]); then the root
    /// lock of the ref (a removed temp ref also loses its lock file), then
    /// the mount lock (its drop removes `mount.lock`) and, last, the store
    /// lock, so no other mount or offline command starts before all of this
    /// ended. Run it after the FUSE session ended (`destroy` ran), also when
    /// the mount failed. A stop with no shutdown of the file system before it
    /// is a crash, and a shutdown whose final commit failed is not clean: a
    /// temp ref then stays.
    pub fn stop(self) -> StopReport {
        let Started {
            fs,
            config: _,
            access: _,
            flusher_fs,
            commit_timer,
            commit_shutdown,
            store,
            temp,
            lock,
            store_lock,
            root_lock,
        } = self;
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
        // Read before the drop: a clean unmount set the flag and made the
        // final commit, and the head commit moves only on a commit that
        // worked. A shutdown whose final commit failed is not clean (WR-01).
        let shut_down = fs.is_shut_down();
        let committed = fs.final_commit_ok();
        let final_commit = fs.meta().head_commit();
        drop(fs);
        // The temp ref ends while the store lock is still held.
        let temp = temp.map(|id| crate::mount_target::finish_temp(&store, id, shut_down, committed, final_commit));
        // The ref lock goes right after the file system; mount.lock and the
        // store lock go last.
        match root_lock {
            Some(l) if matches!(temp, Some(TempEnd::Removed { .. })) => l.remove(),
            l => drop(l),
        }
        drop(lock);
        drop(store_lock);
        StopReport { temp, final_commit_failed: shut_down && !committed }
    }
}

// ── run_mount ─────────────────────────────────────────────────────────────────

/// Run the `mount` subcommand.
///
/// Loads the store, constructs the FUSE filesystem, and starts a blocking
/// `fuser::mount` session. Blocks until the session ends (SIGTERM, Ctrl+C,
/// or `slicefs unmount`). The steps: pre-flight, [`start`], the signal
/// handlers and the panic hook, `fuser::mount`, [`Started::stop`].
///
/// The note that `--cache-size` prints when it is not the default.
pub const CACHE_SIZE_NOTE: &str = "--cache-size has no effect: the store keeps no object cache";

/// `cache_size` (`--cache-size`) is accepted and has no effect (the store keeps
/// no object cache); a value other than the default 0 prints a note.
/// `--meta-cache-size` is the byte cap of the metadata node cache.
/// `allow_other` passes the `allow_other` FUSE mount option (multi-user access).
/// `backend` is the FUSE-T backend (macOS only): "fskit", the default and only one.
/// `force` is accepted but currently unused.
/// `dirty` holds the dirty-data values; they are checked before any side
/// effect and set before the write-log replay.
/// `workers` is the number of request worker threads (`None`: the default
/// of `pool::default_workers`); with 1 there is no pool.
/// `json` (`--json`) prints the line of a removed temp ref as one JSON line.
#[allow(clippy::too_many_arguments, reason = "the mount options of the command line; a struct would only move them")]
pub fn run_mount(
    store_path: &Path,
    mountpoint: &Path,
    noatime: bool,
    allow_other: bool,
    cache_size: usize,
    wal_strategy: Option<&str>,
    backend: Option<&str>,
    force: bool,
    commit_interval_secs: u64,
    gc_interval_secs: u64,
    zstd_level: i32,
    hash: Option<&str>,
    chunk_profile: Option<ChunkProfile>,
    dirty: DirtyConfig,
    workers: Option<usize>,
    meta_cache_size: usize,
    root: Option<&str>,
    commit: Option<&str>,
    temp: bool,
    branch: Option<&str>,
    local_dir: Option<&Path>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    // The allocator first, before any thread of the mount starts (Phase 21 [Allocator]).
    let mmap_threshold = crate::alloc_tune::tune_at_start();
    if cache_size != 0 {
        eprintln!("{CACHE_SIZE_NOTE}");
    }
    // Pre-flight: refuse bad dirty-data values before anything changes.
    dirty.check()?;

    // The request worker count, read once (Phase 21).
    let (n_workers, how) = match workers {
        Some(n) => (n, "set"),
        None => (crate::pool::default_workers(), "default"),
    };
    if n_workers == 0 {
        return Err("--workers must be at least 1".into());
    }
    println!("Workers: {n_workers} ({how})");
    match mmap_threshold {
        Some(b) => println!("Allocator: mmap threshold {b} bytes (fixed)"),
        None => println!("Allocator: system default"),
    }

    // Pre-flight: create mountpoint directory if it doesn't exist.
    if !mountpoint.exists() {
        std::fs::create_dir_all(mountpoint)
            .map_err(|e| format!("failed to create mountpoint {}: {}", mountpoint.display(), e))?;
    }

    // Pre-flight: reject if mountpoint is already in use.
    check_mountpoint_not_in_use(mountpoint)?;

    // Pre-flight: the store header (an early refusal, before the backend choice).
    header::check(store_path, header::Want::Mount)?;

    // ── macOS: Backend selection ──────────────────────────────────────────────
    //
    // Detect FUSE-T version and select the best available backend before
    // touching the store. Errors here abort before any state is modified.
    #[cfg(target_os = "macos")]
    let (selected_backend, fuse_t_version) = {
        use crate::backend::{parse_backend_flag, select_backend_auto};
        let requested: Option<crate::backend::FuseTBackend> = backend
            .map(parse_backend_flag)
            .transpose()
            .map_err(|e: String| -> Box<dyn std::error::Error> { e.into() })?;
        select_backend_auto(requested, force)
            .map_err(|e: String| -> Box<dyn std::error::Error> { e.into() })?
    };

    // Suppress "unused variable" warnings on non-macOS for the parameters that
    // exist but are not used without the macos cfg.
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (backend, force);
    }

    let args = StartArgs {
        noatime,
        allow_other,
        wal_strategy: wal_strategy.map(str::to_string),
        commit_interval_secs,
        gc_interval_secs,
        zstd_level,
        hash: hash.map(str::to_string),
        chunk_profile,
        dirty,
        meta_cache_size: Some(meta_cache_size),
        root: root.map(str::to_string),
        commit: commit.map(str::to_string),
        temp,
        branch: branch.map(str::to_string),
        local_dir: local_dir.map(Path::to_path_buf),
    };
    // Only the mount daemon logs its pack syncs (`[t=..][pack] ...` on
    // stderr), also for the replay of its start. An offline command that
    // replays a write log (`root commit`) prints no such line.
    chunk_store::LOG_SYNCS.store(true, std::sync::atomic::Ordering::Relaxed);
    #[cfg(target_os = "macos")]
    let started = start(store_path, &args, Some(&selected_backend))?;
    #[cfg(not(target_os = "macos"))]
    let started = start(store_path, &args, None)?;

    // ── Mount + startup log ────────────────────────────────────────────────────

    // macOS: the unmount watcher prints this when the mount really appears.
    #[cfg(target_os = "macos")]
    let mounted_msg = format!(
        "SliceFS mounted at {} (backend: {}, fuse-t: {}.{}.{})",
        mountpoint.display(),
        selected_backend.as_mount_option().trim_start_matches("backend="),
        fuse_t_version.0,
        fuse_t_version.1,
        fuse_t_version.2,
    );

    #[cfg(not(target_os = "macos"))]
    println!("SliceFS mounted at {}", mountpoint.display());

    // mount blocks until the FUSE session ends. SIGTERM, SIGINT and SIGHUP
    // unmount the mount point, so the session ends and destroy() runs (the
    // vendored fuser registers no signal handlers).
    {
        let mp = mountpoint.to_path_buf();
        if let Err(e) = crate::signals::install(move |_| crate::unmount::try_soft_unmount(&mp)) {
            eprintln!("[{}] WARNING: no signal handlers ({e}); stop the mount with `slicefs unmount`", ts());
        }
    }
    // The FUSE-T server may not exit at unmount (its SMB server did not), so
    // the session would never end (no destroy, no final commit): end it when
    // the mount is gone.
    #[cfg(target_os = "macos")]
    let unmount_watch_shutdown = crate::stop::StopSignal::new();
    #[cfg(target_os = "macos")]
    let unmount_watch =
        crate::fuset_watch::spawn_unmount_watcher(mountpoint, mounted_msg, Arc::clone(&unmount_watch_shutdown));

    // POOL-03: a panic on a request thread (the reader or a worker) aborts
    // the daemon before the unwind: no reply for the half-done request and
    // no destroy() commit of it; the write log replays at the next mount.
    crate::pool::install_abort_hook();
    // Debug builds only: the test panic of the POOL-03 live check. It is set
    // after the write-log replay, so the entries of the replay do not count.
    #[cfg(debug_assertions)]
    set_test_panic_create(&started.fs);

    // The request pool: only for 2 or more workers (1 runs each request on
    // the reader thread). A spawn error is a mount error, and goes through
    // the stop steps below.
    #[allow(unused_mut, reason = "only the macOS code changes mounted")]
    let mut mounted = match (n_workers >= 2).then(|| crate::pool::Pool::new(n_workers)).transpose() {
        Ok(pool) => mount(
            crate::fuse_callbacks::MountedFs::new(Arc::clone(&started.fs), pool),
            mountpoint,
            &started.config,
        ),
        Err(e) => Err(std::io::Error::other(format!("cannot start {n_workers} request workers: {e}"))),
    };

    #[cfg(target_os = "macos")]
    {
        unmount_watch_shutdown.stop();
        let seen = unmount_watch.join().unwrap_or(true);
        if mounted.is_ok() && !seen {
            mounted = Err(std::io::Error::other(format!(
                "the FUSE-T session ended, but no volume was mounted at {} (backend: {}). \
                 If the FUSE-T extension is not enabled: {}",
                mountpoint.display(),
                selected_backend.as_mount_option().trim_start_matches("backend="),
                crate::backend::ENABLE_FSKIT_HINT,
            )));
        }
    }

    // mount has returned: the FUSE session ended (destroy() ran after a
    // clean unmount). Stop the threads and release mount.lock, also when
    // mount failed. The line of a removed temp ref comes before the error of
    // the mount, so its final commit is printed in both cases.
    let report = started.stop();
    if let Some(line) = report.temp.as_ref().and_then(|end| temp_end_line(end, json)) {
        println!("{line}");
    }
    mounted?;

    print_lock_rows();

    println!("SliceFS unmounted.");

    // A failed final commit keeps every step above (the ref stays, the
    // lines are printed), and the process exits with code 1.
    report.result()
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
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use metadata::wal::WalConfig;
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};
    use tempfile::TempDir;

    const S_IFREG: u32 = 0o100_000;
    const S_IFDIR: u32 = 0o040_000;

    /// Write a valid seeded store in segment format (new format only).
    fn write_seeded_store_segments(store_dir: &TempDir) {
        crate::header::create(store_dir.path()).unwrap();
        use metadata::wal::create_wal;
        let branch = crate::host::default_branch().unwrap();
        let (io, log) = crate::content::store_io_on_branch(store_dir.path(), &branch, None, None).unwrap();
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
        let r = run_mount(&dir.path().join("no-store"), &mnt, true, false, 0, None, None, false, 0, 0, 0, None, None, cfg, None, NODE_CACHE_BYTES, None, None, false, None, None, false);
        let err = r.expect_err("run_mount refuses the dirty values").to_string();
        assert!(!mnt.exists(), "the mount point was not made ({err})");
        assert!(err.contains("16777216") && err.contains("8388608"), "{err}");
    }

    /// `--meta-cache-size` reaches the node cache of the loaded store; the
    /// plain `load_store` keeps the default.
    #[test]
    fn meta_cache_size_sets_the_node_cache_cap() {
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);
        let cap = |io: &Arc<Mutex<StoreIo>>| io.lock().unwrap().node_cache().stats().cap;
        {
            let (_meta, io, _lock) = load_store_with(store_dir.path(), WalConfig::NoWal, None, 1 << 20).unwrap();
            assert_eq!(cap(&io), 1 << 20);
        }
        let (_meta, io, _lock) = load_store(store_dir.path(), WalConfig::NoWal, None).unwrap();
        assert_eq!(cap(&io), NODE_CACHE_BYTES);
    }

    #[test]
    fn test_load_store_returns_correct_inode_1() {
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);

        let (meta, _io, _lock) = load_store(store_dir.path(), WalConfig::NoWal, None).expect("load_store failed");

        // Inode 1 must exist and be a directory (root)
        let root_meta = meta.get_inode(1).expect("root inode missing");
        let kind = root_meta.mode & 0o170_000;
        assert_eq!(kind, S_IFDIR, "inode 1 should be a directory");
    }

    #[test]
    fn test_load_store_finds_seeded_file() {
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);

        let (meta, _io, _lock) = load_store(store_dir.path(), WalConfig::NoWal, None).expect("load_store failed");

        // hello.txt was seeded
        let ino = meta.lookup(1, "hello.txt").expect("hello.txt not found");
        assert!(ino > 1, "file inode should be > 1");
    }

    #[test]
    fn test_load_store_rejects_legacy_format() {
        let store_dir = tempfile::tempdir().unwrap();
        // Write a dictionary.bin to simulate legacy format
        std::fs::write(store_dir.path().join("dictionary.bin"), b"").unwrap();

        let result = load_store(store_dir.path(), WalConfig::NoWal, None);
        assert!(result.is_err(), "should reject legacy format");
        let msg = result.err().unwrap().to_string();
        assert!(
            msg.contains("Re-seed required") || msg.contains("legacy"),
            "error should mention re-seed, got: {}",
            msg
        );
    }

    #[test]
    fn test_load_store_rejects_missing_store() {
        let store_dir = tempfile::tempdir().unwrap();
        // No dictionary.bin, no segments/ — should fail.
        let result = load_store(store_dir.path(), WalConfig::NoWal, None);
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
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);

        let (meta, _io, _lock) = load_store(store_dir.path(), WalConfig::NoWal, None)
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
        use crate::backend::FuseTBackend;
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
        use crate::backend::FuseTBackend;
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

    // ── next_segment_id ───────────────────────────────────────────────────────

    #[test]
    fn test_next_segment_id_empty_dir_returns_1() {
        let dir = tempfile::tempdir().unwrap();
        let id = next_segment_id(dir.path());
        assert_eq!(id, 1, "empty dir should return segment id 1");
    }

    #[test]
    fn test_next_segment_id_with_single_segment() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("segment-000005.seg"), b"").unwrap();
        let id = next_segment_id(dir.path());
        assert_eq!(id, 6, "next id after segment 5 should be 6");
    }

    #[test]
    fn test_next_segment_id_with_multiple_segments() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("segment-000001.seg"), b"").unwrap();
        std::fs::write(dir.path().join("segment-000002.seg"), b"").unwrap();
        std::fs::write(dir.path().join("segment-000042.seg"), b"").unwrap();
        let id = next_segment_id(dir.path());
        assert_eq!(id, 43, "next id should be max + 1");
    }

    #[test]
    fn test_next_segment_id_ignores_non_segment_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mount.lock"), b"").unwrap();
        std::fs::write(dir.path().join("dictionary.bin"), b"").unwrap();
        std::fs::write(dir.path().join("segment-000003.seg"), b"").unwrap();
        let id = next_segment_id(dir.path());
        assert_eq!(id, 4, "should ignore non-segment files");
    }

    #[test]
    fn test_next_segment_id_nonexistent_dir_returns_1() {
        let id = next_segment_id(std::path::Path::new("/nonexistent/path/that/cannot/exist"));
        assert_eq!(id, 1, "nonexistent dir should return 1");
    }

    #[test]
    fn test_next_segment_id_only_malformed_files_returns_1() {
        let dir = tempfile::tempdir().unwrap();
        // Files that look like segments but aren't parseable
        std::fs::write(dir.path().join("segment-abc.seg"), b"").unwrap();
        std::fs::write(dir.path().join("segment-.seg"), b"").unwrap();
        std::fs::write(dir.path().join("notsegment-000001.seg"), b"").unwrap();
        let id = next_segment_id(dir.path());
        assert_eq!(id, 1, "malformed segment files should be ignored");
    }

    // ── load_store dirty mount recovery ──────────────────────────────────────

    #[test]
    fn test_load_store_dirty_mount_recovery() {
        // Simulate a dirty mount: write a seeded store, then create a stale
        // mount.lock file before loading. load_store should recover gracefully.
        let store_dir = tempfile::tempdir().unwrap();
        write_seeded_store_segments(&store_dir);

        // Create a stale mount.lock to simulate a crashed previous mount.
        let lock_path = store_dir.path().join("mount.lock");
        std::fs::write(&lock_path, b"stale").unwrap();

        // load_store should detect DirtyMount, remove the stale lock, and recover.
        let result = load_store(store_dir.path(), WalConfig::NoWal, None);
        assert!(result.is_ok(), "dirty mount recovery should succeed");

        // The store should be loadable — hello.txt was seeded.
        let (meta, _io, _lock) = result.unwrap();
        let ino = meta.lookup(1, "hello.txt");
        assert!(ino.is_ok(), "hello.txt should be accessible after dirty mount recovery");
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

    /// A small seeded store at `<dir>/store`. With `flag`, its header gets
    /// the test-only ro_compat flag line. Then `gc-tmp/bait` (one byte), as
    /// bait for the cleanup of a writable open.
    fn ro_fixture(flag: bool) -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        for (name, data) in source_files() {
            let p = src.join(&name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, data).unwrap();
        }
        let store = dir.path().join("store");
        // The header is made once, with the test flag. A store "without" the
        // flag is a store for which this build knows the flag.
        crate::seed::run_seed_full(&store, &src, None, None, None, &[RO_FLAG_LINE.trim_end().to_string()]).unwrap();
        if !flag {
            header::testing::know_flag(&store, "test-ro-feature");
        }
        std::fs::create_dir_all(store.join("gc-tmp")).unwrap();
        std::fs::write(store.join("gc-tmp").join("bait"), b"x").unwrap();
        dir
    }

    /// Make the flag `line` count again in the header of `store`: this build
    /// does not know it (the header is not rewritten).
    fn append_line(store: &Path, line: &str) {
        assert_eq!(line, RO_FLAG_LINE);
        header::testing::forget_flag(store, "test-ro-feature");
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
    /// the real mount setup, reads of every file, `destroy` and `stop`, and
    /// its tree does not change (names, sizes, content hashes). The tree is
    /// taken after the setup and reads too, so a write that `stop` undoes
    /// (`mount.lock`) is seen.
    #[test]
    fn ro_compat_mount_writes_nothing() {
        let dir = ro_fixture(true);
        let store = dir.path().join("store");
        let t0 = tree(&store);
        let s = start(&store, &ro_args(), None).expect("start");
        assert_eq!(s.access, ro_access(), "the access is read-only, by the test flag");
        assert!(s.config.mount_options.contains(&MountOption::RO), "the mount options have RO");
        // Record now, assert after the tree checks.
        let threads = [s.flusher_fs.is_some(), s.commit_timer.is_some()];
        let lock = s.lock.is_some();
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
        assert!(t1 == t0, "the setup, the reads and the refused changes changed the store tree:\n{}", diff(&t0, &t1));
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
        let t2 = tree(&store);
        assert!(t2 == t0, "destroy and stop changed the store tree:\n{}", diff(&t0, &t2));
        assert_eq!(threads, [false; 2], "no thread started (flusher, commit timer)");
        assert!(!lock, "no mount lock held");
        assert!(!store.join("ctl").exists(), "no ctl/ and no request thread (F7)");
    }

    /// The head and the registry of the branch of this host, read as a
    /// read-only mount reads them.
    fn branch_state(store: &Path) -> BranchState {
        let branch = crate::host::default_branch().unwrap();
        let (io, commit) = crate::content::store_io_read_branch(store, &branch).unwrap();
        read_branch_state(io.store(), commit.as_ref(), None).unwrap()
    }

    /// The requests that the journal of the branch of this host holds above its
    /// last commit (the journal is not open).
    fn journal_requests(store: &Path) -> usize {
        let branch = crate::host::default_branch().unwrap();
        let (_io, commit) = crate::content::store_io_read_branch(store, &branch).unwrap();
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

    /// Plant a ref of kind `kind` named `name` at the head commit of `store`,
    /// with the library (the store is offline). A temp ref gets an end time far
    /// away.
    fn plant_ref(store: &Path, kind: metadata::registry::RefKind, name: &str) -> metadata::registry::RefId {
        use metadata::registry::{RefEntry, RefId, RefKind, PROP_EXPIRES};
        let lock = header::lock_offline(store).unwrap();
        let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
        let commit = state.head.as_ref().expect("a head").commit;
        let id = RefId::new_v7(1_700_000_000_000, [name.as_bytes()[0]; 10]);
        let mut props: std::collections::BTreeMap<String, String> = [("name".to_owned(), name.to_owned())].into_iter().collect();
        if kind == RefKind::Temp {
            props.insert(PROP_EXPIRES.to_owned(), "4000000000".to_owned());
        }
        let entry = RefEntry { id, kind, target: commit, created_at: 1_700_000_000, parent: Some(commit), props };
        let off = crate::roots::open_offline(store, &lock, &state).unwrap();
        off.meta.put_ref(entry).unwrap();
        off.abort().unwrap();
        id
    }

    /// 34-05: a tag mount of a writable store keeps the locks of a writable
    /// mount (the exclusive store lock and `mount.lock`, both taken before the
    /// target is known), and starts no flusher and no commit
    /// timer. The start values would start both on a branch. 35-03: it
    /// starts only the request thread, which holds `ctl/server.lock` until
    /// the stop; `ctl/` is the one change of the store tree.
    #[test]
    fn a_tag_mount_starts_only_the_request_thread() {
        let dir = ro_fixture(false);
        let store = dir.path().join("store");
        plant_ref(&store, metadata::registry::RefKind::Tag, "v1");
        // The planting opened the chunk store for writing and removed the bait of
        // the fixture: plant it again.
        std::fs::create_dir_all(store.join("gc-tmp")).unwrap();
        std::fs::write(store.join("gc-tmp").join("bait"), b"x").unwrap();
        let t0 = tree(&store);
        let args = StartArgs { root: Some("v1".to_string()), ..ro_args() };
        let s = start(&store, &args, None).expect("start");
        assert_eq!(s.access, header::Access::ReadWrite, "the store itself is writable");
        assert!(s.fs.is_read_only(), "the tag mount is read-only");
        assert!(s.config.mount_options.contains(&MountOption::RO), "the mount options have RO");
        assert!(s.flusher_fs.is_none(), "no flusher");
        assert!(s.commit_timer.is_none(), "no commit timer");
        assert!(s.lock.is_some(), "mount.lock is held for the whole mount");
        assert!(store.join("mount.lock").exists());
        assert!(header::lock_offline(&store).is_err(), "the exclusive store lock is held");
        assert!(crate::ctl::server_live(&store), "the request thread holds the server lock");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        assert!(header::lock_offline(&store).is_err(), "the store lock is held after destroy, until stop");
        s.stop();
        assert!(!crate::ctl::server_live(&store), "the server lock is free after stop");
        assert!(!store.join("mount.lock").exists(), "stop removes mount.lock");
        drop(header::lock_offline(&store).expect("the store is free after stop"));
        // A writable chunk store removes `gc-tmp/bait` at its open: the tag mount
        // opens it read-only, so the store tree is as it was (the fixture planted
        // the bait for this check), except `ctl/`.
        let without_ctl = |t: BTreeMap<String, String>| -> BTreeMap<String, String> {
            t.into_iter().filter(|(k, _)| k != "ctl/" && !k.starts_with("ctl/")).collect()
        };
        assert!(store.join("ctl").join("server.lock").is_file(), "the tag mount made ctl/server.lock");
        let (t0, t2) = (without_ctl(t0), without_ctl(tree(&store)));
        assert!(t2 == t0, "the tag mount changed the store tree:\n{}", diff(&t0, &t2));
    }

    /// 34-05: `--root` on a ro_compat store mounts the commit of that ref
    /// read-only (no switch, nothing written). Without `--root` the mount opens
    /// the default branch. A temp ref is refused with the promote hint, and the
    /// refusals for `mount.lock` and a pending log are unchanged.
    #[test]
    fn ro_compat_mount_of_a_named_ref() {
        use metadata::registry::RefKind;
        let dir = ro_fixture(false);
        let store = dir.path().join("store");
        plant_ref(&store, RefKind::Tag, "v1");
        plant_ref(&store, RefKind::Temp, "t");
        // The default branch moves on: a writable mount adds `extra.txt`.
        let s = start(&store, &ro_args(), None).expect("a normal start");
        assert!(matches!(handlers::handle_mkdir(&s.fs, 1, "extra", 0o755, 0, 0, 0), EntryResult::Ok(..)), "mkdir");
        assert!(s.fs.shutdown(), "the final commit");
        s.stop();
        append_line(&store, RO_FLAG_LINE);
        let t0 = tree(&store);

        // The tag: the tree of its commit, without `extra`.
        let args = StartArgs { root: Some("v1".to_string()), ..ro_args() };
        let s = start(&store, &args, None).expect("a tag mounts on a ro_compat store");
        assert_eq!(s.access, ro_access());
        assert!(s.fs.is_read_only());
        assert!(s.config.mount_options.contains(&MountOption::RO));
        assert!(s.lock.is_none() && s.flusher_fs.is_none() && s.commit_timer.is_none());
        let mut got = Vec::new();
        read_all(&s.fs, 1, "", &mut got);
        got.sort();
        assert!(got == source_files(), "the tag shows the files of its commit");
        assert!(
            matches!(handlers::handle_mkdir(&s.fs, 1, "no", 0o755, 0, 0, 0), EntryResult::Error(e) if e == libc::EROFS),
            "mkdir gives EROFS"
        );
        assert!(
            matches!(handlers::handle_lookup(&s.fs, 1, "extra"), EntryResult::Error(e) if e == libc::ENOENT),
            "the tag has no `extra`"
        );
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
        assert!(tree(&store) == t0, "the tag mount changed the store tree");

        // No `--root`: the default branch, which has `extra`.
        let s = start(&store, &ro_args(), None).expect("start");
        assert!(matches!(handlers::handle_lookup(&s.fs, 1, "extra"), EntryResult::Ok(..)), "the default branch has `extra`");
        s.stop();

        // A temp ref: refused with the promote hint, nothing written.
        let args = StartArgs { root: Some("t".to_string()), ..ro_args() };
        let err = start(&store, &args, None).err().expect("a temp ref is refused").to_string();
        assert!(err.contains("temporary branch") && err.contains("kind branch"), "{err}");
        assert!(tree(&store) == t0, "the refusal changed the store tree");

        // `mount.lock` present: the old refusal text.
        std::fs::write(store.join("mount.lock"), b"").unwrap();
        let t1 = tree(&store);
        let args = StartArgs { root: Some("v1".to_string()), ..ro_args() };
        let err = start(&store, &args, None).err().expect("refused").to_string();
        let flag = header::Flag { class: header::Class::RoCompat, name: "test-ro-feature".to_string(), release: "r-test".to_string() };
        assert_eq!(err, header::msg_lock_present(&store, &flag));
        assert!(tree(&store) == t1, "the refusal changed the store tree");
    }

    /// MNT-02, the known limit (T-33-36): a read-only mount writes nothing, so
    /// it takes the root lock of its ref only when `roots/<owner>.lock`
    /// exists. With no file, `root list` shows the mount as not mounted (the
    /// shared store lock still keeps every writer out). With the file, the
    /// lock is held while the mount runs, and the mount does not make or
    /// remove the file.
    #[test]
    fn a_read_only_mount_shows_mounted_only_with_a_lock_file() {
        let dir = ro_fixture(true);
        let store = dir.path().join("store");
        let owner = branch_state(&store).head.expect("a head").owner;
        assert_ne!(owner, metadata::registry::RefId::NIL, "the seeded store has an owner");

        // No lock file: no `roots/` folder, no lock.
        let s = start(&store, &ro_args(), None).expect("start");
        assert!(!store.join("roots").exists(), "a read-only mount made roots/");
        assert!(!crate::roots::RootLock::is_held(&store, &owner), "no file, so no lock");
        // The store lock is held all the same.
        assert!(header::lock_offline(&store).is_err(), "the shared store lock keeps a writer out");
        s.stop();
        assert!(!store.join("roots").exists(), "stop made roots/");

        // With the file: the lock is held while the mount runs.
        std::fs::create_dir_all(store.join("roots")).unwrap();
        let file = crate::roots::RootLock::path(&store, &owner);
        std::fs::write(&file, b"").unwrap();
        let s = start(&store, &ro_args(), None).expect("start");
        assert!(crate::roots::RootLock::is_held(&store, &owner), "the file exists, so the mount holds it");
        s.stop();
        assert!(!crate::roots::RootLock::is_held(&store, &owner), "stop released the lock");
        assert!(file.exists(), "a read-only mount does not remove the file");
    }

    /// WR-02: a read-only mount holds a shared lock on the store directory
    /// while it runs. A SliceFS that knows the flag (here: the header with
    /// no flag line) sees it: offline gc, seed and rehash
    /// refuse, and stats shows the store as mounted. After `stop`, gc
    /// runs.
    #[test]
    fn offline_commands_see_a_ro_compat_mount() {
        let dir = ro_fixture(true);
        let store = dir.path().join("store");
        let s = start(&store, &ro_args(), None).expect("start");
        // A SliceFS that knows the flag: it decides the offline commands.
        header::testing::know_flag(&store, "test-ro-feature");
        let results = [
            ("gc", crate::gc::gc_report(&store).map(drop).map_err(|e| e.to_string())),
        ];
        for (name, r) in results {
            let err = r.err().unwrap_or_else(|| panic!("{name} is refused while a read-only mount runs"));
            assert!(err.contains("is in use"), "{name}: {err}");
        }
        assert!(crate::stats::store_stats(&store).unwrap().mounted, "stats shows the read-only mount");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
        assert!(!crate::stats::store_stats(&store).unwrap().mounted, "not mounted after stop");
        crate::gc::gc_report(&store).expect("gc runs after the unmount");
        // A read-only mount is refused while such a command runs.
        append_line(&store, RO_FLAG_LINE);
        let held = header::lock_offline(&store).unwrap();
        let err = start(&store, &ro_args(), None).err().expect("the mount is refused").to_string();
        assert!(err.contains("is in use"), "{err}");
        drop(held);
    }

    /// #201: a writable mount holds the exclusive store lock from `start`
    /// to the end of `stop`: a second mount and the offline commands are
    /// refused with "in use", and the second mount leaves `mount.lock` of
    /// the first in place. After `stop`, the store is free again.
    #[test]
    fn a_writable_mount_holds_the_store_lock_until_stop() {
        let dir = ro_fixture(false);
        let store = dir.path().join("store");
        let s = start(&store, &ro_args(), None).expect("start");
        assert_eq!(s.access, header::Access::ReadWrite);
        let err = start(&store, &ro_args(), None).err().expect("a second mount is refused").to_string();
        assert!(err.contains("in use"), "{err}");
        assert!(store.join("mount.lock").exists(), "the second mount leaves mount.lock in place");
        assert!(header::lock_offline(&store).is_err(), "offline commands see the mount");
        let t0 = tree(&store);
        let seed = crate::seed::run_seed(&store, &dir.path().join("src"), None).expect_err("seed is refused");
        assert!(seed.to_string().contains("in use"), "{seed}");
        assert!(tree(&store) == t0, "the refused seed wrote nothing");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        assert!(header::lock_offline(&store).is_err(), "the store lock is held after destroy, until stop");
        s.stop();
        assert!(!store.join("mount.lock").exists());
        drop(header::lock_offline(&store).expect("the store is free after stop"));
    }

    /// Object collection is off: a writable mount with `--gc-interval 1`
    /// starts no GC thread and writes no `gc.*` file, in the store or in
    /// `ctl/`.
    #[test]
    fn a_mount_starts_no_gc_and_writes_no_gc_file() {
        let dir = ro_fixture(false);
        let store = dir.path().join("store");
        let args = StartArgs { gc_interval_secs: 1, ..ro_args() };
        let s = start(&store, &args, None).expect("start");
        assert_eq!(s.access, header::Access::ReadWrite);
        std::thread::sleep(Duration::from_millis(1200));
        let names = |p: &Path| -> Vec<String> {
            std::fs::read_dir(p).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
        };
        for name in ["gc.request", "gc.running", "gc.result", "gc.active"] {
            assert!(!store.join(name).exists(), "{name} in the store");
            assert!(!names(&store.join("ctl")).iter().any(|n| n == name), "{name} in ctl/");
        }
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
    }

    /// A stop with nothing to write does not wait for a tick of a thread
    /// (the commit timer polls every 100 ms): the thread wakes at once. The bound has a wide slack; the stop
    /// takes a few ms.
    #[test]
    fn a_stop_does_not_wait_for_a_thread_tick() {
        let dir = ro_fixture(false);
        let store = dir.path().join("store");
        let args = StartArgs { commit_interval_secs: 30, ..Default::default() };
        let s = start(&store, &args, None).expect("start");
        // The threads are now in their waits.
        std::thread::sleep(Duration::from_millis(50));
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        let t = std::time::Instant::now();
        s.stop();
        let took = t.elapsed();
        assert!(took < Duration::from_millis(200), "stop took {took:?}");
    }

    /// Control of the tracer: the same steps on a normal store change its
    /// tree, so the tree compare sees the writes of a mount.
    #[test]
    fn a_normal_mount_changes_the_tree() {
        let dir = ro_fixture(false);
        let store = dir.path().join("store");
        let t0 = tree(&store);
        let s = start(&store, &ro_args(), None).expect("start");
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
        let dir = ro_fixture(true);
        let store = dir.path().join("store");
        let h = branch_state(&store).head.unwrap().commit;
        let t0 = tree(&store);
        let args = StartArgs { commit: Some(h.to_hex()), temp: true, ..ro_args() };
        let Err(e) = start(&store, &args, None) else { panic!("a temp mount of a ro_compat store must be refused") };
        assert_eq!(e.to_string(), "a temporary branch needs a store that this release can write");
        assert!(tree(&store) == t0, "the refused mount wrote nothing");
    }

    /// [Mount lock]: a ro_compat mount refuses a store with `mount.lock` (a
    /// crash, or a mount that runs now), and writes nothing.
    #[test]
    fn ro_compat_refuses_a_mount_lock() {
        let dir = ro_fixture(true);
        let store = dir.path().join("store");
        std::fs::write(store.join("mount.lock"), b"").unwrap();
        let t0 = tree(&store);
        let err = start(&store, &ro_args(), None).err().expect("the mount is refused").to_string();
        for part in ["mount.lock", "test-ro-feature", "r-test"] {
            assert!(err.contains(part), "the message has {part:?}: {err}");
        }
        let t1 = tree(&store);
        assert!(t1 == t0, "the refusal changed the store tree:\n{}", diff(&t0, &t1));
    }

    /// [Ro-compat]: a ro_compat mount refuses a store whose write log has
    /// records to replay (a crash, with `mount.lock` removed), and writes
    /// nothing.
    #[test]
    fn ro_compat_refuses_a_pending_write_log() {
        let dir = ro_fixture(false);
        let store = dir.path().join("store");
        {
            let (meta, io, lock) = load_store(&store, WalConfig::PerOp, None).unwrap();
            let fs = SliceFsFilesystem::new(meta, io, Some(store.clone()));
            assert!(matches!(handlers::handle_mkdir(&fs, 1, "d", 0o755, 0, 0, 0), EntryResult::Ok(..)), "mkdir");
            fs.meta().flush_wal().unwrap();
            drop(fs); // a crash: no commit, no destroy (the journal is not locked any more)
            drop(lock); // as `slicefs unmount --store` removes it
        }
        append_line(&store, RO_FLAG_LINE);
        let n = journal_requests(&store);
        assert!(n >= 1, "the write log has the mkdir record");
        let t0 = tree(&store);
        let err = start(&store, &ro_args(), None).err().expect("the mount is refused").to_string();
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
        let dir = ro_fixture(false);
        let store = dir.path().join("store");
        let s = start(&store, &ro_args(), None).expect("a normal start");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
        append_line(&store, RO_FLAG_LINE);
        let s = start(&store, &ro_args(), None).expect("an empty log is not refused");
        assert_eq!(s.access, ro_access());
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        s.stop();
    }

    /// TMP-01 [Unmount output]: the line of a removed temp branch, as text and
    /// as one JSON line. A kept temp branch prints no stdout line (its note
    /// goes to stderr).
    #[test]
    fn temp_end_line_text_and_json() {
        let id = metadata::registry::RefId::new_v7(1_700_000_000_000, [7; 10]);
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
        let promoted = TempEnd::Promoted { id, commit };
        assert_eq!(
            temp_end_line(&promoted, false),
            Some(format!("temp branch {id} was made a branch while mounted; it stays; final commit {hex}"))
        );
        assert_eq!(
            temp_end_line(&promoted, true),
            Some(format!(r#"{{"final_commit":"{hex}","promoted":true,"removed":false,"temp_branch":"{id}"}}"#)),
            "the text in docs/user/roots.md"
        );
    }
}
