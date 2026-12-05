//! The read of the state of a branch with no lease and no lock on the
//! journal: the way `stats`, `scrub`, `root list` and the other readers see a
//! store (the place of the old scan of the segments).
//!
//! The head record of the branch gives the head and the registry. The journal
//! of the branch on this machine gives the ref records that no commit covers
//! and the number of requests that no commit covers. A journal that a process
//! has open (a mount, or a command that writes) cannot be read: the state is
//! then the last commit, and `journal_in_use` says so.

use std::error::Error;
use std::path::Path;

use metadata::registry::{RefEntry, Registry};
use metadata::wal::{decode_record, Record};

use crate::mount::{read_branch_state, BranchState};

/// Reads the branch that `--branch` names (default: this host) of `store`.
/// A branch with no commit, and a store with no header, have no head and an
/// empty registry. A journal that a process has open (a mount, or a command
/// that writes) cannot be read: the state is then the last commit.
pub(crate) fn read(store: &Path) -> Result<BranchState, Box<dyn Error>> {
    let branch = crate::host::selected_branch()?;
    read_branch(store, &branch)
}

/// [`read`] of the branch `branch`.
pub(crate) fn read_branch(store: &Path, branch: &str) -> Result<BranchState, Box<dyn Error>> {
    // A store with no header has no branch, and a read makes nothing (the
    // engine makes its directories when it is opened).
    if crate::header::read(store)?.is_none() {
        return Ok(BranchState { head: None, registry: Registry::new(), pending: 0, last: None });
    }
    let (io, commit) = crate::content::store_io_read_branch(store, branch)?;
    let cs = std::sync::Arc::clone(io.store());
    let mut state = read_branch_state(&cs, commit.as_ref(), None)?;
    let local = crate::host::selected_local().map_or_else(|| crate::content::default_local_dir(store), Path::to_path_buf);
    let dir = storage_engine::DirHome::new(&local).journal_path(branch).map_err(|e| format!("the journal of the branch {branch}: {e}"))?;
    if dir.is_dir() {
        let from = commit.as_ref().and_then(|c| c.cover).map_or(0, |(_, lsn)| lsn);
        let mut registry = std::mem::replace(&mut state.registry, Registry::new());
        let mut pending = 0;
        let read = storage_engine::read_records(&dir, from, &mut |rec| {
            match decode_record(rec) {
                Ok(Record::Op(_)) => pending += 1,
                Ok(Record::RefPut(bytes)) => match RefEntry::decode(bytes) {
                    Ok(entry) => registry.apply_put(entry),
                    Err(e) => return Err(storage_engine::Error::Corrupt(format!("a RefPut record does not decode: {e}"))),
                },
                Ok(Record::RefDel(id)) => {
                    registry.apply_del(&id);
                }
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
        state.registry = registry;
    }
    Ok(state)
}

impl BranchState {
    /// The GC roots of this state: every ref of the registry and the head
    /// (see `Registry::gc_roots`). A state with no head gives the roots of the
    /// registry alone.
    pub(crate) fn gc_roots(&self, io: &mut impl metadata::store_io::NodeRead) -> Result<metadata::gc::GcRoots, metadata::registry::RegistryError> {
        let mounted = self.head.as_ref().map(|h| (&h.commit, &h.root));
        self.registry.gc_roots(mounted, io)
    }

    /// [`gc_roots`](Self::gc_roots) for scrub (see `Registry::gc_roots_lenient`):
    /// a ref whose target cannot be read as a commit goes to `unreadable`, and
    /// the other roots are still given.
    pub(crate) fn gc_roots_lenient(
        &self,
        io: &mut impl metadata::store_io::NodeRead,
        unreadable: impl FnMut(&RefEntry, metadata::commit::CommitError),
    ) -> metadata::gc::GcRoots {
        let mounted = self.head.as_ref().map(|h| (&h.commit, &h.root));
        self.registry.gc_roots_lenient(mounted, io, unreadable)
    }
}
