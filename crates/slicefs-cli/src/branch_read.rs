//! The read of the state of a branch with no lease and no lock on the
//! journal: the way `stats`, `scrub`, `root commit` and the other readers see
//! a store (the place of the old scan of the segments).
//!
//! The head of the branch is the root of its last engine commit (a commit
//! object, `metadata::commit::read_head`). The journal of the branch on this
//! machine gives the number of requests that no commit covers. A journal that a
//! process has open (a mount, or a command that writes) cannot be read: the
//! state is then the last commit.
//!
//! The refs of a store are read from the engine names (`RefMap`), not here.

use std::error::Error;
use std::path::Path;

use metadata::wal::{decode_record, Record};

use crate::mount::{read_branch_state, BranchState};

/// Reads the branch that `--branch` names (default: this host) of `store`.
/// A branch with no commit, and a store with no header, have no head. A
/// journal that a process has open (a mount, or a command that writes) cannot
/// be read: the state is then the last commit.
pub fn read(store: &Path) -> Result<BranchState, Box<dyn Error>> {
    let branch = crate::host::selected_branch()?;
    read_branch(store, &branch)
}

/// [`read`] of the branch `branch`.
pub fn read_branch(store: &Path, branch: &str) -> Result<BranchState, Box<dyn Error>> {
    // A store with no header has no branch, and a read makes nothing (the
    // engine makes its directories when it is opened).
    if crate::header::read(store)?.is_none() {
        return Ok(BranchState { head: None, note: Vec::new(), pending: 0, last: None });
    }
    let (io, commit) = crate::content::store_io_read_branch(store, branch)?;
    let cs = std::sync::Arc::clone(io.store());
    let mut state = read_branch_state(&cs, commit.as_ref(), None)?;
    let local = crate::host::selected_local().map_or_else(|| crate::content::default_local_dir(store), Path::to_path_buf);
    let dir = storage_engine::DirHome::new(&local).journal_path(branch).map_err(|e| format!("the journal of the branch {branch}: {e}"))?;
    if dir.is_dir() {
        let from = commit.as_ref().and_then(|c| c.cover).map_or(0, |(_, lsn)| lsn);
        let mut pending = 0;
        let read = storage_engine::read_records(&dir, from, &mut |rec| {
            match decode_record(rec) {
                Ok(Record::Op(_)) => pending += 1,
                Err(e) => return Err(storage_engine::Error::Corrupt(e.to_string())),
            }
            Ok(())
        });
        match read {
            Ok(()) => state.pending = pending,
            // A process has the journal: the last commit is all that can be seen.
            Err(e) if e.to_string().contains("in use") => {}
            Err(e) => return Err(format!("the write log of the branch {branch} cannot be read: {e}").into()),
        }
    }
    Ok(state)
}
