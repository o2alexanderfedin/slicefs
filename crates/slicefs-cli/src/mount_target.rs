//! The recovery of a write log that a crash left, before a mount or a command
//! that commits uses the branch.
//!
//! A write log (the journal of the branch on this machine) that holds
//! requests is replayed onto the head of its own branch and committed first
//! ([`recover_pending_log`], `mount::recover_pending`), so the log is empty
//! when the mount starts.
//!
//! The mount targets of plan 41-20 (a tag or a pin mounted read-only, a
//! temporary branch made by fork) are not here yet: `mount --root` and `mount
//! --commit --temp` refuse with a message that names that plan.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;

use metadata::store::CommitOutcome;
use metadata::wal::WalConfig;

use crate::filesystem::DirtyConfig;
use crate::header::{Header, StoreLock};
use crate::oplog::ReplayStats;

/// The settings of the mount that the recovery of a write log uses. The
/// replay writes chunks and metadata, so it must write them as the mount
/// does (T-34-10): the same write hash, compression level, dirty-data limits
/// and write-log mode.
pub(crate) struct RecoverOpts<'a> {
    /// `--hash`: the write hash to record before the store opens (`None`:
    /// keep the recorded one). `start` skips its own record when it ran here.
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

/// Replay the pending write log of the branch onto its own owner and commit
/// it (MNT-03), for `root commit` on a store that no mount holds: it opens
/// the branch (the writer lease and the journal), and `mount::recover_pending`
/// does the work, so a command and a mount recover the same way. A branch with
/// no request in its journal does nothing and returns `None`.
///
/// On a replay or commit error the file system is closed with no commit and
/// the error is returned; the log stays for the next start. The held store
/// lock `_lock` is the proof that no other process on this machine writes the
/// store; the caller reads the branch again afterwards.
pub(crate) fn recover_pending_log(store: &Path, _lock: &StoreLock, opts: &RecoverOpts) -> Result<Option<Recovered>, Box<dyn Error>> {
    let branch = crate::host::selected_branch()?;
    let (io, log) = crate::mount::open_branch_io(store, &branch, crate::host::selected_local(), opts.hash, opts.meta_cache_size, Some(opts.zstd_level))?;
    let cs = Arc::clone(io.lock().unwrap().store());
    let state = crate::mount::read_branch_state(&cs, cs.branch_head().as_ref(), Some(&log));
    let recovered = match state {
        Ok(state) if state.pending > 0 => crate::mount::recover_pending(store, &io, &log, &state, opts).map(Some),
        Ok(_) => Ok(None),
        Err(e) => Err(e),
    };
    drop(log);
    let closed = cs.close();
    let recovered = recovered?;
    closed.map_err(|e| format!("closing the chunk store failed: {e}"))?;
    Ok(recovered)
}
