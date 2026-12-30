//! The recovery of a write log that a crash left, before a mount or a command
//! that commits uses the branch.
//!
//! A write log (the journal of the branch on this machine) that holds
//! requests is replayed onto the head of its own branch and committed first
//! ([`recover_pending_log`], `mount::recover_pending`), so the log is empty
//! when the mount starts.
//!
//! The mount targets, all on engine names ([`metadata::names::RefMap`]):
//!
//! - a branch (`--root NAME` of a branch, `--branch NAME`, or the branch of
//!   this host) mounts writable;
//! - a tag or a pin (`--root`) mounts read-only through a reader that holds
//!   its commit (`Reader::open_tag`, in [`crate::open::store_io_read_tag`]);
//!   the renew thread keeps the hold;
//! - `--commit HASH --temp` makes the temporary branch `tmp/<uuid>` by fork
//!   (`Writer::open_branch_from`, through [`RefMap::fork_temp`]) from the ref
//!   whose history has the commit, and mounts it writable. A clean unmount
//!   deletes it ([`finish_temp`]). A crash leaves it; it has an end time
//!   ([`TEMP_TTL_SECS`] after the start) and the expiry pass removes it then.
//!   A live mount holds its lease, so the pass never removes a mounted branch.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use metadata::names::{RefInfo, RefKind, RefMap};
use metadata::store::CommitOutcome;
use metadata::wal::WalConfig;
use crate::{Hashers, HostPlaces, StoreOpener};
use slicefs_traits::key::ObjectKey;

use crate::filesystem::DirtyConfig;
use crate::mount::{StartArgs, TempEnd};
use crate::header::Header;
use crate::oplog::ReplayStats;

/// The settings of the mount that the recovery of a write log uses. The
/// replay writes chunks and metadata, so it must write them as the mount
/// does (T-34-10): the same write hash, compression level, dirty-data limits
/// and write-log mode.
pub(crate) struct RecoverOpts<'a> {
    /// `--hash`: the write hash, checked before the store opens (another hash
    /// is refused; `None`: keep the recorded one). `start` gives `None`: it
    /// checked the hash before.
    pub(crate) hash: Option<&'a str>,
    /// The write-log mode of the mount.
    pub(crate) wal_config: WalConfig,
    /// The byte cap of the metadata node cache.
    pub(crate) meta_cache_size: usize,
    /// The zstd level for new data.
    pub(crate) zstd_level: i32,
    /// The dirty-data limits.
    pub(crate) dirty: &'a DirtyConfig,
    /// The header of the store (its node ID goes into every commit).
    pub(crate) header: Option<&'a Header>,
    /// The message of the recovery commit (`root commit -m`, only when the
    /// log belongs to the selected ref). `mount::start` gives `None`.
    pub(crate) message: Option<&'a str>,
    /// `mount.stall_limit` of the mount (`HostPlaces::stall_limit`): the
    /// waits of the replay read it.
    pub(crate) stall_limit: Duration,
    /// The test hook of the recovery (`HostPlaces::recovery_hook`; `None`:
    /// no hook).
    pub(crate) hook: Option<crate::RecoveryHook>,
    /// The step policy of the writes of the replay (`HostPlaces::step_policy`).
    pub(crate) step_policy: std::sync::Arc<dyn crate::step_policy::StepPolicy>,
}

impl<'a> RecoverOpts<'a> {
    /// The settings of a recovery that a tool runs (`root clone`, `root
    /// commit`, `rehash`): no hash check, the default write-log mode, node
    /// cache, compression level and dirty limits (`dirty`), and
    /// `mount.stall_limit` of the config of `app` (review WR-05: one place
    /// that takes the limit from the app, so no caller can forget it). The
    /// mount changes the fields that it sets itself and keeps this limit.
    pub(crate) fn of_app(app: &impl HostPlaces, dirty: &'a DirtyConfig, header: Option<&'a Header>, message: Option<&'a str>) -> RecoverOpts<'a> {
        RecoverOpts {
            hash: None,
            wal_config: crate::mount::parse_wal_config(None),
            meta_cache_size: metadata::store_io::NODE_CACHE_BYTES,
            zstd_level: crate::content::DEFAULT_ZSTD_LEVEL,
            dirty,
            header,
            message,
            stall_limit: app.stall_limit(),
            hook: app.recovery_hook(),
            step_policy: app.step_policy(),
        }
    }
}

/// What a recovery did ([`recover_pending_log`]).
pub(crate) struct Recovered {
    /// The `Replayed` line ([`recovery_line`]). The caller prints it: the
    /// mount on stdout, `root commit` on stderr (its stdout can be JSON).
    pub(crate) line: String,
    /// The commit of the replayed state.
    pub(crate) outcome: CommitOutcome,
}

/// The line that reports a recovery. It starts with `Replayed`
/// (`verify-phases.sh` greps that word).
pub(crate) fn recovery_line(stats: &ReplayStats, branch: &str) -> String {
    format!("Replayed {} request(s) from the write log of the branch {branch} ({} skipped).", stats.applied, stats.skipped)
}

/// Replay the pending write log of the branch `branch` onto its own owner and
/// commit it (MNT-03), for `root commit` and `root keep` on a store that no
/// mount holds: it opens the branch (the writer lease and the journal), and
/// `mount::recover_pending` does the work, so a command and a mount recover the
/// same way. A branch with no request in its journal does nothing and returns
/// `None`. The lease is the fence: a writer of the branch (a mount on this or
/// another machine) makes the open fail with `BranchBusy`.
///
/// On a replay or commit error the file system is closed with no commit and
/// the error is returned; the log stays for the next start. The caller reads
/// the branch again afterwards. The journal is in the journal folder of
/// `app` (its `local_dir`).
pub(crate) fn recover_pending_log(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, branch: &str, opts: &RecoverOpts) -> Result<Option<Recovered>, Box<dyn Error>> {
    let (io, log) = crate::mount::open_branch_io(app, store, branch, None, opts.hash, opts.meta_cache_size, Some(opts.zstd_level))?;
    let cs = Arc::clone(io.lock().unwrap().store());
    let state = crate::mount::read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log));
    let recovered = match state {
        Ok(state) if state.pending > 0 => crate::mount::recover_pending(store, &io, &log, &state, opts).map(Some),
        Ok(_) => Ok(None),
        Err(e) => Err(e),
    };
    drop(log);
    if let Some(hook) = &opts.hook {
        hook(crate::RecoveryPoint::BeforeClose, &cs);
    }
    let closed = cs.close();
    let recovered = recovered?;
    // The store error stays the source (review WR-02): a busy close keeps
    // its type, and the CLI exits 75.
    closed.map_err(|e| crate::roots::caused(format!("closing the chunk store failed: {e}"), e))?;
    Ok(recovered)
}

/// The end time of a temporary branch, in seconds after the mount start that
/// makes it (24 h).
pub(crate) const TEMP_TTL_SECS: u64 = 86_400;

/// What a mount opens.
pub(crate) enum Target {
    /// The branch of this host, or `--branch`: the caller makes it if it is
    /// not there.
    Host,
    /// A branch that `--root` names (its engine name), writable.
    Branch(String),
    /// A tag or a pin, read-only through a held reader.
    Held(RefInfo),
    /// The temporary branch that this mount made, writable.
    Temp(RefInfo),
}

impl Target {
    /// The line that the mount prints for a ref that is not a plain branch.
    pub(crate) fn line(&self) -> Option<String> {
        let (info, mode) = match self {
            Target::Held(info) => (info, "read-only"),
            Target::Temp(info) => (info, "writable"),
            Target::Host | Target::Branch(_) => return None,
        };
        Some(format!("Ref: {} ({}), {}, {mode}.", info.id, info.name().unwrap_or("-"), info.kind.name()))
    }
}

/// The first branch, tag or pin (in the order of their IDs) whose history has
/// the commit `target`. Each history is walked from its head, one commit at a
/// time, until the commit is found or the chain ends. A history that does not
/// read is not the holder: the next one may be.
pub(crate) fn find_holder(refs: &RefMap, target: &ObjectKey) -> Result<Option<RefInfo>, Box<dyn Error>> {
    for info in refs.list(&[RefKind::Branch, RefKind::Tag, RefKind::Pin])? {
        let mut found = false;
        let walked = refs.log(&info, &mut |item| {
            if let metadata::names::LogItem::Commit(key, _) = &item
                && key == target
            {
                found = true;
            }
            Ok(!found)
        });
        if walked.is_ok() && found {
            return Ok(Some(info));
        }
    }
    Ok(None)
}

/// What the mount opens, from `--root` and `--commit --temp`. It writes
/// nothing, except the temporary branch of `--commit --temp`: a hold of the
/// ref that has the commit keeps its packs while the new name is made. The
/// caller holds the store lock. The ref map opens through `app`.
pub(crate) fn resolve(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, args: &StartArgs, commit: Option<ObjectKey>) -> Result<Target, Box<dyn Error>> {
    if let Some(commit) = commit {
        let refs = crate::open::ref_map_for_write(app, store)?;
        let from = find_holder(&refs, &commit)?.ok_or_else(|| {
            format!("cannot mount the commit {}: no branch, tag or pin has it in its history (a commit hash is a commit, not a tree or a file)", commit.to_hex())
        })?;
        let now = crate::roots::Now::read();
        let temp = refs
            .fork_temp(commit, &from, Some(now.secs + TEMP_TTL_SECS), now.fresh()?)
            .map_err(|e| format!("cannot mount the commit {}: {e}", commit.to_hex()))?;
        return Ok(Target::Temp(temp));
    }
    let Some(sel) = args.root.as_deref() else {
        return Ok(Target::Host);
    };
    let refs = crate::open::ref_map(app, store)?;
    let info = refs.resolve(sel, |_| true).map_err(|e| format!("cannot mount {}: {e}", crate::roots::printable(sel)))?;
    if let Some(why) = &info.damaged {
        return Err(format!("cannot mount {}: its note does not read ({why})", crate::roots::printable(&info.engine_name)).into());
    }
    match info.kind {
        RefKind::Branch => match args.branch.as_deref() {
            Some(b) if b != info.engine_name => {
                Err(format!("--root names the branch {} and --branch names {}; give one of them", crate::roots::printable(&info.engine_name), crate::roots::printable(b)).into())
            }
            _ => Ok(Target::Branch(info.engine_name)),
        },
        RefKind::Tag | RefKind::Pin => Ok(Target::Held(info)),
        RefKind::Temp => Err(format!(
            "ref {} is a temporary branch and is not mounted with --root; keep it as a branch first: slicefs root keep {} {} --name NAME",
            info.id,
            store.display(),
            info.id
        )
        .into()),
    }
}

/// Remove a temporary branch that no mount holds (the open of its branch
/// failed). Best effort: the expiry pass removes it later if this fails.
pub(crate) fn drop_temp(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, temp: &RefInfo) {
    if let Ok(refs) = crate::open::ref_map_for_write(app, store) {
        let _ = refs.delete(temp);
    }
}

/// The note on stderr when a stop keeps the temporary branch of a temp mount:
/// the branch, the cause `why`, its end time and the command that keeps it.
pub(crate) fn kept_note(store: &Path, temp: &RefInfo, why: &str) -> String {
    let ends = temp.expires_at().map_or_else(|| "has no end time".to_owned(), |t| format!("ends {}", crate::roots::utc(t)));
    format!(
        "note: temporary branch {} was kept: {why}; the next mount of the commit starts a new one; this one {ends}; keep it, with the writes in its write log on this machine, with: slicefs root keep {} {} --name NAME",
        temp.id,
        store.display(),
        temp.id
    )
}

/// End the temporary branch `temp` of a temp mount at its stop (TMP-01).
/// After a clean unmount (the shutdown ran and its final commit worked) the
/// branch is deleted and [`TempEnd::Removed`] has its final commit. Else it
/// stays ([`TempEnd::Kept`], with the note of [`kept_note`] to `note`, which
/// the stop of the mount prints on stderr). No mount
/// opens a temporary branch again: `root keep` on this machine replays the
/// write log of a crash on it, commits it and keeps that commit, and the
/// expiry pass removes the branch when it ends. It never panics: the stop must
/// release the locks.
///
/// The writer must have given the lease back (the file system was dropped), or
/// the engine refuses the delete.
pub(crate) fn finish_temp(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, temp: &RefInfo, shut_down: bool, committed: bool, final_commit: Option<ObjectKey>, note: &dyn Fn(&str)) -> TempEnd {
    match remove_temp(app, store, temp, shut_down, committed, final_commit) {
        Ok(end) => end,
        Err(why) => {
            note(&kept_note(store, temp, &why));
            TempEnd::Kept { id: temp.id }
        }
    }
}

fn remove_temp(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, temp: &RefInfo, shut_down: bool, committed: bool, final_commit: Option<ObjectKey>) -> Result<TempEnd, String> {
    if !shut_down {
        return Err("the mount did not end cleanly".to_owned());
    }
    if !committed {
        return Err("the final commit failed".to_owned());
    }
    let commit = final_commit.ok_or("the branch has no commit")?;
    let refs = crate::open::ref_map_for_write(app, store).map_err(|e| format!("the store cannot be opened: {e}"))?;
    let now = refs.resolve(&temp.id.to_string(), |k| k == RefKind::Temp).map_err(|e| format!("the branch cannot be read: {e}"))?;
    if now.commit_key() != commit {
        return Err("the head is not the last commit of the temporary branch".to_owned());
    }
    refs.delete(&now).map_err(|e| format!("the delete failed: {e}"))?;
    Ok(TempEnd::Removed { id: temp.id, commit })
}
